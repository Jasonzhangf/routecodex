use crate::*;
use axum::body::Body;
use axum::extract::{Extension, State, WebSocketUpgrade};
use axum::http::{HeaderMap, Response};
use futures_util::StreamExt;
use pipeline_runtime::ontology::CompositeChip;
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) async fn responses_websocket_endpoint(
    State(state): State<Arc<V3ListenerState>>,
    headers: HeaderMap,
    connection: Option<Extension<V3FrontConnectionIdentity>>,
    ws: Option<WebSocketUpgrade>,
) -> Response<Body> {
    let response = responses_websocket_upgrade(state.clone(), headers, ws).await;
    commit_model_transport_outcome(
        &state,
        connection.map(|Extension(identity)| identity),
        response,
    )
}

async fn responses_websocket_upgrade(
    state: Arc<V3ListenerState>,
    headers: HeaderMap,
    ws: Option<WebSocketUpgrade>,
) -> Response<Body> {
    let Some(binding) = state
        .manifest
        .hub_v1
        .as_ref()
        .and_then(|hub| hub.entry_protocol_binding_for_endpoint("/v1/responses"))
    else {
        let request_id = match allocate_v3_console_request_id(&state, "/v1/responses", None) {
            Ok(request_id) => request_id,
            Err(response) => return *response,
        };
        return error_output_response_for_server(
            &state.server,
            "/v1/responses",
            &request_id,
            project_http_input_error(
                V3HttpBoundaryErrorKind::EndpointNotEnabled,
                "endpoint path /v1/responses has no entry protocol binding",
            ),
            None,
        );
    };
    let entry_protocol = binding.entry_protocol.clone();
    let execution_mode = binding.execution_mode;
    let pending_owner_symbol = binding.pending_owner_symbol.clone();
    if entry_protocol != "responses"
        || !state
            .server
            .endpoints
            .iter()
            .any(|declared| declared == &entry_protocol)
    {
        let request_id = match allocate_v3_console_request_id(&state, "/v1/responses", None) {
            Ok(request_id) => request_id,
            Err(response) => return *response,
        };
        return error_output_response_for_server(
            &state.server,
            "/v1/responses",
            &request_id,
            project_http_input_error(
                V3HttpBoundaryErrorKind::EndpointNotEnabled,
                format!(
                    "endpoint protocol {entry_protocol} is not enabled on server {}",
                    state.server.id
                ),
            ),
            None,
        );
    }
    let Some(ws) = ws else {
        let request_id = match allocate_v3_console_request_id(&state, "/v1/responses", None) {
            Ok(request_id) => request_id,
            Err(response) => return *response,
        };
        return error_output_response_for_server(
            &state.server,
            "/v1/responses",
            &request_id,
            project_http_input_error(
                V3HttpBoundaryErrorKind::WebSocketUpgradeRequired,
                "WebSocket upgrade is required for GET /v1/responses",
            ),
            None,
        );
    };
    if !has_responses_websocket_beta(&headers) {
        let request_id = match allocate_v3_console_request_id(&state, "/v1/responses", None) {
            Ok(request_id) => request_id,
            Err(response) => return *response,
        };
        return error_output_response_for_server(
            &state.server,
            "/v1/responses",
            &request_id,
            project_http_input_error(
                V3HttpBoundaryErrorKind::WebSocketBetaRequired,
                "OpenAI-Beta: responses_websockets=2026-02-06 is required for /v1/responses WebSocket",
            ),
            None,
        );
    }
    ws.on_upgrade(move |socket| {
        responses_websocket_session(state, headers, execution_mode, pending_owner_symbol, socket)
    })
}

/// Record a provider terminal on the WebSocket entry as provider-private
/// evidence, exactly as the HTTP/SSE entry does.
///
/// The WebSocket client boundary is a transport break, so this is the only
/// reader the witness has on this entry. The artifact and its shape have one
/// owner (`persist_v3_provider_terminal_evidence`); this only supplies the
/// entry identity, which the endpoint guard above already pins to
/// `/v1/responses` over the `responses` entry protocol.
fn record_responses_websocket_provider_terminal_evidence(
    state: &Arc<V3ListenerState>,
    request_id: &str,
    disposition: &routecodex_v3_error::V3ProviderTerminalDisposition,
) {
    persist_v3_provider_terminal_evidence(
        state,
        "responses",
        "/v1/responses",
        request_id,
        disposition,
    );
}

