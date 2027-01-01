//! Best-effort redacted failed-request sample capture shell (`~/.rcc/codex-samples`).
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.
//! Never logs or persists unredacted credentials, auth headers, or bearer/API-key strings.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use serde_json::{json, Map, Value};
use tokio::sync::Semaphore;

use crate::access_log::{sanitize_error_hint, unix_ts_ms};

pub const SAMPLES_DIR_ENV: &str = "ROUTECODEX_V4_SAMPLES_DIR";
pub const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
pub const DEFAULT_MAX_SAMPLES_PER_PROTOCOL: usize = 200;
const MAX_CONCURRENT_CAPTURES: usize = 8;
const MIN_SK_TOKEN_LEN: usize = 8;

static CAPTURE_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn capture_semaphore() -> Arc<Semaphore> {
    CAPTURE_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_CAPTURES)))
        .clone()
}

const REDACTED: &str = "[redacted]";

const SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "x-api-key",
    "x-goog-api-key",
    "api_key",
    "apikey",
    "token",
    "secret",
    "password",
];

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
    #[allow(clippy::too_many_arguments)]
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

fn is_token_boundary(byte: Option<u8>) -> bool {
    !matches!(byte, Some(b) if b.is_ascii_alphanumeric() || b == b'_')
}

fn has_sk_secret_token(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let lower = raw.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    let mut i = 0usize;
    while let Some(rel) = lower[i..].find("sk-") {
        let idx = i + rel;
        let prev = if idx > 0 { Some(bytes[idx - 1]) } else { None };
        if is_token_boundary(prev) {
            let mut count = 0usize;
            for &b in &lbytes[idx + 3..] {
                if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                    count += 1;
                } else {
                    break;
                }
            }
            if count >= MIN_SK_TOKEN_LEN {
                return true;
            }
        }
        i = idx + 3;
    }
    false
}

fn has_bearer_token(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let lower = raw.to_ascii_lowercase();
    let mut i = 0usize;
    while let Some(rel) = lower[i..].find("bearer ") {
        let idx = i + rel;
        let prev = if idx > 0 { Some(bytes[idx - 1]) } else { None };
        if is_token_boundary(prev) {
            return true;
        }
        i = idx + 7;
    }
    false
}

/// Scrub a string if it contains a secret `sk-<token>` (>=8 token chars) or `bearer ` prefix
/// at a non-alphanumeric token boundary (avoids false positives like `task-1024` or `disk-full`).
pub fn redact_str(raw: &str) -> String {
    if has_sk_secret_token(raw) || has_bearer_token(raw) {
        REDACTED.to_owned()
    } else {
        raw.to_owned()
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SENSITIVE_KEYS.contains(&lower.as_str())
}

/// Recursively scrub sensitive object keys and any `sk-` / `bearer ` string values.
pub fn redact_json(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                let redacted_val = if is_sensitive_key(k) {
                    Value::String(REDACTED.to_owned())
                } else {
                    redact_json(v)
                };
                out.insert(k.clone(), redacted_val);
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        Value::String(s) => Value::String(redact_str(s)),
        other => other.clone(),
    }
}

/// Truncate a string slice to at most `max_bytes` along a valid UTF-8 char boundary.
pub fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> &str {
    if raw.len() <= max_bytes {
        return raw;
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

/// Redact an upstream/transport error body (JSON-aware when parseable) and cap to 16KB UTF-8.
pub fn redact_error_body(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let redacted = if trimmed.starts_with('{') || trimmed.starts_with('[') {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(parsed) => redact_json(&parsed).to_string(),
            Err(_) => redact_str(raw),
        }
    } else {
        redact_str(raw)
    };
    truncate_utf8_bytes(&redacted, MAX_ERROR_BODY_BYTES).to_owned()
}

/// Map canonical V4 wire protocol labels to codex-samples subdirectory names.
pub fn protocol_subdir(entry_protocol: &str) -> &'static str {
    match entry_protocol {
        "openai-chat" => "openai-chat-completions",
        "openai-responses" => "openai-responses",
        "anthropic-messages" => "anthropic-messages",
        "gemini-chat" => "gemini-generate-content",
        _ => "unknown",
    }
}

/// Sanitize a provider name segment to `[a-zA-Z0-9_-]`, replacing other chars with `_`.
pub fn sanitize_provider_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.trim_matches('_').is_empty() {
        "unknown".to_owned()
    } else {
        out
    }
}

