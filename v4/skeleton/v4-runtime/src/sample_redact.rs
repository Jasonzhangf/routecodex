// @chip:circuit-pure
//! Pure failed-request sample redaction, UTF-8 truncation, and path-segment shaping.

use std::ops::ControlFlow;
use std::path::PathBuf;

use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

use crate::access_log::sanitize_error_hint;

pub const SAMPLES_DIR_ENV: &str = "ROUTECODEX_V4_SAMPLES_DIR";
pub const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
pub const DEFAULT_MAX_SAMPLES_PER_PROTOCOL: usize = 200;

const MIN_SK_TOKEN_LEN: usize = 8;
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

/// Protocol ID to debug-sample subdirectory mapping (non-canonical display alias table).
const PROTOCOL_SUBDIRS: &[(&str, &str)] = &[
    ("openai-chat", "openai-chat-completions"),
    ("openai-responses", "openai-responses"),
    ("anthropic-messages", "anthropic-messages"),
    ("gemini-chat", "gemini-generate-content"),
];

fn is_token_boundary(byte: Option<u8>) -> bool {
    !byte.map_or(false, |b| logic::or(b.is_ascii_alphanumeric(), cmp::eq(b, b'_')))
}

fn is_sk_token_char(b: u8) -> bool {
    logic::or3(b.is_ascii_alphanumeric(), cmp::eq(b, b'_'), cmp::eq(b, b'-'))
}

fn has_sk_secret_token(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let lower = raw.to_ascii_lowercase();
    let lbytes = lower.as_bytes();
    lower
        .match_indices("sk-")
        .try_fold(false, |_, (idx, _)| {
            let prev = mux::gate_opt(cmp::gt(idx, 0), idx)
                .and_then(|i| bytes.get(i - 1).copied());
            let token_len = lbytes[idx + 3..]
                .iter()
                .take_while(|&&b| is_sk_token_char(b))
                .count();
            let hit = logic::and(
                is_token_boundary(prev),
                cmp::ge(token_len, MIN_SK_TOKEN_LEN),
            );
            mux::mux2(hit, ControlFlow::Break(true), ControlFlow::Continue(false))
        })
        .break_value()
        .unwrap_or(false)
}

fn has_bearer_token(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let lower = raw.to_ascii_lowercase();
    lower
        .match_indices("bearer ")
        .try_fold(false, |_, (idx, _)| {
            let prev = mux::gate_opt(cmp::gt(idx, 0), idx)
                .and_then(|i| bytes.get(i - 1).copied());
            mux::mux2(
                is_token_boundary(prev),
                ControlFlow::Break(true),
                ControlFlow::Continue(false),
            )
        })
        .break_value()
        .unwrap_or(false)
}

/// Scrub a string if it contains a secret `sk-<token>` (>=8 token chars) or `bearer ` prefix
/// at a non-alphanumeric token boundary (avoids false positives like `task-1024` or `disk-full`).
pub fn redact_str(raw: &str) -> String {
    let sensitive = logic::or(has_sk_secret_token(raw), has_bearer_token(raw));
    mux::mux2_lazy(sensitive, raw, |_| REDACTED.to_owned(), str::to_owned)
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SENSITIVE_KEYS.contains(&lower.as_str())
}

fn redact_map(map: &Map<String, Value>) -> Map<String, Value> {
    map.iter()
        .map(|(k, v)| {
            let redacted_val = mux::mux2_lazy(
                is_sensitive_key(k),
                v,
                |_| Value::String(REDACTED.to_owned()),
                redact_json,
            );
            (k.clone(), redacted_val)
        })
        .collect()
}

/// Recursively scrub sensitive object keys and any `sk-` / `bearer ` string values.
pub fn redact_json(value: &Value) -> Value {
    value
        .as_object()
        .map(|map| Value::Object(redact_map(map)))
        .or_else(|| {
            value
                .as_array()
                .map(|items| Value::Array(items.iter().map(redact_json).collect()))
        })
        .or_else(|| value.as_str().map(|s| Value::String(redact_str(s))))
        .unwrap_or_else(|| value.clone())
}

/// Truncate a string slice to at most `max_bytes` along a valid UTF-8 char boundary.
pub fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> &str {
    mux::mux2_lazy(
        cmp::le(raw.len(), max_bytes),
        raw,
        |s| s,
        |s| {
            let end = (0..=max_bytes)
                .rev()
                .try_fold(0usize, |_, i| {
                    mux::mux2(
                        s.is_char_boundary(i),
                        ControlFlow::Break(i),
                        ControlFlow::Continue(0),
                    )
                })
                .break_value()
                .unwrap_or(0);
            &s[..end]
        },
    )
}

/// Redact an upstream/transport error body (JSON-aware when parseable) and cap to 16KB UTF-8.
pub fn redact_error_body(raw: &str) -> String {
    let trimmed = raw.trim_start();
    let looks_json = logic::or(trimmed.starts_with('{'), trimmed.starts_with('['));
    let redacted = mux::mux2_lazy(
        looks_json,
        (trimmed, raw),
        |(t, r)| {
            serde_json::from_str::<Value>(t)
                .map(|parsed| redact_json(&parsed).to_string())
                .unwrap_or_else(|_| redact_str(r))
        },
        |(_, r)| redact_str(r),
    );
    truncate_utf8_bytes(&redacted, MAX_ERROR_BODY_BYTES).to_owned()
}

/// Map canonical V4 wire protocol labels to codex-samples subdirectory names.
pub fn protocol_subdir(entry_protocol: &str) -> &'static str {
    lut::map_key_or(PROTOCOL_SUBDIRS, &entry_protocol, "unknown").unwrap_or("unknown")
}

/// Sanitize a provider name segment to `[a-zA-Z0-9_-]`, replacing other chars with `_`.
pub fn sanitize_provider_segment(raw: &str) -> String {
    let out: String = raw
        .chars()
        .map(|ch| {
            let ok = logic::or3(ch.is_ascii_alphanumeric(), cmp::eq(ch, '_'), cmp::eq(ch, '-'));
            mux::mux2(ok, ch, '_')
        })
        .collect();
    mux::mux2_lazy(
        out.trim_matches('_').is_empty(),
        out,
        |_| "unknown".to_owned(),
        |s| s,
    )
}

pub(crate) fn resolve_samples_root_from(
    env_override: Option<&str>,
    home: Option<&str>,
) -> Option<PathBuf> {
    env_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".rcc").join("codex-samples"))
        })
}

pub(crate) struct SamplePayloadInput<'a> {
    pub ts: u64,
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

pub(crate) fn build_sample_payload(input: SamplePayloadInput<'_>) -> Value {
    json!({
        "ts": input.ts,
        "req_seq": input.req_seq,
        "port": input.port,
        "entry_protocol": input.entry_protocol,
        "target_provider": input.target_provider,
        "target_model": input.target_model,
        "status": input.status,
        "error_hint": sanitize_error_hint(input.error_hint),
        "request": redact_json(input.request),
        "error_body": redact_error_body(input.error_body),
    })
}
