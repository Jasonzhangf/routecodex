use crate::*;
use axum::body::Body;
use axum::http::{HeaderMap, Response};
use serde_json::Value;
use std::sync::Arc;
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
#[inline(never)]
pub(crate) fn execute_v3_non_responses_protocol_branch<'a>(
    state: &'a Arc<V3ListenerState>,
    front_connection_identity: Option<V3FrontConnectionIdentity>,
    request_headers: &'a HeaderMap,
    method: String,
    path: String,
    request_id: String,
    request_identity: &'a V3AllocatedRequestIdentity,
    execution_id: String,
    payload: Value,
    provider_failure_session_scope: V3ProviderFailureSessionScope,
    execution_mode: V3EntryProtocolExecutionMode,
    started_at: Instant,
    request_purpose: V3RequestPurpose,
    requested_stream: bool,
    terminal_evidence: V3ProviderTerminalEvidence<'a>,
    trace_scope: &'a V3DebugTraceScope,
    snapshot_session_id: Option<&'a str>,
    request_console_project_path: Option<&'a str>,
    entry_protocol: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response<Body>> + Send + 'a>> {
    Box::pin(async move {
        if entry_protocol == "gemini" && execution_mode == V3EntryProtocolExecutionMode::Direct {
            return execute_v3_gemini_direct_server_outcome(
                state,
                front_connection_identity,
                method,
                path.clone(),
                request_id.clone(),
                execution_id,
                payload,
                provider_failure_session_scope.clone(),
                request_headers,
                request_identity,
                started_at,
                request_purpose,
            )
            .await;
        }
        if entry_protocol == "anthropic" && execution_mode == V3EntryProtocolExecutionMode::Direct {
            return execute_v3_anthropic_direct_server_outcome(
                state,
                front_connection_identity,
                method,
                path.clone(),
                request_id.clone(),
                execution_id,
                payload,
                provider_failure_session_scope.clone(),
                request_headers,
                request_identity,
                started_at,
                request_purpose,
            )
            .await;
        }
        if entry_protocol == "openai_images"
            && execution_mode == V3EntryProtocolExecutionMode::Direct
        {
            return execute_v3_openai_images_direct_server_outcome(
                state,
                front_connection_identity,
                method,
                path.clone(),
                request_id.clone(),
                execution_id,
                payload,
                None,
                provider_failure_session_scope.clone(),
                request_headers,
                request_identity,
                started_at,
                request_purpose,
            )
            .await;
        }
        if entry_protocol == "openai_images" {
            return error_output_response_for_server(
                &state.server,
                &path,
                &request_id,
                project_http_input_error(
                    V3HttpBoundaryErrorKind::EndpointNotEnabled,
                    "openai_images is Direct-only and cannot enter Hub Relay",
                ),
                None,
            );
        }
        if entry_protocol == "openai_chat" && execution_mode == V3EntryProtocolExecutionMode::Direct
        {
            return execute_v3_openai_chat_direct_server_outcome(
                state,
                front_connection_identity,
                method,
                path.clone(),
                request_id.clone(),
                execution_id,
                payload,
                provider_failure_session_scope.clone(),
                request_headers,
                request_identity,
                started_at,
                request_console_project_path,
                request_purpose,
            )
            .await;
        }
        if entry_protocol == "openai_chat" && execution_mode == V3EntryProtocolExecutionMode::Relay
        {
            let console_payload = payload.clone();
            let console_context = build_v3_console_emission_context(
                state,
                entry_protocol,
                &path,
                request_identity,
                request_headers,
                &console_payload,
            );
            return run_with_v3_pending_cancel_guard(console_context.clone(), async {
                let output =
                    match routecodex_v3_runtime::execute_v3_openai_chat_relay_runtime_with_active_keys(
                        &state.manifest,
                        V3OpenAiChatRelayRuntimeInput {
                            server_id: state.server.id.clone(),
                            failure_session_scope: provider_failure_session_scope.clone(),
                            request_id: request_id.clone(),
                            payload: payload.clone(),
                        },
                        state.provider_health.runtime_health(),
                        state.active_keys.clone(),
                    )
                    .await
                    {
                        Ok(output) => output,
                        Err(error) => project_v3_openai_chat_relay_runtime_failure(error),
                    };
                persist_v3_chat_failure_evidence(state, entry_protocol, &path, &request_id, &output);
                if let Some(disposition) = output.terminal_disposition.clone() {
                    return closeout_v3_non_responses_provider_terminal(
                        state,
                        entry_protocol,
                        &path,
                        &request_id,
                        output.status,
                        output.error_chain.as_deref(),
                        output.diagnostic_source.as_ref(),
                        disposition,
                        output.error_class,
                        front_connection_identity,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                if output.error_chain.is_some() {
                    if let Some(response) = emit_relay_error_chain_if_any(
                        state,
                        trace_scope,
                        entry_protocol,
                        &path,
                        &request_id,
                        snapshot_session_id,
                        output.status,
                        output.error_chain.as_deref(),
                        openai_chat_error_body_for_console(&output.client_body),
                        request_console_project_path,
                    ) {
                        return response;
                    }
                }
                let mut output = output;
                if let Some(response) = capture_v3_relay_provider_snapshots(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &mut output.provider_snapshots,
                ) {
                    return response;
                }
                if let Some(response) = capture_v3_openai_chat_relay_response(
                    state,
                    trace_scope,
                    entry_protocol,
                    &path,
                    &request_id,
                    &payload,
                    &mut output,
                ) {
                    return response;
                }
                let stream_console_finalizer = match (
                    output.stream_observation.clone(),
                    output.observability.clone(),
                ) {
                    (Some(stream_observation), Some(observability)) => Some(V3SseConsoleFinalizer {
                        context: console_context.clone(),
                        status: output.status,
                        node_trace: output.node_trace.clone(),
                        observability,
                        stream_observation,
                        started_at,
                    }),
                    _ => None,
                };
                if let Some(observability) = output.observability.as_ref() {
                    emit_v3_observability_console_lines(
                        &console_context,
                        output.status,
                        &output.node_trace,
                        observability,
                        started_at,
                        output.stream_observation.is_none(),
                    );
                }
                let client_response_capture = V3LiveSnapFinalSseResponseCapture::from_openai_chat_relay(
                    &state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &output,
                );
                let response = openai_chat_relay_output_response(
                    output,
                    stream_console_finalizer,
                    Duration::from_millis(state.server.http_sse_keepalive_ms),
                    requested_stream,
                );
                match client_response_capture {
                    Some(capture) => capture.defer_into(response),
                    None => response,
                }
            })
            .await;
        }
        if entry_protocol == "anthropic" && execution_mode == V3EntryProtocolExecutionMode::Relay {
            let client_headers = match collect_anthropic_relay_client_headers(request_headers) {
                Ok(headers) => headers,
                Err(message) => {
                    return error_output_response_for_server(
                        &state.server,
                        &path,
                        &request_id,
                        project_http_input_error(V3HttpBoundaryErrorKind::MalformedJson, message),
                        request_console_project_path,
                    );
                }
            };
            let console_payload = payload.clone();
            let console_context = build_v3_console_emission_context(
                state,
                entry_protocol,
                &path,
                request_identity,
                request_headers,
                &console_payload,
            );
            return run_with_v3_pending_cancel_guard(console_context.clone(), async {
                let output =
                    match routecodex_v3_runtime::execute_v3_anthropic_relay_runtime_with_active_keys(
                        &state.manifest,
                        V3AnthropicRelayRuntimeInput {
                            server_id: state.server.id.clone(),
                            failure_session_scope: provider_failure_session_scope.clone(),
                            request_id: request_id.clone(),
                            payload: payload.clone(),
                        },
                        client_headers,
                        state.provider_health.runtime_health(),
                        state.active_keys.clone(),
                    )
                    .await
                    {
                        Ok(output) => output,
                        Err(error) => project_v3_anthropic_relay_runtime_failure(error),
                    };
                persist_v3_anthropic_relay_failure_evidence(state, &path, &request_id, &output);
                if let Some(disposition) = output.terminal_disposition.clone() {
                    return closeout_v3_non_responses_provider_terminal(
                        state,
                        entry_protocol,
                        &path,
                        &request_id,
                        output.status,
                        output.error_chain.as_deref(),
                        output.diagnostic_source.as_ref(),
                        disposition,
                        None,
                        front_connection_identity,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                if let Some(response) = emit_relay_error_chain_if_any(
                    state,
                    trace_scope,
                    entry_protocol,
                    &path,
                    &request_id,
                    snapshot_session_id,
                    output.status,
                    output.error_chain.as_deref(),
                    Some(&output.client_response),
                    request_console_project_path,
                ) {
                    return response;
                }
                let mut output = output;
                if let Some(response) = capture_v3_relay_provider_snapshots(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &mut output.provider_snapshots,
                ) {
                    return response;
                }
                if let Some(response) = capture_v3_anthropic_relay_response(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &mut output,
                ) {
                    return response;
                }
                if let Some(observability) = output.observability.as_mut() {
                    if let Err(error) = merge_v3_runtime_stream_observation(
                        observability,
                        output.stream_observation.as_ref(),
                    ) {
                        emit_v3_runtime_observability_contract_failure(
                            &console_context,
                            observability,
                            error,
                        );
                    }
                }
                if let Some(observability) = output.observability.as_ref() {
                    let mut console_observability = observability.clone();
                    if let Err(error) = merge_v3_runtime_stream_observation(
                        &mut console_observability,
                        output.stream_observation.as_ref(),
                    ) {
                        emit_v3_runtime_observability_contract_failure(
                            &console_context,
                            &console_observability,
                            error,
                        );
                    } else {
                        emit_v3_observability_console_lines(
                            &console_context,
                            output.status,
                            &output.node_trace,
                            &console_observability,
                            started_at,
                            true,
                        );
                    }
                }
                let client_response_capture = V3LiveSnapFinalSseResponseCapture::from_anthropic_relay(
                    &state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &output,
                );
                let response = anthropic_relay_output_response(output, requested_stream);
                match client_response_capture {
                    Some(capture) => capture.defer_into(response),
                    None => response,
                }
            })
            .await;
        }
        if entry_protocol == "gemini" && execution_mode == V3EntryProtocolExecutionMode::Relay {
            let console_payload = payload.clone();
            let console_context = build_v3_console_emission_context(
                state,
                entry_protocol,
                &path,
                request_identity,
                request_headers,
                &console_payload,
            );
            return run_with_v3_pending_cancel_guard(console_context.clone(), async {
                let mut output =
                    match routecodex_v3_runtime::execute_v3_gemini_relay_runtime_with_active_keys(
                        &state.manifest,
                        V3GeminiRelayRuntimeInput {
                            server_id: state.server.id.clone(),
                            failure_session_scope: provider_failure_session_scope.clone(),
                            request_id: request_id.clone(),
                            endpoint_path: path.clone(),
                            payload: payload.clone(),
                        },
                        state.provider_health.runtime_health(),
                        state.active_keys.clone(),
                    )
                    .await
                    {
                        Ok(output) => output,
                        Err(error) => project_v3_gemini_relay_runtime_failure(error),
                    };
                persist_v3_gemini_relay_failure_evidence(state, &path, &request_id, &output);
                if let Some(disposition) = output.terminal_disposition.clone() {
                    return closeout_v3_non_responses_provider_terminal(
                        state,
                        entry_protocol,
                        &path,
                        &request_id,
                        output.status,
                        output.error_chain.as_deref(),
                        output.diagnostic_source.as_ref(),
                        disposition,
                        None,
                        front_connection_identity,
                        requested_stream,
                        terminal_evidence,
                    );
                }
                if let Some(response) = emit_relay_error_chain_if_any(
                    state,
                    trace_scope,
                    entry_protocol,
                    &path,
                    &request_id,
                    snapshot_session_id,
                    output.status,
                    output.error_chain.as_deref(),
                    gemini_error_body_for_console(&output.client_body),
                    request_console_project_path,
                ) {
                    return response;
                }
                if let Some(response) = capture_v3_relay_provider_snapshots(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &mut output.provider_snapshots,
                ) {
                    return response;
                }
                if let Some(response) = capture_v3_gemini_relay_response(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &mut output,
                ) {
                    return response;
                }
                let stream_console_finalizer = match (
                    output.stream_observation.clone(),
                    output.observability.clone(),
                ) {
                    (Some(stream_observation), Some(observability)) => {
                        Some(V3SseConsoleFinalizer {
                            context: console_context.clone(),
                            status: output.status,
                            node_trace: output.node_trace.clone(),
                            observability,
                            stream_observation,
                            started_at,
                        })
                    }
                    _ => None,
                };
                if let Some(observability) = output.observability.as_ref() {
                    emit_v3_observability_console_lines(
                        &console_context,
                        output.status,
                        &output.node_trace,
                        observability,
                        started_at,
                        output.stream_observation.is_none(),
                    );
                }
                let client_response_capture = V3LiveSnapFinalSseResponseCapture::from_gemini_relay(
                    &state,
                    entry_protocol,
                    &path,
                    &request_id,
                    &output,
                );
                let response = gemini_relay_output_response(
                    output,
                    stream_console_finalizer,
                    Duration::from_millis(state.server.http_sse_keepalive_ms),
                    requested_stream,
                );
                match client_response_capture {
                    Some(capture) => capture.defer_into(response),
                    None => response,
                }
            })
            .await;
        }
        unreachable!("non-Responses branch requires a supported protocol and execution mode")
    })
}

#[allow(clippy::too_many_arguments)]
fn closeout_v3_non_responses_provider_terminal(
    state: &Arc<V3ListenerState>,
    entry_protocol: &str,
    path: &str,
    request_id: &str,
    status: u16,
    error_chain: Option<&[&'static str]>,
    diagnostic_source: Option<&routecodex_v3_error::V3Error01SourceRaised>,
    disposition: routecodex_v3_error::V3ProviderTerminalDisposition,
    error_class: Option<&'static str>,
    front_connection_identity: Option<V3FrontConnectionIdentity>,
    requested_stream: bool,
    terminal_evidence: V3ProviderTerminalEvidence<'_>,
) -> Response<Body> {
    record_v3_provider_terminal_request_row(
        state,
        entry_protocol,
        path,
        request_id,
        status,
        error_chain.unwrap_or(&[]),
        diagnostic_source,
        &disposition,
        error_class,
        false,
    );
    provider_terminal_response(
        state,
        front_connection_identity,
        disposition,
        requested_stream,
        terminal_evidence,
    )
}