// feature_id: v3.responses_inbound_websocket_proxy
pub(crate) async fn responses_websocket_session(
    state: Arc<V3ListenerState>,
    headers: HeaderMap,
    execution_mode: V3EntryProtocolExecutionMode,
    pending_owner_symbol: Option<String>,
    mut socket: WebSocket,
) {
    while let Some(message) = socket.next().await {
        let message = match message {
            Ok(message) => message,
            Err(_) => break,
        };
        let bytes = match message {
            Message::Text(text) => text.into_bytes(),
            Message::Binary(bytes) => bytes.to_vec(),
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
                continue;
            }
            Message::Pong(_) => continue,
            Message::Close(_) => break,
        };
        if Box::pin(handle_responses_websocket_message_with_mode(
            &state,
            &headers,
            &mut socket,
            &bytes,
            execution_mode,
            pending_owner_symbol.clone(),
        ))
        .await
        .is_err()
        {
            break;
        }
    }
}

pub(crate) async fn handle_responses_websocket_message_with_mode(
    state: &Arc<V3ListenerState>,
    headers: &HeaderMap,
    socket: &mut WebSocket,
    bytes: &[u8],
    execution_mode: V3EntryProtocolExecutionMode,
    pending_owner_symbol: Option<String>,
) -> Result<(), ()> {
    let payload = match ParsedJsonPayload::from_received_bytes(bytes::Bytes::copy_from_slice(bytes))
        .map_err(|error| format!("client WebSocket event is not valid JSON: {error}"))
        .and_then(|payload| responses_websocket_create_payload(payload.value))
    {
        Ok(payload) => payload,
        Err(message) => {
            let _ = send_responses_websocket_error(socket, "invalid_client_event", message).await;
            return Err(());
        }
    };
    let payload = match routecodex_v3_runtime::operation_runner::execute_v3_operation_runner_request_capture_client_json(payload) {
        Ok(captured) => captured,
        Err(error) => {
            let result = routecodex_v3_runtime::project_v3_server_boundary_error_via_sdk(
                routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
                "V3OperationRunnerCaptureClientJson",
                "operation_runner_capture_client_json_failed",
                error.to_string(),
                Some(598),
                None,
            );
            let _ = send_responses_websocket_error_sdk_result(socket, result).await;
            return Err(());
        }
    };
    if payload
        .get("previous_response_id")
        .is_some_and(|value| !value.is_null())
    {
        let _ = send_responses_websocket_error(
            socket,
            "invalid_request",
            "Responses continuation is retired: previous_response_id is unsupported",
        )
        .await;
        return Err(());
    }
    let request_identity =
        match next_v3_console_request_identity(state, "/v1/responses", Some(&payload)) {
            Ok(identity) => identity,
            Err(message) => {
                let _ = send_responses_websocket_error(socket, "runtime_error", message).await;
                return Err(());
            }
        };
    let request_id = request_identity.request_id.clone();
    // The executors below take `request_id` by value, but the provider-terminal
    // arms still need it to record provider-private evidence.
    let evidence_request_id = request_id.clone();
    let execution_id = state.debug.next_execution_id(&state.server.id);
    let execution_scope = state
        .debug
        .start_trace(&state.server.id, &request_id, &execution_id)
        .ok();
    let entry_facts = V3ResponsesEntryFacts::project(&payload);
    let protocol_plan = None;
    let effective_execution_mode =
        responses_effective_execution_mode_for_entry_facts(execution_mode, &entry_facts);
    let outcome = match effective_execution_mode {
        V3EntryProtocolExecutionMode::Direct => {
            Box::pin(execute_responses_direct_server_outcome(
                state,
                headers,
                "WEBSOCKET".to_string(),
                "/v1/responses".to_string(),
                request_id,
                Some(request_identity.pipeline_id.clone()),
                execution_id,
                payload,
                protocol_plan.as_ref(),
                None,
                None,
                None,
                None,
                V3RequestPurpose::Conversation,
            ))
            .await
        }
        V3EntryProtocolExecutionMode::Relay => {
            Box::pin(execute_responses_relay_websocket_output(
                state,
                headers,
                request_id,
                request_identity.pipeline_id.clone(),
                execution_id,
                payload,
                protocol_plan.as_ref(),
            ))
            .await
        }
        V3EntryProtocolExecutionMode::PendingNotImplemented => {
            let owner = pending_owner_symbol
                .as_deref()
                .unwrap_or("missing_pending_owner");
            return send_responses_websocket_error(
                socket,
                "runtime_error",
                format!("Responses WebSocket binding is pending owner {owner}"),
            )
            .await;
        }
    };
    outcome.publish_observations(
        state,
        execution_scope.as_ref(),
        "responses",
        "/v1/responses",
        &evidence_request_id,
    );
    deliver_responses_websocket_outcome(state, &evidence_request_id, socket, outcome).await
}

