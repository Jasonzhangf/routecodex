use crate::*;
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Response, StatusCode};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub(crate) struct V3ModelClientNoResponse {
    pub(crate) streaming: bool,
    pub(crate) diagnostic_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub(crate) diagnostic_cause: Option<routecodex_v3_error::V3Error01SourceRaised>,
}

const WS_HOP_BY_HOP_HEADERS: &[(&str, bool)] = &[
    ("connection", true),
    ("keep-alive", true),
    ("proxy-authenticate", true),
    ("proxy-authorization", true),
    ("te", true),
    ("trailer", true),
    ("transfer-encoding", true),
    ("upgrade", true),
    ("content-length", true),
];

pub(crate) fn model_no_response_output(streaming: bool) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    response.extensions_mut().insert(V3ModelClientNoResponse {
        streaming,
        diagnostic_source: None,
        diagnostic_cause: None,
    });
    response
}

pub(crate) fn commit_model_transport_outcome(
    state: &V3ListenerState,
    connection: Option<V3FrontConnectionIdentity>,
    mut response: Response<Body>,
) -> Response<Body> {
    let streaming = response
        .extensions()
        .get::<V3ModelClientNoResponse>()
        .map(|outcome| {
            append_v3_model_no_response_diagnostic(state, outcome);
            outcome.streaming
        });
    let Some(streaming) = streaming else {
        return response;
    };
    // A model-entry outcome with no client payload breaks the client transport
    // without a fabricated error. It carries no provider response head, so it has
    // no provider-terminal witness to record. The break response replaces this one,
    // so any client-response sample recorder moves with it and the boundary still
    // records the bytes the client receives.
    let mut broken = model_transport_break_response(
        state,
        connection,
        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
        streaming,
    );
    transfer_v3_live_client_capture(&mut response, &mut broken);
    broken
}

fn append_v3_model_no_response_diagnostic(
    state: &V3ListenerState,
    outcome: &V3ModelClientNoResponse,
) {
    let (Some(source), cause) = (
        outcome.diagnostic_source.as_ref(),
        outcome.diagnostic_cause.as_ref(),
    ) else {
        return;
    };
    let cause = cause
        .map(|cause| {
            format!(
                " cause_kind={:?} cause_stage={} cause_code={} cause_message={}",
                cause.source_kind, cause.source_stage, cause.code, cause.message
            )
        })
        .unwrap_or_default();
    let line = format!(
        "[{}] v3 model transport terminal source_kind={:?} source_stage={} code={} message={}{}",
        state.server.port,
        source.source_kind,
        source.source_stage,
        source.code,
        source.message,
        cause
    );
    if let Err(error) = state.debug.append_human_console_line(&line) {
        emit_v3_debug_sink_console_failure(state, &error);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct V3ProviderTerminalEvidence<'a> {
    pub entry_protocol: &'a str,
    pub endpoint: &'a str,
    pub request_id: &'a str,
}

/// A client-protocol error frame prepared by the Server protocol owner.
///
/// The committed SSE transport may consume this sidecar, but it must not
/// inspect provider status or body bytes to reconstruct terminal eligibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct V3ClientSseProtocolErrorSidecar {
    pub(crate) bytes: Vec<u8>,
}

/// Record the typed failure before applying the terminal disposition. A
/// qualified final HTTP error reaches the client through its protocol boundary.
pub(crate) fn provider_terminal_response(
    state: &Arc<V3ListenerState>,
    connection: Option<V3FrontConnectionIdentity>,
    disposition: routecodex_v3_error::V3ProviderTerminalDisposition,
    requested_stream: bool,
    evidence: V3ProviderTerminalEvidence<'_>,
) -> Response<Body> {
    // The diagnostic sink reports persistence failures out of band.
    persist_v3_provider_terminal_evidence(
        state,
        evidence.entry_protocol,
        evidence.endpoint,
        evidence.request_id,
        &disposition,
    );
    if let routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(witness) =
        &disposition
    {
        let mut response = provider_terminal_http_error_response(witness);
        if requested_stream {
            if let Some(sidecar) =
                provider_terminal_sse_error_sidecar(evidence.entry_protocol, witness)
            {
                response.extensions_mut().insert(sidecar);
            }
        }
        return response;
    }
    model_transport_break_response(state, connection, disposition, requested_stream)
}

