use super::relay_runtime_shared::bind_v3_selected_business_auth_kind;
use super::responses_relay_failures::V3_RELAY_TRANSPORT_HANG_REASON;
use super::*;
use crate::hub_v1::{plan_and_govern_relay_request, V3RelayRequestPlanningError};
use crate::operation_runner::plan_execution::{
    prepare_attempt_planning, V3PlanExecutionModePolicy, V3PlanExecutionStop,
    V3PlanExecutionTargetSource, PLANNING_RESIDENCE_DEADLINE_EXCEEDED,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn map_responses_plan_stop_to_failure(
    stop: V3PlanExecutionStop,
    request_execution_control: &mut crate::execution_control::V3RequestExecutionControl,
    client_response_transport_intent: V3HubTransportIntent,
    attempts: usize,
    last_external_http: Option<&routecodex_v3_error::V3ExternalHttpWitness>,
    provider_failure_events: &[V3RuntimeProviderFailureObservation],
) -> Result<V3ResponsesRelayProviderFailure, V3ResponsesRelayRuntimeError> {
    match stop {
        V3PlanExecutionStop::Failed(source)
            if source.code == PLANNING_RESIDENCE_DEADLINE_EXCEEDED =>
        {
            let failure = V3ResponsesRelayProviderFailure {
                attempt_source: None,
                status: 598,
                provider_status: None,
                provider_body_read_failure: None,
                policy_error_type: source.code.clone(),
                policy_error_message: source.message.clone(),
                provider_id: "none".to_string(),
                source_stage: source.source_stage,
                observability: Some(V3RuntimeObservability {
                    entry_protocol: "responses".to_string(),
                    execution_mode: "relay".to_string(),
                    transport: v3_transport_intent_label(client_response_transport_intent)
                        .to_string(),
                    attempts: Some(attempts),
                    provider_failure_events: provider_failure_events.to_vec(),
                    ..V3RuntimeObservability::default()
                }),
                terminal_projection: None,
                terminal_disposition: None,
                error_operator_fault: None,
                failed_attempt_evidence: None,
                matched_policy: None,
                response_processing_code: None,
            };
            // This local planning failure has no HTTP witness of its own.
            Ok(
                super::responses_relay_failures::terminalize_v3_responses_relay_provider_failure_with_source(
                    failure, Some(source), None,
                ),
            )
        }
        V3PlanExecutionStop::Failed(source) => Err(V3ResponsesRelayRuntimeError::Target(format!(
            "{}: {}",
            source.code, source.message
        ))),
        V3PlanExecutionStop::OperatorFault(fault) => {
            Ok(terminalize_v3_responses_relay_provider_failure(
                V3ResponsesRelayProviderFailure::from(fault),
                last_external_http.cloned(),
            ))
        }
        V3PlanExecutionStop::Exhausted {
            exhaustion, source, ..
        } => {
            let (_, source, witness) =
                request_execution_control.take_failure_for_exhaustion(source);
            let failure = V3ResponsesRelayProviderFailure {
                attempt_source: None,
                status: 502,
                provider_status: None,
                provider_body_read_failure: None,
                policy_error_type: "selected_target_exhausted".to_string(),
                policy_error_message: format!(
                    "selected target exhausted after {:?}",
                    exhaustion.attempted_candidates
                ),
                provider_id: "none".to_string(),
                source_stage: "V3Target10ConcreteProviderSelected",
                observability: Some(build_v3_responses_relay_exhaustion_observability(
                    &exhaustion,
                    client_response_transport_intent,
                    attempts,
                )),
                terminal_projection: None,
                terminal_disposition: None,
                error_operator_fault: None,
                failed_attempt_evidence: None,
                matched_policy: None,
                response_processing_code: None,
            };
            let terminal = super::responses_relay_failures::terminalize_v3_responses_relay_provider_failure_with_source(
                failure, source, witness,
            );
            Ok(if provider_failure_events.is_empty() {
                terminal
            } else {
                attach_v3_provider_failure_events_to_failure(terminal, provider_failure_events)
            })
        }
    }
}

fn build_v3_responses_relay_exhaustion_observability(
    exhaustion: &routecodex_v3_target::V3TargetExhaustion,
    transport_intent: V3HubTransportIntent,
    attempts: usize,
) -> V3RuntimeObservability {
    V3RuntimeObservability {
        entry_protocol: "responses".to_string(),
        execution_mode: "relay".to_string(),
        transport: v3_transport_intent_label(transport_intent).to_string(),
        routing_group_id: Some(exhaustion.route.routing_group_id.clone()),
        route_classification_reason: Some(exhaustion.route.route_classification_reason.clone()),
        pool_id: Some(exhaustion.route.pool_id.clone()),
        response_status: Some("error".to_string()),
        attempts: Some(attempts),
        unavailable_candidates: exhaustion.attempted_candidates.clone(),
        ..V3RuntimeObservability::default()
    }
}

#[cfg(test)]
mod planning_timeout_tests {
    use super::*;
    use crate::operation_runner::plan_execution::{
        await_v3_plan_execution_with_deadline, tests::test_manifest,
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
        let failure = map_responses_plan_stop_to_failure(
            V3PlanExecutionStop::Failed(source.clone()),
            &mut control,
            V3HubTransportIntent::Sse,
            1,
            Some(&prior),
            &[],
        )
        .expect("the Responses Relay adapter must consume the typed timeout");
        let output = provider_failure_output(failure, Vec::new(), 0);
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
        // Responses Relay 的唯一执行路径是共享骨架；本入口只把入口事实原样
        // 交给骨架，不重建任何状态：listener 交付的 active key 选择必须随
        // health 句柄继续生效，Direct→Relay 已捕获的路由与已排除候选也继续
        // 沿用，否则同一请求会在 Relay 侧重开一份额度并重发已失败的 provider。
        let _ = (_retry_policy, allow_exhaustion_rescue_probe);
        super::responses_relay_runtime::execute_v3_responses_relay_runtime_with_transport_health_override(
            manifest,
            input,
            Some(transport),
            &V3ResponsesRelayProviderHealthHandle::from_runtime_health(provider_health)
                .with_active_keys(initial_relay_seeds.active_keys.clone()),
            V3ResponsesRelayProviderSnapshotCapture::new(false, false),
            provider_failure_event_sink,
            route_selection_event_sink,
            initial_selected_target,
            initial_expanded,
            initial_request_local_excluded_candidates,
            initial_relay_seeds,
            false,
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
        chat_process_refill.clear();
        let active_keys = initial_relay_seeds.active_keys.clone();
        let auxiliary_compaction = initial_relay_seeds.request_purpose
            == Some(crate::nodes::V3RequestPurpose::AuxiliaryCompaction);
        let client_identity_headers = initial_relay_seeds.client_identity_headers.clone();
        let observability_accumulator = initial_relay_seeds
            .observability_accumulator
            .unwrap_or_else(V3RuntimeObservabilityAccumulator::start);
        let mut route_policy_pending = initial_relay_seeds.route_policy_pending;
        let route_policy_scope = initial_relay_seeds.route_policy_scope;
        let runtime_timing = observability_accumulator.timing();
        macro_rules! commit_route_policy_if_present {
            () => {{
                if let Some(pending) = route_policy_pending.as_ref() {
                    if let Err(error) = pending.commit::<String>() {
                        eprintln!(
                            "[route-policy] non-fatal commit warning req={}: {error}",
                            input.request_id
                        );
                    }
                }
            }};
        }
        compile_v3_hub_v1_static_registry()
            .map_err(|error| V3ResponsesRelayRuntimeError::StaticRegistry(error.to_string()))?;
        let mut trace = Vec::with_capacity(17);
        let client_response_transport_intent =
            v3_responses_relay_transport_intent_from_stream_field(&input.payload);
        let provider_request_transport_intent = client_response_transport_intent;
        let local_tool_output_ids = find_responses_tool_output_ids(&input.payload)?;
        // A request that declares tools enters Relay Chat Process tool
        // governance, which may rewrite tool markup in the complete response.
        // Such a request keeps the whole-attempt client projection.
        let _relay_request_declares_tools = relay_request_declares_tools(&input.payload);
        if input
            .payload
            .get("previous_response_id")
            .is_some_and(|value| !value.is_null())
        {
            return Err(V3ResponsesRelayRuntimeError::ClientInboundCanonical(
                "Responses continuation is retired: previous_response_id is unsupported"
                    .to_string(),
            ));
        }
        let source_estimated_turns = initial_expanded
            .is_none()
            .then(|| crate::nodes::estimate_history_turns(&input.payload, "responses"));
        let req01 = build_v3_hub_req_inbound_01_client_raw(
            input.payload,
            V3HubEntryProtocol::Responses,
            invocation_source,
            client_response_transport_intent,
        );
        trace.push("V3HubReqInbound01ClientRaw");
        // stage-3 丢弃上下文与 Direct 回退共用客户端原始 `/v1/responses` payload
        // 的 Arc 句柄（ReqInbound02 会用 Chat canonical 覆盖 `req01.payload`，
        // 而 Direct 回退不得再经 Chat -> Responses 往返投影）。
        let original_client_payload = std::sync::Arc::clone(&req01.payload.0);
        let projection_drop_context = crate::projection_drop_log::V3ProjectionDropContext::new(
            input.request_id.clone(),
            manifest
                .servers
                .get(&input.server_id)
                .map(|server| server.port.to_string())
                .unwrap_or_default(),
            manifest.debug.projection_drop_log_file.clone(),
            std::sync::Arc::clone(&original_client_payload),
        );
        let request_hook_profile = responses_relay_request_hook_profile(manifest, &input.server_id);
        let deterministic_sample = v3_relay_provider_target_selection_sample(&input.request_id);
        let resolve_mode = match initial_expanded.as_ref() {
            Some(expanded) => {
                crate::operation_runner::V3ResolveTargetExecutionMode::CapturedHandoff {
                    opaque_hit: expanded.route.clone(),
                    route_policy_pending: route_policy_pending.clone(),
                    route_policy_scope: route_policy_scope.clone(),
                }
            }
            None => crate::operation_runner::V3ResolveTargetExecutionMode::RelayFresh {
                manifest: std::sync::Arc::new(manifest.clone()),
                server_id: input.server_id.clone(),
                entry_kind: "responses".to_string(),
                endpoint_path: "/v1/responses".to_string(),
                requested_model: None,
                source_estimated_turns,
                is_compaction: auxiliary_compaction,
                deterministic_sample,
            },
        };
        let image_history = initial_relay_seeds
            .request_execution_control
            .as_ref()
            .and_then(|control| control.image_history.clone());
        use crate::operation_runner::{V3RelayRequestIngressError, V3ResolveTargetOperatorError};
        let (req02, resolved_target) = match crate::operation_runner::run_v3_relay_request_ingress(
            req01,
            build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01,
            resolve_mode,
            move |payload| {
                crate::image_history::has_unprojected_history_images(
                    payload,
                    image_history.as_ref(),
                )
            },
            &mut trace,
        ) {
            Ok(ingress) => ingress,
            Err(V3RelayRequestIngressError::Normalize(error)) => {
                return Err(V3ResponsesRelayRuntimeError::ClientInboundCanonical(error));
            }
            Err(V3RelayRequestIngressError::Runner(error)) => {
                return Err(V3ResponsesRelayRuntimeError::StaticRegistry(
                    error.to_string(),
                ));
            }
            Err(V3RelayRequestIngressError::Resolve(V3ResolveTargetOperatorError::Typed(
                source,
            ))) => {
                return Err(V3ResponsesRelayRuntimeError::Target(format!(
                    "{}: {}",
                    source.code, source.message
                )));
            }
            Err(V3RelayRequestIngressError::Resolve(
                V3ResolveTargetOperatorError::OperatorFault(fault),
            )) => {
                return Ok(provider_failure_output(
                    V3ResponsesRelayProviderFailure::from(fault),
                    trace,
                    0,
                ));
            }
        };
        route_policy_pending = resolved_target.route_policy_pending;
        let target_source = match initial_expanded.clone() {
            Some(expanded) => V3PlanExecutionTargetSource::Expanded(expanded),
            None => V3PlanExecutionTargetSource::OpaqueHit(resolved_target.opaque_hit),
        };
        let mut failed_candidates =
            crate::hub_v1::skeleton::unified_attempt::V3UnifiedAttemptSkeleton::<
                crate::hub_v1::skeleton::unified_attempt::V3SelectedWireDialect,
            >::new(
                initial_request_local_excluded_candidates,
                initial_relay_seeds.request_local_busy_candidates,
            );
        let mut retry_selected: Option<routecodex_v3_target::V3Target10ConcreteProviderSelected> =
            None;
        let mut initial_selected_target = initial_selected_target;
        macro_rules! handle_error_before_resp03 {
            ($expr:expr) => {
                match $expr {
                    Ok(value) => value,
                    Err(error) => {
                        return Err(error.into());
                    }
                }
            };
        }
        let mut request_execution_control = match initial_relay_seeds.request_execution_control {
            Some(control) => control,
            None => {
                crate::nodes::V3RequestExecutionControl::from_manifest(manifest, &input.server_id)
                    .map_err(|error| {
                    V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string())
                })?
            }
        };
        let compact_generation = if auxiliary_compaction {
            request_execution_control.retain_compaction_generation(
                provider_health.compaction_turn_limit_generation(&input.failure_session_scope),
            )
        } else {
            None
        };
        failed_candidates.extend(
            request_execution_control
                .take_refill_excluded_candidates()
                .map_err(|error| {
                    V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string())
                })?,
        );
        let allowed_execution_modes = handle_error_before_resp03!(
            allowed_execution_modes_for_relay_server(manifest, &input.server_id,)
        );
        let plan = prepare_attempt_planning(
            manifest,
            target_source,
            &input.failure_session_scope,
            &provider_health,
            active_keys.clone(),
            &failed_candidates,
            v3_relay_provider_policy_now_epoch_ms()
                .map_err(V3ResponsesRelayRuntimeError::Target)?,
            deterministic_sample,
            retry_selected
                .take()
                .or_else(|| initial_selected_target.take())
                .map(crate::operation_runner::plan_execution::V3PreferredSelection::Fresh),
            V3PlanExecutionModePolicy::DirectEntry {
                entry_protocol: V3HubEntryProtocol::Responses,
                allowed_modes: allowed_execution_modes.clone(),
            },
            transport.is_offline(),
        );
        let image_history = request_execution_control.image_history.clone();
        let (initial_plan, request_outcome) =
            match crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
                request_execution_control
                    .attempt_budget()
                    .residence_deadline(),
                async move {
                    plan_and_govern_relay_request(req02, request_hook_profile, image_history, plan)
                },
            )
            .await
            {
                Ok(plan) => plan,
                Err(V3RelayRequestPlanningError::Govern(error)) => return Err(error.into()),
                Err(V3RelayRequestPlanningError::Plan(stop)) => {
                    let failure = map_responses_plan_stop_to_failure(
                        stop,
                        &mut request_execution_control,
                        client_response_transport_intent,
                        observability_accumulator.attempts(),
                        None,
                        &[],
                    )?;
                    return Ok(provider_failure_output(failure, trace, 0));
                }
            };
        let initial_execution_mode = initial_plan.execution_mode;
        let retained_expanded = initial_plan.expanded;
        failed_candidates.apply_plan_exclusions(initial_plan.request_local_excluded_candidates);
        let mut initial_selected = Some((initial_plan.selected, initial_plan.protocol_decision));
        trace.push("V3HubReqChatProcess04Governed");
        let provider_semantic_body = std::sync::Arc::clone(request_outcome.payload_arc());
        let anthropic_response_projection_context =
            V3AnthropicResponsesProjectionContext::from_chat_canonical_request(
                &provider_semantic_body,
            )
            .map_err(|error| V3ResponsesRelayRuntimeError::ProviderWireEncoding(error.to_string()))?
            .with_projection_drop_context(projection_drop_context.clone());
        let request_tool_thinking_enabled = request_outcome.tool_thinking_enabled();
        let request_tool_thinking_turn_context =
            request_outcome.tool_thinking_turn_context().clone();
        let req04 = request_outcome.into_governed();
        let mut req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
            req04,
            initial_execution_mode,
        );
        trace.push("V3HubReqExecution05Planned");
        let mut last_external_http = None;
        let mut active_episode = None::<routecodex_v3_target::V3ActiveKeyEpisode>;
        let mut active_attempt_dispatched;
        let mut provider_failure_events = Vec::<V3RuntimeProviderFailureObservation>::new();
        let attempt_budget = request_execution_control.attempt_budget();
        let mut provider_send_attempts = attempt_budget.transport_attempts();
        let provider_failure_health = provider_health.clone();
        let failure_context = V3RelayProviderFailurePolicyContext {
            recovery_control: Some(&request_execution_control),
            manifest,
            captured_target_09: Some(&retained_expanded),
            failure_session_scope: input.failure_session_scope.clone(),
            provider_health: &provider_failure_health,
            deterministic_sample,
        };
        loop {
            let (selected, protocol_decision) = if let Some((selected, protocol_decision)) =
                initial_selected.take()
            {
                (selected, protocol_decision)
            } else {
                let preferred_selected = retry_selected.take().map(|s| {
                    crate::operation_runner::plan_execution::V3PreferredSelection::pending(
                        s,
                        active_episode.as_ref(),
                    )
                });
                match crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
                    attempt_budget.residence_deadline(),
                    crate::operation_runner::plan_execution::run_v3_plan_execution_operator_with_probes_active_keys(
                        attempt_budget.clone(),
                    std::sync::Arc::unwrap_or_clone(std::mem::take(&mut req05.previous.previous.previous.payload.0)),
                    manifest,
                    V3PlanExecutionTargetSource::Expanded(retained_expanded.clone()),
                    &input.failure_session_scope,
                    &provider_health,
                        active_keys.clone(),
                    &failed_candidates,
                    &failed_candidates.busy_candidates,
                    v3_relay_provider_policy_now_epoch_ms()
                        .map_err(V3ResponsesRelayRuntimeError::Target)?,
                    deterministic_sample,
                    allow_exhaustion_rescue_probe,
                    preferred_selected,
                    V3PlanExecutionModePolicy::DirectEntry {
                        entry_protocol: V3HubEntryProtocol::Responses,
                        allowed_modes: allowed_execution_modes.clone(),
                    },
                    transport.is_offline(),
                ))
                .await
                {
                    Ok((execution_planned_request, plan)) => {
                        req05.previous.previous.previous.payload.0 =
                            std::sync::Arc::new(execution_planned_request);
                        failed_candidates.apply_plan_exclusions(plan.request_local_excluded_candidates);
                        (plan.selected, plan.protocol_decision)
                    }
                    Err(stop) => {
                        let failure = map_responses_plan_stop_to_failure(
                            stop,
                            &mut request_execution_control,
                            client_response_transport_intent,
                            attempt_budget.transport_attempts(),
                            last_external_http.as_ref(),
                            &provider_failure_events,
                        )?;
                        return Ok(provider_failure_output(failure, trace, 0));
                    }
                }
            };
            if active_episode.as_ref().map(|episode| &episode.selection)
                != selected.active_selection.as_ref()
            {
                active_episode = selected
                    .active_selection
                    .clone()
                    .map(routecodex_v3_target::V3ActiveKeyEpisode::new);
            }
            if !matches!(
                failed_candidates
                    .prepare_candidate(
                        &selected,
                        &provider_health,
                        v3_relay_provider_policy_now_epoch_ms()
                            .map_err(V3ResponsesRelayRuntimeError::Target)?,
                        attempt_budget.residence_deadline(),
                        None,
                    )
                    .await,
                crate::provider_failure_runtime_policy::V3RetryBackoffOutcome::Ready
            ) {
                let (_, deadline_source) =
                    crate::operation_runner::run_v3_err01_source_raised_operator(
                        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
                        "V3AttemptBudget",
                        "residence_deadline_exceeded",
                        "residence deadline exceeded during retry backoff",
                        crate::operation_runner::V3Err01SourceInput::Plain,
                    )
                    .map_err(|error| V3ResponsesRelayRuntimeError::Target(error.to_string()))?;
                let failure = map_responses_plan_stop_to_failure(
                    V3PlanExecutionStop::Failed(deadline_source),
                    &mut request_execution_control,
                    client_response_transport_intent,
                    attempt_budget.transport_attempts(),
                    last_external_http.as_ref(),
                    &provider_failure_events,
                )?;
                return Ok(provider_failure_output(failure, trace, 0));
            }
            active_attempt_dispatched = false;
            if matches!(
                protocol_decision.mode,
                crate::nodes::V3Execution11ProtocolDecisionMode::SameProtocolDirect
            ) {
                let protocol_candidate_keys =
                    match crate::kernel::protocol_candidate_keys_for_decision_mode(
                        &retained_expanded,
                        "responses",
                        &allowed_execution_modes,
                        protocol_decision.mode,
                    ) {
                        Ok(keys) => keys,
                        Err(Ok(source)) => {
                            return Err(V3ResponsesRelayRuntimeError::ExecutionControl(format!(
                                "{}: {}",
                                source.code, source.message
                            )))
                        }
                        Err(Err(fault)) => {
                            return Ok(provider_failure_output(
                                terminalize_v3_responses_relay_provider_failure(
                                    V3ResponsesRelayProviderFailure::from(fault),
                                    last_external_http.clone(),
                                ),
                                trace,
                                0,
                            ));
                        }
                    };
                let mut handoff_trace = trace.clone();
                handoff_trace.push("V3Target10ConcreteProviderSelected");
                handoff_trace.push("V3Execution11ProtocolDecision");
                return Ok(V3ResponsesRelayRuntimeOutput {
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
                        request_payload: (*original_client_payload).clone(),
                        refill_request: None,
                        plan: V3ResponsesProtocolExecutionPlan {
                            refill_prefix: Default::default(),
                            request_origin_kind: if invocation_source
                                == V3HubInvocationSource::Refill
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
                            request_local_excluded_candidates: failed_candidates.clone(),
                            request_local_busy_candidates: failed_candidates
                                .busy_candidates
                                .clone(),
                            _route_policy_pending: route_policy_pending.clone(),
                            _route_policy_scope: route_policy_scope.clone(),
                        },
                        route_policy_pending: route_policy_pending.clone(),
                        route_policy_scope: route_policy_scope.clone(),
                        node_trace: handoff_trace,
                        provider_failure_events,
                        observability_accumulator: observability_accumulator
                            .with_additional_attempts(provider_send_attempts),
                        request_execution_control,
                    }),
                    request_execution_control: None,
                });
            }
            let selected_target_provider_id = selected.candidate.provider_id.clone();
            let provider_wire_protocol = handle_error_before_resp03!(
                provider_wire_protocol_for_selected_candidate(&selected.candidate)
            );
            let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
                req05.clone(),
                V3HubTargetResolution::Routed,
                selected.candidate.clone(),
            );
            let mut selected_observability = build_v3_relay_observability_from_selected(
                &selected,
                client_response_transport_intent,
            );
            selected_observability.attempts = Some(
                observability_accumulator
                    .attempts()
                    .saturating_add(provider_send_attempts)
                    .saturating_add(provider_failure_events.len())
                    .saturating_add(1),
            );
            selected_observability.provider_failure_events = provider_failure_events.clone();
            if let Some(sink) = route_selection_event_sink.as_ref() {
                sink(&selected_observability);
            }
            macro_rules! handle_provider_request_failure {
                ($error:expr) => {{
                    let failure = provider_request_relay_failure(
                        $error,
                        &selected_target_provider_id,
                        Some(selected_observability.clone()),
                    )?;
                    let terminal_failure = handle_error_before_resp03!(
                        handle_v3_responses_relay_provider_failure(
                            &failure_context,
                            selected,
                            failure,
                            &mut V3ResponsesRelayProviderRetryState {
                                failed_candidates: &mut failed_candidates,
                                retry_selected: &mut retry_selected,
                                provider_failure_events: &mut provider_failure_events,
                                provider_failure_event_sink: provider_failure_event_sink.as_ref(),
                                selected_observability: &selected_observability,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                                active_keys: active_keys.as_deref(),
                                active_episode: active_episode.as_mut(),
                                active_attempt_dispatched,
                            },
                        )
                        .await
                    );
                    if let Some(failure) = terminal_failure {
                        return Ok(provider_failure_output(failure, trace, 0));
                    }
                    continue;
                }};
            }
            trace.push("V3HubReqTarget06Resolved");
            let outbound_graph =
                match super::relay_runtime_core::run_v3_relay_request_outbound_graph(
                    req06,
                    manifest,
                    provider_wire_protocol,
                    provider_request_transport_intent,
                    &input.request_id,
                    &projection_drop_context,
                    None,
                    Vec::new(),
                    &mut trace,
                ) {
                    Ok(out) => out,
                    Err(super::relay_runtime_core::V3RelayRequestGraphError::Projection(error))
                    | Err(super::relay_runtime_core::V3RelayRequestGraphError::Compat(error)) => {
                        handle_provider_request_failure!(
                            V3ResponsesRelayRuntimeError::ProviderCompat(error)
                        );
                    }
                    Err(super::relay_runtime_core::V3RelayRequestGraphError::Wire(error)) => {
                        let mapped = match error {
                            V3ProviderReqOutbound08Error::Provider(provider) => {
                                V3ResponsesRelayRuntimeError::Provider(provider)
                            }
                            other => V3ResponsesRelayRuntimeError::Target(other.to_string()),
                        };
                        handle_provider_request_failure!(mapped);
                    }
                    Err(super::relay_runtime_core::V3RelayRequestGraphError::Transport(error)) => {
                        handle_provider_request_failure!(V3ResponsesRelayRuntimeError::Target(
                            error
                        ));
                    }
                    Err(super::relay_runtime_core::V3RelayRequestGraphError::Target(error)) => {
                        return Err(V3ResponsesRelayRuntimeError::Target(error));
                    }
                };
            let upstream_requires_sse = outbound_graph.upstream_requires_sse;
            let restore_plan = outbound_graph.restore_plan;
            let opencode_zen_tcm_bridge = outbound_graph.opencode_zen_tcm_bridge;
            let custom_tool_function_binding = outbound_graph.custom_tool_function_binding;
            let namespace_registry = outbound_graph.namespace_registry;
            let transport_request = outbound_graph.transport_request;
            let transport_request = match bind_v3_selected_business_auth_kind(
                manifest,
                &selected.candidate,
                provider_wire_protocol,
                transport_request,
            ) {
                Ok(transport_request) => transport_request,
                Err(error) => {
                    handle_provider_request_failure!(V3ResponsesRelayRuntimeError::Target(error));
                }
            };
            let transport_request =
                if provider_wire_protocol == V3HubProviderWireProtocol::Responses {
                    transport_request.with_client_identity_headers(&client_identity_headers)
                } else {
                    transport_request
                };
            // 声明契约可以强制 provider transport intent 为 SSE。守卫保留并改为对照该
            // 期望值，这样契约被破坏时仍在本地点出，而不是静默放行。
            let expected_provider_request_transport_intent = if upstream_requires_sse {
                V3HubTransportIntent::Sse
            } else {
                provider_request_transport_intent
            };
            if let Err(error) = validate_v3_responses_relay_provider_request_transport_intent(
                expected_provider_request_transport_intent,
                transport_request.stream_intent(),
            ) {
                handle_provider_request_failure!(error);
            }
            trace.push("V3ProviderReqOutbound09TransportRequest");
            let provider_request_snapshot =
                crate::attempt_recovery::ProviderRequestEvidence::retain(&transport_request);
            let attempt_images = request_execution_control
                .image_history
                .as_ref()
                .map(|history| {
                    history.capture_attempt(transport_request.body(), provider_wire_protocol)
                });
            if selected.route.estimated_history_turns.is_some()
                && provider_health.provider_blocked_until_compact(
                    &failure_context.failure_session_scope,
                    &selected_target_provider_id,
                )
            {
                failed_candidates.exclude_candidate(
                    &selected,
                    routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
                );
                continue;
            }
            if !crate::provider_failure_runtime_policy::prepare_selected_dispatch(
                &selected,
                Some(&retained_expanded),
                active_keys.as_deref(),
                active_episode.as_mut(),
                &request_execution_control,
                &provider_health,
                &input.failure_session_scope,
                &mut failed_candidates,
                v3_relay_provider_policy_now_epoch_ms()
                    .map_err(V3ResponsesRelayRuntimeError::Target)?,
                transport.is_offline(),
            )
            .map_err(V3ResponsesRelayRuntimeError::Target)?
            {
                continue;
            }
            runtime_timing.start_external_nonfatal(&input.request_id, "responses_relay");
            use crate::provider_failure_runtime_policy::account_rotation;
            let (transport_request, rotation_started) = account_rotation::bind_dispatch(
                transport_request,
                &selected,
                active_keys.as_ref(),
                &request_execution_control,
            );
            let mut transport_result = match tokio::time::timeout(
                v3_relay_transport_send_timeout(
                    manifest,
                    &selected_target_provider_id,
                    transport_request.stream_intent(),
                ),
                crate::attempt_recovery::send_with_recovery(
                    transport,
                    transport_request,
                    manifest,
                    &selected.candidate,
                    &provider_health,
                    &input.failure_session_scope,
                    &request_execution_control,
                ),
            )
            .await
            {
                Err(_) => Err(V3ProviderError::Transport {
                    request_id: input.request_id.clone(),
                    provider_id: selected_target_provider_id.clone(),
                    reason: V3_RELAY_TRANSPORT_HANG_REASON.to_string(),
                }),
                Ok(result) => result,
            };
            if !account_rotation::observe_dispatch_result(
                &mut transport_result,
                &selected,
                active_keys.as_deref(),
                &request_execution_control,
                rotation_started.as_deref(),
                &mut failed_candidates,
            )
            .map_err(V3ResponsesRelayRuntimeError::Target)?
            {
                runtime_timing.finish_external_nonfatal(&input.request_id, "responses_relay");
                continue;
            }
            active_attempt_dispatched =
                account_rotation::dispatch_started(rotation_started.as_deref());
            if active_attempt_dispatched {
                last_external_http = None;
                provider_send_attempts =
                    handle_error_before_resp03!(attempt_budget.admit_transport_attempt().map_err(
                        |error| V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string())
                    ));
            }
            let provider_raw = match transport_result {
                Ok(raw) => raw,
                Err(V3ProviderError::HttpStatus { response }) => {
                    last_external_http = Some(
                        crate::hub_v1::relay_runtime_shared::external_http_witness(&response),
                    );
                    runtime_timing
                        .finish_external_nonfatal(&input.request_id, "responses_relay_external");
                    let mut failure = if let Some(reason) = &response.body_read_failure {
                        let mut failure = provider_runtime_failure(
                            V3ProviderError::ResponseBody {
                                request_id: response.request_id.clone(),
                                provider_id: selected_target_provider_id.clone(),
                                reason: format!(
                                    "provider HTTP {} error body read failed: {reason}",
                                    response.status
                                ),
                            },
                            &selected_target_provider_id,
                            Some(selected_observability.clone()),
                        );
                        failure.status = response.status;
                        // The upstream did return an HTTP status; only its error body
                        // could not be read, so the real status still belongs in
                        // `provider_status`.
                        failure.provider_status = Some(response.status);
                        failure
                    } else {
                        provider_http_failure(
                            response.status,
                            &response.body,
                            &selected_target_provider_id,
                            Some(selected_observability.clone()),
                        )
                    };
                    failure.failed_attempt_evidence = Some(
                        build_v3_runtime_provider_failed_attempt_evidence_from_response(
                            provider_send_attempts,
                            Some(provider_request_snapshot.value()),
                            response.status,
                            &response.headers,
                            &response.body,
                            response.body_read_failure.as_deref(),
                        ),
                    );
                    let terminal_failure = handle_error_before_resp03!(
                        handle_v3_responses_relay_provider_failure(
                            &failure_context,
                            selected,
                            failure,
                            &mut V3ResponsesRelayProviderRetryState {
                                failed_candidates: &mut failed_candidates,
                                retry_selected: &mut retry_selected,
                                provider_failure_events: &mut provider_failure_events,
                                provider_failure_event_sink: provider_failure_event_sink.as_ref(),
                                selected_observability: &selected_observability,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                                active_keys: active_keys.as_deref(),
                                active_episode: active_episode.as_mut(),
                                active_attempt_dispatched,
                            },
                        )
                        .await
                    );
                    if let Some(failure) = terminal_failure {
                        return Ok(provider_failure_output(failure, trace, 0));
                    }
                    continue;
                }
                Err(error) => {
                    runtime_timing
                        .finish_external_nonfatal(&input.request_id, "responses_relay_external");
                    if let Some(witness) =
                        crate::hub_v1::external_http_witness_from_provider_error(&error)
                    {
                        last_external_http = Some(witness);
                    }
                    let failed_attempt_evidence =
                        build_v3_runtime_provider_failed_attempt_evidence_from_error(
                            provider_send_attempts,
                            Some(provider_request_snapshot.value()),
                            &error,
                        );
                    let mut failure = provider_runtime_failure(
                        error,
                        &selected_target_provider_id,
                        Some(selected_observability.clone()),
                    );
                    failure.failed_attempt_evidence = failed_attempt_evidence;
                    let terminal_failure = handle_error_before_resp03!(
                        handle_v3_responses_relay_provider_failure(
                            &failure_context,
                            selected,
                            failure,
                            &mut V3ResponsesRelayProviderRetryState {
                                failed_candidates: &mut failed_candidates,
                                retry_selected: &mut retry_selected,
                                provider_failure_events: &mut provider_failure_events,
                                provider_failure_event_sink: provider_failure_event_sink.as_ref(),
                                selected_observability: &selected_observability,
                                trace: &mut trace,
                                last_external_http: &mut last_external_http,
                                active_keys: active_keys.as_deref(),
                                active_episode: active_episode.as_mut(),
                                active_attempt_dispatched,
                            },
                        )
                        .await
                    );
                    if let Some(failure) = terminal_failure {
                        return Ok(provider_failure_output(failure, trace, 0));
                    }
                    continue;
                }
            };
            // The upstream answered: from this instant its head is real evidence,
            // whatever the body turns out to be. It is recorded before the body is
            // interpreted so a stream whose payload never decodes is never reported
            // as if no response had arrived. A branch below that can read a body
            // replaces this with the fuller witness.
            last_external_http = Some(crate::hub_v1::external_http_witness_head(&provider_raw));
            if provider_raw.body_kind()
                == routecodex_v3_provider_responses::V3ProviderResponseBodyKind::Json
            {
                runtime_timing
                    .finish_external_nonfatal(&input.request_id, "responses_relay_external");
            }
            let provider_status = provider_raw.status();
            let sse_first_frame_elapsed =
                std::time::Duration::from_millis(provider_raw.sse_first_frame_elapsed_ms());
            selected_observability.provider_status = Some(provider_status);
            let provider_id = provider_raw.provider_id().to_string();
            match provider_raw.into_body() {
                V3ProviderResponseBody::Json(bytes) => {
                    let provider_value: Value = match serde_json::from_slice(&bytes) {
                        Ok(value) => value,
                        Err(error) => {
                            let mut failure = provider_runtime_failure(
                                V3ProviderError::ResponseBody {
                                    request_id: input.request_id.clone(),
                                    provider_id: selected_target_provider_id.clone(),
                                    reason: format!(
                                        "provider JSON response decode failed: {error}"
                                    ),
                                },
                                &selected_target_provider_id,
                                Some(selected_observability.clone()),
                            );
                            failure.provider_status = Some(provider_status);
                            let terminal_failure = handle_error_before_resp03!(
                                handle_v3_responses_relay_provider_failure(
                                    &failure_context,
                                    selected,
                                    failure,
                                    &mut V3ResponsesRelayProviderRetryState {
                                        failed_candidates: &mut failed_candidates,
                                        retry_selected: &mut retry_selected,
                                        provider_failure_events: &mut provider_failure_events,
                                        provider_failure_event_sink: provider_failure_event_sink
                                            .as_ref(),
                                        selected_observability: &selected_observability,
                                        trace: &mut trace,
                                        last_external_http: &mut last_external_http,
                                        active_keys: active_keys.as_deref(),
                                        active_episode: active_episode.as_mut(),
                                        active_attempt_dispatched,
                                    },
                                )
                                .await
                            );
                            if let Some(failure) = terminal_failure {
                                return Ok(provider_failure_output(failure, trace, 0));
                            }
                            continue;
                        }
                    };
                    let hook_provider_value = if provider_wire_protocol
                        == V3HubProviderWireProtocol::Anthropic
                    {
                        match project_v3_anthropic_message_as_responses_response_with_context(
                            &provider_value,
                            &anthropic_response_projection_context,
                        ) {
                            Ok(value) => value,
                            Err(error) => {
                                let failure = handle_error_before_resp03!(
                                    provider_response_stream_relay_failure(
                                        V3ResponsesRelayRuntimeError::ProviderResponseProjection(
                                            error.to_string(),
                                        ),
                                        &input.request_id,
                                        &selected_target_provider_id,
                                        Some(selected_observability.clone()),
                                    )
                                );
                                let terminal_failure = handle_error_before_resp03!(
                                    handle_v3_responses_relay_provider_failure(
                                        &failure_context,
                                        selected,
                                        failure,
                                        &mut V3ResponsesRelayProviderRetryState {
                                            failed_candidates: &mut failed_candidates,
                                            retry_selected: &mut retry_selected,
                                            provider_failure_events: &mut provider_failure_events,
                                            provider_failure_event_sink:
                                                provider_failure_event_sink.as_ref(),
                                            selected_observability: &selected_observability,
                                            trace: &mut trace,
                                            last_external_http: &mut last_external_http,
                                            active_keys: active_keys.as_deref(),
                                            active_episode: active_episode.as_mut(),
                                            active_attempt_dispatched,
                                        },
                                    )
                                    .await
                                );
                                if let Some(failure) = terminal_failure {
                                    return Ok(provider_failure_output(failure, trace, 0));
                                }
                                continue;
                            }
                        }
                    } else {
                        provider_value.clone()
                    };
                    let hook_provider_protocol =
                        if provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
                            V3HubProviderWireProtocol::Responses
                        } else {
                            provider_wire_protocol
                        };
                    // Complete-attempt success acceptance for the buffered JSON
                    // provider body: a materialized attempt with no deliverable
                    // business content is an internal 502 for the Error chain, not
                    // a normal empty completion.
                    if !crate::hub_v1::v3_provider_attempt_has_deliverable_business_content(
                        hook_provider_protocol,
                        &hook_provider_value,
                    ) {
                        let failure =
                            handle_error_before_resp03!(provider_response_stream_relay_failure(
                                crate::hub_v1::empty_provider_attempt_failure(
                                    hook_provider_protocol
                                ),
                                &input.request_id,
                                &selected_target_provider_id,
                                Some(selected_observability.clone()),
                            ));
                        let terminal_failure = handle_error_before_resp03!(
                            handle_v3_responses_relay_provider_failure(
                                &failure_context,
                                selected,
                                failure,
                                &mut V3ResponsesRelayProviderRetryState {
                                    failed_candidates: &mut failed_candidates,
                                    retry_selected: &mut retry_selected,
                                    provider_failure_events: &mut provider_failure_events,
                                    provider_failure_event_sink: provider_failure_event_sink
                                        .as_ref(),
                                    selected_observability: &selected_observability,
                                    trace: &mut trace,
                                    last_external_http: &mut last_external_http,
                                    active_keys: active_keys.as_deref(),
                                    active_episode: active_episode.as_mut(),
                                    active_attempt_dispatched,
                                },
                            )
                            .await
                        );
                        if let Some(failure) = terminal_failure {
                            return Ok(provider_failure_output(failure, trace, 0));
                        }
                        continue;
                    }
                    let (mut finalized_provider_value, governed_facts) =
                        match run_json_response_hooks_with_invocation_source(
                            V3ResponsesRelayJsonResponseHookInput {
                                session_id: input.failure_session_scope.session_id(),
                                request_id: &input.request_id,
                                provider_value: &hook_provider_value,
                                provider_semantic_body: &provider_semantic_body,
                                manifest,
                                server_id: &input.server_id,
                                provider_protocol: hook_provider_protocol,
                                source_provider_protocol: provider_wire_protocol,
                                namespace_registry: &namespace_registry,
                                opencode_zen_tcm_bridge: opencode_zen_tcm_bridge.as_ref(),
                                restore_plan: restore_plan.as_ref(),
                                custom_tool_function_binding: custom_tool_function_binding.as_ref(),
                                provider_response_transport_intent: V3HubTransportIntent::Json,
                                client_transport_intent: V3HubTransportIntent::Json,
                                tool_thinking_enabled: request_tool_thinking_enabled,
                                tool_thinking_turn_context: &request_tool_thinking_turn_context,
                                compatibility_profile: selected
                                    .candidate
                                    .compatibility_profile
                                    .as_deref(),
                                retain_response_cipher: is_v3_retain_response_cipher(
                                    retained_expanded.candidates.len(),
                                    &selected.candidate.model_id,
                                ),
                            },
                            invocation_source,
                            &mut trace,
                        ) {
                            Ok(value) => value,
                            Err(error) if is_v3_responses_provider_response_failure(&error) => {
                                let failure = provider_response_hook_failure(
                                    error,
                                    &selected_target_provider_id,
                                    Some(selected_observability.clone()),
                                );
                                let terminal_failure = handle_error_before_resp03!(
                                    handle_v3_responses_relay_provider_failure(
                                        &failure_context,
                                        selected,
                                        failure.clone(),
                                        &mut V3ResponsesRelayProviderRetryState {
                                            failed_candidates: &mut failed_candidates,
                                            retry_selected: &mut retry_selected,
                                            provider_failure_events: &mut provider_failure_events,
                                            provider_failure_event_sink:
                                                provider_failure_event_sink.as_ref(),
                                            selected_observability: &selected_observability,
                                            trace: &mut trace,
                                            last_external_http: &mut last_external_http,
                                            active_keys: active_keys.as_deref(),
                                            active_episode: active_episode.as_mut(),
                                            active_attempt_dispatched,
                                        },
                                    )
                                    .await
                                );
                                if let Some(failure) = terminal_failure {
                                    return Ok(provider_failure_output(failure, trace, 0));
                                }
                                continue;
                            }
                            Err(error) => handle_error_before_resp03!(Err(error)),
                        };
                    materialize_v3_runtime_input_usage_estimate_from_request(
                        &mut finalized_provider_value,
                        provider_semantic_body.as_ref(),
                    );
                    let attempt_success_receipt =
                        crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
                    let _ = (
                        &attempt_success_receipt,
                        &local_tool_output_ids.consumed_ids,
                    );
                    handle_error_before_resp03!(failed_candidates
                        .settle_success(
                            &attempt_success_receipt,
                            &provider_health,
                            &request_execution_control,
                            &failure_context.failure_session_scope,
                            &selected,
                            v3_responses_relay_now_epoch_ms()?,
                        )
                        .map_err(|error| V3ResponsesRelayRuntimeError::ProviderHealth(
                            error.to_string()
                        )));
                    let mut observability = selected_observability;
                    observability.provider_status = Some(provider_status);
                    observability.provider_id = Some(provider_id);
                    observability.transport =
                        v3_transport_intent_label(client_response_transport_intent).to_string();
                    let response_status =
                        read_v3_runtime_response_status(&finalized_provider_value);
                    let response_completed = response_status.as_deref() == Some("completed");
                    observability.finish_reason =
                        read_v3_runtime_finish_reason(&finalized_provider_value)
                            .or_else(|| read_v3_runtime_finish_reason(&provider_value))
                            .or_else(|| {
                                infer_v3_runtime_finish_reason_from_provider_event_json(
                                    Some("response.completed"),
                                    response_status.as_deref(),
                                )
                            });
                    observability.response_status = response_status;
                    observability.usage =
                        extract_v3_runtime_usage_summary(&finalized_provider_value);
                    // Resp03 response-side tool projection.
                    observability.timing = runtime_timing
                        .finish_runtime_nonfatal(&input.request_id, "responses_relay_complete");
                    let max_refills =
                        super::resp_chat_process_03_governed::
                            v3_chat_process_refill_max_consecutive();
                    let disposition =
                        super::resp_chat_process_03_governed::decide_v3_chat_process_refill(
                            governed_facts.has_tool_calls,
                            governed_facts.has_source_summary,
                            response_completed,
                            request_execution_control.refill_used(),
                            max_refills,
                        );
                    chat_process_refill.set(disposition);
                    let finalized_response = finalized_provider_value.clone();
                    let client_body = project_v3_responses_relay_client_body(
                        client_response_transport_intent,
                        finalized_provider_value,
                        crate::shared_parts::v3_strip_client_response_id_enabled_for_server(
                            manifest,
                            &input.server_id,
                        ),
                        attempt_budget.clone(),
                    )?;
                    if let (Some(active_keys), Some(episode)) =
                        (active_keys.as_deref(), active_episode.as_mut())
                    {
                        active_keys.accepted_success(episode).map_err(|error| {
                            V3ResponsesRelayRuntimeError::ProviderHealth(error.to_string())
                        })?;
                    }
                    crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                        active_keys.as_deref(),
                        &failure_context.failure_session_scope,
                        &selected,
                        v3_responses_relay_now_epoch_ms()?,
                    );
                    commit_route_policy_if_present!();
                    if disposition == V3ChatProcessRefillDisposition::RequestRefill {
                        request_execution_control
                            .store_refill_excluded_candidates(failed_candidates.into_failures())
                            .map_err(|error| {
                                V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string())
                            })?;
                    }
                    if let (Some(history), Some(images)) =
                        (&request_execution_control.image_history, attempt_images)
                    {
                        history.record_success(&attempt_success_receipt, images);
                    }
                    if let Some(generation) = compact_generation.filter(|_| {
                        disposition != V3ChatProcessRefillDisposition::RequestRefill
                            && super::v3_responses_compact_summary_completed(&finalized_response)
                    }) {
                        provider_health.clear_turn_limits_after_compaction(
                            &failure_context.failure_session_scope,
                            generation,
                            &attempt_success_receipt,
                        );
                    }
                    return Ok(V3ResponsesRelayRuntimeOutput {
                        status: 200,
                        terminal_disposition: None,
                        client_body,
                        node_trace: trace,
                        error_chain: None,
                        observability: Some(observability),
                        diagnostic_source: None,
                        diagnostic_cause: None,
                        stream_observation: None,
                        finalized_response: Some(finalized_response),
                        provider_snapshots: None,
                        protocol_direct_handoff: None,
                        request_execution_control: Some(request_execution_control.clone()),
                    });
                }
                V3ProviderResponseBody::Sse(stream) => {
                    let sse_idle_timeout =
                        crate::hub_v1::relay_runtime_core::v3_provider_sse_idle_timeout(
                            manifest,
                            &selected_target_provider_id,
                        )
                        .map_err(V3ResponsesRelayRuntimeError::Target)?;
                    // A successor owns a fresh Provider timeout even after local residence expires.
                    let stream = if provider_send_attempts == 1 {
                        crate::hub_v1::relay_runtime_core::guard_v3_provider_sse_attempt_deadline(
                            &input.request_id,
                            &selected_target_provider_id,
                            stream,
                            attempt_budget.residence_deadline(),
                        )
                    } else {
                        stream
                    };
                    let attempt_drop_context = projection_drop_context
                        .clone()
                        .with_attempt_target(&selected.route.pool_id, &selected_target_provider_id);
                    let stream_observation = V3RuntimeStreamObservation::default()
                        .with_projection_drop_context(attempt_drop_context.clone());
                    let attempt_anthropic_response_projection_context =
                        anthropic_response_projection_context
                            .clone()
                            .with_projection_drop_context(attempt_drop_context);
                    let stream =
                        crate::hub_v1::relay_runtime_core::guard_v3_provider_sse_idle_with_first_frame_elapsed(
                            &input.request_id,
                            &selected_target_provider_id,
                            stream,
                            sse_idle_timeout,
                            sse_first_frame_elapsed,
                        );
                    let local_failure = std::sync::Arc::new(std::sync::Mutex::new(None));
                    let stream = crate::hub_v1::relay_runtime_core::guard_v3_relay_sse_payload(
                        &input.request_id,
                        &selected_target_provider_id,
                        stream,
                        &attempt_budget,
                        std::sync::Arc::clone(&local_failure),
                    );
                    let provider_value_result =
                    build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
                        provider_wire_protocol,
                        stream,
                        &stream_observation,
                        &attempt_anthropic_response_projection_context,
                    )
                    .await;
                    if let Some(error) = local_failure
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .take()
                    {
                        return Err(V3ResponsesRelayRuntimeError::ExecutionControlResponse(
                            error.to_string(),
                        ));
                    }
                    runtime_timing
                        .finish_external_nonfatal(&input.request_id, "responses_relay_external");
                    let provider_value = match provider_value_result {
                        Ok(value) => value,
                        Err(error) => {
                            let failure = handle_error_before_resp03!(
                                provider_response_stream_relay_failure(
                                    error,
                                    &input.request_id,
                                    &selected_target_provider_id,
                                    Some(selected_observability.clone()),
                                )
                            );
                            let terminal_failure = handle_error_before_resp03!(
                                handle_v3_responses_relay_provider_failure(
                                    &failure_context,
                                    selected,
                                    failure,
                                    &mut V3ResponsesRelayProviderRetryState {
                                        failed_candidates: &mut failed_candidates,
                                        retry_selected: &mut retry_selected,
                                        provider_failure_events: &mut provider_failure_events,
                                        provider_failure_event_sink: provider_failure_event_sink
                                            .as_ref(),
                                        selected_observability: &selected_observability,
                                        trace: &mut trace,
                                        last_external_http: &mut last_external_http,
                                        active_keys: active_keys.as_deref(),
                                        active_episode: active_episode.as_mut(),
                                        active_attempt_dispatched,
                                    },
                                )
                                .await
                            );
                            if let Some(failure) = terminal_failure {
                                return Ok(provider_failure_output_with_observation(
                                    failure,
                                    trace,
                                    Some(stream_observation),
                                ));
                            }
                            continue;
                        }
                    };
                    let hook_provider_protocol =
                        if provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
                            V3HubProviderWireProtocol::Responses
                        } else {
                            provider_wire_protocol
                        };
                    let (mut finalized_provider_value, governed_facts) =
                        match run_json_response_hooks_with_invocation_source(
                            V3ResponsesRelayJsonResponseHookInput {
                                session_id: input.failure_session_scope.session_id(),
                                request_id: &input.request_id,
                                provider_value: &provider_value,
                                provider_semantic_body: &provider_semantic_body,
                                manifest,
                                server_id: &input.server_id,
                                provider_protocol: hook_provider_protocol,
                                source_provider_protocol: provider_wire_protocol,
                                namespace_registry: &namespace_registry,
                                opencode_zen_tcm_bridge: opencode_zen_tcm_bridge.as_ref(),
                                restore_plan: restore_plan.as_ref(),
                                custom_tool_function_binding: custom_tool_function_binding.as_ref(),
                                provider_response_transport_intent: V3HubTransportIntent::Sse,
                                client_transport_intent: client_response_transport_intent,
                                tool_thinking_enabled: request_tool_thinking_enabled,
                                tool_thinking_turn_context: &request_tool_thinking_turn_context,
                                compatibility_profile: selected
                                    .candidate
                                    .compatibility_profile
                                    .as_deref(),
                                retain_response_cipher: is_v3_retain_response_cipher(
                                    retained_expanded.candidates.len(),
                                    &selected.candidate.model_id,
                                ),
                            },
                            invocation_source,
                            &mut trace,
                        ) {
                            Ok(value) => value,
                            Err(error) if is_v3_responses_provider_response_failure(&error) => {
                                let failure = provider_response_hook_failure(
                                    error,
                                    &selected_target_provider_id,
                                    Some(selected_observability.clone()),
                                );
                                let terminal_failure = handle_error_before_resp03!(
                                    handle_v3_responses_relay_provider_failure(
                                        &failure_context,
                                        selected,
                                        failure.clone(),
                                        &mut V3ResponsesRelayProviderRetryState {
                                            failed_candidates: &mut failed_candidates,
                                            retry_selected: &mut retry_selected,
                                            provider_failure_events: &mut provider_failure_events,
                                            provider_failure_event_sink:
                                                provider_failure_event_sink.as_ref(),
                                            selected_observability: &selected_observability,
                                            trace: &mut trace,
                                            last_external_http: &mut last_external_http,
                                            active_keys: active_keys.as_deref(),
                                            active_episode: active_episode.as_mut(),
                                            active_attempt_dispatched,
                                        },
                                    )
                                    .await
                                );
                                if let Some(failure) = terminal_failure {
                                    return Ok(provider_failure_output(failure, trace, 0));
                                }
                                continue;
                            }
                            Err(error) => handle_error_before_resp03!(Err(error)),
                        };
                    materialize_v3_runtime_input_usage_estimate_from_request(
                        &mut finalized_provider_value,
                        provider_semantic_body.as_ref(),
                    );
                    let attempt_success_receipt =
                        crate::nodes::V3AttemptSuccessReceipt::from_protocol_terminal_attempt();
                    let _ = (
                        &attempt_success_receipt,
                        &local_tool_output_ids.consumed_ids,
                    );
                    handle_error_before_resp03!(failed_candidates
                        .settle_success(
                            &attempt_success_receipt,
                            &provider_health,
                            &request_execution_control,
                            &failure_context.failure_session_scope,
                            &selected,
                            v3_responses_relay_now_epoch_ms()?,
                        )
                        .map_err(|error| V3ResponsesRelayRuntimeError::ProviderHealth(
                            error.to_string()
                        )));
                    stream_observation
                        .record_provider_event_json(&json!({
                            "type":"response.completed",
                            "response": finalized_provider_value.clone()
                        }))
                        .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
                    let mut observability = selected_observability;
                    observability.provider_status = Some(provider_status);
                    observability.provider_id = Some(provider_id);
                    observability.transport =
                        v3_transport_intent_label(client_response_transport_intent).to_string();
                    let response_status =
                        read_v3_runtime_response_status(&finalized_provider_value);
                    let response_completed = response_status.as_deref() == Some("completed");
                    observability.finish_reason =
                        read_v3_runtime_finish_reason(&finalized_provider_value)
                            .or_else(|| read_v3_runtime_finish_reason(&provider_value))
                            .or_else(|| {
                                stream_observation
                                    .snapshot()
                                    .ok()
                                    .and_then(|snapshot| snapshot.finish_reason)
                            });
                    if let Some(finish_reason) = observability.finish_reason.as_deref() {
                        stream_observation
                            .record_finish_reason(finish_reason)
                            .map_err(V3ResponsesRelayRuntimeError::ProviderResponseEventCodec)?;
                    }
                    observability.response_status = response_status;
                    observability.usage =
                        extract_v3_runtime_usage_summary(&finalized_provider_value)
                            .or_else(|| extract_v3_runtime_usage_summary(&provider_value))
                            .or_else(|| {
                                stream_observation
                                    .snapshot()
                                    .ok()
                                    .and_then(|snapshot| snapshot.usage)
                            });
                    // Resp03 response-side tool projection.
                    if let Some(timing) = runtime_timing
                        .finish_runtime_nonfatal(&input.request_id, "responses_relay_sse_closeout")
                    {
                        observability.timing = Some(timing);
                        if let Err(error) = stream_observation.record_timing(timing) {
                            eprintln!(
                                "[runtime-timing] non-fatal stream_observation warning req={}: {error}",
                                input.request_id
                            );
                        }
                    }
                    let client_response_is_sse =
                        client_response_transport_intent == V3HubTransportIntent::Sse;
                    let max_refills =
                        super::resp_chat_process_03_governed::
                            v3_chat_process_refill_max_consecutive();
                    let disposition =
                        super::resp_chat_process_03_governed::decide_v3_chat_process_refill(
                            governed_facts.has_tool_calls,
                            governed_facts.has_source_summary,
                            response_completed,
                            request_execution_control.refill_used(),
                            max_refills,
                        );
                    chat_process_refill.set(disposition);
                    let finalized_response = finalized_provider_value.clone();
                    let client_body = project_v3_responses_relay_client_body(
                        client_response_transport_intent,
                        finalized_provider_value,
                        crate::shared_parts::v3_strip_client_response_id_enabled_for_server(
                            manifest,
                            &input.server_id,
                        ),
                        attempt_budget.clone(),
                    )?;
                    if let (Some(active_keys), Some(episode)) =
                        (active_keys.as_deref(), active_episode.as_mut())
                    {
                        active_keys.accepted_success(episode).map_err(|error| {
                            V3ResponsesRelayRuntimeError::ProviderHealth(error.to_string())
                        })?;
                    }
                    crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                        active_keys.as_deref(),
                        &failure_context.failure_session_scope,
                        &selected,
                        v3_responses_relay_now_epoch_ms()?,
                    );
                    commit_route_policy_if_present!();
                    if disposition == V3ChatProcessRefillDisposition::RequestRefill {
                        request_execution_control
                            .store_refill_excluded_candidates(failed_candidates.into_failures())
                            .map_err(|error| {
                                V3ResponsesRelayRuntimeError::ExecutionControl(error.to_string())
                            })?;
                    }
                    if let (Some(history), Some(images)) =
                        (&request_execution_control.image_history, attempt_images)
                    {
                        history.record_success(&attempt_success_receipt, images);
                    }
                    if let Some(generation) = compact_generation.filter(|_| {
                        disposition != V3ChatProcessRefillDisposition::RequestRefill
                            && super::v3_responses_compact_summary_completed(&finalized_response)
                    }) {
                        provider_health.clear_turn_limits_after_compaction(
                            &failure_context.failure_session_scope,
                            generation,
                            &attempt_success_receipt,
                        );
                    }
                    return Ok(V3ResponsesRelayRuntimeOutput {
                        status: 200,
                        terminal_disposition: None,
                        client_body,
                        node_trace: trace,
                        error_chain: None,
                        observability: Some(observability),
                        diagnostic_source: None,
                        diagnostic_cause: None,
                        stream_observation: if client_response_is_sse {
                            Some(stream_observation)
                        } else {
                            None
                        },
                        finalized_response: Some(finalized_response),
                        provider_snapshots: None,
                        protocol_direct_handoff: None,
                        request_execution_control: Some(request_execution_control.clone()),
                    });
                }
            }
        }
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