async fn deliver_responses_websocket_outcome(
    state: &Arc<V3ListenerState>,
    evidence_request_id: &str,
    socket: &mut WebSocket,
    outcome: V3ResponsesDirectServerOutcome,
) -> Result<(), ()> {
    match outcome {
        V3ResponsesDirectServerOutcome::ProviderTerminal(terminal) => {
            record_responses_websocket_provider_terminal_evidence(
                state,
                evidence_request_id,
                &terminal.disposition,
            );
            // Provider terminal evidence stays private. End the affected socket
            // transport without an application error message or close code.
            Err(())
        }
        V3ResponsesDirectServerOutcome::DirectFrame(frame) => {
            send_responses_websocket_frame(socket, frame).await
        }
        V3ResponsesDirectServerOutcome::RelayOutput(output) => {
            send_responses_relay_websocket_output(state, evidence_request_id, socket, output).await
        }
    }
}

pub(crate) async fn execute_responses_relay_websocket_output(
    state: &Arc<V3ListenerState>,
    headers: &HeaderMap,
    request_id: String,
    pipeline_id: String,
    execution_id: String,
    payload: Value,
    protocol_plan: Option<&V3ResponsesProtocolExecutionPlan>,
) -> V3ResponsesDirectServerOutcome {
    let provider_failure_session_scope = match get_failure_session_scope_with_protocol(
        &state.server,
        Some("responses"),
        headers,
        Some(&payload),
        &request_id,
    ) {
        Ok(scope) => scope,
        Err(message) => {
            return V3ResponsesDirectServerOutcome::RelayOutput(
                project_v3_responses_relay_runtime_failure(
                    V3ResponsesRelayRuntimeError::ProviderWireEncoding(message),
                    None,
                ),
            );
        }
    };
    let input = V3ResponsesRelayRuntimeInput {
        server_id: state.server.id.clone(),
        failure_session_scope: provider_failure_session_scope.clone(),
        request_id: request_id.clone(),
        payload: payload.clone(),
    };
    let mut seeds = protocol_plan.map_or_else(V3ResponsesRelayRuntimeSeeds::default, |plan| {
        plan.relay_runtime_seeds()
    });
    seeds.image_history = state
        .image_history
        .for_request(&provider_failure_session_scope);
    seeds.client_identity_headers = responses_client_identity_headers(headers);
    let output = match protocol_plan {
        Some(plan) => {
            execute_v3_responses_relay_runtime_with_default_transport_health(
                &state.manifest,
                input,
                &state.provider_health,
                V3ResponsesRelayProviderSnapshotCapture::new(false, false),
                None,
                None,
                Some(plan.decision.target.clone()),
                Some(plan.expanded.clone()),
                seeds,
            )
            .await
        }
        None => {
            execute_v3_responses_relay_runtime_with_default_transport_health(
                &state.manifest,
                input,
                &state.provider_health,
                V3ResponsesRelayProviderSnapshotCapture::new(false, false),
                None,
                None,
                None,
                None,
                seeds,
            )
            .await
        }
    };
    let mut relay_output = match output {
        Ok(output) => output,
        Err(error) => project_v3_responses_relay_runtime_failure(error, None),
    };
    if let Some(handoff) = relay_output.protocol_direct_handoff.take() {
        let relay_trace = relay_output.node_trace.clone();
        let mut relay_events = relay_output
            .observability
            .as_ref()
            .map(|observability| observability.provider_failure_events.clone())
            .unwrap_or_default();
        relay_events.extend(handoff.provider_failure_events);
        let request_execution_control = handoff.request_execution_control;
        let mut outcome = execute_responses_direct_server_outcome(
            state,
            headers,
            "WEBSOCKET".to_string(),
            "/v1/responses".to_string(),
            request_id,
            Some(pipeline_id),
            execution_id,
            handoff.request_payload.clone(),
            Some(&handoff.plan),
            Some(handoff.observability_accumulator),
            Some(request_execution_control),
            None,
            None,
            V3RequestPurpose::Conversation,
        )
        .await;
        outcome.prepend_observations(&relay_trace, relay_events);
        return outcome;
    }
    V3ResponsesDirectServerOutcome::RelayOutput(relay_output)
}

