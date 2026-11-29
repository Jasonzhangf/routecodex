use crate::endpoint_handlers::{
    prepend_v3_protocol_plan_trace_to_foundation_output, resolve_v3_dry_run_target_label,
};
use crate::*;
use axum::body::Body;
use axum::http::{HeaderMap, Response};
use serde_json::{json, Value};
use std::sync::Arc;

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

pub(crate) async fn execute_v3_responses_relay_provider_request_dry_run(
    manifest: &V3Config05ManifestPublished,
    debug: &V3DebugRuntime,
    mut fixture: V3DryRunFixture,
    failure_session_scope: V3ProviderFailureSessionScope,
    request_headers: &HeaderMap,
) -> V3FoundationRuntimeOutput {
    let client_identity_headers = responses_client_identity_headers(request_headers);
    let outcome = execute_v3_responses_relay_dry_run_orchestration_with_client_identity(
        manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: fixture.server_id.clone(),
            failure_session_scope,
            request_id: fixture.fixture_id.clone(),
            payload: std::mem::take(&mut fixture.request_payload),
        },
        client_identity_headers.clone(),
    )
    .await;
    match outcome {
        V3ResponsesRelayDryRunOutcome::Foundation(output) => output,
        V3ResponsesRelayDryRunOutcome::DirectHandoff(handoff) => {
            fixture.request_payload = handoff.request_payload;
            let mut output = execute_v3_responses_direct_dry_run_runtime_with_client_identity(
                fixture,
                manifest,
                debug,
                Some(&handoff.plan),
                client_identity_headers,
            )
            .await;
            prepend_v3_protocol_plan_trace_to_foundation_output(&mut output, &handoff.node_trace);
            output
        }
    }
}

