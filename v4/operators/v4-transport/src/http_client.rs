//! Thin reqwest HTTP/SSE upstream buffering shell consuming linear `DispatchAuth`.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use futures_util::StreamExt;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{json, Value};
use std::time::Duration;
use v4_ontology::sealed::{DispatchAuth, SealedState};
use v4_ontology::states::{
    ProviderAttemptEvent, ProviderAttemptState, PROVIDER_ATTEMPT_TRANSITIONS,
};

/// Authentication header scheme applied to an outbound upstream request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpstreamAuthScheme {
    #[default]
    Bearer,
    AnthropicApiKey,
    GeminiApiKey,
}

/// Wire request issued to one upstream provider attempt.
#[derive(Debug, Clone)]
pub struct ProviderWireRequest {
    pub base_url: String,
    pub path: String,
    pub api_key: String,
    pub auth_scheme: UpstreamAuthScheme,
    pub body: Value,
    pub timeout_ms: u64,
    pub sse_first_frame_timeout_ms: u64,
    pub headers: Vec<(String, String)>,
}

/// Best-effort usage and completion metadata extracted from a response or SSE stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamUsageSummary {
    pub finish_reason: Option<String>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

/// Final state of an incremental SSE stream: usage metadata plus the explicit
/// upstream terminal error message when the stream ended in a failure event.
#[derive(Debug, Clone, Default)]
pub struct StreamSettlement {
    pub usage: StreamUsageSummary,
    pub terminal_error: Option<String>,
}

/// Outcome of one upstream provider HTTP attempt (buffered or incremental SSE).
#[derive(Debug)]
pub enum ProviderAttemptOutcome {
    BufferedSuccess {
        status: u16,
        body: Value,
        raw_text: String,
        folded_from_sse: bool,
    },
    StreamingSuccess {
        status: u16,
        initial_chunks: Vec<Vec<u8>>,
        rx: tokio::sync::mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
        settlement_rx: tokio::sync::oneshot::Receiver<StreamSettlement>,
    },
    UpstreamHttpError {
        status: u16,
        body: String,
    },
    TransportError {
        message: String,
    },
}

pub(crate) fn advance_attempt(
    state: SealedState<ProviderAttemptState>,
    event: ProviderAttemptEvent,
) -> Result<SealedState<ProviderAttemptState>, String> {
    state
        .advance(PROVIDER_ATTEMPT_TRANSITIONS, event)
        .map(|(next, _action)| next)
        .map_err(str::to_owned)
}

pub(crate) fn release_attempt(state: SealedState<ProviderAttemptState>) {
    if let Err(err) = advance_attempt(state, ProviderAttemptEvent::Release) {
        eprintln!("v4-transport release_attempt failed: {err}");
    }
}

fn finalize_attempt(
    state: SealedState<ProviderAttemptState>,
    event: ProviderAttemptEvent,
    label: &str,
) {
    match advance_attempt(state, event) {
        Ok(next) => release_attempt(next),
        Err(err) => eprintln!("v4-transport {label} transition failed: {err}"),
    }
}

pub(crate) fn fail_transport(
    state: SealedState<ProviderAttemptState>,
    message: String,
) -> ProviderAttemptOutcome {
    finalize_attempt(state, ProviderAttemptEvent::ReceiveTransportError, "transport-error");
    ProviderAttemptOutcome::TransportError { message }
}

pub(crate) fn fail_http_error(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    body: String,
) -> ProviderAttemptOutcome {
    finalize_attempt(state, ProviderAttemptEvent::ReceiveHttpError, "http-error");
    ProviderAttemptOutcome::UpstreamHttpError { status, body }
}

pub(crate) fn succeed_buffered(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    body: Value,
    raw_text: String,
    folded_from_sse: bool,
) -> ProviderAttemptOutcome {
    finalize_attempt(state, ProviderAttemptEvent::ReceiveSuccess, "success");
    ProviderAttemptOutcome::BufferedSuccess {
        status,
        body,
        raw_text,
        folded_from_sse,
    }
}

fn trim_duplicate_version_prefix<'a>(base: &str, raw_suffix: &'a str) -> &'a str {
    if base.ends_with("/v1") && raw_suffix.starts_with("/v1/") {
        return &raw_suffix[3..];
    }
    if base.ends_with("/v1beta") && raw_suffix.starts_with("/v1beta/") {
        return &raw_suffix[7..];
    }
    raw_suffix
}