pub(crate) fn responses_websocket_create_payload(
    mut event: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let object = event
        .as_object_mut()
        .ok_or_else(|| "client WebSocket event must be a JSON object".to_string())?;
    use crate::websocket_chip::{
        v3_server_websocket_classify_circuit, V3WsClassifyFacts, V3WsClientEventClass,
        DEFAULT_WS_CLASSIFY_COLD_POLICY,
    };

    let event_type = object
        .remove("type")
        .and_then(|value| value.as_str().map(str::to_string));
    let event_class = v3_server_websocket_classify_circuit()
        .run(
            &DEFAULT_WS_CLASSIFY_COLD_POLICY,
            V3WsClassifyFacts {
                event_type: event_type.clone(),
            },
        )
        .expect("WebSocket client event decision table must resolve")
        .event_class;
    match event_class {
        V3WsClientEventClass::AcceptedCreate => Ok(()),
        V3WsClientEventClass::UnsupportedType => Err(format!(
            "unsupported client WebSocket event type {}; expected response.create",
            event_type.as_deref().unwrap_or_default()
        )),
        V3WsClientEventClass::MissingType => {
            Err("client WebSocket event is missing type".to_string())
        }
    }?;
    if object.contains_key("response") {
        return Err(
            "response.create must be a flat event; nested response payload is unsupported"
                .to_string(),
        );
    }
    Ok(event)
}

pub(crate) async fn send_responses_websocket_frame(
    socket: &mut WebSocket,
    frame: V3Server16HttpFrame,
) -> Result<(), ()> {
    if !frame.error_chain.is_empty() || frame.status >= 400 {
        // No source of failure authorizes a WebSocket error frame. Drop the
        // affected transport without projecting provider or synthetic text.
        return Err(());
    }
    match frame.body {
        V3Server16Body::Json(value) => {
            let event = json!({"type": "response.completed", "response": value});
            send_responses_websocket_json(socket, &event).await
        }
        V3Server16Body::Bytes(bytes) => {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Err(());
            };
            let event = json!({"type": "response.completed", "response": value});
            send_responses_websocket_json(socket, &event).await
        }
        V3Server16Body::Sse(_) => Err(()),
        V3Server16Body::CommittedSse(stream) => {
            send_responses_websocket_sse_stream(socket, stream).await
        }
    }
}

pub(crate) async fn send_responses_relay_websocket_output(
    state: &Arc<V3ListenerState>,
    request_id: &str,
    socket: &mut WebSocket,
    output: V3ResponsesRelayRuntimeOutput,
) -> Result<(), ()> {
    if let Some(disposition) = output.terminal_disposition.as_ref() {
        record_responses_websocket_provider_terminal_evidence(state, request_id, disposition);
        // Provider terminal evidence stays private. End the affected socket
        // transport without an application error message or close code.
        return Err(());
    }
    if !output.error_chain.as_ref().is_none_or(Vec::is_empty) || output.status >= 400 {
        // No source of failure authorizes a WebSocket error frame. Drop the
        // affected transport without projecting provider or synthetic text.
        return Err(());
    }
    match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => {
            let event = json!({"type": "response.completed", "response": value});
            send_responses_websocket_json(socket, &event).await
        }
        V3ResponsesRelayClientBody::Sse(stream) => {
            send_responses_websocket_sse_stream(socket, stream).await
        }
    }
}

