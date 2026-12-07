//! external HTTP witness 与 provider 失败 attempt 证据（含凭据脱敏）。

use crate::V3RuntimeProviderFailedAttemptEvidence;
use routecodex_v3_error::V3ExternalHttpWitness;
use routecodex_v3_provider_responses::{
    V3ProviderError, V3ProviderHttpFailure, V3ProviderResp14Raw, V3ProviderResponseHeader,
};
use serde_json::{json, Value};
use std::sync::Arc;

/// The canonical provider-terminal witness builder: the upstream HTTP response
/// is recorded losslessly whenever one was received, whatever its status.
///
/// Client-projection eligibility (bug `705d624` keeps HTTP 502 out of any
/// client response) is deliberately not part of this. Evidence capture is
/// decoupled from the rule that decides whether a client may see the response,
/// and a failed body read is recorded as such instead of erasing the status
/// and headers that were really received.
pub fn external_http_witness(response: &V3ProviderHttpFailure) -> V3ExternalHttpWitness {
    let witness = V3ExternalHttpWitness::new(
        response.status,
        response
            .headers
            .iter()
            .map(|header| (header.name.clone(), header.value.clone()))
            .collect(),
        response.body.clone(),
    );
    match response.body_read_failure.as_deref() {
        Some(reason) => witness.with_body_read_failure(reason),
        None => witness,
    }
}

/// The witness for a head that really arrived, whatever the status.
///
/// An SSE body is not materialized here, so the empty body is the truthful
/// statement that no readable bytes were captured at this instant.
fn external_http_witness_from_head(
    status: u16,
    headers: &[V3ProviderResponseHeader],
    body: Vec<u8>,
) -> V3ExternalHttpWitness {
    V3ExternalHttpWitness::new(
        status,
        headers
            .iter()
            .map(|header| (header.name.clone(), header.value.clone()))
            .collect(),
        body,
    )
}

/// The witness for a raw provider response the moment its head arrives,
/// whatever its status or body kind.
///
/// `external_http_witness` only ever sees responses that came back through the
/// transport-error path (`V3ProviderError::HttpStatus`). A stream does not: it
/// is returned as `Ok`, held for buffering, and only fails once its body has
/// been consumed. For a stream whose payload never decodes, the arrival of the
/// head is the only moment the runtime observes that upstream really answered,
/// so recording it here keeps the evidence honest: a received head is never
/// reported as `no_response`. An already-buffered JSON body is kept losslessly;
/// an SSE body is not materialized, so the empty body is the truthful statement
/// that no readable bytes were captured. A branch that can read a body replaces
/// this with the fuller witness.
///
/// Evidence capture only. It does not change client projection, provider
/// rotation, or health.
pub fn external_http_witness_head(response: &V3ProviderResp14Raw) -> V3ExternalHttpWitness {
    let body = response.json_body();
    let witness = external_http_witness_from_head(
        response.status(),
        response.headers(),
        body.map(<[u8]>::to_vec).unwrap_or_default(),
    );
    if response.status() >= 400 && body.is_none() {
        witness.with_body_read_failure("Provider HTTP error body was not materialized")
    } else {
        witness
    }
}

/// Build the witness from a provider error that carries a real response head.
///
/// Only errors raised *after* the head was read qualify: `HttpStatus`, and the
/// two failures the transport raises once it has already parsed the head
/// (`UnexpectedContentType`, `ResponseBodyUnreadable`). A genuine pre-head
/// transport failure carries no evidence and stays `None`.
pub(crate) fn external_http_witness_from_provider_error(
    error: &V3ProviderError,
) -> Option<V3ExternalHttpWitness> {
    match error {
        V3ProviderError::HttpStatus { response } => Some(external_http_witness(response)),
        V3ProviderError::UnexpectedContentType {
            status, headers, ..
        }
        | V3ProviderError::ResponseBodyUnreadable {
            status, headers, ..
        } => Some(external_http_witness_from_head(
            *status,
            headers,
            Vec::new(),
        )),
        _ => None,
    }
}

fn v3_failed_attempt_response_header_is_credential(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "authorization" | "proxy-authorization" | "x-api-key" | "api-key" | "cookie" | "set-cookie"
    )
}

fn v3_failed_attempt_json_key_is_credential(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "x-api-key"
            | "api-key"
            | "api_key"
            | "apikey"
            | "cookie"
            | "set-cookie"
            | "token"
            | "access_token"
            | "refresh_token"
            | "client_secret"
            | "password"
            | "secret"
    )
}

