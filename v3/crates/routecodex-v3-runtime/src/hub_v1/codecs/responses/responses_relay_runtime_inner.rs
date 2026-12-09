use super::relay_runtime_core::{
    execute_v3_relay_runtime_core_with_options, V3RelayExecutionOptions,
    V3RelayMaterializeSseFuture, V3RelayMaterializedResponseError,
    V3RelayMaterializedResponseInput, V3RelayMaterializedResponseOutput, V3RelayProtocolCodec,
    V3RelayRefillCarrier, V3RelaySseMode,
};
use super::relay_runtime_shared::{V3RelayCoreError, V3RelayProviderFailure};
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct V3ResponsesRelayRequestState {
    original_client_payload: Arc<Value>,
    provider_semantic_body: Arc<Value>,
    anthropic_response_projection_context: Option<V3AnthropicResponsesProjectionContext>,
    request_tool_thinking_turn_context: crate::V3ToolThinkingTurnContext,
    invocation_source: Option<V3HubInvocationSource>,
    strip_client_response_id: bool,
    allowed_execution_modes: Vec<String>,
}

pub(super) fn responses_failure_to_relay_failure(
    failure: V3ResponsesRelayProviderFailure,
) -> (
    V3RelayProviderFailure,
    Option<routecodex_v3_error::V3InternalErrorCode>,
) {
    let code = failure.response_processing_code;
    let relay = V3RelayProviderFailure {
        status: failure.status,
        provider_status: failure.provider_status,
        provider_body_read_failure: failure.provider_body_read_failure,
        client_response: json!({
            "error": {
                "code": failure.policy_error_type,
                "message": failure.policy_error_message,
                "provider_id": failure.provider_id,
            }
        }),
        source_stage: failure.source_stage,
        attempt_source: failure.attempt_source,
        terminal_projection: failure.terminal_projection,
        terminal_disposition: failure.terminal_disposition,
        error_operator_fault: failure.error_operator_fault,
        failed_attempt_evidence: failure.failed_attempt_evidence,
        error_type_fn: |body| {
            body.pointer("/error/code")
                .or_else(|| body.pointer("/error/type"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        },
        error_message_fn: |body| {
            body.pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("provider failure")
                .to_string()
        },
    };
    (relay, code)
}

fn relay_failure_to_responses_failure(
    failure: V3RelayProviderFailure,
    observability: Option<V3RuntimeObservability>,
    provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
) -> V3ResponsesRelayProviderFailure {
    let policy_error_type = (failure.error_type_fn)(&failure.client_response)
        .unwrap_or_else(|| "provider_failure".to_string());
    let policy_error_message = (failure.error_message_fn)(&failure.client_response);
    let provider_id = failure
        .client_response
        .pointer("/error/provider_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            observability
                .as_ref()
                .and_then(|obs| obs.provider_id.clone())
        })
        .unwrap_or_else(|| "none".to_string());
    let mut responses_failure = V3ResponsesRelayProviderFailure {
        status: failure.status,
        provider_status: failure.provider_status,
        provider_body_read_failure: failure.provider_body_read_failure,
        policy_error_type,
        policy_error_message,
        provider_id,
        source_stage: failure.source_stage,
        observability,
        terminal_projection: failure.terminal_projection,
        terminal_disposition: failure.terminal_disposition,
        error_operator_fault: failure.error_operator_fault,
        failed_attempt_evidence: failure.failed_attempt_evidence,
        matched_policy: None,
        response_processing_code: None,
        attempt_source: failure.attempt_source,
    };
    if !provider_failure_events.is_empty() {
        responses_failure = attach_v3_provider_failure_events_to_failure(
            responses_failure,
            &provider_failure_events,
        );
    }
    responses_failure
}

fn map_responses_relay_core_error(error: V3RelayCoreError) -> V3ResponsesRelayRuntimeError {
    match error {
        V3RelayCoreError::StaticRegistry(msg) => V3ResponsesRelayRuntimeError::StaticRegistry(msg),
        V3RelayCoreError::EndpointPath(msg) | V3RelayCoreError::Target(msg) => {
            V3ResponsesRelayRuntimeError::Target(msg)
        }
        V3RelayCoreError::Request(err) => V3ResponsesRelayRuntimeError::Request(err),
        V3RelayCoreError::ClientInboundCanonical(msg) => {
            V3ResponsesRelayRuntimeError::ClientInboundCanonical(msg)
        }
        V3RelayCoreError::ProviderWireEncoding(msg) => {
            V3ResponsesRelayRuntimeError::ProviderWireEncoding(msg)
        }
        V3RelayCoreError::ProviderHealth(msg) => V3ResponsesRelayRuntimeError::ProviderHealth(msg),
        V3RelayCoreError::ExecutionControl(msg) => {
            V3ResponsesRelayRuntimeError::ExecutionControl(msg)
        }
        V3RelayCoreError::ProviderResponseEventCodec(msg) => {
            V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(msg)
        }
        V3RelayCoreError::ResponseGovernance(err) => V3ResponsesRelayRuntimeError::Response(err),
        V3RelayCoreError::ExecutionControlResponse(msg) => {
            V3ResponsesRelayRuntimeError::ExecutionControlResponse(msg)
        }
    }
}

pub(crate) struct V3ResponsesRelayCodec;

impl V3RelayProtocolCodec for V3ResponsesRelayCodec {
    type Output = V3ResponsesRelayRuntimeOutput;
    type SseOutcome = ();
    type RequestState = V3ResponsesRelayRequestState;

    const ENTRY_PROTOCOL: V3HubEntryProtocol = V3HubEntryProtocol::Responses;
    const ENTRY_KIND: &'static str = "responses";
    const EXPECTED_PROVIDER_TYPE: Option<&'static str> = None;
    const SSE_MODE: V3RelaySseMode = V3RelaySseMode::MaterializedCanonical;

    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError> {
        provider_wire_protocol_for_selected_candidate(selected).map_err(V3RelayCoreError::Target)
    }

    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        _payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError> {
        Ok(responses_relay_request_hook_profile(manifest, server_id))
    }

    fn req_inbound_02(
        req01: V3HubReqInbound01ClientRaw,
    ) -> Result<V3HubReqInbound02Normalized, V3RelayCoreError> {
        build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01)
            .map_err(V3RelayCoreError::ClientInboundCanonical)
    }

    fn provider_http_failure(
        status: u16,
        body: &[u8],
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        let failure = super::responses_relay_failures::provider_http_failure(
            status,
            body,
            provider_id,
            None,
        );
        responses_failure_to_relay_failure(failure).0
    }

    fn request_compat_failure(
        _stage: &'static str,
        _error_type: &'static str,
        error: super::V3ProviderCompatError,
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        let failure = provider_request_relay_failure(
            V3ResponsesRelayRuntimeError::ProviderCompat(error),
            provider_id,
            None,
        )
        .unwrap_or_else(|err| {
            super::responses_relay_failures::provider_runtime_failure(
                V3ProviderError::Transport {
                    request_id: String::new(),
                    provider_id: provider_id.to_string(),
                    reason: err.to_string(),
                },
                provider_id,
                None,
            )
        });
        responses_failure_to_relay_failure(failure).0
    }

    fn model_from_endpoint_path(_endpoint_path: &str) -> Result<String, V3RelayCoreError> {
        Ok(String::new())
    }

    fn validate_client_payload(_payload: &Value) -> Result<(), V3RelayCoreError> {
        Ok(())
    }

    fn init_request_state(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        payload: &Value,
        original_client_payload: &Arc<Value>,
        invocation_source: V3HubInvocationSource,
        _options: &V3RelayExecutionOptions,
    ) -> Result<Self::RequestState, V3RelayCoreError> {
        let _local_tool_output_ids = find_responses_tool_output_ids(payload).map_err(|error| {
            match error {
                V3ResponsesRelayRuntimeError::ClientInboundCanonical(msg) => {
                    V3RelayCoreError::ClientInboundCanonical(msg)
                }
                other => V3RelayCoreError::Target(other.to_string()),
            }
        })?;
        let _relay_request_declares_tools = relay_request_declares_tools(payload);
        if payload
            .get("previous_response_id")
            .is_some_and(|value| !value.is_null())
        {
            return Err(V3RelayCoreError::ClientInboundCanonical(
                "Responses continuation is retired: previous_response_id is unsupported"
                    .to_string(),
            ));
        }
        Ok(V3ResponsesRelayRequestState {
            original_client_payload: Arc::clone(original_client_payload),
            provider_semantic_body: Arc::new(Value::Null),
            anthropic_response_projection_context: None,
            request_tool_thinking_turn_context: Default::default(),
            invocation_source: Some(invocation_source),
            strip_client_response_id:
                crate::shared_parts::v3_strip_client_response_id_enabled_for_server(
                    manifest, server_id,
                ),
            allowed_execution_modes: Vec::new(),
        })
    }

    fn prepare_request_state_after_govern(
        state: &mut Self::RequestState,
        request_outcome: &crate::hub_v1::V3HubRelayRequestOutcome,
        drop_ctx: &crate::projection_drop_log::V3ProjectionDropContext,
        allowed_execution_modes: &[String],
    ) -> Result<(), V3RelayCoreError> {
        let provider_semantic_body = Arc::clone(request_outcome.payload_arc());
        let anthropic_ctx =
            V3AnthropicResponsesProjectionContext::from_chat_canonical_request(
                &provider_semantic_body,
            )
            .map_err(|error| V3RelayCoreError::ProviderWireEncoding(error.to_string()))?
            .with_projection_drop_context(drop_ctx.clone());
        state.provider_semantic_body = provider_semantic_body;
        state.anthropic_response_projection_context = Some(anthropic_ctx);
        state.request_tool_thinking_turn_context =
            request_outcome.tool_thinking_turn_context().clone();
        state.allowed_execution_modes = allowed_execution_modes.to_vec();
        Ok(())
    }

    fn validate_and_augment_transport_request(
        _state: &Self::RequestState,
        provider_wire_protocol: V3HubProviderWireProtocol,
        transport_intent: V3HubTransportIntent,
        upstream_requires_sse: bool,
        client_identity_headers: &[(String, String)],
        request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
        provider_id: &str,
    ) -> Result<
        routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
        V3RelayProviderFailure,
    > {
        let request = if provider_wire_protocol == V3HubProviderWireProtocol::Responses {
            request.with_client_identity_headers(client_identity_headers)
        } else {
            request
        };
        let expected_intent = if upstream_requires_sse {
            V3HubTransportIntent::Sse
        } else {
            transport_intent
        };
        if let Err(error) = validate_v3_responses_relay_provider_request_transport_intent(
            expected_intent,
            request.stream_intent(),
        ) {
            let failure = provider_request_relay_failure(error, provider_id, None)
                .unwrap_or_else(|err| {
                    super::responses_relay_failures::provider_runtime_failure(
                        V3ProviderError::Transport {
                            request_id: String::new(),
                            provider_id: provider_id.to_string(),
                            reason: err.to_string(),
                        },
                        provider_id,
                        None,
                    )
                });
            return Err(responses_failure_to_relay_failure(failure).0);
        }
        Ok(request)
    }

    fn assemble_direct_handoff_output(
        state: &Self::RequestState,
        protocol_decision: crate::nodes::V3Execution11ProtocolDecision,
        retained_expanded: &routecodex_v3_target::V3Target09CandidateSetExpanded,
        failed_candidates: &crate::hub_v1::skeleton::unified_attempt::V3UnifiedAttemptSkeleton<
            crate::hub_v1::skeleton::unified_attempt::V3SelectedWireDialect,
        >,
        route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
        route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
        observability_accumulator: crate::runtime_timing::V3RuntimeObservabilityAccumulator,
        provider_send_attempts: usize,
        request_execution_control: crate::nodes::V3RequestExecutionControl,
        last_external_http: Option<routecodex_v3_error::V3ExternalHttpWitness>,
    ) -> Result<Self::Output, V3RelayCoreError> {
        let protocol_candidate_keys = match crate::kernel::protocol_candidate_keys_for_decision_mode(
            retained_expanded,
            "responses",
            &state.allowed_execution_modes,
            protocol_decision.mode,
        ) {
            Ok(keys) => keys,
            Err(Ok(source)) => {
                return Err(V3RelayCoreError::ExecutionControl(format!(
                    "{}: {}",
                    source.code, source.message
                )))
            }
            Err(Err(fault)) => {
                return Ok(provider_failure_output(
                    terminalize_v3_responses_relay_provider_failure(
                        V3ResponsesRelayProviderFailure::from(fault),
                        last_external_http,
                    ),
                    trace,
                    0,
                ));
            }
        };
        let mut handoff_trace = trace;
        handoff_trace.push("V3Target10ConcreteProviderSelected");
        handoff_trace.push("V3Execution11ProtocolDecision");
        Ok(V3ResponsesRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body: V3ResponsesRelayClientBody::Json(json!({})),
            node_trace: handoff_trace.clone(),
            error_chain: None,
            observability: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation: None,
            finalized_response: None,
            provider_snapshots: None,
            protocol_direct_handoff: Some(V3ResponsesProtocolDirectHandoff {
                request_payload: (*state.original_client_payload).clone(),
                plan: V3ResponsesProtocolExecutionPlan {
                    refill_prefix: Default::default(),
                    request_origin_kind: if state.invocation_source
                        == Some(V3HubInvocationSource::Refill)
                    {
                        crate::operation_runner::V3RequestOriginKind::InternalFollowup
                    } else {
                        crate::operation_runner::V3RequestOriginKind::ClientEntry
                    },
                    native_ingress: None,
                    decision: protocol_decision,
                    node_trace: handoff_trace.clone(),
                    expanded: retained_expanded.clone(),
                    protocol_candidate_keys,
                    request_local_excluded_candidates: (**failed_candidates).clone(),
                    request_local_busy_candidates: failed_candidates.busy_candidates.clone(),
                    _route_policy_pending: route_policy_pending.clone(),
                    _route_policy_scope: route_policy_scope.clone(),
                },
                route_policy_pending,
                route_policy_scope,
                node_trace: handoff_trace,
                provider_failure_events,
                observability_accumulator: observability_accumulator
                    .with_additional_attempts(provider_send_attempts),
                request_execution_control,
            }),
            request_execution_control: None,
        })
    }

    fn materialize_sse_stream<'a>(
        state: &'a Self::RequestState,
        provider_wire_protocol: V3HubProviderWireProtocol,
        stream: routecodex_v3_provider_responses::V3ProviderSseStream,
        stream_observation: &'a V3RuntimeStreamObservation,
        attempt_drop_context: crate::projection_drop_log::V3ProjectionDropContext,
        request_id: &'a str,
        provider_id: &'a str,
    ) -> V3RelayMaterializeSseFuture<'a> {
        let attempt_anthropic_ctx = state
            .anthropic_response_projection_context
            .clone()
            .expect("anthropic projection context prepared")
            .with_projection_drop_context(attempt_drop_context);
        Box::pin(async move {
            build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
                provider_wire_protocol,
                stream,
                stream_observation,
                &attempt_anthropic_ctx,
            )
            .await
            .map_err(|error| {
                provider_response_stream_relay_failure(error, request_id, provider_id, None)
                    .map(responses_failure_to_relay_failure)
                    .unwrap_or_else(|err| {
                        let failure = super::responses_relay_failures::provider_runtime_failure(
                            V3ProviderError::ResponseBody {
                                request_id: request_id.to_string(),
                                provider_id: provider_id.to_string(),
                                reason: err.to_string(),
                            },
                            provider_id,
                            None,
                        );
                        responses_failure_to_relay_failure(failure)
                    })
            })
        })
    }

    fn project_materialized_response(
        state: &Self::RequestState,
        input: V3RelayMaterializedResponseInput<'_>,
        trace: &mut Vec<&'static str>,
    ) -> Result<V3RelayMaterializedResponseOutput, V3RelayMaterializedResponseError> {
        let hook_provider_value = if input.is_json_body
            && input.provider_wire_protocol == V3HubProviderWireProtocol::Anthropic
        {
            let ctx = state
                .anthropic_response_projection_context
                .as_ref()
                .expect("anthropic projection context prepared");
            match project_v3_anthropic_message_as_responses_response_with_context(
                input.provider_value,
                ctx,
            ) {
                Ok(value) => value,
                Err(error) => {
                    let failure = provider_response_stream_relay_failure(
                        V3ResponsesRelayRuntimeError::ProviderResponseProjection(error.to_string()),
                        input.request_id,
                        input.provider_id,
                        None,
                    )
                    .map_err(|err| {
                        V3RelayMaterializedResponseError::Fatal(V3RelayCoreError::Target(
                            err.to_string(),
                        ))
                    })?;
                    let (relay_failure, code) = responses_failure_to_relay_failure(failure);
                    return Err(V3RelayMaterializedResponseError::Retryable(
                        relay_failure,
                        code,
                    ));
                }
            }
        } else {
            input.provider_value.clone()
        };
        let hook_provider_protocol =
            if input.provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
                V3HubProviderWireProtocol::Responses
            } else {
                input.provider_wire_protocol
            };
        if input.is_json_body
            && !crate::hub_v1::v3_provider_attempt_has_deliverable_business_content(
                hook_provider_protocol,
                &hook_provider_value,
            )
        {
            let failure = provider_response_stream_relay_failure(
                crate::hub_v1::empty_provider_attempt_failure(hook_provider_protocol),
                input.request_id,
                input.provider_id,
                None,
            )
            .map_err(|err| {
                V3RelayMaterializedResponseError::Fatal(V3RelayCoreError::Target(err.to_string()))
            })?;
            let (relay_failure, code) = responses_failure_to_relay_failure(failure);
            return Err(V3RelayMaterializedResponseError::Retryable(
                relay_failure,
                code,
            ));
        }
        let invocation_source = state
            .invocation_source
            .unwrap_or(V3HubInvocationSource::Client);
        let (mut finalized_provider_value, governed_facts) =
            match run_json_response_hooks_with_invocation_source(
                V3ResponsesRelayJsonResponseHookInput {
                    session_id: input.session_id,
                    request_id: input.request_id,
                    provider_value: &hook_provider_value,
                    provider_semantic_body: &state.provider_semantic_body,
                    manifest: input.manifest,
                    server_id: input.server_id,
                    provider_protocol: hook_provider_protocol,
                    source_provider_protocol: input.provider_wire_protocol,
                    namespace_registry: input.namespace_registry,
                    opencode_zen_tcm_bridge: input.opencode_zen_tcm_bridge,
                    restore_plan: input.restore_plan,
                    custom_tool_function_binding: input.custom_tool_function_binding,
                    provider_response_transport_intent: input.provider_response_transport_intent,
                    tool_thinking_enabled: input.tool_thinking_enabled,
                    tool_thinking_turn_context: &state.request_tool_thinking_turn_context,
                    compatibility_profile: input.compatibility_profile,
                    retain_response_cipher: input.retain_response_cipher,
                },
                invocation_source,
                trace,
            ) {
                Ok(value) => value,
                Err(error) if is_v3_responses_provider_response_failure(&error) => {
                    let failure = provider_response_hook_failure(error, input.provider_id, None);
                    let (relay_failure, code) = responses_failure_to_relay_failure(failure);
                    return Err(V3RelayMaterializedResponseError::Retryable(
                        relay_failure,
                        code,
                    ));
                }
                Err(V3ResponsesRelayRuntimeError::Response(err)) => {
                    return Err(V3RelayMaterializedResponseError::Fatal(
                        V3RelayCoreError::ResponseGovernance(err),
                    ));
                }
                Err(error) => {
                    return Err(V3RelayMaterializedResponseError::Fatal(
                        V3RelayCoreError::Target(error.to_string()),
                    ));
                }
            };
        materialize_v3_runtime_input_usage_estimate_from_request(
            &mut finalized_provider_value,
            state.provider_semantic_body.as_ref(),
        );
        let response_status = read_v3_runtime_response_status(&finalized_provider_value);
        let response_completed = response_status.as_deref() == Some("completed");
        let finish_reason = read_v3_runtime_finish_reason(&finalized_provider_value)
            .or_else(|| read_v3_runtime_finish_reason(input.provider_value))
            .or_else(|| {
                if input.is_json_body {
                    infer_v3_runtime_finish_reason_from_provider_event_json(
                        Some("response.completed"),
                        response_status.as_deref(),
                    )
                } else {
                    None
                }
            });
        let usage = extract_v3_runtime_usage_summary(&finalized_provider_value)
            .or_else(|| extract_v3_runtime_usage_summary(input.provider_value));
        Ok(V3RelayMaterializedResponseOutput {
            finalized_response: finalized_provider_value,
            governed_facts,
            response_completed,
            response_status,
            finish_reason,
            usage,
        })
    }

    fn assemble_materialized_output(
        state: &Self::RequestState,
        finalized_response: Value,
        client_transport_intent: V3HubTransportIntent,
        attempt_budget: crate::nodes::V3AttemptBudget,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        stream_observation: Option<V3RuntimeStreamObservation>,
        request_execution_control: crate::nodes::V3RequestExecutionControl,
    ) -> Result<Self::Output, V3RelayCoreError> {
        let client_body = project_v3_responses_relay_client_body(
            client_transport_intent,
            finalized_response.clone(),
            state.strip_client_response_id,
            attempt_budget,
        )
        .map_err(|error| match error {
            V3ResponsesRelayRuntimeError::ExecutionControlResponse(msg) => {
                V3RelayCoreError::ExecutionControlResponse(msg)
            }
            V3ResponsesRelayRuntimeError::Response(err) => {
                V3RelayCoreError::ResponseGovernance(err)
            }
            other => V3RelayCoreError::Target(other.to_string()),
        })?;
        Ok(V3ResponsesRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body,
            node_trace: trace,
            error_chain: None,
            observability: Some(observability),
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation,
            finalized_response: Some(finalized_response),
            provider_snapshots: None,
            protocol_direct_handoff: None,
            request_execution_control: Some(request_execution_control),
        })
    }

    fn project_json_response(
        _request_id: &str,
        _session_id: &str,
        _provider_value: Value,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _chat_request: &Value,
        _transport_intent: V3HubTransportIntent,
        _trace: &mut Vec<&'static str>,
        _compatibility_profile: Option<&str>,
        _retain_response_cipher: bool,
        _tool_thinking_enabled: bool,
        _expected_model_id: &str,
        _namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        _refill: &mut V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "Responses relay uses MaterializedCanonical projection".to_string(),
        ))
    }

    fn build_sse_outcome(
        _provider_health: &V3ProviderFailureRuntimeHealth,
        _failure_session_scope: &V3ProviderFailureSessionScope,
        _provider_id: String,
        _interface_id: String,
        _auth_alias: String,
        _model_id: String,
        _recorded: bool,
    ) -> Self::SseOutcome {
    }

    fn project_sse(
        _request_id: &str,
        _provider: routecodex_v3_provider_responses::V3ProviderSseStream,
        _provider_wire_protocol: V3HubProviderWireProtocol,
        _compatibility_profile: Option<String>,
        _retain_response_cipher: bool,
        _tool_thinking_enabled: bool,
        _stream_observation: V3RuntimeStreamObservation,
        _client_include_usage: bool,
        _outcome: Self::SseOutcome,
    ) -> Result<V3RelayProjectedSseStream, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "Responses relay uses MaterializedCanonical SSE".to_string(),
        ))
    }

    fn assemble_json_output(
        _client_response: Value,
        _trace: Vec<&'static str>,
        _observability: V3RuntimeObservability,
        _provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output {
        unreachable!("Responses relay uses assemble_materialized_output")
    }

    fn assemble_sse_output(
        _sse: V3RelayCommittedSseStream,
        _trace: Vec<&'static str>,
        _observability: V3RuntimeObservability,
        _stream_observation: V3RuntimeStreamObservation,
        _provider_snapshots: V3RelayProviderSnapshots,
    ) -> Self::Output {
        unreachable!("Responses relay uses assemble_materialized_output")
    }

    fn assemble_failure_output(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> Self::Output {
        Self::assemble_failure_output_with_context(
            failure,
            trace,
            provider_failure_events,
            None,
            None,
        )
    }

    fn assemble_failure_output_with_context(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
        observability: Option<V3RuntimeObservability>,
        stream_observation: Option<V3RuntimeStreamObservation>,
    ) -> Self::Output {
        let responses_failure =
            relay_failure_to_responses_failure(failure, observability, provider_failure_events);
        provider_failure_output_with_observation(responses_failure, trace, stream_observation)
    }
}

#[cfg(test)]
mod planning_timeout_tests {
    use super::*;
    use super::relay_runtime_core::map_relay_plan_stop_to_failure;
    use crate::operation_runner::plan_execution::{
        await_v3_plan_execution_with_deadline, tests::test_manifest, V3PlanExecutionStop,
    };
    use routecodex_v3_error::{V3ExternalHttpWitness, V3ProviderTerminalDisposition};

    #[tokio::test]
    async fn responses_relay_planning_timeout_keeps_the_source_and_terminates_without_a_prior_witness(
    ) {
        let manifest = test_manifest("test-provider");
        let mut control =
            crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
                .unwrap();
        let before = crate::operation_runner::err01_execution_count_for_test();
        let Err(V3PlanExecutionStop::Failed(source)) = await_v3_plan_execution_with_deadline(
            std::time::Instant::now(),
            std::future::pending::<Result<(), V3PlanExecutionStop>>(),
        )
        .await
        else {
            panic!("expired planning must return the original timeout");
        };
        let prior = V3ExternalHttpWitness::new(429, vec![], b"prior provider response".to_vec());
        let (failure, obs) = map_relay_plan_stop_to_failure::<V3ResponsesRelayCodec>(
            V3PlanExecutionStop::Failed(source.clone()),
            &mut control,
            Some(&prior),
            V3HubTransportIntent::Sse,
            1,
        )
        .expect("the Responses Relay adapter must consume the typed timeout");
        let output = V3ResponsesRelayCodec::assemble_failure_output_with_context(
            failure,
            Vec::new(),
            Vec::new(),
            obs,
            None,
        );
        assert_eq!(output.status, 598);
        assert_eq!(output.diagnostic_source, Some(source));
        assert_eq!(
            output.terminal_disposition,
            Some(V3ProviderTerminalDisposition::NoResponse)
        );
        assert_eq!(
            crate::operation_runner::err01_execution_count_for_test() - before,
            1,
            "the adapter must not raise the deadline failure again"
        );
    }
}

// Construct the large Relay state machine outside the caller's poll frame.
// The owner returns only the heap pointer to every caller, including dry-run.
#[inline(never)]
pub(crate) fn execute_v3_responses_relay_runtime_inner<'a, T: ResponsesTransport + 'a>(
    manifest: &'a V3Config05ManifestPublished,
    input: V3ResponsesRelayRuntimeInput,
    transport: &'a T,
    provider_health: V3ProviderFailureRuntimeHealth,
    _retry_policy: V3ResponsesRelayRetryPolicy,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<V3RuntimeRouteSelectionEventSink>,
    initial_selected_target: Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    initial_expanded: Option<routecodex_v3_target::V3Target09CandidateSetExpanded>,
    initial_request_local_excluded_candidates: BTreeMap<String, u8>,
    initial_relay_seeds: V3ResponsesRelayRuntimeSeeds,
) -> std::pin::Pin<
    Box<
        impl std::future::Future<
                Output = Result<V3ResponsesRelayRuntimeOutput, V3ResponsesRelayRuntimeError>,
            > + Send
            + 'a,
    >,
> {
    Box::pin(async move {
        let chat_process_refill = V3ResponsesRelayRefillSignal::default();
        execute_v3_responses_relay_runtime_inner_with_refill(
            manifest,
            input,
            transport,
            provider_health,
            _retry_policy,
            allow_exhaustion_rescue_probe,
            provider_failure_event_sink,
            route_selection_event_sink,
            initial_selected_target,
            initial_expanded,
            initial_request_local_excluded_candidates,
            initial_relay_seeds,
            V3HubInvocationSource::Client,
            chat_process_refill,
        )
        .await
    })
}

// Construct the large Relay state machine outside the caller's poll frame.
// The owner returns only the heap pointer to every caller, including dry-run.
#[inline(never)]
pub(crate) fn execute_v3_responses_relay_runtime_inner_with_refill<
    'a,
    T: ResponsesTransport + 'a,
>(
    manifest: &'a V3Config05ManifestPublished,
    input: V3ResponsesRelayRuntimeInput,
    transport: &'a T,
    provider_health: V3ProviderFailureRuntimeHealth,
    _retry_policy: V3ResponsesRelayRetryPolicy,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<V3RuntimeRouteSelectionEventSink>,
    initial_selected_target: Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    initial_expanded: Option<routecodex_v3_target::V3Target09CandidateSetExpanded>,
    initial_request_local_excluded_candidates: BTreeMap<String, u8>,
    initial_relay_seeds: V3ResponsesRelayRuntimeSeeds,
    invocation_source: V3HubInvocationSource,
    chat_process_refill: V3ResponsesRelayRefillSignal,
) -> std::pin::Pin<
    Box<
        impl std::future::Future<
                Output = Result<V3ResponsesRelayRuntimeOutput, V3ResponsesRelayRuntimeError>,
            > + Send
            + 'a,
    >,
> {
    Box::pin(async move {
        let request_execution_control = match initial_relay_seeds.request_execution_control {
            Some(control) => control,
            None => crate::nodes::V3RequestExecutionControl::from_manifest(
                manifest,
                &input.server_id,
            )
            .map_err(|error| V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string()))?,
        };
        let request_origin_kind = initial_relay_seeds.request_origin_kind.unwrap_or_else(|| {
            if invocation_source == V3HubInvocationSource::Refill {
                crate::operation_runner::V3RequestOriginKind::InternalFollowup
            } else {
                crate::operation_runner::V3RequestOriginKind::ClientEntry
            }
        });
        let mut refill = V3RelayRefillCarrier {
            request_origin_kind,
            restore_plan: None,
            active_keys: initial_relay_seeds.active_keys.clone(),
            request_execution_control,
            accumulated_items: Vec::new(),
            accumulated_usage: None,
            round: None,
        };
        let mut failure_events = Vec::new();
        let options = V3RelayExecutionOptions {
            initial_selected_target,
            initial_expanded,
            initial_request_local_excluded_candidates,
            initial_request_local_busy_candidates: initial_relay_seeds
                .request_local_busy_candidates,
            auxiliary_compaction: initial_relay_seeds.request_purpose
                == Some(crate::nodes::V3RequestPurpose::AuxiliaryCompaction),
            client_identity_headers: initial_relay_seeds.client_identity_headers,
            observability_accumulator: initial_relay_seeds.observability_accumulator,
            route_policy_pending: initial_relay_seeds.route_policy_pending,
            route_policy_scope: initial_relay_seeds.route_policy_scope,
            provider_failure_event_sink,
            route_selection_event_sink,
            allow_direct_handoff: true,
            invocation_source: Some(invocation_source),
            chat_process_refill: Some(chat_process_refill),
        };
        execute_v3_relay_runtime_core_with_options::<V3ResponsesRelayCodec, T>(
            manifest,
            &input.server_id,
            input.failure_session_scope,
            &input.request_id,
            "/v1/responses",
            V3HubExecutionMode::Relay,
            input.payload,
            transport,
            provider_health,
            Vec::new(),
            allow_exhaustion_rescue_probe,
            None,
            &mut failure_events,
            &mut refill,
            options,
        )
        .await
        .map_err(map_responses_relay_core_error)
    })
}

