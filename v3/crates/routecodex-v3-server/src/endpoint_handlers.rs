use crate::*;
use axum::body::Body;
use axum::http::{HeaderMap, Response};
use serde_json::{json, Value};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Record the terminal row for a client that disconnected while the runtime
/// outcome was pending, including before any business frame was delivered.
///
/// The transport owns this disconnect fact: only it sees the committed channel
/// drop, and its pending runtime task is aborted before the runtime closeout can
/// record anything. The typed `ClientDisconnect` source keeps the row a
/// `request.cancelled` with no upstream provider status, instead of a fabricated
/// provider 502. The source string names the typed Error01 fact this transport
/// path actually holds; it is not the typed `V3Error06ClientProjected` of the
/// Direct lane, so `exposed` stays false and no Error06 projection is claimed.
pub(crate) use crate::handlers::*;

pub(crate) fn pending_endpoint_after_json_parse(
    state: Arc<V3ListenerState>,
    front_connection_identity: Option<V3FrontConnectionIdentity>,
    request_headers: HeaderMap,
    method: String,
    path: String,
    started_at: Instant,
    entry_protocol: String,
    execution_mode: V3EntryProtocolExecutionMode,
    pending_owner_symbol: Option<String>,
    request_purpose: V3RequestPurpose,
    payload: ParsedJsonPayload,
    client_disconnect_slot: Option<crate::V3ClientDisconnectSlot>,
    flight_record_control: Arc<Mutex<Option<V3RequestExecutionControl>>>,
) -> std::pin::Pin<Box<impl std::future::Future<Output = Response<Body>> + Send>> {
    // Avoid a second poll frame for the large protocol-dispatch future.
    Box::pin(pending_endpoint_after_json_parse_inner(
        state,
        front_connection_identity,
        request_headers,
        method,
        path,
        started_at,
        entry_protocol,
        execution_mode,
        pending_owner_symbol,
        request_purpose,
        payload,
        client_disconnect_slot,
        flight_record_control,
    ))
}

