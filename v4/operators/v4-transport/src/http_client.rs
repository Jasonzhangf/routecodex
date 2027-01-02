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
        usage_rx: tokio::sync::oneshot::Receiver<StreamUsageSummary>,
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
    let _ = advance_attempt(state, ProviderAttemptEvent::Release);
}

fn build_target_url(base_url: &str, path: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let raw_suffix = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    let suffix = if base.ends_with("/v1") && raw_suffix.starts_with("/v1/") {
        &raw_suffix[3..]
    } else if base.ends_with("/v1beta") && raw_suffix.starts_with("/v1beta/") {
        &raw_suffix[7..]
    } else {
        &raw_suffix
    };
    format!("{base}{suffix}")
}

fn is_reserved_header(
    lower_name: &str,
    has_api_key: bool,
    auth_scheme: UpstreamAuthScheme,
) -> bool {
    if matches!(
        lower_name,
        "content-type" | "content-length" | "host" | "transfer-encoding" | "connection"
    ) {
        return true;
    }
    if !has_api_key {
        return false;
    }
    match auth_scheme {
        UpstreamAuthScheme::Bearer => lower_name == "authorization",
        UpstreamAuthScheme::AnthropicApiKey => lower_name == "x-api-key",
        UpstreamAuthScheme::GeminiApiKey => lower_name == "x-goog-api-key",
    }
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
        if is_reserved_header(&trimmed_name.to_ascii_lowercase(), has_api_key, auth_scheme) {
            continue;
        }
        out.push((trimmed_name.to_owned(), trimmed_val.to_owned()));
    }
    out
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
    out.extend(filtered);
    out
}

fn is_sensitive_auth_header(lower_name: &str) -> bool {
    matches!(lower_name, "authorization" | "x-api-key" | "x-goog-api-key")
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
        if let (Ok(hn), Ok(mut hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&val),
        ) {
            if is_sensitive_auth_header(&name.to_ascii_lowercase()) {
                hv.set_sensitive(true);
            }
            request = request.header(hn, hv);
        }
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

/// Execute one upstream provider POST attempt while consuming linear `DispatchAuth`.
pub async fn execute_attempt(
    auth: DispatchAuth,
    req: ProviderWireRequest,
) -> ProviderAttemptOutcome {
    let (_provider_id, _attempt_id) = auth.consume();
    let state = SealedState::<ProviderAttemptState>::init();

    let state = match advance_attempt(state, ProviderAttemptEvent::BuildWire) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let request = match prepare_authorized_request(&req) {
        Ok(r) => r,
        Err(message) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError { message };
        }
    };

    let state = match advance_attempt(state, ProviderAttemptEvent::Send) {
        Ok(next) => next,
        Err(msg) => return ProviderAttemptOutcome::TransportError { message: msg },
    };

    let resp = match request.send().await {
        Ok(r) => r,
        Err(err) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError {
                message: format!("UPSTREAM_SEND_ERROR: {err}"),
            };
        }
    };

    let status = resp.status().as_u16();
    let is_sse = is_sse_response(&resp);

    let raw_text = match buffer_response_text(resp).await {
        Ok(t) => t,
        Err(message) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError { message };
        }
    };

    if !(200..300).contains(&status) {
        if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
            release_attempt(s_http);
        }
        return ProviderAttemptOutcome::UpstreamHttpError {
            status,
            body: raw_text,
        };
    }

    let parsed = if is_sse {
        match crate::sse_fold::parse_sse_events(&raw_text) {
            Ok(events) => {
                let terminal_error = events.iter().find_map(|(event, chunk)| {
                    crate::stream_client::extract_terminal_sse_error(event.as_deref(), chunk)
                });
                if let Some(body) = terminal_error {
                    if let Ok(s_http) = advance_attempt(state, ProviderAttemptEvent::ReceiveHttpError) {
                        release_attempt(s_http);
                    }
                    return ProviderAttemptOutcome::UpstreamHttpError { status: 502, body };
                }
                crate::sse_fold::fold_sse_events_to_completion_json(&events)
            }
            Err(message) => Err(message),
        }
    } else if raw_text.trim().is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_str::<Value>(&raw_text)
            .map_err(|err| format!("UPSTREAM_JSON_INVALID: {err}"))
    };

    match parsed {
        Ok(body) => {
            if let Ok(s_ok) = advance_attempt(state, ProviderAttemptEvent::ReceiveSuccess) {
                release_attempt(s_ok);
            }
            ProviderAttemptOutcome::BufferedSuccess {
                status,
                body,
                raw_text,
                folded_from_sse: is_sse,
            }
        }
        Err(message) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            ProviderAttemptOutcome::TransportError { message }
        }
    }
}
