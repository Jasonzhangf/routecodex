use super::direct_runtime_helpers::{
    apply_v3_direct_policy_result, build_v3_direct_runtime_observability,
    direct_compaction_completed,
    run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch,
    v3_direct_client_transport_label, v3_direct_selection_now_ms, V3DirectPolicyApplyOptions,
    V3DirectPolicyStepOutcome, V3DirectProviderFailurePolicyContext,
    V3DirectProviderFailurePolicyState,
};
use super::direct_runtime_helpers_stream::{
    collect_direct_sse_attempt, direct_runtime_allowed_execution_modes, error_output,
    frame_direct_sse_attempt_as_json, relay_handoff_output, runtime_source,
    seal_direct_sse_attempt, total_attempts,
};
use super::direct_state::V3ResponsesDirectRuntimeOutput;
use super::{
    build_v3_provider_error_source, direct_runtime_helpers_stream, json, Arc, BTreeSet,
    ResponsesTransport, V3ActiveKeyEpisode, V3Config05ManifestPublished, V3DirectProtocolCodec,
    V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink,
    V3ExternalHttpWitness, V3HubProviderWireProtocol, V3ProviderAttemptBody, V3ProviderError,
    V3ProviderFailureRuntimeHealth, V3ProviderFailureSessionScope, V3RuntimeObservability,
    V3RuntimeObservabilityAccumulator, V3RuntimeProviderFailureEventSink,
    V3RuntimeProviderFailureObservation, V3RuntimeRouteSelectionEventSink,
    V3RuntimeStreamObservation,
};

// V3 Direct 统一执行骨架（Jason 2026-08-08：不同协议共用一个大骨架，
// 只有 codec 不同；禁止每个协议独立写一套 runtime）。
//
// 骨架流程（对所有 direct 同协议入口一致）：
//   standardize -> route (Router05..Target09) -> select (Target10)
//   -> decision (SameProtocolDirect / RelayHandoff)
//   -> policy -> wire -> transport -> send -> response projection
//   -> client frame，失败走统一 failure policy 循环。
// 协议差异全部收敛在 `V3DirectProtocolCodec`。

use crate::nodes::*;
pub(crate) fn prepare_direct_json_response_frame(
    body: serde_json::Value,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    provider_id: String,
    provider_status: u16,
) -> crate::shared_parts::V3DirectSourceResult<serde_json::Value> {
    crate::operation_runner::response::ResponseStage::Frame
        .run(
            body,
            move |body| {
                crate::shared_parts::enforce_v3_provider_json_attempt_admission(
                    provider_protocol,
                    &body,
                    &provider_id,
                    provider_status,
                )?;
                Ok((body, ()))
            },
            |reason| {
                crate::shared_parts::direct_internal_error(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3DirectResp15ClientPayloadReady",
                    "direct_json_frame_operator_failed",
                    reason,
                    routecodex_v3_error::V3InternalErrorCode::V3DirectResp15ClientPayloadReady,
                )
            },
        )
        .map(|(body, ())| body)
}

pub(crate) fn direct_json_frame_failure_status(
    source: &V3Error01SourceRaised,
    provider_status: u16,
) -> u16 {
    if source.source_kind == V3ErrorSourceKind::ProviderFailure {
        // This branch follows a successful HTTP exchange. Keep the local
        // empty-attempt status distinct from the upstream witness in source.
        502
    } else {
        provider_status
    }
}

pub(crate) struct V3DirectExecutionOptions<S> {
    pub(crate) client_identity_headers: Vec<(String, String)>,
    pub(crate) provider_health_neutral: bool,
    pub(crate) initial_selected_target:
        Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
    pub(crate) initial_protocol_decision: Option<V3Execution11ProtocolDecision>,
    pub(crate) initial_standardized_request: Option<S>,
    pub(crate) request_origin_kind: crate::operation_runner::V3RequestOriginKind,
    pub(crate) initial_expanded: Option<routecodex_v3_target::V3Target09CandidateSetExpanded>,
    pub(crate) initial_route_policy_scope: Option<crate::route_policy::V3RoutePolicyScope>,
    pub(crate) initial_route_policy_pending: Option<crate::route_policy::V3RoutePolicyPendingGuard>,
    pub(crate) observability_accumulator: Option<V3RuntimeObservabilityAccumulator>,
    pub(crate) request_execution_control: Option<crate::nodes::V3RequestExecutionControl>,
    pub(crate) initial_plan_trace: Option<Vec<&'static str>>,
}

impl<S> Default for V3DirectExecutionOptions<S> {
    fn default() -> Self {
        Self {
            client_identity_headers: Vec::new(),
            provider_health_neutral: false,
            initial_selected_target: None,
            initial_protocol_decision: None,
            initial_standardized_request: None,
            request_origin_kind: crate::operation_runner::V3RequestOriginKind::ClientEntry,
            initial_expanded: None,
            initial_route_policy_scope: None,
            initial_route_policy_pending: None,
            observability_accumulator: None,
            request_execution_control: None,
            initial_plan_trace: None,
        }
    }
}