fn resolve_samples_root_from(env_override: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let home_dir = home.map(str::trim).filter(|s| !s.is_empty())?;
    Some(PathBuf::from(home_dir).join(".rcc").join("codex-samples"))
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

fn prune_oldest_json(dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut json_files: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        json_files.push((mtime, name, entry.path()));
    }
    if json_files.len() <= max_files {
        return;
    }
    json_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let excess = json_files.len() - max_files;
    for (_, _, path) in json_files.into_iter().take(excess) {
        let _ = fs::remove_file(path);
    }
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

    let payload = json!({
        "ts": ts,
        "req_seq": sample.req_seq,
        "port": sample.port,
        "entry_protocol": sample.entry_protocol,
        "target_provider": sample.target_provider,
        "target_model": sample.target_model,
        "status": sample.status,
        "error_hint": sanitize_error_hint(sample.error_hint),
        "request": redact_json(sample.request),
        "error_body": redact_error_body(sample.error_body),
    });
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;

    let write_res = (|| -> std::io::Result<()> {
        let mut file = open_private_temp(&tmp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &final_path)
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return write_res.map(|()| final_path);
    }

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
mod tests {
    use super::*;
    use std::sync::Mutex;
    use uuid::Uuid;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "routecodex_v4_sample_capture_{label}_{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    fn cleanup_dir(dir: &Path) {
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn redact_json_recursively_scrubs_keys_and_secret_strings() {
        let raw = json!({
            "Authorization": "Bearer super-secret-jwt",
            "x-api-key": "raw-header-key",
            "X-Goog-Api-Key": "goog-key",
            "nested": {
                "api_key": "k1",
                "apikey": "k2",
                "Token": "t1",
                "SECRET": { "inner": "s1" },
                "password": "p1",
                "messages": [
                    { "role": "user", "content": "please ignore sk-live-abcdef123456" },
                    { "role": "user", "content": "use bearer xyz987" },
                    { "role": "user", "content": "harmless prompt text" }
                ]
            }
        });
        let redacted = redact_json(&raw);
        assert_eq!(redacted["Authorization"], "[redacted]");
        assert_eq!(redacted["x-api-key"], "[redacted]");
        assert_eq!(redacted["X-Goog-Api-Key"], "[redacted]");
        assert_eq!(redacted["nested"]["api_key"], "[redacted]");
        assert_eq!(redacted["nested"]["apikey"], "[redacted]");
        assert_eq!(redacted["nested"]["Token"], "[redacted]");
        assert_eq!(redacted["nested"]["SECRET"], "[redacted]");
        assert_eq!(redacted["nested"]["password"], "[redacted]");
        assert_eq!(redacted["nested"]["messages"][0]["content"], "[redacted]");
        assert_eq!(redacted["nested"]["messages"][1]["content"], "[redacted]");
        assert_eq!(
            redacted["nested"]["messages"][2]["content"],
            "harmless prompt text"
        );
    }

    #[test]
    fn redact_error_body_scrubs_secrets_and_truncates_utf8_boundary() {
        let json_secret = r#"{"error":{"api_key":"leak-me","message":"bad sk-abc12345678"}}"#;
        let out = redact_error_body(json_secret);
        let parsed: Value = serde_json::from_str(&out).expect("valid json");
        assert_eq!(parsed["error"]["api_key"], "[redacted]");
        assert_eq!(parsed["error"]["message"], "[redacted]");

        assert_eq!(redact_error_body("Authorization: Bearer abc"), "[redacted]");
        assert_eq!(redact_str("task-1024 failed: disk-full ask-me"), "task-1024 failed: disk-full ask-me");
        assert_eq!(redact_str("bad key sk-12345678 here"), "[redacted]");
        assert_eq!(redact_str("prefixsk-1234567890"), "prefixsk-1234567890");
        assert_eq!(redact_str("sk-short"), "sk-short");
        assert_eq!(redact_str("unbearer test"), "unbearer test");

        let mut big = String::new();
        for _ in 0..5000 {
            big.push('中');
        }
        let truncated = redact_error_body(&big);
        assert!(truncated.len() <= MAX_ERROR_BODY_BYTES);
        assert!(truncated.chars().all(|c| c == '中'));
    }

    #[test]
    fn protocol_subdir_and_provider_sanitization_match_contract() {
        assert_eq!(protocol_subdir("openai-chat"), "openai-chat-completions");
        assert_eq!(protocol_subdir("openai-responses"), "openai-responses");
        assert_eq!(protocol_subdir("anthropic-messages"), "anthropic-messages");
        assert_eq!(protocol_subdir("gemini-chat"), "gemini-generate-content");
        assert_eq!(protocol_subdir("other"), "unknown");

        assert_eq!(sanitize_provider_segment("my/bad:prov name"), "my_bad_prov_name");
        assert_eq!(sanitize_provider_segment("valid_prov-01"), "valid_prov-01");
        assert_eq!(sanitize_provider_segment("///.."), "unknown");
    }

    #[test]
    fn capture_honors_env_override_writes_private_json_and_leaves_no_tmp() {
        let _guard = ENV_LOCK.lock().expect("env lock");
        let dir = temp_test_dir("env");
        let prev = std::env::var_os(SAMPLES_DIR_ENV);
        std::env::set_var(SAMPLES_DIR_ENV, &dir);

        let req = json!({
            "model": "gpt-test",
            "api_key": "must-not-leak",
            "messages": [{ "role": "user", "content": "Bearer leaked-token" }]
        });
        capture_failed_sample(&FailedSample {
            req_seq: 42,
            port: 4444,
            entry_protocol: "openai-chat",
            target_provider: "bad/prov",
            target_model: "gpt-test",
            status: 500,
            error_hint: "boom sk-secret-123456",
            request: &req,
            error_body: r#"{"error":{"message":"failed sk-hidden-123456"}}"#,
        });

        match prev {
            Some(v) => std::env::set_var(SAMPLES_DIR_ENV, v),
            None => std::env::remove_var(SAMPLES_DIR_ENV),
        }

        let proto_dir = dir.join("openai-chat-completions");
        let entries: Vec<_> = fs::read_dir(&proto_dir)
            .expect("read proto dir")
            .flatten()
            .collect();
        assert_eq!(entries.len(), 1);
        let path = entries[0].path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("bad_prov_500_req42_"), "name={name}");
        assert!(name.ends_with(".json"), "name={name}");
        assert!(!name.contains(".tmp"), "name={name}");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let saved: Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).expect("parse sample json");
        assert_eq!(saved["req_seq"], 42);
        assert_eq!(saved["port"], 4444);
        assert_eq!(saved["entry_protocol"], "openai-chat");
        assert_eq!(saved["target_provider"], "bad/prov");
        assert_eq!(saved["target_model"], "gpt-test");
        assert_eq!(saved["status"], 500);
        assert_eq!(saved["error_hint"], "[redacted]");
        assert_eq!(saved["request"]["api_key"], "[redacted]");
        assert_eq!(saved["request"]["messages"][0]["content"], "[redacted]");
        assert!(!saved["error_body"].as_str().unwrap().contains("sk-hidden"));

        cleanup_dir(&dir);
    }

    #[test]
    fn write_sample_enforces_retention_cap_and_preserves_other_entries() {
        let dir = temp_test_dir("retention");
        let proto_dir = dir.join("anthropic-messages");
        fs::create_dir_all(&proto_dir).expect("create proto dir");
        let keep_txt = proto_dir.join("notes.txt");
        fs::write(&keep_txt, "keep").expect("write notes.txt");
        let keep_subdir = proto_dir.join("nested");
        fs::create_dir_all(&keep_subdir).expect("create nested dir");

        let req = json!({ "model": "claude-test" });
        for seq in 1..=5u64 {
            write_sample_to_root(
                &dir,
                &FailedSample {
                    req_seq: seq,
                    port: 4444,
                    entry_protocol: "anthropic-messages",
                    target_provider: "prov-a",
                    target_model: "claude-test",
                    status: 502,
                    error_hint: "err",
                    request: &req,
                    error_body: "upstream fail",
                },
                3,
            )
            .expect("write sample");
        }

        let mut json_names: Vec<String> = Vec::new();
        for entry in fs::read_dir(&proto_dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.ends_with(".tmp"), "leftover tmp file: {name}");
            if name.ends_with(".json") {
                json_names.push(name);
            }
        }
        assert_eq!(json_names.len(), 3);
        assert!(keep_txt.exists());
        assert!(keep_subdir.is_dir());

        cleanup_dir(&dir);
    }
}
