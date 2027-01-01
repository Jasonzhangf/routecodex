//! Thin reqwest HTTP/SSE upstream buffering shell consuming linear `DispatchAuth`.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use crate::sse_fold::fold_sse_to_completion_json;
use futures_util::StreamExt;
use reqwest::header::{HeaderName, HeaderValue};
use serde_json::{json, Value};
use std::time::Duration;
use v4_ontology::sealed::{DispatchAuth, SealedState};
use v4_ontology::states::{
    ProviderAttemptEvent, ProviderAttemptState, PROVIDER_ATTEMPT_TRANSITIONS,
};

/// Wire request issued to one upstream provider attempt.
#[derive(Debug, Clone)]
pub struct ProviderWireRequest {
    pub base_url: String,
    pub path: String,
    pub api_key: String,
    pub body: Value,
    pub timeout_ms: u64,
    pub headers: Vec<(String, String)>,
}

/// Outcome of one buffered upstream provider HTTP attempt.
#[derive(Debug, Clone)]
pub enum ProviderAttemptOutcome {
    BufferedSuccess {
        status: u16,
        body: Value,
        raw_text: String,
        folded_from_sse: bool,
    },
    UpstreamHttpError {
        status: u16,
        body: String,
    },
    TransportError {
        message: String,
    },
}

fn advance_attempt(
    state: SealedState<ProviderAttemptState>,
    event: ProviderAttemptEvent,
) -> Result<SealedState<ProviderAttemptState>, String> {
    state
        .advance(PROVIDER_ATTEMPT_TRANSITIONS, event)
        .map(|(next, _action)| next)
        .map_err(str::to_owned)
}

fn release_attempt(state: SealedState<ProviderAttemptState>) {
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

fn is_reserved_header(lower_name: &str, has_api_key: bool) -> bool {
    matches!(
        lower_name,
        "content-type" | "content-length" | "host" | "transfer-encoding" | "connection"
    ) || (has_api_key && lower_name == "authorization")
}

/// Filter custom provider headers, skipping empty entries and reserved wire headers.
pub fn filter_custom_headers(
    headers: &[(String, String)],
    has_api_key: bool,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, val) in headers {
        let trimmed_name = name.trim();
        let trimmed_val = val.trim();
        if trimmed_name.is_empty() || trimmed_val.is_empty() {
            continue;
        }
        if is_reserved_header(&trimmed_name.to_ascii_lowercase(), has_api_key) {
            continue;
        }
        out.push((trimmed_name.to_owned(), trimmed_val.to_owned()));
    }
    out
}

async fn buffer_response_text(resp: reqwest::Response) -> Result<String, String> {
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

    let timeout = Duration::from_millis(req.timeout_ms.max(100));
    let client = match reqwest::Client::builder().timeout(timeout).build() {
        Ok(c) => c,
        Err(err) => {
            if let Ok(s_err) = advance_attempt(state, ProviderAttemptEvent::ReceiveTransportError) {
                release_attempt(s_err);
            }
            return ProviderAttemptOutcome::TransportError {
                message: format!("HTTP_CLIENT_BUILD_ERROR: {err}"),
            };
        }
    };

    let url = build_target_url(&req.base_url, &req.path);
    let has_api_key = !req.api_key.is_empty();
    let mut request = client
        .post(&url)
        .header("content-type", "application/json")
        .json(&req.body);
    if has_api_key {
        request = request.bearer_auth(&req.api_key);
    }
    for (name, val) in filter_custom_headers(&req.headers, has_api_key) {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&val),
        ) {
            request = request.header(hn, hv);
        }
    }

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
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
        .unwrap_or(false);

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
        fold_sse_to_completion_json(&raw_text)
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
