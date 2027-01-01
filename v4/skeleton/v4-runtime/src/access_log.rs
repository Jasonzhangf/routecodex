//! Structured 1-line JSON access log emitter (stderr only; never logs secrets or bodies).
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

static REQ_SEQ_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Allocate a monotonically increasing per-process request sequence number.
pub fn next_req_seq() -> u64 {
    REQ_SEQ_COUNTER.fetch_add(1, Ordering::Relaxed)
}

/// Fields written as one JSON line to stderr per proxy lifecycle event.
pub struct AccessLogEntry<'a> {
    pub event: &'a str,
    pub req_seq: Option<u64>,
    pub server_id: &'a str,
    pub port: u16,
    pub entry_protocol: &'a str,
    pub route_pool: Option<&'a str>,
    pub endpoint: Option<&'a str>,
    pub project: Option<&'a str>,
    pub color_key: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub target_provider: &'a str,
    pub target_model: &'a str,
    pub key_alias: &'a str,
    pub stream: bool,
    pub status: u16,
    pub latency_ms: u64,
    pub finish_reason: Option<&'a str>,
    pub usage_in: Option<u64>,
    pub usage_out: Option<u64>,
    pub usage_cached: Option<u64>,
    pub usage_total: Option<u64>,
    pub error_hint: Option<&'a str>,
}

const MAX_ERROR_HINT_CHARS: usize = 160;

fn collapse_single_line(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::new();
    let mut count = 0usize;
    let mut pending_space = false;
    for ch in raw.chars() {
        if count >= max_chars {
            break;
        }
        if ch.is_control() || ch.is_whitespace() {
            if !cleaned.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            if count + 1 >= max_chars {
                break;
            }
            cleaned.push(' ');
            count += 1;
            pending_space = false;
        }
        cleaned.push(ch);
        count += 1;
    }
    cleaned
}

fn extract_json_error_fields(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    let val: Value = serde_json::from_str(trimmed).ok()?;
    let err_obj = val.get("error").filter(|v| v.is_object());
    let err_type = err_obj
        .and_then(|e| e.get("type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let err_code = err_obj
        .and_then(|e| e.get("code"))
        .or_else(|| val.get("code"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let err_msg = err_obj
        .and_then(|e| e.get("message"))
        .or_else(|| val.get("message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut parts = Vec::new();
    if let Some(t) = err_type {
        parts.push(format!("type={t}"));
    }
    if let Some(c) = err_code {
        if err_type != Some(c) {
            parts.push(format!("code={c}"));
        }
    }
    if let Some(m) = err_msg {
        parts.push(format!("message={m}"));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Produce a single-line, secret-scrubbed, length-bounded upstream error summary.
pub fn sanitize_error_hint(raw: &str) -> String {
    let extracted = extract_json_error_fields(raw);
    let source = extracted.as_deref().unwrap_or(raw);
    let lowered_src = source.to_ascii_lowercase();
    if lowered_src.contains("sk-") || lowered_src.contains("bearer ") {
        return "[redacted]".to_owned();
    }
    let cleaned = collapse_single_line(source, MAX_ERROR_HINT_CHARS);
    let lowered = cleaned.to_ascii_lowercase();
    if lowered.contains("sk-") || lowered.contains("bearer ") {
        return "[redacted]".to_owned();
    }
    cleaned
}

pub(crate) fn unix_ts_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    if let Some(v) = value.map(str::trim).filter(|s| !s.is_empty()) {
        map.insert(key.to_owned(), json!(v));
    }
}

fn insert_opt_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(v) = value {
        map.insert(key.to_owned(), json!(v));
    }
}

/// Format an [`AccessLogEntry`] as a single-line JSON string containing metadata only.
pub fn format_access_log_json(entry: &AccessLogEntry<'_>) -> String {
    let mut obj = json!({
        "ts": unix_ts_ms(),
        "event": entry.event,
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
    if let Some(map) = obj.as_object_mut() {
        insert_opt_u64(map, "req_seq", entry.req_seq);
        insert_opt_str(map, "route_pool", entry.route_pool);
        insert_opt_str(map, "endpoint", entry.endpoint);
        insert_opt_str(map, "project", entry.project);
        insert_opt_str(map, "color_key", entry.color_key);
        insert_opt_str(map, "session_id", entry.session_id);
        insert_opt_str(map, "finish_reason", entry.finish_reason);
        insert_opt_u64(map, "usage_in", entry.usage_in);
        insert_opt_u64(map, "usage_out", entry.usage_out);
        insert_opt_u64(map, "usage_cached", entry.usage_cached);
        insert_opt_u64(map, "usage_total", entry.usage_total);
        insert_opt_str(map, "error_hint", entry.error_hint);
    }
    obj.to_string()
}

/// Emit one JSON access log line to stderr without secrets or request/response bodies.
pub fn emit_access_log(entry: &AccessLogEntry<'_>) {
    eprintln!("{}", format_access_log_json(entry));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_error_hint_extracts_json_fields_and_redacts_secrets() {
        let json_err = r#"{"error":{"message":"Model \"gpt-6.3-astra\" is not supported by any configured account in this group","type":"model_not_found"}}"#;
        assert_eq!(
            sanitize_error_hint(json_err),
            r#"type=model_not_found message=Model "gpt-6.3-astra" is not supported by any configured account in this group"#
        );

        let top_code = r#"{"code":"USER_INACTIVE","message":"User account is not active"}"#;
        assert_eq!(
            sanitize_error_hint(top_code),
            "code=USER_INACTIVE message=User account is not active"
        );

        let leaked = r#"{"error":{"type":"auth_error","message":"bad key sk-secret-123456"}}"#;
        assert_eq!(sanitize_error_hint(leaked), "[redacted]");
        assert_eq!(sanitize_error_hint("Authorization: Bearer abc"), "[redacted]");
    }
}