async fn send_responses_websocket_sse_stream(
    socket: &mut WebSocket,
    mut stream: V3ResponsesRelayClientStream,
) -> Result<(), ()> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    loop {
        let next_chunk = tokio::select! {
            client_message = socket.next() => {
                match client_message {
                    Some(Ok(Message::Ping(payload))) => {
                        if socket.send(Message::Pong(payload)).await.is_err() {
                            return Err(());
                        }
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => continue,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Err(()),
                    Some(Ok(Message::Text(_))) | Some(Ok(Message::Binary(_))) => {
                        return Err(());
                    }
                }
            }
            chunk = stream.next() => chunk,
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        let frames = match decoder.push(build_v3_sse_transport_in_01_raw_chunk(&chunk)) {
            Ok(frames) => frames,
            Err(_) => return Err(()),
        };
        for frame in frames {
            match responses_websocket_event_text_from_sse_fields(frame.frame().fields()) {
                Ok(Some(text)) => {
                    if socket.send(Message::Text(text)).await.is_err() {
                        return Err(());
                    }
                }
                Ok(None) => return Ok(()),
                Err(_) => return Err(()),
            }
        }
    }
    match decoder.finish() {
        Ok(()) => Ok(()),
        Err(_) => Err(()),
    }
}

pub(crate) fn responses_websocket_event_text_from_sse_fields(
    fields: &[SseField],
) -> Result<Option<String>, String> {
    let mut data_lines = Vec::new();
    for field in fields {
        if let SseField::Named { name, value } = field {
            if name == "data" {
                data_lines.push(value.as_str());
            }
        }
    }
    if data_lines.is_empty() {
        return Ok(None);
    }
    let data = data_lines.join("\n");
    if data.trim() == "[DONE]" {
        return Ok(None);
    }
    let value: serde_json::Value = serde_json::from_str(&data)
        .map_err(|error| format!("runtime SSE data is not valid JSON: {error}"))?;
    Ok(Some(value.to_string()))
}

pub(crate) async fn send_responses_websocket_error(
    socket: &mut WebSocket,
    code: &'static str,
    message: impl Into<String>,
) -> Result<(), ()> {
    let result = routecodex_v3_runtime::project_v3_server_websocket_error_via_sdk(code, message);
    send_responses_websocket_error_sdk_result(socket, result).await
}

pub(crate) async fn send_responses_websocket_error_sdk_result(
    socket: &mut WebSocket,
    result: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        routecodex_v3_runtime::V3RelayErrorOperatorFault,
    >,
) -> Result<(), ()> {
    match result {
        Ok(projected) => send_responses_websocket_projected_error(socket, projected).await,
        Err(fault) => {
            send_responses_websocket_sdk_fault_diagnostic(fault);
            Err(())
        }
    }
}

fn send_responses_websocket_sdk_fault_diagnostic(
    fault: routecodex_v3_runtime::V3RelayErrorOperatorFault,
) {
    let policy = &fault.policy_failure;
    let original = fault
        .original_source
        .as_ref()
        .map(|source| {
            format!(
                "original_kind={:?} original_stage={} original_code={} original_message={:?}",
                source.source_kind, source.source_stage, source.code, source.message
            )
        })
        .unwrap_or_else(|| "original=<none>".to_string());
    let message = format!(
        "[v3-websocket-internal-error] class=runtime_failure policy_kind={:?} policy_stage={} policy_code={} policy_message={:?} {}",
        policy.source_kind, policy.source_stage, policy.code, policy.message, original
    );
    #[cfg(test)]
    record_responses_websocket_sdk_fault_diagnostic(&message);
    eprintln!("{message}");
}

#[cfg(test)]
static RESPONSES_WEBSOCKET_SDK_FAULT_DIAGNOSTICS: std::sync::OnceLock<
    std::sync::Mutex<Vec<String>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
fn record_responses_websocket_sdk_fault_diagnostic(message: &str) {
    RESPONSES_WEBSOCKET_SDK_FAULT_DIAGNOSTICS
        .get_or_init(|| std::sync::Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(message.to_string());
}

async fn send_responses_websocket_projected_error(
    _socket: &mut WebSocket,
    projected: routecodex_v3_error::V3Error06ClientProjected,
) -> Result<(), ()> {
    eprintln!(
        "[v3-websocket-internal-error] class={} cause={}",
        projected.error_class, projected.error_detail
    );
    Err(())
}

pub(crate) async fn send_responses_websocket_json(
    socket: &mut WebSocket,
    event: &serde_json::Value,
) -> Result<(), ()> {
    socket
        .send(Message::Text(event.to_string()))
        .await
        .map_err(|_| ())
}

pub(crate) fn has_responses_websocket_beta(headers: &HeaderMap) -> bool {
    headers
        .get("openai-beta")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim() == "responses_websockets=2026-02-06")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_projection_uses_json_data_not_opaque_event_label() {
        let fields = vec![
            SseField::Named {
                name: "event".to_string(),
                value: "provider.label".to_string(),
            },
            SseField::Named {
                name: "data".to_string(),
                value: r#"{"type":"response.completed"}"#.to_string(),
            },
        ];
        assert_eq!(
            responses_websocket_event_text_from_sse_fields(&fields).unwrap(),
            Some(r#"{"type":"response.completed"}"#.to_string())
        );
    }

    #[test]
    fn websocket_projection_does_not_synthesize_json_from_event_only_frame() {
        let fields = vec![SseField::Named {
            name: "event".to_string(),
            value: "response.completed".to_string(),
        }];
        assert_eq!(
            responses_websocket_event_text_from_sse_fields(&fields).unwrap(),
            None
        );
    }
}