#[inline(never)]
pub(crate) fn execute_v3_provider_request_dry_run_branch<'a>(
    state: &'a Arc<V3ListenerState>,
    entry_protocol: &'a str,
    execution_mode: V3EntryProtocolExecutionMode,
    method: String,
    path: String,
    request_headers: &'a HeaderMap,
    request_identity: &'a V3AllocatedRequestIdentity,
    request_id: String,
    payload: Value,
    provider_failure_session_scope: V3ProviderFailureSessionScope,
    trace_scope: &'a V3DebugTraceScope,
    snapshot_session_id: Option<&'a str>,
    request_console_project_path: Option<&'a str>,
    responses_protocol_plan: Option<&'a V3MetadataCenterExecutionPlan>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response<Body>> + Send + 'a>> {
    Box::pin(async move {
        if entry_protocol == "responses" && execution_mode == V3EntryProtocolExecutionMode::Direct {
            let fixture = V3DryRunFixture {
                fixture_id: request_id.clone(),
                server_id: state.server.id.clone(),
                method,
                path: path.clone(),
                request_payload: payload.clone(),
                response_payload: json!({
                    "object": "response",
                    "status": "completed",
                    "output_text": "routecodex provider-request dry-run stopped before provider send",
                    "output": [{"type":"output_text","text":"routecodex provider-request dry-run stopped before provider send"}]
                }),
            };
            let output = execute_v3_responses_direct_dry_run_runtime_with_client_identity(
                fixture,
                &state.manifest,
                &state.debug,
                responses_protocol_plan.map(std::ops::Deref::deref),
                responses_client_identity_headers(request_headers),
            )
            .await;
            let raw_input_items = payload
                .get("input")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            emit_v3_dry_run_console_lines(
                &build_v3_console_emission_context(
                    state,
                    entry_protocol,
                    &path,
                    request_identity,
                    request_headers,
                    &payload,
                ),
                &resolve_v3_dry_run_target_label(state),
                "provider-request-dry-run",
                raw_input_items,
                raw_input_items,
                output.status,
                output.node_trace.len(),
            );
            if v3_codex_sample_scope_allows(state, execution_mode) {
                if let Err(error) = persist_v3_codex_sample_payload(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    "request.json",
                    &payload,
                ) {
                    return foundation_output_response(project_v3_debug_failure(
                        "V3DebugProviderRequestCaptured",
                        V3DebugError::Sink(error),
                    ));
                }
                if let Err(error) = persist_v3_codex_sample_payload(
                    state,
                    entry_protocol,
                    &path,
                    &request_id,
                    "response.json",
                    &output.body,
                ) {
                    return foundation_output_response(project_v3_debug_failure(
                        "V3DebugProviderResponseCaptured",
                        V3DebugError::Sink(error),
                    ));
                }
            }
            if let Some(response) = record_v3_live_snapshot_projection(
                state,
                trace_scope,
                snapshot_session_id,
                output.status,
                &output.node_trace,
                "provider_request_dry_run",
            ) {
                return response;
            }
            if let Some(response) = capture_v3_foundation_runtime_response(
                state,
                trace_scope,
                entry_protocol,
                execution_mode,
                &path,
                &request_id,
                &output,
            ) {
                return response;
            }
            persist_v3_chat_failure_evidence_sources(
                state,
                entry_protocol,
                &path,
                &request_id,
                &[],
                output.diagnostic_source.as_ref(),
                output.diagnostic_cause.as_ref(),
            );
            return foundation_output_response(output);
        }
        if entry_protocol == "responses" && execution_mode == V3EntryProtocolExecutionMode::Relay {
            let output = execute_v3_responses_relay_provider_request_dry_run(
                &state.manifest,
                &state.debug,
                V3DryRunFixture {
                    fixture_id: request_id.clone(),
                    server_id: state.server.id.clone(),
                    method: method.clone(),
                    path: path.clone(),
                    request_payload: payload.clone(),
                    response_payload: json!({
                        "object": "response",
                        "status": "completed",
                        "output_text": "routecodex provider-request dry-run stopped before provider send",
                        "output": [{"type":"output_text","text":"routecodex provider-request dry-run stopped before provider send"}]
                    }),
                },
                provider_failure_session_scope,
                request_headers,
            )
            .await;
            let raw_input_items = payload
                .get("input")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            emit_v3_dry_run_console_lines(
                &build_v3_console_emission_context(
                    state,
                    entry_protocol,
                    &path,
                    request_identity,
                    request_headers,
                    &payload,
                ),
                &resolve_v3_dry_run_target_label(state),
                "provider-request-dry-run",
                raw_input_items,
                raw_input_items,
                output.status,
                output.node_trace.len(),
            );
            if let Some(response) = record_v3_live_snapshot_projection(
                state,
                trace_scope,
                snapshot_session_id,
                output.status,
                &output.node_trace,
                "provider_request_dry_run",
            ) {
                return response;
            }
            if let Some(response) = capture_v3_foundation_runtime_response(
                state,
                trace_scope,
                entry_protocol,
                execution_mode,
                &path,
                &request_id,
                &output,
            ) {
                return response;
            }
            persist_v3_chat_failure_evidence_sources(
                state,
                entry_protocol,
                &path,
                &request_id,
                &[],
                output.diagnostic_source.as_ref(),
                output.diagnostic_cause.as_ref(),
            );
            return foundation_output_response(output);
        }
        if entry_protocol == "anthropic" && execution_mode == V3EntryProtocolExecutionMode::Relay {
            let client_headers = match collect_anthropic_relay_client_headers(request_headers) {
                Ok(headers) => headers,
                Err(message) => {
                    return error_output_response_for_server_with_project_path(
                        &state.server,
                        &path,
                        &request_id,
                        project_http_input_error(V3HttpBoundaryErrorKind::MalformedJson, message),
                        request_console_project_path,
                    );
                }
            };
            let output = execute_v3_anthropic_relay_dry_run_runtime_with_client_headers(
                &state.manifest,
                V3AnthropicRelayRuntimeInput {
                    server_id: state.server.id.clone(),
                    failure_session_scope: provider_failure_session_scope,
                    request_id: request_id.clone(),
                    payload: payload.clone(),
                },
                client_headers,
            )
            .await;
            if let Some(response) = record_v3_live_snapshot_projection(
                state,
                trace_scope,
                snapshot_session_id,
                output.status,
                &output.node_trace,
                "provider_request_dry_run",
            ) {
                return response;
            }
            if let Some(response) = capture_v3_foundation_runtime_response(
                state,
                trace_scope,
                entry_protocol,
                execution_mode,
                &path,
                &request_id,
                &output,
            ) {
                return response;
            }
            persist_v3_chat_failure_evidence_sources(
                state,
                entry_protocol,
                &path,
                &request_id,
                &[],
                output.diagnostic_source.as_ref(),
                output.diagnostic_cause.as_ref(),
            );
            return foundation_output_response(output);
        }
        unreachable!("provider-request dry-run branch requires a supported protocol")
    })
}