fn provider_terminal_http_error_response(
    witness: &routecodex_v3_error::V3ExternalHttpWitness,
) -> Response<Body> {
    let witness = witness.client_projection();
    let connection_headers = witness
        .headers()
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("connection"))
        .flat_map(|(_, value)| value.split(|byte| *byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect::<std::collections::HashSet<_>>();
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(witness.status()).expect("provider status"));
    for (name, value) in witness.headers() {
        let Ok(name) = HeaderName::from_bytes(name.as_bytes()) else {
            continue;
        };
        if is_hop_by_hop_header(&name) || connection_headers.contains(&name) {
            continue;
        }
        let Ok(value) = HeaderValue::from_bytes(value) else {
            continue;
        };
        builder = builder.header(name, value);
    }
    builder
        .body(Body::from(witness.body().to_vec()))
        .expect("provider HTTP error response")
}

pub(super) fn provider_terminal_sse_error_sidecar(
    entry_protocol: &str,
    witness: &routecodex_v3_error::V3ExternalHttpWitness,
) -> Option<V3ClientSseProtocolErrorSidecar> {
    let witness = witness.client_projection();
    if entry_protocol == "responses" {
        let body = responses_provider_error_body(witness)?;
        let mut event = body.as_object().cloned().unwrap_or_default();
        for (name, value) in responses_provider_error_details(&body) {
            if name != "type" && name != "error" {
                event.insert(name, value);
            }
        }
        event.insert("type".to_string(), json!("error"));
        event.insert("sequence_number".to_string(), json!(0));
        return Some(V3ClientSseProtocolErrorSidecar {
            bytes: encode_provider_sse_error_event(
                Some("error"),
                &serde_json::to_vec(&event).ok()?,
            )?,
        });
    }
    let mut body = match serde_json::from_slice::<Value>(witness.body()) {
        Ok(body) => body,
        Err(_) if entry_protocol == "openai_chat" => {
            let message = std::str::from_utf8(witness.body()).ok()?;
            let error = serde_json::to_vec(&json!({"error":{"message":message}})).ok()?;
            return Some(V3ClientSseProtocolErrorSidecar {
                bytes: encode_provider_sse_error_event(None, &error)?,
            });
        }
        Err(_) => return None,
    };
    let event_name = match entry_protocol {
        // These profiles require an explicit SSE error event and an object with
        // the protocol error type. Add only that required outer field.
        "anthropic" => {
            let object = body.as_object_mut()?;
            let already_typed = object
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|value| value == "error");
            object
                .entry("type")
                .or_insert_with(|| Value::String("error".to_string()));
            Some(("error", already_typed))
        }
        // Chat and Gemini carry the complete provider error JSON as the SSE
        // data value. Keep its original valid UTF-8 bytes unchanged.
        "openai_chat" | "gemini" => None,
        _ => return None,
    };
    let (event_name, already_typed) = match event_name {
        Some((name, already_typed)) => (Some(name), already_typed),
        None => (None, false),
    };
    let encoded_body = if already_typed {
        // Preserve the Provider's exact JSON representation when it already
        // satisfies the entry protocol's required error type.
        witness.body().to_vec()
    } else if event_name.is_some() {
        serde_json::to_vec(&body).ok()?
    } else {
        witness.body().to_vec()
    };
    Some(V3ClientSseProtocolErrorSidecar {
        bytes: encode_provider_sse_error_event(event_name, &encoded_body)?,
    })
}

fn responses_provider_error_body(
    witness: &routecodex_v3_error::V3ExternalHttpWitness,
) -> Option<Value> {
    match serde_json::from_slice(witness.body()) {
        Ok(body) => Some(body),
        Err(_) => Some(Value::String(
            std::str::from_utf8(witness.body()).ok()?.to_owned(),
        )),
    }
}

fn responses_provider_error_details(body: &Value) -> serde_json::Map<String, Value> {
    let detail = body.get("error").unwrap_or(body);
    let mut fields = detail.as_object().cloned().unwrap_or_default();
    let message = fields.remove("message").unwrap_or_else(|| detail.clone());
    fields.insert("message".to_string(), responses_error_string(message));
    for field in ["code", "param"] {
        let value = fields.remove(field).unwrap_or(Value::Null);
        fields.insert(
            field.to_string(),
            if value.is_null() {
                value
            } else {
                responses_error_string(value)
            },
        );
    }
    fields
}

