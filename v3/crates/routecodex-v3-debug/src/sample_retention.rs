//! Startup and write-time sample retention.
//!
//! Retention is optional housekeeping over the shared sample tree, so an
//! unreadable or vanished directory must never fail the caller's mainline: the
//! affected entry is left untouched and the reason is recorded. The single
//! contract-bound retention failure is the process-shared lock, which stays
//! with its owner in [`crate::sample_store`].

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn record_v3_codex_sample_retention_skip(path: &Path, error: &dyn std::fmt::Display) {
    eprintln!("codex sample retention skipped {}: {error}", path.display());
}

fn next_v3_codex_sample_retention_entry(
    entries: &mut fs::ReadDir,
    context: &Path,
) -> Option<fs::DirEntry> {
    loop {
        match entries.next()? {
            Ok(entry) => return Some(entry),
            Err(error) => record_v3_codex_sample_retention_skip(context, &error),
        }
    }
}

fn visit_v3_codex_sample_child_dirs(dir: &Path, mut visit: impl FnMut(PathBuf)) {
    let mut entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            record_v3_codex_sample_retention_skip(dir, &error);
            return;
        }
    };
    while let Some(entry) = next_v3_codex_sample_retention_entry(&mut entries, dir) {
        match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => visit(entry.path()),
            Ok(_) => {}
            Err(error) => record_v3_codex_sample_retention_skip(&entry.path(), &error),
        }
    }
}

fn sort_request_dirs(dirs: &mut [(PathBuf, SystemTime)]) {
    dirs.sort_by(|left, right| {
        left.1
            .cmp(&right.1)
            .then_with(|| left.0.as_os_str().cmp(right.0.as_os_str()))
    });
}

/// Keep at most `retention` request directories across every endpoint and port.
///
/// Every filesystem failure below is per-entry housekeeping, so it is recorded
/// and skipped rather than propagated: a vanished or unreadable sample
/// directory must not stop the aggregate server from binding its listeners.
pub(crate) fn enforce_v3_codex_sample_global_retention(
    samples_root: &Path,
    protected_request_dir: Option<&Path>,
    retention: usize,
) -> Result<(), String> {
    let mut request_dirs = Vec::new();
    visit_v3_codex_sample_child_dirs(samples_root, |endpoint_path| {
        let ports_dir = endpoint_path.join("ports");
        if !ports_dir.is_dir() {
            return;
        }
        visit_v3_codex_sample_child_dirs(&ports_dir, |port_path| {
            visit_v3_codex_sample_child_dirs(&port_path, |path| {
                let Ok(modified) = fs::metadata(&path).and_then(|metadata| metadata.modified())
                else {
                    record_v3_codex_sample_retention_skip(&path, &"metadata unavailable");
                    return;
                };
                request_dirs.push((path, modified));
            });
        });
    });
    if request_dirs.len() <= retention {
        return Ok(());
    }
    sort_request_dirs(&mut request_dirs);
    let excess = request_dirs.len() - retention;
    let removable = request_dirs
        .into_iter()
        .filter(|(entry, _)| {
            protected_request_dir.is_none_or(|protected| entry.as_path() != protected)
        })
        .take(excess)
        .collect::<Vec<_>>();
    if removable.len() != excess {
        return Err(format!(
            "codex sample retention cannot preserve current request while removing {excess} directories"
        ));
    }
    for (entry, _) in removable {
        if let Err(error) = fs::remove_dir_all(&entry) {
            record_v3_codex_sample_retention_skip(&entry, &error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::sort_request_dirs;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    #[test]
    fn request_directories_sort_oldest_first_with_path_tie_break() {
        let first = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let mut dirs = vec![
            (PathBuf::from("same-time/z"), first),
            (PathBuf::from("new"), first + Duration::from_secs(2)),
            (PathBuf::from("old"), first),
            (PathBuf::from("same-time/a"), first),
        ];
        sort_request_dirs(&mut dirs);
        assert_eq!(
            dirs.into_iter().map(|(path, _)| path).collect::<Vec<_>>(),
            vec![
                PathBuf::from("old"),
                PathBuf::from("same-time/a"),
                PathBuf::from("same-time/z"),
                PathBuf::from("new"),
            ]
        );
    }
}
