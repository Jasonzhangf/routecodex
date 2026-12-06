//! Deterministic disk ring quota enforcement by entry count and total bytes.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskRingQuota {
    pub max_entries: usize,
    pub max_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiskQuotaReport {
    pub kept_entries: usize,
    pub kept_bytes: u64,
    pub evicted_entries: usize,
    pub evicted_bytes: u64,
}

#[derive(Debug)]
struct MeasuredEntry {
    path: PathBuf,
    modified: SystemTime,
    bytes: u64,
    protected: bool,
}

impl DiskRingQuota {
    pub const fn new(max_entries: usize, max_bytes: u64) -> Self {
        Self {
            max_entries,
            max_bytes,
        }
    }

    /// Evicts oldest unprotected entries (files or directories) under `dir` until
    /// remaining count <= `max_entries` and total size <= `max_bytes`.
    pub fn enforce(&self, dir: &Path, protect: Option<&Path>) -> Result<DiskQuotaReport, String> {
        if !dir.exists() {
            return Ok(DiskQuotaReport::default());
        }
        let mut entries = Vec::new();
        for item in fs::read_dir(dir).map_err(|error| error.to_string())? {
            let item = item.map_err(|error| error.to_string())?;
            let path = item.path();
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'))
            {
                continue;
            }
            let metadata = item.metadata().map_err(|error| error.to_string())?;
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let bytes = path_size(&path, &metadata)?;
            let protected = protect.is_some_and(|target| target == path);
            entries.push(MeasuredEntry {
                path,
                modified,
                bytes,
                protected,
            });
        }

        entries.sort_by(|left, right| {
            left.modified
                .cmp(&right.modified)
                .then_with(|| left.path.cmp(&right.path))
        });

        let mut total_entries = entries.len();
        let mut total_bytes: u64 = entries.iter().map(|entry| entry.bytes).sum();
        let mut report = DiskQuotaReport::default();

        for entry in &entries {
            if total_entries <= self.max_entries && total_bytes <= self.max_bytes {
                break;
            }
            if entry.protected {
                continue;
            }
            if entry.path.is_dir() {
                fs::remove_dir_all(&entry.path).map_err(|error| error.to_string())?;
            } else {
                fs::remove_file(&entry.path).map_err(|error| error.to_string())?;
            }
            total_entries = total_entries.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(entry.bytes);
            report.evicted_entries = report.evicted_entries.saturating_add(1);
            report.evicted_bytes = report.evicted_bytes.saturating_add(entry.bytes);
        }

        report.kept_entries = total_entries;
        report.kept_bytes = total_bytes;
        Ok(report)
    }
}

fn path_size(path: &Path, metadata: &fs::Metadata) -> Result<u64, String> {
    if !metadata.is_dir() {
        return Ok(metadata.len());
    }
    let mut total = 0_u64;
    for item in fs::read_dir(path).map_err(|error| error.to_string())? {
        let item = item.map_err(|error| error.to_string())?;
        let child_meta = item.metadata().map_err(|error| error.to_string())?;
        total = total.saturating_add(path_size(&item.path(), &child_meta)?);
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::DiskRingQuota;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn enforces_count_and_byte_budget_while_protecting_newest() {
        let dir = tempdir().unwrap();
        let oldest = dir.path().join("01-oldest.bin");
        let middle = dir.path().join("02-middle.bin");
        let newest = dir.path().join("03-newest.bin");
        fs::write(&oldest, vec![b'a'; 60]).unwrap();
        fs::write(&middle, vec![b'b'; 60]).unwrap();
        fs::write(&newest, vec![b'c'; 60]).unwrap();

        let quota = DiskRingQuota::new(2, 100);
        let report = quota.enforce(dir.path(), Some(&newest)).unwrap();
        assert_eq!(report.kept_entries, 1);
        assert_eq!(report.kept_bytes, 60);
        assert_eq!(report.evicted_entries, 2);
        assert!(!oldest.exists());
        assert!(!middle.exists());
        assert!(newest.exists());
    }
}