fn build_target_url(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let raw_suffix = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let suffix = trim_duplicate_version_prefix(base, &raw_suffix);
    format!("{base}{suffix}")
}

fn is_auth_header_for_scheme(lower_name: &str, auth_scheme: UpstreamAuthScheme) -> bool {
    match auth_scheme {
        UpstreamAuthScheme::Bearer => lower_name == "authorization",
        UpstreamAuthScheme::AnthropicApiKey => lower_name == "x-api-key",
        UpstreamAuthScheme::GeminiApiKey => lower_name == "x-goog-api-key",
    }
}

fn is_reserved_header(
    lower_name: &str,
    has_api_key: bool,
    auth_scheme: UpstreamAuthScheme,
) -> bool {
    let hop = matches!(
        lower_name,
        "content-type" | "content-length" | "host" | "transfer-encoding" | "connection"
    );
    hop || (has_api_key && is_auth_header_for_scheme(lower_name, auth_scheme))
}

/// Filter custom provider headers, skipping empty entries and reserved wire headers
/// for the active authentication scheme.
pub fn filter_custom_headers(
    headers: &[(String, String)],
    has_api_key: bool,
    auth_scheme: UpstreamAuthScheme,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, val) in headers {
        let trimmed_name = name.trim();
        let trimmed_val = val.trim();
        if trimmed_name.is_empty() || trimmed_val.is_empty() {
            continue;
        }
        let lower = trimmed_name.to_ascii_lowercase();
        if is_reserved_header(&lower, has_api_key, auth_scheme) {
            continue;
        }
        out.push((trimmed_name.to_owned(), trimmed_val.to_owned()));
    }
    out
}

fn push_scheme_auth_headers(
    out: &mut Vec<(String, String)>,
    api_key: &str,
    filtered: &[(String, String)],
    auth_scheme: UpstreamAuthScheme,
) {
    match auth_scheme {
        UpstreamAuthScheme::Bearer => {
            out.push(("authorization".to_owned(), format!("Bearer {api_key}")));
        }
        UpstreamAuthScheme::AnthropicApiKey => {
            out.push(("x-api-key".to_owned(), api_key.to_owned()));
            let has_version = filtered
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("anthropic-version"));
            if !has_version {
                out.push(("anthropic-version".to_owned(), "2023-06-01".to_owned()));
            }
        }
        UpstreamAuthScheme::GeminiApiKey => {
            out.push(("x-goog-api-key".to_owned(), api_key.to_owned()));
        }
    }
}

pub(crate) fn build_auth_header_entries(
    api_key: &str,
    custom_headers: &[(String, String)],
    auth_scheme: UpstreamAuthScheme,
) -> Vec<(String, String)> {
    let has_api_key = !api_key.is_empty();
    let filtered = filter_custom_headers(custom_headers, has_api_key, auth_scheme);
    let mut out = Vec::new();
    if has_api_key {
        push_scheme_auth_headers(&mut out, api_key, &filtered, auth_scheme);
    }
    out.extend(filtered);
    out
}

static SHARED_HTTP_CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> =
    std::sync::OnceLock::new();

fn shared_http_client() -> Result<&'static reqwest::Client, String> {
    SHARED_HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .pool_idle_timeout(Duration::from_secs(90))
                .tcp_keepalive(Duration::from_secs(30))
                .build()
                .map_err(|err| format!("HTTP_CLIENT_BUILD_ERROR: {err}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

fn apply_single_header(
    request: reqwest::RequestBuilder,
    name: &str,
    val: &str,
) -> reqwest::RequestBuilder {
    let (Ok(hn), Ok(mut hv)) = (HeaderName::from_bytes(name.as_bytes()), HeaderValue::from_str(val))
    else {
        return request;
    };
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization" | "x-api-key" | "x-goog-api-key"
    ) {
        hv.set_sensitive(true);
    }
    request.header(hn, hv)
}

pub(crate) fn prepare_authorized_request(
    req: &ProviderWireRequest,
) -> Result<reqwest::RequestBuilder, String> {
    let client = shared_http_client()?;
    let timeout = Duration::from_millis(req.timeout_ms.max(100));
    let url = build_target_url(&req.base_url, &req.path);
    let mut request = client
        .post(&url)
        .timeout(timeout)
        .header("content-type", "application/json")
        .json(&req.body);
    for (name, val) in build_auth_header_entries(&req.api_key, &req.headers, req.auth_scheme) {
        request = apply_single_header(request, &name, &val);
    }
    Ok(request)
}

pub(crate) fn is_sse_response(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false)
}

