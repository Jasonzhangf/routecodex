// feature_id: v3.config_mgmt_store
// Revision ledger 跨进程串行化：ledger 的读-改-写（seq 递增 + 整文件替换）必须
// 在进程间互斥，否则两个 Admin 进程各自读到同一份旧 ledger，各自算出同一个
// `seq`，后写者覆盖先写者，导致「已提交 N 条、账本只剩 M 条」的静默丢账。
// 唯一 owner 是 config-mgmt 的 RevisionStore；锁只保护 ledger 文件本身，
// 不参与配置语义、不做准入判定。
use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use crate::store::V3ConfigMgmtError;

/// ledger 旁的独占锁文件（`<ledger>.lock`）。进程内与跨进程共用同一把
/// advisory `flock` 独占锁，因此同进程内的多个 store 实例也互斥。
#[derive(Debug)]
pub(crate) struct LedgerLock {
    file: File,
}

impl LedgerLock {
    /// 阻塞获取独占锁；返回即表示本进程独占 ledger 的读-改-写窗口。
    pub(crate) fn acquire(ledger_path: &Path) -> Result<Self, V3ConfigMgmtError> {
        if let Some(parent) = ledger_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let path = lock_path(ledger_path);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(V3ConfigMgmtError::Revision(format!(
                "revision ledger lock {} failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            )));
        }
        Ok(Self { file })
    }
}

impl Drop for LedgerLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

fn lock_path(ledger_path: &Path) -> PathBuf {
    let mut name = ledger_path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("config-revisions.json"));
    name.push(".lock");
    ledger_path.with_file_name(name)
}