fn redact_v3_failed_attempt_json(value: &mut Value) -> bool {
    match value {
        Value::Object(fields) => {
            let mut changed = false;
            for (name, field) in fields.iter_mut() {
                if v3_failed_attempt_json_key_is_credential(name) {
                    changed |= field.as_str() != Some("[REDACTED]");
                    *field = Value::String("[REDACTED]".to_string());
                } else {
                    changed |= redact_v3_failed_attempt_json(field);
                }
            }
            changed
        }
        Value::Array(values) => values.iter_mut().fold(false, |changed, value| {
            changed | redact_v3_failed_attempt_json(value)
        }),
        _ => false,
    }
}

fn project_v3_failed_attempt_response(
    status: u16,
    headers: &[V3ProviderResponseHeader],
    body: &[u8],
    body_read_failure: Option<&str>,
) -> Value {
    let headers = headers
        .iter()
        .map(|header| {
            let name = header.name.clone();
            let value = if v3_failed_attempt_response_header_is_credential(&name) {
                "[REDACTED]".to_string()
            } else {
                String::from_utf8_lossy(&header.value).to_string()
            };
            json!({"name": name, "value": value})
        })
        .collect::<Vec<Value>>();
    let (body_bytes, redacted) = match serde_json::from_slice::<Value>(body) {
        Ok(mut value) => {
            if redact_v3_failed_attempt_json(&mut value) {
                let bytes = serde_json::to_vec(&value).unwrap_or_else(|_| {
                    b"[REDACTED: failed-attempt body serialization failed]".to_vec()
                });
                (bytes, true)
            } else {
                (body.to_vec(), false)
            }
        }
        Err(_) => (body.to_vec(), false),
    };
    json!({
        "kind": "external_http",
        "status": status,
        "headers": headers,
        "body": {
            "bytes": body_bytes,
            "redacted": redacted,
        },
        "body_read_failure": body_read_failure,
    })
}

pub(crate) fn build_v3_runtime_provider_failed_attempt_evidence_from_response(
    attempt: usize,
    provider_request: Option<Value>,
    status: u16,
    headers: &[V3ProviderResponseHeader],
    body: &[u8],
    body_read_failure: Option<&str>,
) -> Arc<V3RuntimeProviderFailedAttemptEvidence> {
    Arc::new(V3RuntimeProviderFailedAttemptEvidence {
        attempt,
        provider_request,
        provider_response: project_v3_failed_attempt_response(
            status,
            headers,
            body,
            body_read_failure,
        ),
    })
}

pub(crate) fn build_v3_runtime_provider_failed_attempt_evidence_no_response(
    attempt: usize,
    provider_request: Option<Value>,
) -> Arc<V3RuntimeProviderFailedAttemptEvidence> {
    Arc::new(V3RuntimeProviderFailedAttemptEvidence {
        attempt,
        provider_request,
        provider_response: json!({"kind": "no_response"}),
    })
}

pub(crate) fn build_v3_runtime_provider_failed_attempt_evidence_from_error(
    attempt: usize,
    provider_request: Option<Value>,
    error: &V3ProviderError,
) -> Option<Arc<V3RuntimeProviderFailedAttemptEvidence>> {
    match error {
        V3ProviderError::HttpStatus { response } => Some(
            build_v3_runtime_provider_failed_attempt_evidence_from_response(
                attempt,
                provider_request,
                response.status,
                &response.headers,
                &response.body,
                response.body_read_failure.as_deref(),
            ),
        ),
        V3ProviderError::UnexpectedContentType {
            status, headers, ..
        } => Some(
            build_v3_runtime_provider_failed_attempt_evidence_from_response(
                attempt,
                provider_request,
                *status,
                headers,
                &[],
                None,
            ),
        ),
        V3ProviderError::ResponseBodyUnreadable {
            status,
            headers,
            reason,
            ..
        } => Some(
            build_v3_runtime_provider_failed_attempt_evidence_from_response(
                attempt,
                provider_request,
                *status,
                headers,
                &[],
                Some(reason),
            ),
        ),
        V3ProviderError::Transport { .. }
        | V3ProviderError::InternalTransport { .. }
        | V3ProviderError::WebSocketTransport { .. }
        | V3ProviderError::WebSocketProtocol { .. } => Some(
            build_v3_runtime_provider_failed_attempt_evidence_no_response(
                attempt,
                provider_request,
            ),
        ),
        _ => None,
    }
}