pub(crate) async fn buffer_response_text(resp: reqwest::Response) -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let piece = chunk.map_err(|err| format!("UPSTREAM_STREAM_READ_ERROR: {err}"))?;
        bytes.extend_from_slice(&piece);
    }
    String::from_utf8(bytes).map_err(|err| format!("UPSTREAM_UTF8_ERROR: {err}"))
}

pub(crate) fn build_and_prepare_attempt(
    auth: DispatchAuth,
    req: &ProviderWireRequest,
) -> Result<(SealedState<ProviderAttemptState>, reqwest::RequestBuilder), ProviderAttemptOutcome> {
    let (_provider_id, _attempt_id) = auth.consume();
    let state = SealedState::<ProviderAttemptState>::init();
    let state = advance_attempt(state, ProviderAttemptEvent::BuildWire)
        .map_err(|message| ProviderAttemptOutcome::TransportError { message })?;
    let request = match prepare_authorized_request(req) {
        Ok(r) => r,
        Err(msg) => return Err(fail_transport(state, msg)),
    };
    let state = advance_attempt(state, ProviderAttemptEvent::Send)
        .map_err(|message| ProviderAttemptOutcome::TransportError { message })?;
    Ok((state, request))
}

enum BufferedParseFailure {
    SseTerminal502(String),
    Transport(String),
}

pub(crate) fn parse_non_sse_json(raw_text: &str) -> Result<Value, String> {
    if raw_text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str::<Value>(raw_text).map_err(|err| format!("UPSTREAM_JSON_INVALID: {err}"))
}

fn parse_sse_buffered_body(raw_text: &str) -> Result<Value, BufferedParseFailure> {
    let events =
        crate::sse_fold::parse_sse_events(raw_text).map_err(BufferedParseFailure::Transport)?;
    let terminal_error = events.iter().find_map(|(event, chunk)| {
        crate::stream_observe::extract_terminal_sse_error(event.as_deref(), chunk)
    });
    if let Some(body) = terminal_error {
        return Err(BufferedParseFailure::SseTerminal502(body));
    }
    crate::sse_fold::fold_sse_events_to_completion_json(&events)
        .map_err(BufferedParseFailure::Transport)
}

fn finalize_buffered_attempt(
    state: SealedState<ProviderAttemptState>,
    status: u16,
    raw_text: String,
    is_sse: bool,
) -> ProviderAttemptOutcome {
    let parsed = if is_sse {
        parse_sse_buffered_body(&raw_text)
    } else {
        parse_non_sse_json(&raw_text).map_err(BufferedParseFailure::Transport)
    };
    match parsed {
        Ok(body) => succeed_buffered(state, status, body, raw_text, is_sse),
        Err(BufferedParseFailure::SseTerminal502(body)) => fail_http_error(state, 502, body),
        Err(BufferedParseFailure::Transport(msg)) => fail_transport(state, msg),
    }
}

/// Execute one upstream provider POST attempt while consuming linear `DispatchAuth`.
pub async fn execute_attempt(
    auth: DispatchAuth,
    req: ProviderWireRequest,
) -> ProviderAttemptOutcome {
    let (state, request) = match build_and_prepare_attempt(auth, &req) {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let resp = match request.send().await {
        Ok(r) => r,
        Err(err) => return fail_transport(state, format!("UPSTREAM_SEND_ERROR: {err}")),
    };
    let status = resp.status().as_u16();
    let is_sse = is_sse_response(&resp);
    let raw_text = match buffer_response_text(resp).await {
        Ok(t) => t,
        Err(msg) => return fail_transport(state, msg),
    };
    if !(200..300).contains(&status) {
        return fail_http_error(state, status, raw_text);
    }
    finalize_buffered_attempt(state, status, raw_text, is_sse)
}
