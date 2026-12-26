//! Process-local fixture state. The lock outlives the home guard so restoration
//! and removal finish before another public test can start a listener.
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard};

pub struct ServerTestLock {
    process_wide: bool,
    isolated: OnceLock<Arc<Mutex<()>>>,
}

fn process_home_lock_dir() -> PathBuf {
    std::env::temp_dir().join(format!("fa22072-proc-home-lock-{}", std::process::id()))
}

async fn acquire_process_home_lock() -> PathBuf {
    let lock_dir = process_home_lock_dir();
    loop {
        match std::fs::create_dir(&lock_dir) {
            Ok(()) => return lock_dir,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(error) => panic!(
                "failed to create process home lock {}: {error}",
                lock_dir.display()
            ),
        }
    }
}

impl ServerTestLock {
    /// Lease shared by every module copy compiled into this test binary.
    ///
    /// `#[path]` includes compile separate copies of this module with separate
    /// Rust statics. The pid-scoped lock directory is therefore the single
    /// process-wide owner of the fixture HOME lease.
    pub const fn new() -> Self {
        Self {
            process_wide: true,
            isolated: OnceLock::new(),
        }
    }

    /// Instance-local lease for a private rendezvous while the process-wide
    /// fixture lease is already held by the outer test.
    #[allow(dead_code)]
    pub const fn new_isolated() -> Self {
        Self {
            process_wide: false,
            isolated: OnceLock::new(),
        }
    }

    fn isolated_mutex(&self) -> &Arc<Mutex<()>> {
        self.isolated.get_or_init(|| Arc::new(Mutex::new(())))
    }

    /// Acquire the HOME fixture as one lease.
    ///
    /// The mutex is owned by the returned `TestHomeGuard`, not by the second
    /// tuple element. `TestHomeGuard::drop` restores HOME and removes its owned
    /// directory, and only then do the guard's fields drop and release the
    /// mutex. Existing `let (_home_guard, _lock) = ...` bindings therefore stay
    /// correct: the inert token drops first and the lease keeps the mutex until
    /// cleanup is complete.
    pub async fn lock(&self) -> (TestHomeGuard, TestHomeLockToken) {
        if self.process_wide {
            let lock_dir = acquire_process_home_lock().await;
            (
                TestHomeGuard::new_process_leased(lock_dir),
                TestHomeLockToken,
            )
        } else {
            let guard = self.isolated_mutex().clone().lock_owned().await;
            (
                TestHomeGuard::new_leased(guard),
                TestHomeLockToken,
            )
        }
    }

    /// Report whether the HOME lease is currently held by any owner.
    ///
    /// Used by the lease-order regression test to prove that the mutex outlives
    /// fixture cleanup without relying on timing.
    #[allow(dead_code)] // Only the lease-order regression test needs this probe.
    pub fn lease_is_held(&self) -> bool {
        if self.process_wide {
            process_home_lock_dir().exists()
        } else {
            self.isolated_mutex().try_lock().is_err()
        }
    }

    /// Acquire the lease in two steps and report the HOME observed at the handover.
    ///
    /// The reported value is read while the lease is already held by this caller
    /// and before this caller installs its own fixture home, so it is exactly the
    /// state the previous lease owner left behind.
    #[allow(dead_code)] // Only the lease-order regression test needs this probe.
    pub async fn lock_observed(&self) -> (Option<OsString>, TestHomeGuard, TestHomeLockToken) {
        if self.process_wide {
            let lock_dir = acquire_process_home_lock().await;
            let observed = std::env::var_os("HOME");
            (
                observed,
                TestHomeGuard::new_process_leased(lock_dir),
                TestHomeLockToken,
            )
        } else {
            let guard = self.isolated_mutex().clone().lock_owned().await;
            let observed = std::env::var_os("HOME");
            (
                observed,
                TestHomeGuard::new_leased(guard),
                TestHomeLockToken,
            )
        }
    }
}

/// Inert tuple companion kept so existing `(_home_guard, _lock)` bindings compile
/// without owning the mutex. Dropping it never releases the HOME lease.
#[derive(Default)]
pub struct TestHomeLockToken;

#[allow(dead_code)]
enum TestHomeLease {
    Isolated(OwnedMutexGuard<()>),
    ProcessDirectory(PathBuf),
}

impl Drop for TestHomeLease {
    fn drop(&mut self) {
        if let TestHomeLease::ProcessDirectory(lock_dir) = self {
            std::fs::remove_dir(lock_dir).unwrap();
        }
    }
}

pub struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
    // Declared last so it drops after `Drop::drop` finished HOME restoration and
    // directory removal.
    _lease: Option<TestHomeLease>,
}

impl TestHomeGuard {
    /// Create a fixture home whose lease this guard owns until its field drop.
    ///
    /// The mutex is released from the guard's field drop, which runs only after
    /// `Drop::drop` restored HOME and removed the owned directory. Callers that
    /// receive the guard therefore keep the lease for the whole cleanup window.
    fn new_leased(lease: OwnedMutexGuard<()>) -> Self {
        let (previous, path) = create_fixture_home();
        Self {
            previous,
            path,
            _lease: Some(TestHomeLease::Isolated(lease)),
        }
    }

    /// Create a fixture home owned by the pid-scoped process lease directory.
    fn new_process_leased(lock_dir: PathBuf) -> Self {
        let (previous, path) = create_fixture_home();
        Self {
            previous,
            path,
            _lease: Some(TestHomeLease::ProcessDirectory(lock_dir)),
        }
    }

    #[allow(dead_code)] // Only sample-audit consumers need this shared helper.
    pub fn codex_samples_root(&self, port: u16) -> PathBuf {
        self.path
            .join(".rcc")
            .join("codex-samples")
            .join("openai-responses")
            .join("ports")
            .join(port.to_string())
    }

    #[allow(dead_code)]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    #[allow(dead_code)]
    pub fn new() -> Self {
        let (previous, path) = create_fixture_home();
        Self {
            previous,
            path,
            _lease: None,
        }
    }
}

fn create_fixture_home() -> (Option<OsString>, PathBuf) {
    let path = std::env::temp_dir().join(format!(
        "fa22072-boundary-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    let previous = std::env::var_os("HOME");
    std::env::set_var("HOME", &path);
    (previous, path)
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        std::fs::remove_dir_all(&self.path).unwrap();
        assert!(!self.path.exists(), "owned fixture home must be absent");
        eprintln!(
            "fixture-home-cleanup absent=true path={}",
            self.path.display()
        );
    }
}
