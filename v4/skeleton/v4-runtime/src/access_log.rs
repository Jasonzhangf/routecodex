//! Structured 1-line JSON access log emitter (stderr only; never logs secrets or bodies).
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;

/// Fields written as one JSON line to stderr per completed HTTP proxy attempt/request.
pub struct AccessLogEntry<'a> {
    pub server_id: &'a str,
    pub port: u16,
    pub entry_protocol: &'a str,
    pub target_provider: &'a str,
    pub target_model: &'a str,
    pub key_alias: &'a str,
    pub stream: bool,
    pub status: u16,
    pub latency_ms: u64,
    pub error_hint: Option<&'a str>,
}

const MAX_ERROR_HINT_CHARS: usize = 120;

/// Produce a single-line, secret-scrubbed, length-bounded upstream error summary.
pub fn sanitize_error_hint(raw: &str) -> String {
    let mut cleaned = String::new();
    for ch in raw.chars() {
        if cleaned.chars().count() >= MAX_ERROR_HINT_CHARS {
            break;
        }
        if ch == '\n' || ch == '\r' || ch == '\t' {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
        } else {
            cleaned.push(ch);
        }
    }
    let lowered = cleaned.to_ascii_lowercase();
    if lowered.contains("sk-") || lowered.contains("bearer ") {
        return "[redacted]".to_owned();
    }
    cleaned.trim().to_owned()
}

fn unix_ts_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Format an [`AccessLogEntry`] as a single-line JSON string containing metadata only.
pub fn format_access_log_json(entry: &AccessLogEntry<'_>) -> String {
    let mut obj = json!({
        "ts": unix_ts_ms(),
        "server_id": entry.server_id,
        "port": entry.port,
        "entry_protocol": entry.entry_protocol,
        "target_provider": entry.target_provider,
        "target_model": entry.target_model,
        "key_alias": entry.key_alias,
        "stream": entry.stream,
        "status": entry.status,
        "latency_ms": entry.latency_ms,
    });
    if let (Some(hint), Some(map)) = (entry.error_hint.filter(|s| !s.is_empty()), obj.as_object_mut()) {
        map.insert("error_hint".to_owned(), json!(hint));
    }
    obj.to_string()
}

/// Emit one JSON access log line to stderr without secrets or request/response bodies.
pub fn emit_access_log(entry: &AccessLogEntry<'_>) {
    eprintln!("{}", format_access_log_json(entry));
}