#[derive(Debug, Default)]
pub(crate) struct V3ResponsesRelayToolOutputIds {
    pub(crate) consumed_ids: Vec<String>,
}

pub(crate) fn find_responses_tool_output_ids(
    payload: &Value,
) -> Result<V3ResponsesRelayToolOutputIds, V3ResponsesRelayRuntimeError> {
    let mut ids = V3ResponsesRelayToolOutputIds::default();
    for item in payload
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if !matches!(
            item.get("type").and_then(Value::as_str),
            Some("function_call_output" | "custom_tool_call_output" | "tool_call_output")
        ) {
            continue;
        }
        let id = item
            .get("call_id")
            .or_else(|| item.get("tool_call_id"))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty());
        let Some(id) = id else {
            // 命名无配对输出（name+namespace，无 call_id）是合法客户端语义：
            // 它没有可消费的 call 身份，身份由 name/namespace 承载，下游 canonical
            // 保留该身份且不得伪造 call_id。只有既无 call_id 又无 name 才是畸形输入。
            if item
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|value| !value.trim().is_empty())
            {
                continue;
            }
            return Err(V3ResponsesRelayRuntimeError::ClientInboundCanonical(
                "Responses tool output requires call_id".to_string(),
            ));
        };
        if !ids.consumed_ids.iter().any(|existing| existing == id) {
            ids.consumed_ids.push(id.to_owned());
        }
    }
    Ok(ids)
}

/// A request that declares tools enters Relay Chat Process tool governance,
/// which may rewrite tool markup in the complete response. Such a request keeps
/// the whole-attempt client projection; only a tool-free request may commit its
/// first business frame at provider arrival time.
pub(crate) fn relay_request_declares_tools(payload: &Value) -> bool {
    fn declares_tools(value: &Value) -> bool {
        value
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|tools| !tools.is_empty())
    }
    // Top-level declarations.
    if ["tools", "additional_tools"].iter().any(|field| {
        payload
            .get(*field)
            .and_then(Value::as_array)
            .is_some_and(|tools| !tools.is_empty())
    }) {
        return true;
    }
    // A Responses client can also declare tools as an input item. Chat Process
    // rewrites the business carriers for every declared tool, so an item that
    // adds declarations keeps whole-attempt buffering too.
    payload
        .get("input")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
                kind.contains("tool") || declares_tools(item)
            })
        })
}
