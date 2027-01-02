//! Structured 1-line JSON access log emitter (stderr only; never logs secrets or bodies).
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

#[path = "access_log_format.rs"]
mod access_log_format;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use access_log_format::sanitize_error_hint;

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

pub(crate) fn unix_ts_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Format an [`AccessLogEntry`] as a single-line JSON string containing metadata only.
pub fn format_access_log_json(entry: &AccessLogEntry<'_>) -> String {
    access_log_format::format_access_log_json_at(entry, unix_ts_ms())
}

/// Emit one JSON access log line to stderr without secrets or request/response bodies.
pub fn emit_access_log(entry: &AccessLogEntry<'_>) {
    eprintln!("{}", format_access_log_json(entry));
}

#[cfg(test)]
#[path = "access_log_tests.rs"]
mod tests;
