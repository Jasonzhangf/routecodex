use crate::*;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) struct V3ModelClientNoResponse {
    pub(crate) streaming: bool,
    pub(crate) protocol: Option<V3SseClientProtocol>,
    pub(crate) diagnostic_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub(crate) diagnostic_cause: Option<routecodex_v3_error::V3Error01SourceRaised>,
}

pub(crate) fn model_no_response_output(
    streaming: bool,
    protocol: Option<V3SseClientProtocol>,
) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    response.extensions_mut().insert(V3ModelClientNoResponse {
        streaming,
        protocol,
        diagnostic_source: None,
        diagnostic_cause: None,
    });
    response
}

/// Convert a model-entry no-response outcome on the uncommitted transport path.
///
/// The client has not received an HTTP response head yet, so the connection is
/// aborted without a status line or body: no provider error, synthesized error
/// response, or fabricated success reaches the client.
pub(crate) fn commit_model_transport_outcome(
    state: &V3ListenerState,
    connection: Option<V3FrontConnectionIdentity>,
    mut response: Response<Body>,
) -> Response<Body> {
    let outcome = response
        .extensions()
        .get::<V3ModelClientNoResponse>()
        .map(|outcome| {
            append_v3_model_no_response_diagnostic(state, outcome);
            (outcome.streaming, outcome.protocol)
        });
    let Some((streaming, protocol)) = outcome else {
        return response;
    };
    let mut broken = break_model_transport_response(state, connection, streaming, protocol, false);
    transfer_v3_live_client_capture(&mut response, &mut broken);
    broken
}

/// Convert a model-entry no-response outcome after the client SSE channel
/// already committed its HTTP 200 `text/event-stream` transport head.
///
/// The client has received SSE framing, so ending by truncating the chunked
/// body would surface as a generic read error. Emit exactly one
/// protocol-native neutral `server_error` event and finish the response cleanly.
/// No provider status, body, request id, route, health, retry, or diagnostic
/// detail enters the event.
pub(crate) fn commit_model_transport_outcome_committed(
    state: &V3ListenerState,
    mut response: Response<Body>,
) -> Response<Body> {
    let outcome = response
        .extensions()
        .get::<V3ModelClientNoResponse>()
        .map(|outcome| {
            append_v3_model_no_response_diagnostic(state, outcome);
            outcome.protocol
        });
    let Some(protocol) = outcome else {
        return response;
    };
    let mut broken = break_model_transport_response(state, None, true, protocol, true);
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

/// Record the typed failure, then terminate the affected client transport.
///
/// The disposition's witness is provider-private evidence: no provider status,
/// headers, code, or body byte is projected to a model client. HTTP, SSE, and
/// WebSocket all share the no-response boundary.
pub(crate) fn provider_terminal_response(
    state: &Arc<V3ListenerState>,
    _connection: Option<V3FrontConnectionIdentity>,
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
    model_no_response_output(
        requested_stream,
        V3SseClientProtocol::from_entry_protocol(evidence.entry_protocol),
    )
}

#[cfg(test)]
#[test]
fn bug0054_provider_terminal_keeps_witness_private_in_disposition() {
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
        panic!("real HTTP error must stay typed provider evidence");
    };
    assert_eq!(http, real);
    let Terminal::ProjectExternalHttp(event) = decide(
        V3ExternalErrorKind::ProviderApplicationEvent,
        Some(200),
        head.clone(),
    ) else {
        panic!("explicit relay event must stay typed provider evidence");
    };
    assert_eq!(event.status(), head.status());
    assert_eq!(event.body(), head.body());
    assert_eq!(event.headers(), head.headers());
}