fn responses_error_string(value: Value) -> Value {
    match value {
        Value::String(_) => value,
        value => Value::String(value.to_string()),
    }
}

pub(crate) fn responses_websocket_provider_error_event(
    witness: &routecodex_v3_error::V3ExternalHttpWitness,
) -> Option<Value> {
    let witness = witness.client_projection();
    let body = responses_provider_error_body(witness)?;
    let mut event = match body.get("error") {
        Some(_) => body.as_object().cloned().unwrap_or_default(),
        None => serde_json::Map::new(),
    };
    let mut error = responses_provider_error_details(&body);
    let error_type = error.remove("type").unwrap_or_else(|| json!("error"));
    error.insert("type".to_string(), responses_error_string(error_type));
    event.insert("type".to_string(), json!("error"));
    event.insert("status".to_string(), json!(witness.status()));
    event.insert("error".to_string(), Value::Object(error));
    Some(Value::Object(event))
}

fn encode_provider_sse_error_event(event_name: Option<&str>, body: &[u8]) -> Option<Vec<u8>> {
    let body = std::str::from_utf8(body).ok()?;
    let mut encoded = Vec::with_capacity(body.len() + 32);
    if let Some(event_name) = event_name {
        encoded.extend_from_slice(b"event: ");
        encoded.extend_from_slice(event_name.as_bytes());
        encoded.extend_from_slice(b"\n");
    }
    for line in body.split('\n') {
        encoded.extend_from_slice(b"data: ");
        encoded.extend_from_slice(line.strip_suffix('\r').unwrap_or(line).as_bytes());
        encoded.extend_from_slice(b"\n");
    }
    encoded.extend_from_slice(b"\n");
    Some(encoded)
}

#[cfg(test)]
#[test]
fn bug0054_terminal_http_and_ws_consume_one_projection() {
    use routecodex_v3_error::{
        build_v3_error_01_source_raised_external, V3ErrorHandlingCenter, V3ErrorSourceKind,
        V3ExternalErrorKind, V3ExternalErrorLink, V3ExternalHttpWitness,
        V3ProviderTerminalDisposition as Terminal,
    };
    let decide = |kind, status, witness| {
        let source = build_v3_error_01_source_raised_external(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_response_empty",
            "explicit",
            V3ExternalErrorLink {
                kind,
                status,
                code: Some("provider_response_empty".into()),
                message: Some("explicit".into()),
                provider_id: Some("provider".into()),
                upstream_request_id: None,
            },
        );
        V3ErrorHandlingCenter::provider_terminal_disposition_for_source(
            &source,
            true,
            Some(witness),
        )
    };
    let head = V3ExternalHttpWitness::new(
        200,
        vec![("content-type".into(), b"text/event-stream".to_vec())],
        b"original".to_vec(),
    );
    assert_eq!(
        decide(V3ExternalErrorKind::Provider, None, head.clone()),
        Terminal::ExternalHttp(head.clone())
    );
    let real = V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".into(), b"30".to_vec())],
        br#"{"error":{"message":"wait"}}"#.to_vec(),
    );
    let Terminal::ProjectExternalHttp(http) =
        decide(V3ExternalErrorKind::Provider, Some(429), real.clone())
    else {
        panic!("real HTTP error must project");
    };
    assert_eq!(http, real);
    let response = provider_terminal_http_error_response(&http);
    assert_eq!(response.status(), 429);
    assert_eq!(response.headers()["retry-after"], "30");
    assert_eq!(
        responses_websocket_provider_error_event(&http).unwrap()["status"],
        429
    );
    let Terminal::ProjectExternalHttp(event) = decide(
        V3ExternalErrorKind::ProviderApplicationEvent,
        Some(200),
        head.clone(),
    ) else {
        panic!("explicit relay event must project");
    };
    assert_eq!(event.status(), head.status());
    assert_eq!(event.body(), head.body());
    assert_eq!(event.headers(), head.headers());
    let response = provider_terminal_http_error_response(&event);
    assert_eq!(response.status(), 502);
    assert_eq!(response.headers()["content-type"], "application/json");
    let ws = responses_websocket_provider_error_event(&event).unwrap();
    assert_eq!(ws["status"], 502);
    assert_eq!(ws["error"]["type"], "provider_response_empty");
    assert_eq!(ws["error"]["message"], "explicit");
}