pub(crate) async fn pending_endpoint_after_json_parse_inner(
    state: Arc<V3ListenerState>,
    front_connection_identity: Option<V3FrontConnectionIdentity>,
    mut request_headers: HeaderMap,
    method: String,
    path: String,
    started_at: Instant,
    entry_protocol: String,
    mut execution_mode: V3EntryProtocolExecutionMode,
    pending_owner_symbol: Option<String>,
    request_purpose: V3RequestPurpose,
    payload: ParsedJsonPayload,
    client_disconnect_slot: Option<crate::V3ClientDisconnectSlot>,
    flight_record_control: Arc<Mutex<Option<V3RequestExecutionControl>>>,
) -> Response<Body> {
    let raw_client_request = Arc::clone(&payload.raw);
    let payload = payload.value;
    let client_keepalive_interval = Some(Duration::from_millis(state.server.http_sse_keepalive_ms));
    let request_identity = match allocate_v3_console_request_identity(&state, &path, Some(&payload))
    {
        Ok(request_identity) => request_identity,
        Err(response) => return *response,
    };
    let request_id = request_identity.request_id.clone();
    let ingress_control =
        match V3RequestExecutionControl::from_manifest(&state.manifest, &state.server.id) {
            Ok(control) => control,
            Err(error) => {
                return error_output_response_for_server_with_project_path(
                    &state.server,
                    &path,
                    &request_id,
                    project_v3_server_boundary_error_via_sdk(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3RequestExecutionControl",
                        "request_execution_control_failed",
                        error.to_string(),
                        Some(598),
                        None,
                    ),
                    None,
                )
            }
        };
    ingress_control.attach_flight_record(build_v3_flight_record_capture(
        &state,
        &request_headers,
        &method,
        &path,
        &request_id,
        raw_client_request,
    ));
    request_headers.remove("x-routecodex-debug");
    *flight_record_control
        .lock()
        .expect("flight record control custody") = Some(ingress_control.clone());
    ingress_control
        .scope_flight_record(Box::pin(async move {
    let request_console_identity =
        resolve_v3_console_log_identity_from_parts(&request_headers, &payload, &request_id);
    if let Some(client_disconnect_slot) = &client_disconnect_slot {
        let recorder_state = Arc::clone(&state);
        let recorder_request_id = request_id.clone();
        let recorder_endpoint = path.clone();
        let recorder_entry_protocol = entry_protocol.clone();
        let recorder_identity = request_console_identity.clone();
        client_disconnect_slot.set(Box::new(move || {
            record_v3_transport_disconnect_cancelled(
                &recorder_state,
                &recorder_endpoint,
                &recorder_request_id,
                &recorder_entry_protocol,
                &recorder_identity,
            );
        }));
    }
    // One allocation: every terminal branch records this same request identity.
    let terminal_evidence = V3ProviderTerminalEvidence {
        entry_protocol: &entry_protocol,
        endpoint: &path,
        request_id: &request_id,
    };
    let console_log_session_id = request_console_identity.session_id.clone();
    let responses_entry_facts =
        (entry_protocol == "responses").then(|| V3ResponsesEntryFacts::project(&payload));
    let requested_stream = v3_request_wants_sse(&request_headers, &payload)
        || (entry_protocol == "gemini" && path.ends_with(":streamGenerateContent"));
    let (execution_id, trace_scope) =
        match crate::client_transport_observation::start_v3_client_trace(
            &state,
            front_connection_identity,
            &request_id,
            console_log_session_id.clone(),
        ) {
            Ok(trace) => trace,
            Err(error) => {
                return foundation_output_response(project_v3_debug_failure(
                    "V3Server03HttpRequestRaw",
                    error,
                ));
            }
        };
    if let Err(error) = state.debug.record_node_event(
        &trace_scope,
        "V3Server03HttpRequestRaw",
        "received",
        Some(json!({
            "method": method.clone(),
            "path": path.clone(),
            "entry_protocol": entry_protocol.clone(),
            "execution_mode": execution_mode.as_str(),
            "request_purpose": if request_purpose.is_compaction() {
                "compaction"
            } else {
                "conversation"
            },
            "server_id": state.server.id.clone(),
            "front_connection_identity": front_connection_identity.map(|identity| identity.0)
        })),
    ) {
        return foundation_output_response(project_v3_debug_failure(
            "V3Server03HttpRequestRaw",
            error,
        ));
    }
    let provider_failure_session_scope = match get_failure_session_scope_with_payload(
        &state.server,
        &request_headers,
        Some(&payload),
        &request_id,
    ) {
            Ok(scope) => scope,
            Err(message) => {
                return error_output_response_for_server_with_project_path(
                    &state.server,
                    &path,
                    &request_id,
                    project_v3_server_boundary_error_via_sdk(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3Server03HttpRequestRaw",
                        "provider_transport_handoff_scope_incomplete",
                        message,
                        Some(598),
                        None,
                    ),
                    None,
                );
            }
        };
    let provider_failure_session_scope = match provider_failure_session_scope
        .with_transport_handoff_scope(
            request_identity.pipeline_id.clone(),
            state.server.port,
            state.front_transport_broker.generation(),
        ) {
        Ok(scope) => scope,
        Err(message) => {
            return error_output_response_for_server_with_project_path(
                &state.server,
                &path,
                &request_id,
                project_v3_server_boundary_error_via_sdk(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3Server03HttpRequestRaw",
                    "provider_transport_handoff_scope_incomplete",
                    message,
                    Some(598),
                    None,
                ),
                None,
            );
        }
    };
    let payload = match routecodex_v3_runtime::operation_runner::execute_v3_operation_runner_request_capture_client_json(payload) {
        Ok(captured) => captured,
        Err(error) => {
            return error_output_response_for_server_with_project_path(
                &state.server,
                &path,
                &request_id,
                project_v3_server_boundary_error_via_sdk(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3OperationRunnerCaptureClientJson",
                    "operation_runner_capture_client_json_failed",
                    error.to_string(),
                    Some(598),
                    None,
                ),
                None,
            );
        }
    };
    let mut responses_request_execution_control = None;
    let responses_protocol_plan = if entry_protocol == "responses"
        && responses_entry_facts
            .as_ref()
            .is_some_and(responses_entry_facts_allow_fresh_protocol_plan)
    {
        let raw = build_v3_server_03_http_request_raw_with_purpose_and_scope(
            state.server.id.clone(),
            provider_failure_session_scope.clone(),
            request_id.clone(),
            execution_id.clone(),
            method.clone(),
            path.clone(),
            request_purpose,
            Some(state.server.port),
            Some(request_identity.pipeline_id.clone()),
            payload.clone(),
        );
        let image_history = state
            .image_history
            .for_request(&provider_failure_session_scope);
        let plan_result = plan_v3_responses_protocol_execution_with_recovery(
            &state.manifest,
            raw,
            state.provider_health.runtime_health(),
            current_epoch_ms(),
            image_history,
            state.active_keys.clone(),
        )
        .await;
        let plan = match plan_result {
            Ok((plan, control)) => {
                *flight_record_control
                    .lock()
                    .expect("flight record control custody") = Some(control.clone());
                responses_request_execution_control = Some(control);
                plan
            }
            Err(failure) => {
                let node_trace = failure.node_trace.clone();
                let projected = match finish_v3_protocol_execution_plan_failure(
                    &state,
                    front_connection_identity,
                    &entry_protocol,
                    &path,
                    &request_id,
                    requested_stream,
                    terminal_evidence,
                    project_v3_protocol_execution_plan_failure(failure),
                ) {
                    Ok(projected) => projected,
                    Err(response) => return *response,
                };
                if projected.pool_exhausted {
                    // A selection-time pool exhaustion is a provider terminal:
                    // no candidate was admitted, so there is no upstream
                    // response to witness and the client boundary is the
                    // transport break. The Error06 body stays provider-private
                    // evidence on disk, never a client payload.
                    if let Some(response) = persist_v3_projected_terminal_error_evidence(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        &payload,
                        &node_trace,
                        &projected,
                    ) {
                        return response;
                    }
                    record_v3_provider_terminal_request_row(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        projected.status,
                        &projected.chain,
                        Some(&projected.diagnostic_source),
                        &routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                        Some(projected.error_class),
                        true,
                    );
                    return provider_terminal_response(
                        &state,
                        front_connection_identity,
                        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                let frame = build_v3_server_16_http_frame_from_v3_error_06(projected);
                return responses_direct_output_response(
                    project_v3_responses_error_frame_for_request_if_sse(
                        frame,
                        &request_headers,
                        Some(&payload),
                    ),
                    client_keepalive_interval,
                );
            }
        };
        execution_mode = match plan.decision.mode {
            V3Execution11ProtocolDecisionMode::SameProtocolDirect => {
                V3EntryProtocolExecutionMode::Direct
            }
            V3Execution11ProtocolDecisionMode::HubRelay => V3EntryProtocolExecutionMode::Relay,
        };
        let metadata_plan = V3MetadataCenterExecutionPlan::new(
            request_id.clone(),
            request_identity.pipeline_id.clone(),
            state.server.id.clone(),
            state.server.port,
            provider_failure_session_scope.session_id().to_string(),
            v3_request_wants_sse(&request_headers, &payload),
            plan,
        );
        Some(metadata_plan)
    } else {
        None
    };
    if let Some(response) = capture_v3_live_raw_request(
        &state,
        &trace_scope,
        &entry_protocol,
        execution_mode,
        &path,
        &request_id,
        &payload,
    ) {
        return response;
    }
    let snapshot_session_id = if entry_protocol == "responses" {
        match start_v3_live_snapshot_session(&state, &trace_scope) {
            Ok(session_id) => session_id,
            Err(response) => return *response,
        }
    } else {
        None
    };
    let request_console_project_path = resolve_v3_console_project_path(&request_headers, &payload);
    if is_provider_request_dry_run(&request_headers)
        && match entry_protocol.as_str() {
            "responses" => matches!(
                execution_mode,
                V3EntryProtocolExecutionMode::Direct | V3EntryProtocolExecutionMode::Relay
            ),
            "anthropic" => execution_mode == V3EntryProtocolExecutionMode::Relay,
            _ => false,
        }
    {
        return execute_v3_provider_request_dry_run_branch(
            &state,
            &entry_protocol,
            execution_mode,
            method.clone(),
            path.clone(),
            &request_headers,
            &request_identity,
            request_id.clone(),
            payload.clone(),
            provider_failure_session_scope.clone(),
            &trace_scope,
            snapshot_session_id.as_deref(),
            request_console_project_path.as_deref(),
            responses_protocol_plan.as_ref(),
        )
        .await;
    }
    if entry_protocol != "responses"
        && matches!(
            entry_protocol.as_str(),
            "gemini" | "anthropic" | "openai_chat"
        )
        && matches!(
            execution_mode,
            V3EntryProtocolExecutionMode::Direct | V3EntryProtocolExecutionMode::Relay
        )
    {
        return execute_v3_non_responses_protocol_branch(
            &state,
            front_connection_identity,
            &request_headers,
            method,
            path.clone(),
            request_id.clone(),
            &request_identity,
            execution_id,
            payload,
            provider_failure_session_scope.clone(),
            execution_mode,
            started_at,
            request_purpose,
            requested_stream,
            terminal_evidence,
            &trace_scope,
            snapshot_session_id.as_deref(),
            request_console_project_path.as_deref(),
            &entry_protocol,
        )
        .await;
    }
    if entry_protocol == "responses" && execution_mode == V3EntryProtocolExecutionMode::Relay {
        let console_payload = payload.clone();
        let runtime_input = V3ResponsesRelayRuntimeInput {
            server_id: state.server.id.clone(),
            failure_session_scope: provider_failure_session_scope.clone(),
            request_id: request_id.clone(),
            payload,
        };
        let console_context = build_v3_console_emission_context(
            &state,
            &entry_protocol,
            &path,
            &request_identity,
            &request_headers,
            &console_payload,
        );
        let provider_failure_event_sink = build_v3_provider_failure_event_sink(&console_context);
        let route_selection_event_sink = build_v3_route_selection_event_sink(&console_context);
        // Keep raw provider attempts in the request-scoped recorder so terminal
        // errors can flush the original wire evidence even when normal debug
        // snapshot stages are disabled. Successful requests still persist only
        // explicitly enabled intermediate stages.
        let plan = responses_protocol_plan.as_ref();
        let mut output = match execute_v3_responses_relay_runtime_with_default_transport_health(
            &state.manifest,
            runtime_input,
            &state.provider_health,
            V3ResponsesRelayProviderSnapshotCapture::new(true, true),
            Some(provider_failure_event_sink.clone()),
            Some(route_selection_event_sink.clone()),
            plan.map(|plan| plan.decision.target.clone()),
            plan.map(|plan| plan.expanded.clone()),
            std::collections::BTreeMap::new(),
            {
                let mut seeds = plan.map_or_else(V3ResponsesRelayRuntimeSeeds::default, |plan| {
                    plan.relay_runtime_seeds()
                });
                seeds.request_execution_control = responses_request_execution_control.clone();
                seeds.request_purpose = Some(request_purpose);
                seeds.client_identity_headers = responses_client_identity_headers(&request_headers);
                seeds
            },
        )
        .await
        {
            Ok(mut output) => {
                if let Some(plan) = plan {
                    prepend_v3_protocol_plan_trace_to_responses_relay_output(
                        &mut output,
                        &plan.node_trace,
                    );
                }
                output
            }
            Err(error) => project_v3_responses_relay_runtime_failure(error, None),
        };
        if output.protocol_direct_handoff.is_none() {
            publish_v3_responses_closeout_observations(
                &state,
                Some(&trace_scope),
                &entry_protocol,
                &path,
                &request_id,
                &output.node_trace,
                output.error_chain.as_deref(),
                output.observability.as_ref(),
                output.diagnostic_source.as_ref(),
                output.diagnostic_cause.as_ref(),
            );
        }
        if let Some(disposition) = output.terminal_disposition.clone() {
            // A provider terminal disposition ends the client transport without
            // a client payload, so this path never reaches the relay closeout
            // below. The chain and status are still real typed facts: persist
            // the error evidence and project the chain first, otherwise a
            // request that really failed keeps an observability row whose every
            // Error node reads "not_reached" and leaves no artifact on disk.
            if let Some(response) = persist_v3_responses_relay_terminal_error_evidence(
                &state,
                &entry_protocol,
                &path,
                &request_id,
                &console_payload,
                &output,
            ) {
                return response;
            }
            if let Some(response) = project_v3_responses_relay_error_chain(
                &state,
                &trace_scope,
                &entry_protocol,
                &path,
                &request_id,
                snapshot_session_id.as_deref(),
                request_console_project_path.as_deref(),
                &output,
            ) {
                return response;
            }
            return provider_terminal_response(
                &state,
                front_connection_identity,
                disposition,
                requested_stream,
                terminal_evidence,
            );
        }
        if output.protocol_direct_handoff.is_some() {
            if let Some(response) = capture_v3_responses_relay_provider_snapshots(
                &state,
                &entry_protocol,
                &path,
                &request_id,
                &mut output,
            ) {
                return response;
            }
        }
        if let Some(handoff) = output.protocol_direct_handoff.take() {
            let relay_trace = output.node_trace.clone();
            let mut outcome = execute_responses_direct_server_outcome(
                &state,
                &request_headers,
                method,
                path.clone(),
                request_id.clone(),
                Some(request_identity.pipeline_id.clone()),
                execution_id,
                handoff.request_payload.clone(),
                Some(&handoff.plan),
                Some(handoff.observability_accumulator),
                Some(handoff.request_execution_control),
                Some(provider_failure_event_sink.clone()),
                Some(route_selection_event_sink.clone()),
                request_purpose,
            )
            .await;
            outcome.prepend_observations(&relay_trace, handoff.provider_failure_events);
            outcome.publish_observations(
                &state,
                Some(&trace_scope),
                &entry_protocol,
                &path,
                &request_id,
            );
            match outcome {
                V3ResponsesDirectServerOutcome::ProviderTerminal(terminal) => {
                    if let Some(response) = persist_v3_responses_direct_terminal_error_evidence(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        &handoff.request_payload,
                        &terminal,
                    ) {
                        return response;
                    }
                    if record_v3_live_snapshot_projection(
                        &state,
                        &trace_scope,
                        snapshot_session_id.as_deref(),
                        terminal.status,
                        &terminal.node_trace,
                        "live_response",
                    )
                    .is_some()
                    {
                        eprintln!(
                            "V3 terminal snapshot capture failed; retaining the runtime outcome"
                        );
                    }
                    return provider_terminal_response(
                        &state,
                        front_connection_identity,
                        terminal.disposition,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                V3ResponsesDirectServerOutcome::DirectFrame(mut frame) => {
                    // Recovered provider failures are not terminal client errors; only the
                    // Error06/status truth may create error.json after a successful handoff.
                    persist_responses_direct_frame_error_evidence(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        &handoff.request_payload,
                        &frame,
                    );
                    if let Some(response) = capture_v3_responses_direct_response(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        &mut frame,
                    ) {
                        return response;
                    }
                    if let Some(response) = record_v3_live_snapshot_projection(
                        &state,
                        &trace_scope,
                        snapshot_session_id.as_deref(),
                        frame.status,
                        &frame.node_trace,
                        "live_response",
                    ) {
                        return response;
                    }
                    let client_response_capture =
                        V3LiveSnapFinalSseResponseCapture::from_direct_frame(
                            &state,
                            &entry_protocol,
                            &path,
                            &request_id,
                            &frame,
                        );
                    let stream_console_finalizer =
                        emit_v3_direct_frame_console_lines(&console_context, &frame, started_at);
                    let frame =
                        project_v3_responses_direct_stream_error_frame_if_requested(frame, true);
                    let response = responses_direct_output_response_with_console(
                        frame,
                        stream_console_finalizer,
                        client_keepalive_interval,
                    );
                    return match client_response_capture {
                        Some(capture) => capture.defer_into(response),
                        None => response,
                    };
                }
                V3ResponsesDirectServerOutcome::RelayOutput(relay_output) => {
                    if let Some(disposition) = relay_output.terminal_disposition.clone() {
                        // Same entry, same defect as the branch below: a
                        // provider terminal disposition bypasses the relay
                        // closeout, so the real typed chain and the on-disk
                        // evidence have to be recorded here as well.
                        if let Some(response) = persist_v3_responses_relay_terminal_error_evidence(
                            &state,
                            &entry_protocol,
                            &path,
                            &request_id,
                            &console_payload,
                            &relay_output,
                        ) {
                            return response;
                        }
                        if let Some(response) = project_v3_responses_relay_error_chain(
                            &state,
                            &trace_scope,
                            &entry_protocol,
                            &path,
                            &request_id,
                            snapshot_session_id.as_deref(),
                            request_console_project_path.as_deref(),
                            &relay_output,
                        ) {
                            return response;
                        }
                        return provider_terminal_response(
                            &state,
                            front_connection_identity,
                            disposition,
                            requested_stream,
                            terminal_evidence,
                        );
                    }
                    return finalize_v3_responses_relay_server_output(
                        &state,
                        &trace_scope,
                        snapshot_session_id.as_deref(),
                        &entry_protocol,
                        &path,
                        &request_id,
                        relay_output,
                        &console_context,
                        started_at,
                        request_console_project_path.as_deref(),
                        &console_payload,
                        client_keepalive_interval,
                    );
                }
            }
        }
        return finalize_v3_responses_relay_server_output(
            &state,
            &trace_scope,
            snapshot_session_id.as_deref(),
            &entry_protocol,
            &path,
            &request_id,
            output,
            &console_context,
            started_at,
            request_console_project_path.as_deref(),
            &console_payload,
            client_keepalive_interval,
        );
    }
    if entry_protocol == "responses" && execution_mode == V3EntryProtocolExecutionMode::Direct {
        let raw_request_payload = payload.clone();
        let console_payload = payload.clone();
        let console_context = build_v3_console_emission_context(
            &state,
            &entry_protocol,
            &path,
            &request_identity,
            &request_headers,
            &console_payload,
        );
        let provider_failure_event_sink = build_v3_provider_failure_event_sink(&console_context);
        let route_selection_event_sink = build_v3_route_selection_event_sink(&console_context);
        let outcome = execute_responses_direct_server_outcome(
            &state,
            &request_headers,
            method,
            path.clone(),
            request_id.clone(),
            Some(request_identity.pipeline_id.clone()),
            execution_id,
            payload,
            responses_protocol_plan
                .as_ref()
                .map(V3MetadataCenterExecutionPlan::protocol_plan),
            None,
            responses_request_execution_control,
            Some(provider_failure_event_sink.clone()),
            Some(route_selection_event_sink.clone()),
            request_purpose,
        )
        .await;
        outcome.publish_observations(
            &state,
            Some(&trace_scope),
            &entry_protocol,
            &path,
            &request_id,
        );
        match outcome {
            V3ResponsesDirectServerOutcome::ProviderTerminal(terminal) => {
                if let Some(response) = persist_v3_responses_direct_terminal_error_evidence(
                    &state,
                    &entry_protocol,
                    &path,
                    &request_id,
                    &raw_request_payload,
                    &terminal,
                ) {
                    return response;
                }
                if record_v3_live_snapshot_projection(
                    &state,
                    &trace_scope,
                    snapshot_session_id.as_deref(),
                    terminal.status,
                    &terminal.node_trace,
                    "live_response",
                )
                .is_some()
                {
                    eprintln!("V3 terminal snapshot capture failed; retaining the runtime outcome");
                }
                provider_terminal_response(
                    &state,
                    front_connection_identity,
                    terminal.disposition,
                    requested_stream,
                    terminal_evidence,
                )
            }
            V3ResponsesDirectServerOutcome::DirectFrame(mut frame) => {
                // Recovered provider attempts are observability events, not a terminal
                // client error. Only status/Error06 truth creates error.json.
                persist_responses_direct_frame_error_evidence(
                    &state,
                    &entry_protocol,
                    &path,
                    &request_id,
                    &raw_request_payload,
                    &frame,
                );
                if let Some(response) = capture_v3_responses_direct_response(
                    &state,
                    &entry_protocol,
                    &path,
                    &request_id,
                    &mut frame,
                ) {
                    return response;
                }
                if let Some(response) = record_v3_live_snapshot_projection(
                    &state,
                    &trace_scope,
                    snapshot_session_id.as_deref(),
                    frame.status,
                    &frame.node_trace,
                    "live_response",
                ) {
                    return response;
                }
                let client_response_capture = V3LiveSnapFinalSseResponseCapture::from_direct_frame(
                    &state,
                    &entry_protocol,
                    &path,
                    &request_id,
                    &frame,
                );
                let stream_console_finalizer =
                    emit_v3_direct_frame_console_lines(&console_context, &frame, started_at);
                if matches!(&frame.body, V3Server16Body::Sse(_)) {
                    let body =
                        std::mem::replace(&mut frame.body, V3Server16Body::Bytes(Vec::new()));
                    let V3Server16Body::Sse(stream) = body else {
                        unreachable!("matched live Direct SSE body")
                    };
                    frame.body = V3Server16Body::Sse(wrap_v3_live_sse_dump_stream(
                        stream,
                        state.sse_dump_enabled,
                        state.server.port,
                        &path,
                        &request_id,
                    ));
                } else if matches!(&frame.body, V3Server16Body::CommittedSse(_)) {
                    let body =
                        std::mem::replace(&mut frame.body, V3Server16Body::Bytes(Vec::new()));
                    let V3Server16Body::CommittedSse(stream) = body else {
                        unreachable!("matched committed Direct SSE body")
                    };
                    frame.body = V3Server16Body::CommittedSse(wrap_v3_committed_sse_dump_stream(
                        stream,
                        state.sse_dump_enabled,
                        state.server.port,
                        &path,
                        &request_id,
                    ));
                }
                let response = responses_direct_output_response_with_console(
                    frame,
                    stream_console_finalizer,
                    client_keepalive_interval,
                );
                match client_response_capture {
                    Some(capture) => capture.defer_into(response),
                    None => response,
                }
            }
            V3ResponsesDirectServerOutcome::RelayOutput(output) => {
                if let Some(disposition) = output.terminal_disposition.clone() {
                    // Third and last Responses terminal-disposition site: same
                    // entry, same defect, so the real typed chain and the
                    // on-disk evidence are recorded before the client transport
                    // is broken without a payload.
                    if let Some(response) = persist_v3_responses_relay_terminal_error_evidence(
                        &state,
                        &entry_protocol,
                        &path,
                        &request_id,
                        &raw_request_payload,
                        &output,
                    ) {
                        return response;
                    }
                    if let Some(response) = project_v3_responses_relay_error_chain(
                        &state,
                        &trace_scope,
                        &entry_protocol,
                        &path,
                        &request_id,
                        snapshot_session_id.as_deref(),
                        request_console_project_path.as_deref(),
                        &output,
                    ) {
                        return response;
                    }
                    return provider_terminal_response(
                        &state,
                        front_connection_identity,
                        disposition,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                finalize_v3_responses_relay_server_output(
                    &state,
                    &trace_scope,
                    snapshot_session_id.as_deref(),
                    &entry_protocol,
                    &path,
                    &request_id,
                    output,
                    &console_context,
                    started_at,
                    request_console_project_path.as_deref(),
                    &raw_request_payload,
                    client_keepalive_interval,
                )
            }
        }
    } else if execution_mode == V3EntryProtocolExecutionMode::PendingNotImplemented {
        let pending_not_implemented = execution_mode.as_str();
        let Some(pending_owner) = pending_owner_symbol else {
            return error_output_response_for_server_with_project_path(
                &state.server,
                &path,
                &request_id,
                project_http_input_error(
                    V3HttpBoundaryErrorKind::EndpointNotEnabled,
                    format!(
                        "entry protocol {entry_protocol} pending binding lacks explicit pending owner"
                    ),
                ),
                request_console_project_path.as_deref(),
            );
        };
        let output = execute_v3_foundation_pending_runtime(
            V3FoundationRuntimeInput {
                server_id: state.server.id.clone(),
                request_id: request_id.clone(),
                execution_id,
                method,
                path: path.clone(),
                payload,
            },
            &state.debug,
        );
        if let Some(response) = record_v3_live_snapshot_projection(
            &state,
            &trace_scope,
            snapshot_session_id.as_deref(),
            output.status,
            &output.node_trace,
            "live_response",
        ) {
            return response;
        }
        pending_binding_output_response(
            &state,
            output,
            &entry_protocol,
            &path,
            &request_id,
            pending_not_implemented,
            &pending_owner,
        )
    } else {
        error_output_response_for_server_with_project_path(
            &state.server,
            &path,
            &request_id,
            project_http_input_error(
                V3HttpBoundaryErrorKind::EndpointNotEnabled,
                format!(
                    "entry protocol {entry_protocol} is bound to unsupported execution mode {}",
                    execution_mode.as_str()
                ),
            ),
            request_console_project_path.as_deref(),
        )
    }
    }))
    .await
}

#[path = "endpoint_trace.rs"]
mod endpoint_trace;
pub(crate) use endpoint_trace::{
    is_provider_request_dry_run, merge_v3_direct_handoff_provider_failure_events,
    merge_v3_protocol_plan_trace, merge_v3_relay_handoff_provider_failure_events_into_direct_frame,
    prepend_v3_protocol_plan_trace_to_foundation_output,
    prepend_v3_protocol_plan_trace_to_responses_relay_output,
    prepend_v3_relay_handoff_trace_to_direct_frame, resolve_v3_dry_run_target_label,
};

#[path = "request_identity.rs"]
mod request_identity;
pub(crate) use request_identity::*;