/// Terminate a model request whose terminal outcome has no client payload.
///
/// There are two client-visible boundaries:
///
/// - Uncommitted: the client has not received an HTTP response head. The Front
///   connection is aborted without status, headers, or body.
/// - Committed SSE with no business frame: send exactly one protocol-native
///   generic `server_error` event with the neutral message
///   `upstream response unavailable`, then finish cleanly. Provider evidence
///   never enters the event.
///
/// Once a business frame has been committed, the streaming body owner ends the
/// transport detectably without injecting an error frame or fabricated
/// completion.
fn break_model_transport_response(
    state: &V3ListenerState,
    connection: Option<V3FrontConnectionIdentity>,
    requested_stream: bool,
    protocol: Option<V3SseClientProtocol>,
    committed_sse: bool,
) -> Response<Body> {
    if requested_stream && committed_sse {
        let body = generic_protocol_sse_error_terminal(protocol);
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .header("cache-control", "no-cache")
            .body(Body::from(body))
            .expect("V3 SSE generic terminal response");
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

/// Encode one protocol-native generic terminal error event.
///
/// The payload stays deliberately free of provider status, body, request ids,
/// route, health, cooldown, retry, and diagnostic control state. Every protocol
/// uses its standard SSE error envelope so a committed keepalive stream ends
/// with valid framing and a clean EOF instead of a truncated chunked body.
pub(crate) fn generic_protocol_sse_error_terminal(
    protocol: Option<V3SseClientProtocol>,
) -> Vec<u8> {
    const MESSAGE: &str = "upstream response unavailable";
    let (event_name, body) = match protocol {
        Some(V3SseClientProtocol::Responses) => (
            Some("error"),
            json!({
                "code": Value::Null,
                "error": {"message": MESSAGE, "type": "server_error"},
                "message": MESSAGE,
                "param": Value::Null,
                "sequence_number": 0,
                "type": "error",
            }),
        ),
        Some(V3SseClientProtocol::Anthropic) => (
            Some("error"),
            json!({
                "type": "error",
                "error": {"type": "api_error", "message": MESSAGE},
            }),
        ),
        Some(V3SseClientProtocol::Gemini) => (
            None,
            json!({
                "error": {
                    "code": 503,
                    "message": MESSAGE,
                    "status": "UNAVAILABLE",
                    "type": "server_error",
                },
            }),
        ),
        Some(V3SseClientProtocol::OpenAiChat) | None => (
            None,
            json!({"error": {"type": "server_error", "message": MESSAGE}}),
        ),
    };
    let encoded = serde_json::to_vec(&body).expect("generic SSE terminal JSON");
    encode_generic_sse_error_event(event_name, &encoded)
        .expect("generic SSE terminal event encoding")
}

fn encode_generic_sse_error_event(event_name: Option<&str>, body: &[u8]) -> Option<Vec<u8>> {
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
mod generic_terminal_tests {
    use super::*;

    fn text(protocol: Option<V3SseClientProtocol>) -> String {
        String::from_utf8(generic_protocol_sse_error_terminal(protocol)).unwrap()
    }

    #[test]
    fn generic_terminal_is_protocol_native_and_carries_only_the_neutral_message() {
        let chat = text(Some(V3SseClientProtocol::OpenAiChat));
        assert!(chat.contains(r#""type":"server_error""#), "{chat}");
        assert!(chat.contains("upstream response unavailable"), "{chat}");
        assert!(!chat.contains("event:"), "{chat}");
        for protocol in [
            V3SseClientProtocol::Responses,
            V3SseClientProtocol::Anthropic,
        ] {
            let event = text(Some(protocol));
            assert!(event.starts_with("event: error\ndata: "), "{event}");
            assert!(event.contains("upstream response unavailable"), "{event}");
        }
        let gemini = text(Some(V3SseClientProtocol::Gemini));
        assert!(gemini.starts_with("data: "), "{gemini}");
        assert!(gemini.contains("upstream response unavailable"), "{gemini}");
        for rendered in [chat, text(Some(V3SseClientProtocol::Responses)), gemini] {
            for forbidden in ["429", "retry-after", "provider_id", "request_id", "secret"] {
                assert!(
                    !rendered.contains(forbidden),
                    "leaked {forbidden}: {rendered}"
                );
            }
        }
    }
}