fn is_hop_by_hop_header(name: &HeaderName) -> bool {
    routecodex_v3_config::table_fsm::contains_key(WS_HOP_BY_HOP_HEADERS, name.as_str())
}

/// Break the model client's transport for a terminal outcome that has no client payload.
///
/// This is the single implementation of the model-client break. The provider terminal
/// entry `provider_terminal_response` records the provider witness first and then
/// delegates here; a model-entry outcome that carries no provider response enters
/// directly through `commit_model_transport_outcome`. Neither entry projects a provider
/// status, header, or body to the client, and only the provider terminal entry has a
/// witness to record.
fn model_transport_break_response(
    state: &V3ListenerState,
    connection: Option<V3FrontConnectionIdentity>,
    disposition: routecodex_v3_error::V3ProviderTerminalDisposition,
    requested_stream: bool,
) -> Response<Body> {
    match disposition {
        // An unqualified real upstream HTTP error is still provider evidence only.
        // The qualified variant is handled before this break path.
        routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(_)
        | routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(_)
        | routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse => {}
    }
    if requested_stream {
        // A streaming client must observe a transport failure. The response
        // head is written so the client stays in streaming mode and retries
        // the same request, instead of reading a header-less close as a
        // normal end of stream. No client payload and no fabricated upstream
        // status is sent; the typed Error chain keeps the real cause.
        if let Some(connection) = connection {
            // Claim the boundary before Hyper can enqueue the response head, so
            // a concurrent restart replacement defers instead of closing the
            // socket and dropping that head. A closeout that already committed
            // keeps its `503` as the client-visible boundary.
            state
                .front_transport_broker
                .claim_current_connection_transport_break(connection);
        }
        return v3_sse_transport_disconnect_response(state, connection);
    }
    let Some(connection) = connection else {
        // A model-entry outcome can reach this boundary before the Front
        // connection identity is attached to the request, e.g. a cancelled JSON
        // request whose runtime attempt already settled. There is no client
        // socket to abort, so the break contributes no payload — exactly the
        // same client-visible outcome as the aborted case below, with no
        // fabricated provider status and no panic.
        return Response::new(Body::empty());
    };
    assert!(
        state
            .front_transport_broker
            .abort_current_connection_without_response(connection),
        "current Front connection must be registered before no-response abort"
    );
    // The socket has been closed before Hyper can write this return value.
    Response::new(Body::empty())
}

/// Break the client SSE transport for a provider terminal that has no client payload.
///
/// The client observes an aborted transfer: the response head plus one SSE comment
/// frame reach the transport, then the body fails, so the transfer never terminates
/// with a valid final chunk. A client that retries a transport failure keeps the
/// session alive across provider exhaustion and recovers when a provider becomes
/// eligible again.
///
/// The failure is gated on the Front transport reporting that it wrote response bytes.
/// Hyper writes a body only while it can make progress, so an immediately failing
/// stream aborts the connection before the response head reaches the client, which is
/// exactly the silent close this terminal must not produce. The bounded wait keeps the
/// terminal finite when the transport can no longer report progress.
///
/// A concurrent exec replacement owns the same client boundary. This terminal
/// suppresses a restart closeout that has not committed, and commits the restart
/// closeout that the replacement deferred while waiting for the head. The client then
/// observes an incomplete transfer or a transport close, without an error frame.
fn v3_sse_transport_disconnect_response(
    state: &V3ListenerState,
    connection: Option<V3FrontConnectionIdentity>,
) -> Response<Body> {
    let broker = state.front_transport_broker.clone();
    let body = stream::once(async { Ok::<Vec<u8>, io::Error>(b":\n\n".to_vec()) }).chain(
        stream::once(async move {
            if let Some(connection) = connection {
                broker
                    .settle_current_connection_transport_break(connection, Duration::from_secs(2))
                    .await;
            }
            Err(io::Error::other(
                "provider pool exhausted; SSE transport unavailable",
            ))
        }),
    );
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(body))
        .expect("V3 SSE transport disconnect response")
}
