// @chip:circuit-pure
//! Pure single-line JSON access-log formatting and secret-scrubbed error-hint shaping.

use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Map, Value};

use super::AccessLogEntry;

const MAX_ERROR_HINT_CHARS: usize = 160;

fn collapse_single_line(raw: &str, max_chars: usize) -> String {
    raw.split(|ch: char| logic::or(ch.is_control(), ch.is_whitespace()))
        .filter(|tok| logic::not(tok.is_empty()))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

fn non_empty_str<'a>(val: Option<&'a Value>, key: &str) -> Option<&'a str> {
    val.and_then(|obj| obj.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
}

fn extract_json_error_fields(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    mux::gate_opt(trimmed.starts_with('{'), trimmed)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|val| {
            let err_obj = val.get("error").filter(|v| v.is_object());
            let err_type = non_empty_str(err_obj, "type");
            let err_code = non_empty_str(err_obj, "code").or_else(|| non_empty_str(Some(&val), "code"));
            let err_msg = non_empty_str(err_obj, "message").or_else(|| non_empty_str(Some(&val), "message"));
            let mut parts = Vec::new();
            err_type.into_iter().for_each(|t| parts.push(format!("type={t}")));
            err_code
                .filter(|c| logic::not(cmp::eq(err_type, Some(*c))))
                .into_iter()
                .for_each(|c| parts.push(format!("code={c}")));
            err_msg.into_iter().for_each(|m| parts.push(format!("message={m}")));
            mux::gate_opt(logic::not(parts.is_empty()), ()).map(|()| parts.join(" "))
        })
}

fn contains_secret_marker(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    logic::or(lowered.contains("sk-"), lowered.contains("bearer "))
}

/// Produce a single-line, secret-scrubbed, length-bounded upstream error summary.
pub fn sanitize_error_hint(raw: &str) -> String {
    let extracted = extract_json_error_fields(raw);
    let source = extracted.as_deref().unwrap_or(raw);
    mux::mux2_lazy(
        contains_secret_marker(source),
        source,
        |_| "[redacted]".to_owned(),
        |src| {
            let cleaned = collapse_single_line(src, MAX_ERROR_HINT_CHARS);
            mux::mux2_owned(
                contains_secret_marker(&cleaned),
                "[redacted]".to_owned(),
                cleaned,
            )
        },
    )
}

fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    value
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
        .into_iter()
        .for_each(|v| {
            let prev = map.insert(key.to_owned(), json!(v));
            drop(prev);
        });
}

fn insert_opt_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    value.into_iter().for_each(|v| {
        let prev = map.insert(key.to_owned(), json!(v));
        drop(prev);
    });
}

/// Format an [`AccessLogEntry`] as a single-line JSON string with explicit timestamp.
pub(crate) fn format_access_log_json_at(entry: &AccessLogEntry<'_>, ts_ms: u64) -> String {
    let mut obj = json!({
        "ts": ts_ms,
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
    obj.as_object_mut().into_iter().for_each(|map| {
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
    });
    obj.to_string()
}
