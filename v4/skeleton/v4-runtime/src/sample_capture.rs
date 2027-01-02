//! Best-effort redacted failed-request sample capture shell (`~/.rcc/codex-samples`).
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.
//! Never logs or persists unredacted credentials, auth headers, or bearer/API-key strings.

#[path = "sample_redact.rs"]
mod sample_redact;

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use serde_json::Value;
use tokio::sync::Semaphore;

use crate::access_log::{sanitize_error_hint, unix_ts_ms};

pub use sample_redact::{
    protocol_subdir, redact_error_body, redact_json, redact_str, sanitize_provider_segment,
    truncate_utf8_bytes, DEFAULT_MAX_SAMPLES_PER_PROTOCOL, MAX_ERROR_BODY_BYTES, SAMPLES_DIR_ENV,
};
use sample_redact::{build_sample_payload, resolve_samples_root_from, SamplePayloadInput};

const MAX_CONCURRENT_CAPTURES: usize = 8;

static CAPTURE_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn capture_semaphore() -> Arc<Semaphore> {
    CAPTURE_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_CAPTURES)))
        .clone()
}

/// Metadata and payload inputs for capturing one failed proxy attempt or terminal abort.
pub struct FailedSample<'a> {
    pub req_seq: u64,
    pub port: u16,
    pub entry_protocol: &'a str,
    pub target_provider: &'a str,
    pub target_model: &'a str,
    pub status: u16,
    pub error_hint: &'a str,
    pub request: &'a Value,
    pub error_body: &'a str,
}

/// Owned payload for non-blocking background capture via `spawn_blocking`.
#[derive(Debug, Clone)]
pub struct OwnedFailedSample {
    pub req_seq: u64,
    pub port: u16,
    pub entry_protocol: String,
    pub target_provider: String,
    pub target_model: String,
    pub status: u16,
    pub error_hint: String,
    pub request: Value,
    pub error_body: String,
}

impl OwnedFailedSample {
    pub fn from_parts(
        req_seq: u64,
        port: u16,
        entry_protocol: &str,
        target_provider: &str,
        target_model: &str,
        status: u16,
        error_hint: &str,
        request: &Value,
        error_body: &str,
    ) -> Self {
        Self {
            req_seq,
            port,
            entry_protocol: entry_protocol.to_owned(),
            target_provider: target_provider.to_owned(),
            target_model: target_model.to_owned(),
            status,
            error_hint: error_hint.to_owned(),
            request: request.clone(),
            error_body: error_body.to_owned(),
        }
    }

    pub fn as_borrowed(&self) -> FailedSample<'_> {
        FailedSample {
            req_seq: self.req_seq,
            port: self.port,
            entry_protocol: &self.entry_protocol,
            target_provider: &self.target_provider,
            target_model: &self.target_model,
            status: self.status,
            error_hint: &self.error_hint,
            request: &self.request,
            error_body: &self.error_body,
        }
    }
}

/// Resolve the samples root directory from `ROUTECODEX_V4_SAMPLES_DIR` or `$HOME/.rcc/codex-samples`.
pub fn resolve_samples_root() -> Option<PathBuf> {
    let env_dir = std::env::var(SAMPLES_DIR_ENV).ok();
    let home = std::env::var("HOME").ok();
    resolve_samples_root_from(env_dir.as_deref(), home.as_deref())
}

#[cfg(unix)]
fn open_private_temp(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private_temp(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

pub(crate) fn remove_file_best_effort(path: &Path, context: &str) {
    if let Err(err) = fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!(
                "cleanup {context} failed for `{}`: {}",
                path.display(),
                sanitize_error_hint(&err.to_string())
            );
        }
    }
}

fn collect_json_files(dir: &Path) -> Vec<(SystemTime, String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut json_files = Vec::new();
    for entry in entries.flatten() {
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_file || !name.ends_with(".json") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        json_files.push((mtime, name, entry.path()));
    }
    json_files
}

fn prune_oldest_json(dir: &Path, max_files: usize) {
    let mut json_files = collect_json_files(dir);
    if json_files.len() <= max_files {
        return;
    }
    json_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let excess = json_files.len() - max_files;
    for (_, _, path) in json_files.into_iter().take(excess) {
        remove_file_best_effort(&path, "prune");
    }
}

fn write_atomic_private(tmp_path: &Path, final_path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let write_res = (|| -> std::io::Result<()> {
        let mut file = open_private_temp(tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp_path, final_path)
    })();
    if write_res.is_err() {
        remove_file_best_effort(tmp_path, "cleanup");
    }
    write_res
}

fn write_sample_to_root(
    root: &Path,
    sample: &FailedSample<'_>,
    max_per_protocol: usize,
) -> std::io::Result<PathBuf> {
    let ts = unix_ts_ms();
    let proto_dir = root.join(protocol_subdir(sample.entry_protocol));
    fs::create_dir_all(&proto_dir)?;

    let provider_seg = sanitize_provider_segment(sample.target_provider);
    let file_name = format!(
        "{provider_seg}_{}_req{}_{ts}.json",
        sample.status, sample.req_seq
    );
    let final_path = proto_dir.join(&file_name);
    let tmp_seq = TMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = proto_dir.join(format!(".{file_name}.{tmp_seq}.tmp"));

    let payload = build_sample_payload(SamplePayloadInput {
        ts,
        req_seq: sample.req_seq,
        port: sample.port,
        entry_protocol: sample.entry_protocol,
        target_provider: sample.target_provider,
        target_model: sample.target_model,
        status: sample.status,
        error_hint: sample.error_hint,
        request: sample.request,
        error_body: sample.error_body,
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

    write_atomic_private(&tmp_path, &final_path, &bytes)?;
    prune_oldest_json(&proto_dir, max_per_protocol);
    Ok(final_path)
}

/// Best-effort capture of a failed request sample; never fails or aborts proxy handling.
pub fn capture_failed_sample(sample: &FailedSample<'_>) {
    let Some(root) = resolve_samples_root() else {
        return;
    };
    if let Err(err) = write_sample_to_root(&root, sample, DEFAULT_MAX_SAMPLES_PER_PROTOCOL) {
        eprintln!(
            "sample_capture write failed for req{} status={}: {}",
            sample.req_seq,
            sample.status,
            sanitize_error_hint(&err.to_string())
        );
    }
}

/// Schedule bounded non-blocking sample capture on Tokio's blocking thread pool.
pub fn capture_failed_sample_async(sample: OwnedFailedSample) {
    let Ok(permit) = capture_semaphore().try_acquire_owned() else {
        return;
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        capture_failed_sample(&sample.as_borrowed());
    });
}

#[cfg(test)]
#[path = "sample_capture_tests.rs"]
mod sample_capture_tests;
