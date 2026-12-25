//! Process-local fixture state. The lock outlives the home guard so restoration
//! and removal finish before another public test can start a listener, including
//! across sibling test modules compiled into one aggregated test executable.
use std::{ffi::OsString, io::ErrorKind, path::PathBuf, time::Duration};
use tokio::sync::{Mutex, MutexGuard};

pub struct ServerTestLock(Mutex<()>);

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
    pub const fn new() -> Self {
        Self(Mutex::const_new(()))
    }

    pub async fn lock(&self) -> (TestHomeGuard, MutexGuard<'_, ()>) {
        let lock = self.0.lock().await;
        let process_lock_dir = acquire_process_home_lock().await;
        (
            TestHomeGuard::with_process_lock(Some(process_lock_dir)),
            lock,
        )
    }
}

pub struct TestHomeGuard {
    previous: Option<OsString>,
    path: PathBuf,
    process_lock_dir: Option<PathBuf>,
}

impl TestHomeGuard {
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

    #[allow(dead_code)]
    pub fn new() -> Self {
        Self::with_process_lock(None)
    }

    fn with_process_lock(process_lock_dir: Option<PathBuf>) -> Self {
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
        Self {
            previous,
            path,
            process_lock_dir,
        }
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
        let absent = !self.path.exists();
        if let Some(lock_dir) = self.process_lock_dir.take() {
            let _ = std::fs::remove_dir(&lock_dir);
        }
        assert!(absent, "owned fixture home must be absent");
        eprintln!(
            "fixture-home-cleanup absent=true path={}",
            self.path.display()
        );
    }
}