pub async fn execute_v3_direct_runtime_kernel_core<C, T: ResponsesTransport + ?Sized>(
    control: C::Control,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    now_epoch_ms: u64,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<&V3RuntimeRouteSelectionEventSink>,
) -> V3ResponsesDirectRuntimeOutput
where
    C: V3DirectProtocolCodec + Send + Sync + 'static,
    C::Control: Send + Sync + 'static,
    C::Standardized: Send + Sync + 'static,
    C::Policy: Send + Sync + 'static,
{
    let request_key_catalog =
        crate::kernel::direct_request_key_hooks::default_v3_direct_request_key_hook_catalog();
    execute_v3_direct_runtime_kernel_core_with_key_catalog::<C, T>(
        control,
        manifest,
        raw,
        transport,
        provider_health,
        now_epoch_ms,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        &request_key_catalog,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn execute_v3_direct_runtime_kernel_core_with_fsm<C, T: ResponsesTransport + ?Sized>(
    control: C::Control,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    now_epoch_ms: u64,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<&V3RuntimeRouteSelectionEventSink>,
    request_key_catalog: &crate::kernel::direct_request_key_hooks::V3DirectRequestKeyHookCatalog,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> V3ResponsesDirectRuntimeOutput
where
    C: V3DirectProtocolCodec + Send + Sync + 'static,
    C::Control: Send + Sync + 'static,
    C::Standardized: Send + Sync + 'static,
    C::Policy: Send + Sync + 'static,
{
    let mut fsm_driver = match crate::operation_runner::V3RequestExecutionDriver::start(
        raw.request_id.clone(),
        format!("direct-{:?}-{}", C::HUB_ENTRY_PROTOCOL, raw.request_id),
        crate::operation_runner::V3RequestOriginKind::ClientEntry,
    ) {
        Ok(driver) => driver,
        Err(error) => return super::direct_start_fault(error),
    };
    let output = Box::pin(execute_v3_direct_runtime_kernel_core_resident::<C, T>(
        control,
        manifest,
        raw,
        transport,
        provider_health,
        now_epoch_ms,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        request_key_catalog,
        active_keys,
        V3DirectExecutionOptions::default(),
        Some(&mut fsm_driver),
    ))
    .await;
    super::finalize_direct_runtime_output(&mut fsm_driver, output)
}

pub async fn execute_v3_direct_runtime_kernel_core_with_key_catalog<
    C,
    T: ResponsesTransport + ?Sized,
>(
    control: C::Control,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    now_epoch_ms: u64,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<&V3RuntimeRouteSelectionEventSink>,
    request_key_catalog: &crate::kernel::direct_request_key_hooks::V3DirectRequestKeyHookCatalog,
) -> V3ResponsesDirectRuntimeOutput
where
    C: V3DirectProtocolCodec + Send + Sync + 'static,
    C::Control: Send + Sync + 'static,
    C::Standardized: Send + Sync + 'static,
    C::Policy: Send + Sync + 'static,
{
    execute_v3_direct_runtime_kernel_core_with_fsm::<C, T>(
        control,
        manifest,
        raw,
        transport,
        provider_health,
        now_epoch_ms,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        request_key_catalog,
        None,
    )
    .await
}

pub async fn execute_v3_direct_runtime_kernel_core_with_active_keys<
    C: V3DirectProtocolCodec + Send + Sync + 'static,
    T: ResponsesTransport + ?Sized,
>(
    control: C::Control,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    now_epoch_ms: u64,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<&V3RuntimeRouteSelectionEventSink>,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> V3ResponsesDirectRuntimeOutput
where
    C::Control: Send + Sync + 'static,
    C::Standardized: Send + Sync + 'static,
    C::Policy: Send + Sync + 'static,
{
    let request_key_catalog =
        crate::kernel::direct_request_key_hooks::default_v3_direct_request_key_hook_catalog();
    execute_v3_direct_runtime_kernel_core_with_fsm::<C, T>(
        control,
        manifest,
        raw,
        transport,
        provider_health,
        now_epoch_ms,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        &request_key_catalog,
        active_keys,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_v3_direct_runtime_kernel_core_resident<
    C,
    T: ResponsesTransport + ?Sized,
>(
    control: C::Control,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    now_epoch_ms: u64,
    allow_exhaustion_rescue_probe: bool,
    provider_failure_event_sink: Option<&V3RuntimeProviderFailureEventSink>,
    route_selection_event_sink: Option<&V3RuntimeRouteSelectionEventSink>,
    request_key_catalog: &crate::kernel::direct_request_key_hooks::V3DirectRequestKeyHookCatalog,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    options: V3DirectExecutionOptions<C::Standardized>,
    mut fsm_driver: Option<&mut crate::operation_runner::V3RequestExecutionDriver>,
) -> V3ResponsesDirectRuntimeOutput
where
    C: V3DirectProtocolCodec + Send + Sync + 'static,
    C::Control: Send + Sync + 'static,
    C::Standardized: Send + Sync + 'static,
    C::Policy: Send + Sync + 'static,
{
    let V3DirectExecutionOptions {
        client_identity_headers,
        provider_health_neutral,
        mut initial_selected_target,
        initial_protocol_decision,
        initial_standardized_request,
        request_origin_kind,
        initial_expanded,
        initial_route_policy_scope,
        initial_route_policy_pending,
        observability_accumulator,
        request_execution_control: initial_execution_control,
        initial_plan_trace,
    } = options;
    let hook_registry = C::hook_registry_override(&control)
        .cloned()
        .unwrap_or_else(crate::hooks::register_responses_direct_hooks);
    let accumulator =
        observability_accumulator.unwrap_or_else(V3RuntimeObservabilityAccumulator::start);
    let runtime_timing = accumulator.timing();
    let mut trace = vec!["V3Config05ManifestPublished", "V3Server03HttpRequestRaw"];
    // stage-3 丢弃记录要写「客户端原始值」，必须在 codec 标准化之前取句柄：
    // `standardized` 之后还会被 before-send prepare 改写。
    let client_original_body = std::sync::Arc::new(raw.body.clone());
    let raw_request_purpose = raw.request_purpose;
    let initial_selected_target_present = initial_selected_target.is_some();
    let preplanned = initial_selected_target_present
        || initial_expanded.is_some()
        || initial_protocol_decision.is_some();
    let prepare_ingress_state = move |control: &C::Control,
                                      standardized: &C::Standardized,
                                      initial_control: Option<
        crate::nodes::V3RequestExecutionControl,
    >,
                                      manifest_ref: &V3Config05ManifestPublished,
                                      health_ref: &V3ProviderFailureRuntimeHealth,
                                      check_continuation: bool|
          -> Result<
        (
            crate::nodes::V3RequestExecutionControl,
            V3ProviderFailureSessionScope,
            Option<u64>,
            bool,
        ),
        Result<
            V3Error01SourceRaised,
            crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
        >,
    > {
        let request_execution_control = crate::kernel::resolve_v3_direct_request_execution_control(
            initial_control,
            manifest_ref,
            C::server_id(standardized),
        )?;
        if check_continuation {
            if let Some(source) = C::check_retired_continuation(C::body(standardized)) {
                return Err(source);
            }
        }
        let failure_session_scope = C::failure_session_scope(control, standardized);
        let effective_purpose = C::request_purpose(standardized, raw_request_purpose);
        let request_is_compaction = effective_purpose.is_compaction()
            || C::endpoint(standardized)
                .trim_end_matches('/')
                .ends_with("/responses/compact");
        let compaction_turn_limit_generation = request_is_compaction
            .then(|| {
                request_execution_control.retain_compaction_generation(
                    health_ref.compaction_turn_limit_generation(&failure_session_scope),
                )
            })
            .flatten();
        Ok((
            request_execution_control,
            failure_session_scope,
            compaction_turn_limit_generation,
            request_is_compaction,
        ))
    };
    let (
        mut standardized,
        mut control,
        request_execution_control,
        direct_failure_session_scope,
        compaction_turn_limit_generation,
        fresh_resolved_target,
    ) = if preplanned {
        let standardized = match initial_standardized_request {
            Some(standardized) => {
                if !C::matches_raw_request(&standardized, &raw) {
                    return direct_runtime_helpers_stream::source_failure_output(
                        crate::shared_parts::direct_plain_error(
                            V3ErrorSourceKind::InvalidRequest,
                            C::STANDARDIZED_STAGE,
                            "preplanned_request_mismatch",
                            "the preplanned ingress belongs to a different request",
                        ),
                        None,
                        trace,
                        &hook_registry,
                    );
                }
                standardized
            }
            None => match crate::operation_runner::normalize_v3_direct_request(
                raw,
                request_origin_kind,
                C::build_standardized,
                C::body_mut,
            ) {
                Ok(standardized) => standardized,
                Err(error) => {
                    trace.push(C::STANDARDIZED_STAGE);
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source(C::STANDARDIZED_STAGE, error),
                        None,
                        trace,
                        &hook_registry,
                    );
                }
            },
        };
        trace.push(C::STANDARDIZED_STAGE);
        let (request_execution_control, failure_session_scope, compaction_turn_limit_generation, _) =
            match prepare_ingress_state(
                &control,
                &standardized,
                initial_execution_control,
                manifest,
                &provider_health,
                false,
            ) {
                Ok(state) => state,
                Err(source) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        source,
                        None,
                        trace,
                        &hook_registry,
                    )
                }
            };
        (
            standardized,
            control,
            request_execution_control,
            failure_session_scope,
            compaction_turn_limit_generation,
            None,
        )
    } else {
        struct DirectIngressPreparation<C> {
            control: C,
            request_execution_control: crate::nodes::V3RequestExecutionControl,
            failure_session_scope: V3ProviderFailureSessionScope,
            compaction_turn_limit_generation: Option<u64>,
            request_is_compaction: bool,
        }

        let planned_manifest = std::sync::Arc::new(manifest.clone());
        let control_manifest = std::sync::Arc::clone(&planned_manifest);
        let ingress_health = provider_health.clone();
        let ingress = match crate::operation_runner::run_v3_direct_request_ingress(
            raw,
            request_origin_kind,
            C::build_standardized,
            C::body_mut,
            move |standardized| -> Result<
                DirectIngressPreparation<C::Control>,
                Result<
                    V3Error01SourceRaised,
                    crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
                >,
            > {
                let (
                    request_execution_control,
                    failure_session_scope,
                    compaction_turn_limit_generation,
                    request_is_compaction,
                ) = prepare_ingress_state(
                    &control,
                    standardized,
                    initial_execution_control,
                    &control_manifest,
                    &ingress_health,
                    true,
                )?;
                Ok(DirectIngressPreparation {
                    control,
                    request_execution_control,
                    failure_session_scope,
                    compaction_turn_limit_generation,
                    request_is_compaction,
                })
            },
            move |standardized, prepared| {
                crate::operation_runner::V3ResolveTargetExecutionMode::DirectFresh {
                    manifest: std::sync::Arc::clone(&planned_manifest),
                    server_id: C::server_id(standardized).to_string(),
                    endpoint_path: C::endpoint(standardized).to_string(),
                    entry_protocol: C::ENTRY_PROTOCOL.to_string(),
                    request_id: C::request_id(standardized).to_string(),
                    session_id: prepared.failure_session_scope.session_id().to_string(),
                    conversation_id: prepared.failure_session_scope.session_id().to_string(),
                    port: C::server_id(standardized).to_string(),
                    longcontext_threshold_tokens: crate::configured_v3_longcontext_threshold_tokens(
                        &planned_manifest,
                        C::server_id(standardized),
                    ),
                    is_compaction: prepared.request_is_compaction,
                    now_epoch_ms,
                }
            },
            |payload, prepared| {
                C::has_unprojected_history_images(payload, &prepared.request_execution_control)
            },
        ) {
            Ok(ingress) => ingress,
            Err(crate::operation_runner::V3DirectRequestIngressError::Normalize(error)) => {
                trace.push(C::STANDARDIZED_STAGE);
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source(C::STANDARDIZED_STAGE, error),
                    None,
                    trace,
                    &hook_registry,
                );
            }
            Err(crate::operation_runner::V3DirectRequestIngressError::Prepare(error)) => {
                trace.push(C::STANDARDIZED_STAGE);
                return direct_runtime_helpers_stream::source_failure_output(
                    error,
                    None,
                    trace,
                    &hook_registry,
                );
            }
            Err(crate::operation_runner::V3DirectRequestIngressError::Resolve(
                crate::operation_runner::V3ResolveTargetOperatorError::Typed(source),
            )) => {
                trace.push(C::STANDARDIZED_STAGE);
                return error_output(source, trace, &hook_registry);
            }
            Err(crate::operation_runner::V3DirectRequestIngressError::Resolve(
                crate::operation_runner::V3ResolveTargetOperatorError::OperatorFault(fault),
            )) => {
                trace.push(C::STANDARDIZED_STAGE);
                return direct_runtime_helpers_stream::operator_fault_output_with_observability_and_snapshots(
                    fault,
                    trace,
                    None,
                    None,
                    None,
                );
            }
        };
        trace.push(C::STANDARDIZED_STAGE);
        (
            ingress.standardized,
            ingress.prepared.control,
            ingress.prepared.request_execution_control,
            ingress.prepared.failure_session_scope,
            ingress.prepared.compaction_turn_limit_generation,
            Some(ingress.target),
        )
    };
    if request_origin_kind == crate::operation_runner::V3RequestOriginKind::InternalFollowup {
        trace.push("normalize_request_losslessly:internal_followup");
    }
    let request_purpose = C::request_purpose(&standardized, raw_request_purpose);
    let request_is_compaction = request_purpose.is_compaction()
        || C::endpoint(&standardized)
            .trim_end_matches('/')
            .ends_with("/responses/compact");
    let attempt_budget = request_execution_control.attempt_budget();
    if let Some(plan_trace) = initial_plan_trace {
        trace.extend(plan_trace);
    }
    if let Some(source) = preplanned
        .then(|| C::check_retired_continuation(C::body(&standardized)))
        .flatten()
    {
        return direct_runtime_helpers_stream::source_failure_output(
            source,
            None,
            trace,
            &hook_registry,
        );
    }
    if let Err(message) = crate::kernel::validate_initial_direct_plan(
        initial_selected_target.is_some(),
        initial_protocol_decision.is_some(),
    ) {
        trace.push("V3Execution11ProtocolDecision");
        return direct_runtime_helpers_stream::source_failure_output(
            runtime_source("V3Execution11ProtocolDecision", message),
            None,
            trace,
            &hook_registry,
        );
    }
    let availability = provider_health.session_bound_availability(&direct_failure_session_scope);
    let mut route_policy_pending = initial_route_policy_pending;
    let mut route_policy_scope = initial_route_policy_scope.or_else(|| {
        (C::ENTRY_PROTOCOL == "responses").then(|| {
            crate::route_policy::V3RoutePolicyScope::without_conversation(
                C::server_id(&standardized),
                direct_failure_session_scope.routing_group(),
                direct_failure_session_scope.session_id(),
                C::server_id(&standardized),
            )
            .with_conversation(direct_failure_session_scope.session_id())
        })
    });
    let (mut expanded, mut target_source) = if let Some(initial_expanded) = initial_expanded {
        (
            Some(initial_expanded.clone()),
            Some(
                crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::Expanded(
                    initial_expanded,
                ),
            ),
        )
    } else if let Some(resolved_target) = fresh_resolved_target {
        route_policy_pending = resolved_target.route_policy_pending;
        if let Some(scope) = resolved_target.route_policy_scope {
            route_policy_scope = Some(scope);
        }
        trace.extend([
            "V3Router05RequestClassified",
            "V3Router06RoutePoolResolved",
            "V3Router07OpaqueTargetHitOnce",
        ]);
        (
            None,
            Some(
                crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::OpaqueHit(
                    resolved_target.opaque_hit,
                ),
            ),
        )
    } else {
        (None, None)
    };
    let mut failed_candidates = crate::hub_v1::skeleton::unified_attempt::V3UnifiedAttemptSkeleton::<
        crate::hub_v1::skeleton::unified_attempt::V3SelectedWireDialect,
    >::new(BTreeSet::new());
    let mut retry_selected: Option<routecodex_v3_target::V3Target10ConcreteProviderSelected> = None;
    let mut active_episode = None::<V3ActiveKeyEpisode>;
    let mut provider_failure_events = Vec::<V3RuntimeProviderFailureObservation>::new();
    let mut last_external_http = None::<V3ExternalHttpWitness>;
    let mut send_attempts = 0usize;
    let mut consecutive_errors: u32 = 0;
    let mut initial_selection_time = Some(now_epoch_ms);
    let mut provider_request_snapshot;
    let mut provider_response_snapshot = None;
    let allowed_modes =
        direct_runtime_allowed_execution_modes(manifest, C::server_id(&standardized));
    loop {
        let now_epoch_ms = if let Some(initial) = initial_selection_time.take() {
            initial
        } else {
            match v3_direct_selection_now_ms(&provider_health) {
                Ok(now_ms) => now_ms,
                Err(error) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source("V3Target10ConcreteProviderSelected", error),
                        None,
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    );
                }
            }
        };
        let active_dispatch_clock = std::time::Instant::now();
        let preferred = initial_selected_target
            .take()
            .or_else(|| retry_selected.take());
        let (selected, planned_decision) = if let Some(source) = target_source.as_ref() {
            let expands_target = matches!(
                source,
                crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::OpaqueHit(_)
            );
            let mode_policy = if C::ENTRY_PROTOCOL == "responses" {
                crate::operation_runner::plan_execution::V3PlanExecutionModePolicy::responses_entry(
                    allowed_modes.clone(),
                    request_purpose,
                )
            } else {
                crate::operation_runner::plan_execution::V3PlanExecutionModePolicy::DirectEntry {
                    entry_protocol: C::HUB_ENTRY_PROTOCOL,
                    allowed_modes: allowed_modes.clone(),
                }
            };
            let (planned_request, plan) =
                match crate::hub_v1::skeleton::unified_attempt::plan_next_candidate_attempt(
                    &attempt_budget,
                    std::mem::take(C::body_mut(&mut standardized)),
                    manifest,
                    source,
                    &direct_failure_session_scope,
                    &provider_health,
                    active_keys.clone(),
                    &mut failed_candidates,
                    Some(request_execution_control.clone()),
                    now_epoch_ms,
                    0,
                    allow_exhaustion_rescue_probe,
                    preferred,
                    active_episode.as_ref(),
                    mode_policy,
                    transport.is_offline(),
                )
                .await
                {
                    Ok(value) => value,
                    Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::Failed(
                        source,
                    )) => {
                        return error_output(source, trace, &hook_registry);
                    }
                    Err(
                        crate::operation_runner::plan_execution::V3PlanExecutionStop::OperatorFault(
                            fault,
                        ),
                    ) => {
                        return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                        Err(fault),
                        last_external_http,
                        trace,
                        &hook_registry,
                        None,
                        None,
                        None,
                    );
                    }
                    Err(
                        crate::operation_runner::plan_execution::V3PlanExecutionStop::Exhausted {
                            exhaustion: error,
                            source,
                            ..
                        },
                    ) => {
                        let detail = if error.attempted_candidates.is_empty() {
                            "no candidates".to_string()
                        } else {
                            error.attempted_candidates.join(", ")
                        };
                        let exhausted_observability = V3RuntimeObservability {
                            entry_protocol: C::ENTRY_PROTOCOL.to_string(),
                            routing_group_id: Some(error.route.routing_group_id.clone()),
                            pool_id: Some(error.route.pool_id.clone()),
                            attempts: Some(total_attempts(&accumulator, send_attempts)),
                            provider_failure_events: provider_failure_events.clone(),
                            timing: runtime_timing.finish_runtime_nonfatal(
                                C::request_id(&standardized),
                                "direct_exhausted",
                            ),
                            provider_status: None,
                            response_status: Some("error".to_string()),
                            unavailable_candidates: error.attempted_candidates.clone(),
                            ..V3RuntimeObservability::default()
                        };
                        let (_, source, witness) =
                            request_execution_control.take_failure_for_exhaustion(source);
                        return direct_runtime_helpers_stream::target_exhausted_output_with_observability(
                        source.map_or_else(
                            || {
                                crate::shared_parts::direct_plain_error(
                                    V3ErrorSourceKind::TargetPoolExhausted,
                                    "V3Target10ConcreteProviderSelected",
                                    "selected_target_exhausted",
                                    format!(
                                        "{} candidates unavailable: {detail}",
                                        error.attempted_candidates.len()
                                    ),
                                )
                            },
                            Ok,
                        ),
                        witness,
                        trace,
                        &hook_registry,
                        Some(exhausted_observability),
                    );
                    }
                };
            *C::body_mut(&mut standardized) = planned_request;
            expanded = Some(plan.expanded.clone());
            target_source = Some(
                crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::Expanded(
                    plan.expanded,
                ),
            );
            if expands_target {
                trace.extend(["V3Target08KindClassified", "V3Target09CandidateSetExpanded"]);
            }
            (plan.selected, Some(plan.protocol_decision))
        } else if let Some(selected) = preferred {
            if !request_is_compaction
                && provider_health.provider_blocked_until_compact(
                    &direct_failure_session_scope,
                    &selected.candidate.provider_id,
                )
            {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source(
                        "V3Target09CandidateSetExpanded",
                        "pinned provider is blocked until compaction",
                    ),
                    None,
                    trace,
                    &hook_registry,
                );
            }
            if !routecodex_v3_target::V3TargetInterpreter::candidate_within_turn_limit(
                manifest,
                &selected.route,
                &selected.candidate,
            ) {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source(
                        "V3Target09CandidateSetExpanded",
                        "pinned provider model reached its estimated turn limit",
                    ),
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                );
            }
            (selected, None)
        } else {
            return direct_runtime_helpers_stream::source_failure_output(
                runtime_source(
                    "V3Target09CandidateSetExpanded",
                    "routed candidate set missing",
                ),
                last_external_http.clone(),
                trace,
                &hook_registry,
            );
        };
        crate::hub_v1::skeleton::unified_attempt::sync_active_episode(
            &mut active_episode,
            &selected,
        );
        trace.push("V3Target10ConcreteProviderSelected");
        if let Some(sink) = route_selection_event_sink.as_ref() {
            let transport_label = if C::body(&standardized)
                .get("stream")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
            {
                "sse"
            } else {
                "json"
            };
            let mut observability = build_v3_direct_runtime_observability(
                &selected,
                C::ENTRY_PROTOCOL,
                transport_label,
                None,
                "in_progress",
                provider_failure_events.clone(),
            );
            observability.attempts = Some(total_attempts(&accumulator, send_attempts));
            sink(&observability);
        }
        let decision = match planned_decision.map(Ok).unwrap_or_else(|| {
            build_v3_execution_11_protocol_decision_from_v3_target_10(
                selected.clone(),
                C::ENTRY_PROTOCOL,
                &allowed_modes,
            )
            .map_err(crate::nodes::raise_v3_execution_11_protocol_decision_failure)
        }) {
            Ok(decision) => decision,
            Err(source) => {
                trace.push("V3Execution11ProtocolDecision");
                return direct_runtime_helpers_stream::source_failure_output(
                    source,
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                );
            }
        };
        trace.push("V3Execution11ProtocolDecision");
        if !matches!(
            decision.mode,
            V3Execution11ProtocolDecisionMode::SameProtocolDirect
        ) {
            let captured_target_09 = match expanded.as_ref() {
                Some(expanded) => expanded.clone(),
                None => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source(
                            "V3Target09CandidateSetExpanded",
                            "typed Relay handoff requires the captured Target09 candidate set",
                        ),
                        last_external_http.clone(),
                        trace,
                        &hook_registry,
                    )
                }
            };
            return relay_handoff_output(
                decision.target,
                captured_target_09,
                failed_candidates.busy_candidates.clone(),
                route_policy_pending.clone(),
                route_policy_scope.clone(),
                trace,
                provider_failure_events.clone(),
                accumulator.with_additional_attempts(send_attempts),
                request_execution_control,
                active_keys.clone(),
            );
        }
        let retain_request_cipher = match crate::hub_v1::is_v3_retain_request_cipher(
            expanded.as_ref().map(|set| set.candidates.len()),
            &selected.candidate.model_id,
        ) {
            Ok(retain) => retain,
            Err(error) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source(
                        "V3Target09CandidateSetExpanded",
                        format!("Direct request cipher eligibility failed: {error:?}"),
                    ),
                    None,
                    trace,
                    &hook_registry,
                )
            }
        };
        let server_id = C::server_id(&standardized).to_string();
        let request_id = C::request_id(&standardized).to_string();
        let tool_thinking_enabled = match C::prepare_before_send_with_execution_control(
            &mut control,
            manifest,
            &server_id,
            &mut standardized,
            &request_id,
            now_epoch_ms,
            &request_execution_control,
            &mut trace,
        ) {
            Ok(enabled) => enabled,
            Err(failure) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    failure,
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                )
            }
        };
        let policy = Arc::new(C::run_route_with_control(
            &control,
            selected.clone(),
            &standardized,
        ));
        trace.push(C::POLICY_STAGE);
        // stage-3 丢弃上下文：请求身份 + 入口端口 + 客户端原始 payload 句柄 +
        // 独立丢弃日志路径。客户端原始 payload 在此保留为 Arc 句柄向下传递，
        // 使 stage 3 只看到 canonical payload 时仍能记录 source_value。
        let projection_drop_context = crate::projection_drop_log::V3ProjectionDropContext::new(
            C::request_id(&standardized).to_string(),
            manifest
                .servers
                .get(C::server_id(&standardized))
                .map(|server| server.port.to_string())
                .unwrap_or_default(),
            manifest.debug.projection_drop_log_file.clone(),
            client_original_body.clone(),
        );
        let deterministic_sample =
            crate::provider_failure_runtime_policy::v3_relay_provider_target_selection_sample(
                C::request_id(&standardized),
            );
        macro_rules! run_direct_core_failure_policy {
            (@eval $source:expr, $status:expr, $witness:expr, $dispatched:expr) => {
                match run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch(
                    &V3DirectProviderFailurePolicyContext {
                        manifest: Some(manifest),
                        failure_session_scope: &direct_failure_session_scope,
                        provider_health: &provider_health,
                        recovery_control: Some(&request_execution_control),
                        availability: &availability,
                        expanded: expanded.as_ref(),
                        deterministic_sample,
                    },
                    C::policy_target(&policy),
                    $source,
                    $status,
                    &mut V3DirectProviderFailurePolicyState { trace: &mut trace },
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    $witness,
                    $dispatched,
                )
                .await
                {
                    Ok(result) => result,
                    Err(failure) => {
                        return direct_runtime_helpers_stream::policy_failure_output_with_observability(
                            failure,
                            last_external_http,
                            trace,
                            None,
                        );
                    }
                }
            };
            (
                @source_or_settle
                result: $result:expr,
                status: $status:expr,
                transport: $transport:expr,
                finish_timing_if_active: $finish_active:expr,
                finish_projection_timing: $finish_proj:expr,
                req_snapshot: $req_snapshot:expr,
                resp_snapshot: $resp_snapshot:expr $(,)?
            ) => {
                match $result {
                    Ok(val) => val,
                    Err(Err(fault)) => {
                        if $finish_active {
                            runtime_timing.finish_external_if_active_nonfatal(
                                C::request_id(&standardized),
                                "direct_stream_fault",
                            );
                        }
                        return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                            Err(fault),
                            last_external_http.clone(),
                            trace,
                            &hook_registry,
                            None,
                            Some($req_snapshot.value()),
                            $resp_snapshot,
                        );
                    }
                    Err(Ok(source)) => {
                        if $finish_active {
                            runtime_timing.finish_external_if_active_nonfatal(
                                C::request_id(&standardized),
                                "direct_stream_error",
                            );
                        } else if $finish_proj {
                            runtime_timing.finish_external_nonfatal(
                                C::request_id(&standardized),
                                "direct_projection_error",
                            );
                        }
                        if source.source_kind != V3ErrorSourceKind::ProviderFailure
                            && !routecodex_v3_error::is_v3_recoverable_response_processing_source(&source)
                        {
                            return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                                Ok(source),
                                last_external_http.clone(),
                                trace,
                                &hook_registry,
                                None,
                                Some($req_snapshot.value()),
                                $resp_snapshot,
                            );
                        }
                        run_direct_core_failure_policy!(
                            settle:
                            source: source,
                            status: $status,
                            transport: $transport,
                            witness: last_external_http.as_ref(),
                            dispatched: true,
                            evidence: None,
                            req_snapshot: $req_snapshot,
                            resp_snapshot: $resp_snapshot,
                            observability_status: None::<u16>,
                            record_timing: false,
                        );
                    }
                }
            };
            (
                settle:
                source: $source:expr,
                status: $status:expr,
                transport: $transport:expr,
                witness: $witness:expr,
                dispatched: $dispatched:expr,
                evidence: $evidence:expr,
                req_snapshot: $req_snapshot:expr,
                resp_snapshot: $resp_snapshot:expr,
                observability_status: $obs_status:expr,
                terminal_timing: $terminal_timing:expr,
                release_after_error: $release_after_error:expr,
                error_stage: $error_stage:expr,
                error_msg: $error_msg:expr $(,)?
            ) => {{
                let mut policy_result =
                    run_direct_core_failure_policy!(@eval $source, $status, $witness, $dispatched);
                let local_retry_target = {
                    let candidate = &C::policy_target(&policy).candidate;
                    let overload_status = if $dispatched {
                        last_external_http
                            .as_ref()
                            .map(|w| w.status())
                            .or(Some($status))
                    } else {
                        None
                    };
                    let retry_decision =
                        routecodex_v3_error::backoff_chip::resolve_local_overload_retry(
                            &routecodex_v3_error::backoff_chip::V3LocalOverloadRetryFacts {
                                is_local: candidate.is_local,
                                wait_until_slot: candidate.concurrency_wait_until_slot,
                                is_terminal_exhaustion: policy_result.decision.action
                                    == routecodex_v3_error::V3Error05ExecutionAction::ProjectTerminal,
                                is_retryable_source: true,
                                status: overload_status,
                            },
                        )
                        .unwrap_or(
                            routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::PreserveTerminal,
                        );
                    if retry_decision
                        == routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::RetryWithBackoff
                    {
                        policy_result.decision.action =
                            routecodex_v3_error::V3Error05ExecutionAction::Reselect;
                        policy_result.retry_selected = None;
                        Some((
                            candidate.provider_id.clone(),
                            candidate.auth_alias.clone(),
                            candidate.concurrency_backoff_ladder_ms.clone(),
                        ))
                    } else {
                        None
                    }
                };
                match apply_v3_direct_policy_result(
                    policy_result,
                    C::policy_target(&policy),
                    C::ENTRY_PROTOCOL,
                    $transport,
                    provider_failure_event_sink,
                    &mut provider_failure_events,
                    total_attempts(&accumulator, send_attempts),
                    last_external_http.clone(),
                    &mut trace,
                    $req_snapshot,
                    $resp_snapshot,
                    runtime_source($error_stage, $error_msg),
                    &hook_registry,
                    V3DirectPolicyApplyOptions {
                        failed_attempt_evidence: $evidence,
                        observability_status: $obs_status,
                        terminal_timing: $terminal_timing,
                        release_after_error: $release_after_error,
                    },
                    fsm_driver.as_deref_mut(),
                ) {
                    V3DirectPolicyStepOutcome::Retry(next) => {
                        if let Some((provider_id, auth_alias, ladder)) = local_retry_target {
                            failed_candidates.clear_busy_candidates();
                            crate::operation_runner::plan_execution::execute_local_overload_backoff_retry(
                                &request_execution_control,
                                &provider_id,
                                &auth_alias,
                                ladder.as_deref(),
                            )
                            .await;
                            retry_selected = None;
                            continue;
                        }
                        // The consecutive-error ladder measures provider-boundary failures: a
                        // request-local failure outside the provider boundary (e.g. post-selection
                        // request build) must not advance the provider-side consecutive error
                        // counter nor consume a backoff wait. Reselection still proceeds.
                        if $dispatched {
                            consecutive_errors = consecutive_errors.saturating_add(1);
                            crate::operation_runner::plan_execution::sleep_consecutive_error_backoff(
                                consecutive_errors,
                                attempt_budget.residence_deadline(),
                            )
                            .await;
                        } else {
                            trace.push("V3ConsecutiveBackoffSkippedNotDispatched");
                        }
                        retry_selected = next;
                        continue;
                    }
                    V3DirectPolicyStepOutcome::Return(output) => return output,
                }
            }};
            (
                settle:
                source: $source:expr,
                status: $status:expr,
                transport: $transport:expr,
                witness: $witness:expr,
                dispatched: $dispatched:expr,
                evidence: $evidence:expr,
                req_snapshot: $req_snapshot:expr,
                resp_snapshot: $resp_snapshot:expr,
                observability_status: $obs_status:expr,
                record_timing: $record_timing:expr $(,)?
            ) => {{
                let release_fn = |trace: &mut Vec<&'static str>| {
                    C::release_after_error(
                        &control,
                        manifest,
                        C::server_id(&standardized),
                        &standardized,
                        C::request_id(&standardized),
                        trace,
                    )
                };
                run_direct_core_failure_policy!(
                    settle:
                    source: $source,
                    status: $status,
                    transport: $transport,
                    witness: $witness,
                    dispatched: $dispatched,
                    evidence: $evidence,
                    req_snapshot: Some($req_snapshot.value()),
                    resp_snapshot: $resp_snapshot.clone(),
                    observability_status: $obs_status,
                    terminal_timing: $record_timing.then_some((
                        &runtime_timing,
                        C::request_id(&standardized),
                        "direct_provider_terminal",
                    )),
                    release_after_error: Some(&release_fn),
                    error_stage: "V3Error05ExecutionDecision",
                    error_msg: "provider failure entered a non-provider Error05 lane",
                );
            }};
        }
        macro_rules! recover_post_selection_build_error {
            (@transport $expr:expr) => {
                match $expr {
                    Ok(value) => value,
                    Err(error) => recover_post_selection_build_error!(
                        runtime_source("V3Transport13ResponsesHttpRequest", error),
                        "V3Transport13ResponsesHttpRequest"
                    ),
                }
            };
            ($source_res:expr, $stage:expr) => {{
                let source = match $source_res {
                    Ok(source) => source,
                    Err(fault) => {
                        return direct_runtime_helpers_stream::source_failure_output(
                            Err(fault),
                            last_external_http.clone(),
                            trace,
                            &crate::hooks::register_responses_direct_hooks(),
                        );
                    }
                };
                if source.code == "invalid_provider_request_payload"
                    || !matches!(
                        source.source_kind,
                        V3ErrorSourceKind::RuntimeFailure | V3ErrorSourceKind::ProviderFailure
                    )
                {
                    return direct_runtime_helpers_stream::source_failure_output(
                        Ok(source),
                        last_external_http.clone(),
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    );
                }
                let source = if matches!(source.source_kind, V3ErrorSourceKind::RuntimeFailure) {
                    match crate::kernel::build_v3_direct_source_raised_external(
                        V3ErrorSourceKind::ProviderFailure,
                        $stage,
                        source.code.clone(),
                        source.message.clone(),
                        V3ExternalErrorLink {
                            kind: V3ExternalErrorKind::Provider,
                            status: None,
                            code: Some(source.code),
                            provider_id: Some(C::policy_target(&policy).candidate.provider_id.clone()),
                            upstream_request_id: None,
                            message: Some(source.message),
                        },
                    ) {
                        Ok(source) => source,
                        Err(fault) => {
                            return direct_runtime_helpers_stream::source_failure_output(
                                Err(fault),
                                last_external_http.clone(),
                                trace,
                                &crate::hooks::register_responses_direct_hooks(),
                            );
                        }
                    }
                } else {
                    source
                };
                if let Err(release_error) = C::release_after_error(
                    &control,
                    manifest,
                    C::server_id(&standardized),
                    &standardized,
                    C::request_id(&standardized),
                    &mut trace,
                ) {
                    return error_output(
                        release_error,
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    );
                }
                run_direct_core_failure_policy!(
                    settle:
                    source: source,
                    status: 502,
                    transport: "json",
                    witness: last_external_http.as_ref(),
                    dispatched: false,
                    evidence: None,
                    req_snapshot: None,
                    resp_snapshot: None,
                    observability_status: None,
                    terminal_timing: None,
                    release_after_error: None,
                    error_stage: $stage,
                    error_msg: "post-selection request build failure entered non-provider Error05 lane",
                );
            }};
        }
        use crate::kernel::V3DirectProviderRequestError;
        let observe = manifest.debug.snapshots || manifest.debug.codex_samples;
        let request_result = C::run_provider_request_with_control(
            &control,
            &policy,
            &projection_drop_context,
            retain_request_cipher,
            observe.then_some(&mut trace),
        )
        .unwrap_or_else(|| {
            C::request_hooks().run(
                C::policy_body(&policy).clone(),
                Arc::clone(&policy),
                *request_key_catalog,
                &projection_drop_context,
                retain_request_cipher,
                observe.then_some(&mut trace),
            )
        });
        let request = match request_result {
            Ok(request) => request,
            Err(V3DirectProviderRequestError::Projection(source)) => {
                recover_post_selection_build_error!(source, "V3RequestProjection")
            }
            Err(V3DirectProviderRequestError::Transport(source)) => {
                trace.push("V3Provider12ResponsesWirePayload");
                recover_post_selection_build_error!(source, "V3Transport13ResponsesHttpRequest")
            }
        };
        trace.push("V3Provider12ResponsesWirePayload");
        let client_response_wants_json = request.stream_intent
            == routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json;
        let provider_requires_upstream_sse = request.upstream_requires_sse;
        let custom_tool_function_binding = request.custom_tool_function_binding;
        let namespace_identities = request.namespace_identities;
        let transport_request = if client_identity_headers.is_empty() {
            request.transport
        } else {
            request
                .transport
                .with_client_identity_headers(&client_identity_headers)
        };
        let transport_request = if C::ENTRY_PROTOCOL == "responses" {
            transport_request
        } else {
            let provider_protocol = recover_post_selection_build_error!(@transport
                crate::hub_v1::provider_wire_protocol_for_selected_candidate(&selected.candidate)
            );
            recover_post_selection_build_error!(@transport
                crate::hub_v1::bind_v3_selected_business_auth_kind(
                    manifest,
                    &selected.candidate,
                    provider_protocol,
                    transport_request,
                )
            )
        };
        let handoff_scope = recover_post_selection_build_error!(@transport
            C::provider_transport_handoff_scope(&standardized)
        );
        let transport_request = recover_post_selection_build_error!(@transport
            transport_request.with_handoff_scope(handoff_scope)
        );
        trace.push("V3Transport13ResponsesHttpRequest");
        provider_request_snapshot =
            crate::attempt_recovery::ProviderRequestEvidence::retain(&transport_request);
        let attempt_images = (C::ENTRY_PROTOCOL == "responses")
            .then(|| {
                crate::hub_v1::skeleton::unified_attempt::capture_attempt_images(
                    &request_execution_control,
                    transport_request.body(),
                    crate::hub_v1::V3HubProviderWireProtocol::Responses,
                )
            })
            .flatten();
        let mut transport_request = transport_request;
        let refill_scope = crate::refill_history::V3RefillScope::Direct {
            retain_request_cipher,
        };
        let refill_input_len = match transport_request.body().get("input") {
            Some(serde_json::Value::Array(input)) => input.len(),
            Some(serde_json::Value::String(_)) => 1,
            _ => 0,
        };
        if C::ENTRY_PROTOCOL == "responses"
            && request_origin_kind == crate::operation_runner::V3RequestOriginKind::InternalFollowup
        {
            if let Err(error) = (hook_registry.restore_direct_refill_history)(
                transport_request.body_mut(),
                &request_execution_control,
                &selected.candidate.active_key_identity(),
                refill_scope,
            ) {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("ResponsesDirectProviderTransportHook", error),
                    None,
                    trace,
                    &hook_registry,
                );
            }
        }
        let attempt_timeout =
            crate::kernel::default_transport::responses_direct_transport_send_timeout(
                manifest,
                &C::policy_target(&policy).candidate.provider_id,
                transport_request.stream_intent(),
            );
        let (transport_result, dispatched) = match failed_candidates
            .prepare_and_dispatch_provider_attempt(
                transport,
                manifest,
                C::request_id(&standardized),
                "direct_send",
                crate::kernel::default_transport::V3_DIRECT_TRANSPORT_HANG_REASON,
                C::policy_target(&policy),
                expanded.as_ref(),
                active_keys.as_ref(),
                active_episode.as_mut(),
                &request_execution_control,
                &provider_health,
                &direct_failure_session_scope,
                &runtime_timing,
                now_epoch_ms.saturating_add(active_dispatch_clock.elapsed().as_millis() as u64),
                !request_is_compaction,
                attempt_timeout,
                transport_request,
            )
            .await
        {
            Ok(
                crate::hub_v1::skeleton::unified_attempt::V3SharedDispatchOutcome::SkipCandidate,
            ) => {
                continue;
            }
            Ok(crate::hub_v1::skeleton::unified_attempt::V3SharedDispatchOutcome::Completed {
                result,
                dispatched,
                ..
            }) => (result, dispatched),
            Err(error) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3ProviderHealthStateMutated", error),
                    last_external_http,
                    trace,
                    &crate::hooks::register_responses_direct_hooks(),
                )
            }
        };
        if dispatched {
            send_attempts = match crate::hub_v1::skeleton::unified_attempt::admit_dispatched_attempt(
                true,
                &mut last_external_http,
                &attempt_budget,
                fsm_driver.as_deref_mut(),
                "direct-generic",
            ) {
                Ok(attempts) => attempts,
                Err(error) => {
                    if let Err(release_error) = C::release_after_error(
                        &control,
                        manifest,
                        C::server_id(&standardized),
                        &standardized,
                        C::request_id(&standardized),
                        &mut trace,
                    ) {
                        return error_output(
                            release_error,
                            trace,
                            &crate::hooks::register_responses_direct_hooks(),
                        );
                    }
                    return direct_runtime_helpers_stream::source_failure_output(
                        direct_runtime_helpers_stream::direct_attempt_budget_error_source(error),
                        None,
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    );
                }
            };
        }
        let provider_raw =
            match crate::hub_v1::skeleton::unified_attempt::settle_transport_result_witness(
                transport_result,
                total_attempts(&accumulator, send_attempts),
                provider_request_snapshot.value(),
                &mut last_external_http,
                &runtime_timing,
                C::request_id(&standardized),
                None,
                Some("direct_transport_error"),
            ) {
                Ok(raw) => raw,
                Err(settled_err) => {
                    let (error, failed_attempt_evidence) =
                        settled_err.into_provider_error_and_evidence();
                    let hang = C::ENTRY_PROTOCOL == "responses"
                        && matches!(
                            &error,
                            V3ProviderError::Transport { reason, .. }
                                if reason == crate::kernel::default_transport::V3_DIRECT_TRANSPORT_HANG_REASON
                                    || routecodex_v3_error::is_v3_provider_response_header_timeout_reason(
                                        reason,
                                    )
                        );
                    let source = match build_v3_provider_error_source(
                        "V3Transport13ResponsesHttpRequest",
                        error,
                    ) {
                        Ok(source) => source,
                        Err(fault) => {
                            let mut observability = build_v3_direct_runtime_observability(
                                C::policy_target(&policy),
                                C::ENTRY_PROTOCOL,
                                if C::body(&standardized)
                                    .get("stream")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(false)
                                {
                                    "sse"
                                } else {
                                    "json"
                                },
                                None,
                                "failed",
                                provider_failure_events.clone(),
                            );
                            observability.attempts =
                                Some(total_attempts(&accumulator, send_attempts));
                            return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                                Err(fault),
                                last_external_http,
                                trace,
                                &hook_registry,
                                Some(observability),
                                Some(provider_request_snapshot.value()),
                                None,
                            );
                        }
                    };
                    if source.source_kind != V3ErrorSourceKind::ProviderFailure
                        && !routecodex_v3_error::is_v3_recoverable_response_processing_source(
                            &source,
                        )
                    {
                        return error_output(source, trace, &hook_registry);
                    }
                    let source = if hang {
                        let mut source = source;
                        source.code = crate::kernel::V3_TRANSIENT_TRANSPORT_HANG_CODE.to_string();
                        source
                    } else {
                        source
                    };
                    let failure_status = source
                        .external_error
                        .as_ref()
                        .and_then(|error| error.provider_http_status())
                        .unwrap_or(502);
                    run_direct_core_failure_policy!(
                        settle:
                        source: source,
                        status: failure_status,
                        transport: "json",
                        witness: last_external_http.as_ref().filter(|_| dispatched),
                        dispatched: dispatched,
                        evidence: failed_attempt_evidence,
                        req_snapshot: provider_request_snapshot,
                        resp_snapshot: provider_response_snapshot,
                        observability_status: None::<u16>,
                        record_timing: true,
                    );
                }
            };
        let provider_response_is_stream = provider_raw.body_kind()
            == routecodex_v3_provider_responses::V3ProviderResponseBodyKind::Sse;
        if C::ENTRY_PROTOCOL == "responses" && !provider_response_is_stream {
            runtime_timing.finish_external_nonfatal(
                C::request_id(&standardized),
                "direct_nonstream_response",
            );
        }
        trace.push("V3ProviderResp14Raw");
        if let Some(driver) = fsm_driver.as_deref_mut() {
            if let Err(error) = driver.mark_buffering() {
                let mut fault = direct_runtime_helpers_stream::build_direct_fault_output(
                    direct_runtime_helpers_stream::sdk_fault_leaf_source(
                        "V3ProviderResp14Raw",
                        error,
                    ),
                    None,
                    crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                        None,
                        last_external_http,
                    ),
                    trace,
                    None,
                    Some(provider_request_snapshot.value()),
                    provider_response_snapshot,
                );
                fault.request_execution_control = Some(request_execution_control);
                return fault;
            }
        }
        // The upstream answered: from this instant its head is real evidence,
        let refill_capture = (C::ENTRY_PROTOCOL == "responses"
            && request_execution_control.refill_used()
                < crate::hub_v1::v3_chat_process_refill_max_consecutive())
        .then(|| {
            super::direct_execution_control::DirectRefillCapture::new(
                selected.candidate.active_key_identity(),
                refill_scope,
            )
        });
        let mut json_has_source_summary = false;
        if let Some(body) = provider_raw.json_body() {
            let capture_snapshot =
                crate::hub_v1::skeleton::unified_attempt::should_capture_provider_snapshot(
                    manifest,
                    &request_execution_control,
                    "provider-response",
                );
            if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(body) {
                if let Some(capture) = &refill_capture {
                    capture.capture(&parsed);
                }
                json_has_source_summary =
                    crate::hub_v1::has_v3_source_explicit_nonempty_summary(&parsed);
                provider_response_snapshot = capture_snapshot.then(|| {
                    json!({
                        "status": provider_raw.status(),
                        "providerId": provider_raw.provider_id(),
                        "bodyKind": "json",
                        "body": parsed,
                    })
                });
            } else {
                provider_response_snapshot = capture_snapshot.then(|| {
                    json!({
                        "status": provider_raw.status(),
                        "providerId": provider_raw.provider_id(),
                        "bodyKind": "json",
                        "body": json!({"rawBody": String::from_utf8_lossy(body)}),
                    })
                });
            }
            if C::ENTRY_PROTOCOL == "responses" {
                last_external_http = Some(V3ExternalHttpWitness::new(
                    provider_raw.status(),
                    provider_raw
                        .headers()
                        .iter()
                        .map(|header| (header.name.clone(), header.value.clone()))
                        .collect(),
                    body.to_vec(),
                ));
            }
        }
        if C::ENTRY_PROTOCOL != "responses" && provider_raw.status() >= 400 {
            let provider_status = provider_raw.status();
            let provider_name = provider_raw.provider_id().to_string();
            let response_headers = provider_raw
                .headers()
                .iter()
                .map(|header| (header.name.clone(), header.value.clone()))
                .collect();
            let (response_body, body_read_failure) = match provider_raw.into_body_bytes().await {
                Ok(body) => (Some(body), None),
                Err(error) => (None, Some(error.to_string())),
            };
            let witness = V3ExternalHttpWitness::new(
                provider_status,
                response_headers,
                response_body.as_ref().cloned().unwrap_or_default(),
            );
            last_external_http = Some(match body_read_failure.as_deref() {
                Some(reason) => witness.with_body_read_failure(reason),
                None => witness,
            });
            let provider_detail = response_body
                .and_then(|body| {
                    serde_json::from_slice::<serde_json::Value>(&body)
                        .ok()
                        .and_then(|value| {
                            value
                                .pointer("/error/message")
                                .or_else(|| value.pointer("/message"))
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                        })
                        .or_else(|| {
                            String::from_utf8(body)
                                .ok()
                                .filter(|text| !text.trim().is_empty())
                                .map(|text| text.chars().take(512).collect())
                        })
                })
                .or(body_read_failure);
            runtime_timing.finish_external_nonfatal(
                C::request_id(&standardized),
                "direct_provider_http_error",
            );
            let source = match crate::kernel::build_v3_direct_source_raised_external(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                format!("provider_http_{provider_status}"),
                provider_detail.as_deref().map_or_else(
                    || format!("provider {provider_name} returned {provider_status}"),
                    |detail| {
                        format!("provider {provider_name} returned {provider_status}: {detail}")
                    },
                ),
                V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: Some(provider_status),
                    code: Some(format!("HTTP_{provider_status}")),
                    provider_id: Some(provider_name),
                    upstream_request_id: None,
                    message: Some(provider_detail.as_deref().map_or_else(
                        || format!("provider returned HTTP {provider_status}"),
                        |detail| format!("provider returned HTTP {provider_status}: {detail}"),
                    )),
                },
            ) {
                Ok(source) => source,
                Err(fault) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        Err(fault),
                        last_external_http.clone(),
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    );
                }
            };
            run_direct_core_failure_policy!(
                settle:
                source: source,
                status: provider_status,
                transport: "json",
                witness: last_external_http.as_ref(),
                dispatched: true,
                evidence: None,
                req_snapshot: provider_request_snapshot,
                resp_snapshot: provider_response_snapshot,
                observability_status: Some(provider_status),
                record_timing: false,
            );
        }
        let provider_status = provider_raw.status();
        let response_projection_context =
            match crate::kernel::v3_direct_protocol_codec::build_direct_response_compat_context(
                C::policy_target(&policy),
                namespace_identities,
                tool_thinking_enabled,
                C::tool_thinking_turn_context(&standardized).clone(),
                custom_tool_function_binding.clone(),
            ) {
                Ok(context) => context,
                Err(error) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source("V3DirectResp14ProviderCompat", error),
                        last_external_http.clone(),
                        trace,
                        &crate::hooks::register_responses_direct_hooks(),
                    )
                }
            };
        let response_projection_context =
            response_projection_context.with_runtime_timing(runtime_timing.clone());
        let direct_namespace_tool_identities = response_projection_context
            .namespace_tool_identities
            .clone();
        let direct_dsml_context =
            crate::direct_response_hooks::V3DirectDsmlContext::from_request_with_aliases(
                C::body(&standardized),
                &direct_namespace_tool_identities,
            );
        let projection_status = if C::ENTRY_PROTOCOL == "responses" {
            provider_status
        } else {
            502
        };
        let projection_transport =
            if C::ENTRY_PROTOCOL == "responses" && provider_response_is_stream {
                "sse"
            } else {
                "json"
            };
        let mut response_projection = run_direct_core_failure_policy!(
            @source_or_settle
            result: C::run_response_projection_with_control(
                &control,
                provider_raw,
                response_projection_context,
            )
            .await,
            status: projection_status,
            transport: projection_transport,
            finish_timing_if_active: false,
            finish_projection_timing: C::ENTRY_PROTOCOL != "responses" || provider_response_is_stream,
            req_snapshot: provider_request_snapshot,
            resp_snapshot: provider_response_snapshot,
        );
        if C::ENTRY_PROTOCOL == "responses" {
            trace.push("V3DirectResp14ProviderProjectionPrepared");
        }
        let attempt_body = std::mem::replace(
            &mut response_projection.attempt_payload.body,
            V3ProviderAttemptBody::Bytes(Vec::new()),
        );
        let upstream_sse_attempt = matches!(&attempt_body, V3ProviderAttemptBody::Sse(_));
        let fold_upstream_sse_to_json = upstream_sse_attempt
            && client_response_wants_json
            && provider_requires_upstream_sse
            && C::ENTRY_PROTOCOL == "openai_chat";
        let (client_body, attempt_success_receipt) = match attempt_body {
            V3ProviderAttemptBody::Sse(stream) => {
                let client_transport = if fold_upstream_sse_to_json {
                    "json"
                } else {
                    "sse"
                };
                let prepared = if C::ENTRY_PROTOCOL == "responses" {
                    let stream_observation = response_projection
                        .stream_observation
                        .clone()
                        .unwrap_or_default();
                    response_projection.stream_observation = Some(stream_observation.clone());
                    direct_runtime_helpers_stream::project_and_collect_direct_sse_attempt(
                        stream,
                        stream_observation,
                        runtime_timing.clone(),
                        manifest,
                        C::server_id(&standardized),
                        C::request_id(&standardized),
                        &response_projection.compat_plan,
                        &direct_dsml_context,
                        direct_namespace_tool_identities,
                        &hook_registry,
                        &direct_failure_session_scope,
                        attempt_budget.clone(),
                        refill_capture.clone(),
                    )
                    .await
                    .map(V3ClientBody::CommittedSse)
                } else {
                    let target_observation = bind_direct_sse_stream_observation(
                        &mut response_projection.stream_observation,
                    );
                    let projected = crate::kernel::wrap_direct_sse_provider_event_json_observation_stream_with_compat_hook(
                        stream,
                        target_observation.clone(),
                        runtime_timing.clone(),
                        false,
                        response_projection.compat_plan.provider_protocol,
                        response_projection.compat_plan.has_block(
                            crate::direct_response_hooks::V3DirectResponseCompatBlock::DeepseekConsoleGoResponseShape,
                        ),
                        response_projection.compat_plan.has_block(
                            crate::direct_response_hooks::V3DirectResponseCompatBlock::ThinkingTags,
                        ) && response_projection.compat_plan.provider_protocol
                            == V3HubProviderWireProtocol::Responses,
                        response_projection
                            .compat_plan
                            .has_block(
                                crate::direct_response_hooks::V3DirectResponseCompatBlock::ProviderResponseCompat,
                            )
                            .then(|| {
                                response_projection
                                    .compat_plan
                                    .provider_response_compat_profile()
                            })
                            .flatten()
                            .map(ToOwned::to_owned),
                        response_projection
                            .compat_plan
                            .custom_tool_function_binding
                            .clone(),
                        hook_registry.direct_sse_typed_hooks(),
                        tool_thinking_enabled,
                        Some(C::request_id(&standardized).to_owned()),
                        direct_namespace_tool_identities,
                        None,
                    );
                    collect_direct_sse_attempt(
                        projected,
                        response_projection.compat_plan.provider_protocol,
                        attempt_budget.clone(),
                        Some(manifest),
                        Some(C::request_id(&standardized)),
                        Some((&hook_registry, &direct_dsml_context)),
                        !fold_upstream_sse_to_json,
                    )
                    .await
                    .and_then(|attempt| {
                        if fold_upstream_sse_to_json {
                            frame_direct_sse_attempt_as_json(attempt).map(V3ClientBody::Json)
                        } else {
                            seal_direct_sse_attempt(
                                response_projection.compat_plan.provider_protocol,
                                attempt,
                            )
                            .map(V3ClientBody::CommittedSse)
                        }
                    })
                };
                let client_body = run_direct_core_failure_policy!(
                    @source_or_settle
                    result: prepared,
                    status: provider_status,
                    transport: client_transport,
                    finish_timing_if_active: true,
                    finish_projection_timing: false,
                    req_snapshot: provider_request_snapshot,
                    resp_snapshot: provider_response_snapshot,
                );
                let receipt = match &client_body {
                    V3ClientBody::CommittedSse(committed) => {
                        V3AttemptSuccessReceipt::from_sealed_sse_attempt(committed)
                    }
                    _ => {
                        trace.push("V3ServerRespOutbound06ClientFrame");
                        V3AttemptSuccessReceipt::from_buffered_terminal_attempt()
                    }
                };
                (client_body, receipt)
            }
            V3ProviderAttemptBody::Json(mut body) => {
                let normalization = if C::ENTRY_PROTOCOL == "responses" {
                    hook_registry
                        .project_complete_direct_json(&mut body, &direct_dsml_context)
                        .map_err(crate::hooks::direct_complete_response_error_source)
                        .and_then(|()| {
                            crate::direct_response_hooks::project_v3_direct_json_response(
                                &mut body,
                                crate::shared_parts::v3_strip_client_response_id_enabled_for_server(
                                    manifest,
                                    C::server_id(&standardized),
                                ),
                                response_projection.compat_plan.provider_protocol,
                            )
                        })
                } else {
                    hook_registry
                        .project_complete_direct_json(&mut body, &direct_dsml_context)
                        .map_err(crate::hooks::direct_complete_response_error_source)
                };
                let frame = normalization.and_then(|()| {
                    prepare_direct_json_response_frame(
                        body,
                        response_projection.compat_plan.provider_protocol,
                        C::policy_target(&policy).candidate.provider_id.clone(),
                        provider_status,
                    )
                });
                let body = match frame {
                    Ok(framed) => framed,
                    Err(source) => {
                        runtime_timing.finish_external_if_active_nonfatal(
                            C::request_id(&standardized),
                            "direct_json_frame_failed",
                        );
                        let source = match source {
                            Ok(source) => source,
                            Err(fault) => {
                                return direct_runtime_helpers_stream::source_failure_output(
                                    Err(fault),
                                    last_external_http.clone(),
                                    trace,
                                    &hook_registry,
                                )
                            }
                        };
                        let frame_failure_status =
                            direct_json_frame_failure_status(&source, provider_status);
                        run_direct_core_failure_policy!(
                            settle:
                            source: source,
                            status: frame_failure_status,
                            transport: "json",
                            witness: last_external_http.as_ref(),
                            dispatched: true,
                            evidence: None,
                            req_snapshot: Some(provider_request_snapshot.value()),
                            resp_snapshot: provider_response_snapshot.clone(),
                            observability_status: None,
                            terminal_timing: None,
                            release_after_error: None,
                            error_stage: "V3Error05ExecutionDecision",
                            error_msg: "post-hook admission entered a non-provider Error05 lane",
                        );
                    }
                };
                trace.push("V3ServerRespOutbound06ClientFrame");
                (
                    V3ClientBody::Json(body),
                    V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
                )
            }
            V3ProviderAttemptBody::Bytes(body) => (
                V3ClientBody::Bytes(body),
                V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
            ),
        };
        let mut client_headers = std::mem::take(&mut response_projection.attempt_payload.headers);
        if fold_upstream_sse_to_json {
            client_headers.insert("content-type".to_string(), "application/json".to_string());
        }
        let client_payload = V3Resp15ClientPayload {
            status: response_projection.attempt_payload.status,
            headers: client_headers,
            body: client_body,
        };
        let live_client_sse = matches!(&client_payload.body, V3ClientBody::Sse(_));
        if let Err(commit_error) = C::commit_after_response(
            &attempt_success_receipt,
            &control,
            manifest,
            C::server_id(&standardized),
            &standardized,
            C::request_id(&standardized),
            &mut trace,
        ) {
            return error_output(commit_error, trace, &hook_registry);
        }
        if let Err((stage, error)) = failed_candidates.settle_attempt_success_full(
            &attempt_success_receipt,
            &provider_health,
            &request_execution_control,
            &direct_failure_session_scope,
            C::policy_target(&policy),
            active_keys.as_deref(),
            active_episode.as_mut(),
            route_policy_pending.as_ref(),
            C::request_id(&standardized),
            "direct_complete",
            now_epoch_ms,
            !provider_health_neutral && (C::ENTRY_PROTOCOL == "responses" || provider_status < 400),
            provider_status < 400,
        ) {
            return direct_runtime_helpers_stream::source_failure_output(
                runtime_source(stage, error),
                last_external_http.clone(),
                trace,
                &hook_registry,
            );
        }
        if C::ENTRY_PROTOCOL == "responses" {
            trace.push("V3DirectResp15ClientPayloadReady");
            trace.push("V3Resp15ClientPayload");
        }
        let mut observability = build_v3_direct_runtime_observability(
            C::policy_target(&policy),
            C::ENTRY_PROTOCOL,
            v3_direct_client_transport_label(&client_payload),
            Some(provider_status),
            "completed",
            provider_failure_events.clone(),
        );
        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
        if C::ENTRY_PROTOCOL == "responses" {
            observability.timing = match crate::kernel::finish_v3_direct_runtime_timing(
                upstream_sse_attempt,
                live_client_sse,
                response_projection.stream_observation.as_ref(),
                &runtime_timing,
            ) {
                Ok(timing) => timing,
                Err(source) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        source,
                        last_external_http.clone(),
                        trace,
                        &hook_registry,
                    )
                }
            };
        } else if upstream_sse_attempt && !fold_upstream_sse_to_json {
            observability.timing = match response_projection.stream_observation.as_ref() {
                Some(observation) => match observation.snapshot() {
                    Ok(snapshot) => snapshot.timing,
                    Err(error) => {
                        eprintln!(
                            "[runtime-timing] non-fatal observation snapshot warning req={}: {error}",
                            C::request_id(&standardized)
                        );
                        None
                    }
                },
                None => None,
            };
        } else {
            runtime_timing.finish_external_if_active_nonfatal(
                C::request_id(&standardized),
                "direct_complete",
            );
            observability.timing = runtime_timing
                .finish_runtime_nonfatal(C::request_id(&standardized), "direct_complete");
        }
        if let Some(generation) = compaction_turn_limit_generation.filter(|_| {
            !provider_health_neutral
                && (C::ENTRY_PROTOCOL == "responses" || (200..300).contains(&provider_status))
                && direct_compaction_completed(&client_payload.body, request_purpose)
        }) {
            provider_health.clear_turn_limits_after_compaction(
                &direct_failure_session_scope,
                generation,
                &attempt_success_receipt,
            );
        }
        if C::ENTRY_PROTOCOL == "responses" {
            if let Some(capture) = refill_capture {
                if let Err(error) = capture.publish(&request_execution_control, refill_input_len) {
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source("V3DirectResp14ProviderProjectionPrepared", error),
                        None,
                        trace,
                        &hook_registry,
                    );
                }
            }
            if !live_client_sse {
                crate::hub_v1::skeleton::unified_attempt::record_attempt_images_success(
                    &request_execution_control,
                    &attempt_success_receipt,
                    attempt_images,
                );
            }
        }
        if json_has_source_summary {
            bind_direct_sse_stream_observation(&mut response_projection.stream_observation)
                .record_source_summary_observed();
        }
        let output = V3ResponsesDirectRuntimeOutput {
            client_payload,
            terminal_disposition: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            provider_request_snapshot: crate::attempt_recovery::capture_snapshot_stage(
                manifest,
                "provider-request",
            )
            .then(|| provider_request_snapshot.value()),
            provider_response_snapshot,
            node_trace: trace,
            error_chain: None,
            observability: Some(observability),
            stream_observation: response_projection.stream_observation,
            protocol_relay_handoff: None,
            request_execution_control: Some(request_execution_control),
        };
        if let Some(driver) = fsm_driver.as_deref_mut() {
            if let Err(error) = driver.mark_committing() {
                return super::direct_execution_fault(
                    "V3DirectResp15ClientPayloadReady",
                    error,
                    output,
                );
            }
        }
        return output;
    }
}

pub(crate) fn bind_direct_sse_stream_observation(
    observation: &mut Option<V3RuntimeStreamObservation>,
) -> V3RuntimeStreamObservation {
    let bound = observation.clone().unwrap_or_default();
    *observation = Some(bound.clone());
    bound
}
