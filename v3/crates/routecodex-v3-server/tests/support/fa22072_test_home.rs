//! Process-local fixture state. The lock outlives the home guard so restoration
//! and removal finish before another public test can start a listener.
use std::sync::{Arc, OnceLock};
use std::{ffi::OsString, path::PathBuf};
use tokio::sync::{Mutex, OwnedMutexGuard};

pub struct ServerTestLock(OnceLock<Arc<Mutex<()>>>);

impl ServerTestLock {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    fn mutex(&self) -> &Arc<Mutex<()>> {
        self.0.get_or_init(|| Arc::new(Mutex::new(())))
    }

    /// Acquire the process-local HOME fixture as one lease.
    ///
    /// The mutex is owned by the returned `TestHomeGuard`, not by the second
    /// tuple element. `TestHomeGuard::drop` restores HOME and removes its owned
    /// directory, and only then do the guard's fields drop and release the
    /// mutex. Existing `let (_home_guard, _lock) = ...` bindings therefore stay
    /// correct: the inert token drops first and the lease keeps the mutex until
    /// cleanup is complete.
    pub async fn lock(&self) -> (TestHomeGuard, TestHomeLockToken) {
        let guard = self.mutex().clone().lock_owned().await;
        (
            TestHomeGuard::new_leased(guard),
            TestHomeLockToken::default(),
        )
    }

    /// Report whether the HOME lease is currently held by any owner.
    ///
    /// Used by the lease-order regression test to prove that the mutex outlives
    /// fixture cleanup without relying on timing.
    #[allow(dead_code)] // Only the lease-order regression test needs this probe.
    pub fn lease_is_held(&self) -> bool {
        self.mutex().try_lock().is_err()
    }

    /// Acquire the lease in two steps and report the HOME observed at the handover.
    ///
    /// The reported value is read while the lease is already held by this caller
    /// and before this caller installs its own fixture home, so it is exactly the
    /// state the previous lease owner left behind.
    #[allow(dead_code)] // Only the lease-order regression test needs this probe.
    pub async fn lock_observed(&self) -> (Option<OsString>, TestHomeGuard, TestHomeLockToken) {
        let guard = self.mutex().clone().lock_owned().await;
        let observed = std::env::var_os("HOME");
        (
            observed,
            TestHomeGuard::new_leased(guard),
            TestHomeLockToken::default(),
        )
    }
}

/// Inert tuple companion kept so existing `(_home_guard, _lock)` bindings compile
/// without owning the mutex. Dropping it never releases the HOME lease.
#[derive(Default)]
pub struct TestHomeLockToken;

pub struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
    // Declared last so it drops after `Drop::drop` finished HOME restoration and
    // directory removal.
    _lease: Option<OwnedMutexGuard<()>>,
}

impl TestHomeGuard {
    /// Create a fixture home whose mutex lease the guard itself owns.
    ///
    /// The mutex is released from the guard's field drop, which runs only after
    /// `Drop::drop` restored HOME and removed the owned directory. Callers that
    /// receive the guard therefore keep the lease for the whole cleanup window.
    fn new_leased(lease: OwnedMutexGuard<()>) -> Self {
        let (previous, path) = create_fixture_home();
        Self {
            previous,
            path,
            _lease: Some(lease),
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

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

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
