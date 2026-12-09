use crate::direct_response_hooks::V3DirectResponseCompatBlock;
use crate::execution_control::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use crate::hooks::{build_v3_provider_error_source, V3HookRegistry};
use crate::hub_v1::{
    record_v3_provider_sse_json_frame_for_protocol, V3HubProviderWireProtocol,
    V3RuntimeObservability, V3RuntimeProviderFailureEventSink, V3RuntimeProviderFailureObservation,
    V3RuntimeRouteSelectionEventSink, V3RuntimeStreamObservation,
};
use crate::nodes::*;
use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;
use crate::runtime_timing::{V3RuntimeObservabilityAccumulator, V3RuntimeTimingState};
use crate::shared_parts::V3ProviderAttemptBody;
use async_trait::async_trait;
use futures_util::{stream, StreamExt};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_debug::{V3DebugError, V3DebugRuntime, V3DryRunFixture};
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    V3Error01SourceRaised, V3Error05ExecutionAction, V3Error05ExecutionDecision,
    V3Error06ClientProjected, V3ErrorActionScope, V3ErrorHandlingCenter, V3ErrorSourceKind,
    V3ExternalErrorKind, V3ExternalErrorLink, V3ExternalHttpWitness, V3ProviderFailureSessionScope,
    V3ProviderTerminalDisposition, V3_ERROR_CHAIN_NODE_IDS, V3_TRANSIENT_TRANSPORT_HANG_CODE,
};
use routecodex_v3_provider_responses::{
    ReqwestResponsesTransport, ResponsesTransport, V3ProviderAvailabilityReader, V3ProviderError,
    V3ProviderFailureRecord, V3ProviderResp14Raw, V3ProviderResponseBodyKind,
    V3ProviderResponseHeader, V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk,
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03, SseField, SseIncrementalDecoder,
    SseTransportIn03ValidatedFrameStream, SseTransportLimits,
};
use routecodex_v3_target::{V3ActiveKeyEpisode, V3TargetCandidate};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

pub mod direct_request_key_hooks;
#[path = "kernel/direct_runtime_helpers_stream.rs"]
pub(crate) mod direct_runtime_helpers_stream;
#[cfg(test)]
pub(crate) use crate::runtime_timing::V3RuntimeTimingSummary;
#[cfg(test)]
pub(crate) use direct_runtime_helpers::{
    record_v3_direct_provider_failure_record, run_v3_direct_provider_failure_policy,
};
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub use direct_runtime_helpers_stream::v3_test_set_direct_sse_frame_fault;
pub(crate) use direct_runtime_helpers_stream::{
    candidate_key,
    wrap_direct_sse_provider_event_json_observation_stream_with_compat as wrap_direct_sse_provider_event_json_observation_stream_with_compat_hook,
};
#[cfg(test)]
pub(crate) use direct_runtime_helpers_stream::{
    collect_direct_sse_attempt_after_terminal, direct_attempt_store_error_source,
    sdk_fault_leaf_source, source_failure_output_with_observability_and_snapshots,
    target_exhausted_output_with_observability, test_direct_sse_attempt_stream,
    wrap_direct_sse_provider_event_json_observation_stream,
};
pub(crate) use direct_runtime_helpers_stream::{
    direct_runtime_allowed_execution_modes, error_output, relay_handoff_output,
    require_static_hooks, runtime_source, total_attempts, validate_initial_direct_plan,
};
#[cfg(test)]
pub(crate) use direct_state::V3DirectDebugNodePublication;
#[path = "kernel/direct_response_thinking_compat.rs"]
mod direct_response_thinking_compat;
pub(crate) use direct_response_thinking_compat::{
    rewrite_v3_direct_thinking_attempt, wrap_v3_direct_responses_thinking_tag_consumer_stream,
};
#[path = "kernel/direct_protocol_plan.rs"]
mod direct_protocol_plan;
#[cfg(test)]
pub(crate) use direct_protocol_plan::execute_v3_responses_direct_runtime_kernel_with_transport_debug_core;
pub(crate) use direct_protocol_plan::protocol_candidate_keys_for_decision_mode;
pub use direct_protocol_plan::{
    execute_v3_responses_direct_dry_run_runtime,
    execute_v3_responses_direct_dry_run_runtime_with_client_identity,
    execute_v3_responses_direct_dry_run_runtime_with_initial_target,
    plan_v3_responses_protocol_execution_with_provider_health,
    plan_v3_responses_protocol_execution_with_recovery,
};
pub(crate) use direct_state::protocol_plan_operator_fault;
mod direct_client_sse_collapse;
mod direct_execution_control;
mod direct_runtime_timing;
mod direct_sse_consumers;
use direct_execution_control::resolve_v3_direct_request_execution_control;
use direct_runtime_timing::finish_v3_direct_runtime_timing;
pub(crate) use direct_sse_consumers::V3DirectSseTypedHookCatalog;
mod v3_direct_gemini_codec;
mod v3_direct_protocol_codec;
pub use crate::operation_runner::provider_request::{
    V3DirectProviderRequest, V3DirectProviderRequestError,
};
pub use v3_direct_gemini_codec::V3GeminiDirectCodec;
pub use v3_direct_protocol_codec::{
    V3ChatDirectCodec, V3DirectProtocolCodec, V3DirectResponseProjectionFuture,
};
mod v3_direct_anthropic_codec;
pub use v3_direct_anthropic_codec::{
    V3AnthropicDirect11Policy, V3AnthropicDirectCodec, V3Req04StandardizedAnthropic,
};
#[path = "kernel/default_transport.rs"]
mod default_transport;
pub use default_transport::{
    default_provider_transport_handoff_checkpoints, default_responses_transport,
    restore_default_provider_transport_handoff_checkpoints,
};
mod direct_kernel_entrypoints;
mod direct_state;
pub use direct_kernel_entrypoints::{
    execute_v3_responses_direct_runtime_kernel,
    execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug,
    execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target,
};
use direct_state::V3ResponsesDirectRuntimeCoreState;
pub(crate) use direct_state::V3ResponsesRefillPrefix;
pub use direct_state::{
    project_v3_protocol_execution_plan_failure, V3ResponsesDirectRuntimeOutput,
    V3ResponsesDirectRuntimeSharedState, V3ResponsesProtocolExecutionPlan,
    V3ResponsesProtocolExecutionPlanFailure, V3ResponsesProtocolRelayHandoff,
};
pub(crate) fn finalize_direct_runtime_output(
    driver: &mut crate::operation_runner::V3RequestExecutionDriver,
    output: V3ResponsesDirectRuntimeOutput,
) -> V3ResponsesDirectRuntimeOutput {
    let is_business_commit = output.error_chain.is_none()
        && output.protocol_relay_handoff.is_none()
        && output.terminal_disposition.is_none();
    let reason = crate::operation_runner::derive_request_finalize_reason(
        is_business_commit,
        output.protocol_relay_handoff.is_some(),
        output.terminal_disposition.as_ref(),
        output.diagnostic_source.as_ref(),
    );
    let _ = driver.finalize(reason);
    output
}

async fn execute_v3_responses_direct_runtime_kernel_core<T: ResponsesTransport + ?Sized>(
    state: V3ResponsesDirectRuntimeCoreState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
) -> V3ResponsesDirectRuntimeOutput {
    let mut fsm_driver = crate::operation_runner::V3RequestExecutionDriver::start(
        raw.request_id.clone(),
        format!("responses-direct-{}", raw.request_id),
        state.request_origin_kind,
    )
    .ok();
    let output = Box::pin(execute_v3_responses_direct_runtime_kernel_core_resident(
        state,
        manifest,
        raw,
        hook_registry,
        transport,
    ))
    .await;
    if let Some(driver) = fsm_driver.as_mut() {
        finalize_direct_runtime_output(driver, output)
    } else {
        output
    }
}

async fn execute_v3_responses_direct_runtime_kernel_core_resident<
    T: ResponsesTransport + ?Sized,
>(
    state: V3ResponsesDirectRuntimeCoreState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
) -> V3ResponsesDirectRuntimeOutput {
    let accumulator = state
        .observability_accumulator
        .clone()
        .unwrap_or_else(V3RuntimeObservabilityAccumulator::start);
    let runtime_timing = accumulator.timing();
    let mut trace = vec!["V3Config05ManifestPublished", "V3Server03HttpRequestRaw"];
    require_static_hooks(&hook_registry);
    let V3ResponsesDirectRuntimeCoreState {
        client_identity_headers,
        now_epoch_ms,
        provider_health,
        active_keys,
        initial_selected_target,
        initial_expanded,
        initial_request_local_excluded_candidates,
        initial_request_local_busy_candidates: _,
        initial_route_policy_scope,
        initial_route_policy_pending,
        initial_protocol_decision,
        initial_standardized_request,
        request_origin_kind,
        initial_plan_trace,
        provider_health_neutral,
        allow_exhaustion_rescue_probe,
        provider_failure_event_sink,
        route_selection_event_sink,
        observability_accumulator: _,
        request_execution_control,
    } = state;

    // stage-3 丢弃记录要写「客户端原始值」，必须在 Req04 归一化之前取句柄：
    // `standardized.body` 之后会被 control prepare 与 before-send 改写。
    let client_original_body = std::sync::Arc::new(raw.body.clone());
    let initial_selected_target_present = initial_selected_target.is_some();
    let preplanned = initial_selected_target_present
        || initial_expanded.is_some()
        || initial_protocol_decision.is_some();
    let (mut standardized, request_execution_control, fresh_ingress) = if preplanned {
        let standardized = match initial_standardized_request {
            Some(standardized) => {
                if standardized.request_id != raw.request_id
                    || standardized.execution_id != raw.execution_id
                    || standardized.server_id != raw.server_id
                    || standardized.port != raw.port
                    || standardized.pipeline_id != raw.pipeline_id
                    || standardized.failure_session_scope != raw.failure_session_scope
                    || standardized.endpoint != raw.path
                    || standardized.method != raw.method
                    || standardized.request_purpose != raw.request_purpose
                {
                    return direct_runtime_helpers_stream::source_failure_output(
                        crate::shared_parts::direct_plain_error(
                            V3ErrorSourceKind::InvalidRequest,
                            "V3Req04StandardizedResponses",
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
                build_v3_req_04_standardized_responses_from_v3_server_03,
                |standardized| &mut standardized.body,
            ) {
                Ok(standardized) => standardized,
                Err(error) => {
                    trace.push("V3Req04StandardizedResponses");
                    return direct_runtime_helpers_stream::source_failure_output(
                        runtime_source("V3Req04StandardizedResponses", error),
                        None,
                        trace,
                        &hook_registry,
                    );
                }
            },
        };
        trace.push("V3Req04StandardizedResponses");
        let request_execution_control = match resolve_v3_direct_request_execution_control(
            request_execution_control,
            manifest,
            &standardized.server_id,
        ) {
            Ok(control) => control,
            Err(source) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    source,
                    None,
                    trace,
                    &hook_registry,
                )
            }
        };
        (standardized, request_execution_control, None)
    } else {
        struct DirectIngressPreparation {
            request_execution_control: V3RequestExecutionControl,
            provider_health: V3ProviderFailureRuntimeHealth,
            compaction_turn_limit_generation: Option<u64>,
            request_is_compaction: bool,
        }

        let planned_manifest = std::sync::Arc::new(manifest.clone());
        let control_manifest = std::sync::Arc::clone(&planned_manifest);
        let fresh_health = provider_health.clone();
        let ingress = match crate::operation_runner::run_v3_direct_request_ingress(
            raw,
            request_origin_kind,
            build_v3_req_04_standardized_responses_from_v3_server_03,
            |standardized| &mut standardized.body,
            move |standardized| {
                let request_execution_control = match resolve_v3_direct_request_execution_control(
                    request_execution_control,
                    &control_manifest,
                    &standardized.server_id,
                ) {
                    Ok(control) => control,
                    Err(source) => return Err(source),
                };
                if let Some(source) = v3_direct_retired_continuation_error(&standardized.body) {
                    return Err(source);
                }
                let provider_health = fresh_health.unwrap_or_else(|| {
                    V3ProviderFailureRuntimeHealth::from_manifest(&control_manifest)
                });
                let request_is_compaction = standardized.request_purpose.is_compaction()
                    || standardized
                        .endpoint
                        .trim_end_matches('/')
                        .ends_with("/responses/compact");
                let compaction_turn_limit_generation = request_is_compaction
                    .then(|| {
                        request_execution_control.retain_compaction_generation(
                            provider_health.compaction_turn_limit_generation(
                                &standardized.failure_session_scope,
                            ),
                        )
                    })
                    .flatten();
                Ok(DirectIngressPreparation {
                    request_execution_control,
                    provider_health,
                    compaction_turn_limit_generation,
                    request_is_compaction,
                })
            },
            move |standardized, prepared| {
                crate::operation_runner::V3ResolveTargetExecutionMode::DirectFresh {
                    manifest: std::sync::Arc::clone(&planned_manifest),
                    server_id: standardized.server_id.clone(),
                    endpoint_path: standardized.endpoint.clone(),
                    entry_protocol: "responses".to_string(),
                    request_id: standardized.request_id.clone(),
                    session_id: standardized.failure_session_scope.session_id().to_string(),
                    conversation_id: standardized.failure_session_scope.session_id().to_string(),
                    port: standardized.server_id.clone(),
                    longcontext_threshold_tokens: crate::configured_v3_longcontext_threshold_tokens(
                        &planned_manifest,
                        &standardized.server_id,
                    ),
                    is_compaction: prepared.request_is_compaction,
                    now_epoch_ms,
                }
            },
            |payload, prepared| {
                crate::image_history::has_unprojected_history_images(
                    payload,
                    prepared.request_execution_control.image_history.as_ref(),
                )
            },
        ) {
            Ok(ingress) => ingress,
            Err(crate::operation_runner::V3DirectRequestIngressError::Normalize(error)) => {
                trace.push("V3Req04StandardizedResponses");
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3Req04StandardizedResponses", error),
                    None,
                    trace,
                    &hook_registry,
                );
            }
            Err(crate::operation_runner::V3DirectRequestIngressError::Prepare(error)) => {
                trace.push("V3Req04StandardizedResponses");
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
                trace.push("V3Req04StandardizedResponses");
                return error_output(source, trace, &hook_registry);
            }
            Err(crate::operation_runner::V3DirectRequestIngressError::Resolve(
                crate::operation_runner::V3ResolveTargetOperatorError::OperatorFault(fault),
            )) => {
                trace.push("V3Req04StandardizedResponses");
                return direct_runtime_helpers_stream::operator_fault_output(
                    fault,
                    trace,
                    &hook_registry,
                );
            }
        };
        trace.push("V3Req04StandardizedResponses");
        (
            ingress.standardized,
            ingress.prepared.request_execution_control,
            Some((
                ingress.target,
                ingress.prepared.provider_health,
                ingress.prepared.compaction_turn_limit_generation,
            )),
        )
    };
    if request_origin_kind == crate::operation_runner::V3RequestOriginKind::InternalFollowup {
        trace.push("normalize_request_losslessly:internal_followup");
    }
    let attempt_budget = request_execution_control.attempt_budget();
    if let Some(plan_trace) = initial_plan_trace {
        // Reuse the Server's Router05..Target09 trace without re-entering the Router.
        trace.extend(plan_trace);
    }
    if let Some(source) = preplanned
        .then(|| v3_direct_retired_continuation_error(&standardized.body))
        .flatten()
    {
        return direct_runtime_helpers_stream::source_failure_output(
            source,
            None,
            trace,
            &hook_registry,
        );
    }
    if let Err(message) = validate_initial_direct_plan(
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
    let direct_failure_session_scope = standardized.failure_session_scope.clone();
    let request_is_compaction = standardized.request_purpose.is_compaction()
        || standardized
            .endpoint
            .trim_end_matches('/')
            .ends_with("/responses/compact");
    let (fresh_resolved_target, provider_health, compaction_turn_limit_generation) =
        match fresh_ingress {
            Some((target, health, generation)) => (Some(target), health, generation),
            None => {
                let health = provider_health
                    .unwrap_or_else(|| V3ProviderFailureRuntimeHealth::from_manifest(manifest));
                let generation = request_is_compaction
                    .then(|| {
                        request_execution_control.retain_compaction_generation(
                            health.compaction_turn_limit_generation(&direct_failure_session_scope),
                        )
                    })
                    .flatten();
                (None, health, generation)
            }
        };
    let availability = provider_health.session_bound_availability(&direct_failure_session_scope);
    let mut pinned_selected = None;
    let mut route_policy_pending = initial_route_policy_pending;
    let mut route_policy_scope = initial_route_policy_scope.unwrap_or_else(|| {
        crate::route_policy::V3RoutePolicyScope::without_conversation(
            &standardized.server_id,
            direct_failure_session_scope.routing_group(),
            direct_failure_session_scope.session_id(),
            &standardized.server_id,
        )
        .with_conversation(direct_failure_session_scope.session_id())
    });
    let (mut expanded, mut target_source) = if let Some(initial_expanded) = initial_expanded {
        // Server-side protocol plan already ran Router05..Target09; reuse its
        // candidate set for in-Target reselection instead of re-entering the
        // Router.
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
            route_policy_scope = scope;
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
    let standardized_request_id = standardized.request_id.clone();
    let standardized_server_id = standardized.server_id.clone();
    let commit_route_policy = |_receipt: &V3AttemptSuccessReceipt| -> Result<(), String> {
        if let Some(pending) = route_policy_pending.as_ref() {
            if let Err(error) = pending.commit::<String>() {
                eprintln!(
                    "[route-policy] non-fatal commit warning req={}: {error}",
                    standardized_request_id
                );
            }
        }
        Ok(())
    };
    let mut failed_candidates = initial_request_local_excluded_candidates;
    match request_execution_control.take_refill_excluded_candidates() {
        Ok(excluded) => failed_candidates.extend(excluded),
        Err(error) => {
            return direct_runtime_helpers_stream::source_failure_output(
                runtime_source("V3ExecutionAttemptBudget", error.to_string()),
                None,
                trace,
                &hook_registry,
            );
        }
    }
    let request_local_busy_candidates = BTreeSet::new();
    let mut retry_selected: Option<routecodex_v3_target::V3Target10ConcreteProviderSelected> = None;
    let mut initial_selected_target = initial_selected_target;
    let mut provider_failure_events = Vec::<V3RuntimeProviderFailureObservation>::new();
    let mut last_external_http = None::<V3ExternalHttpWitness>;
    let mut send_attempts = 0usize;
    let mut retry_backoff_step = 0usize;
    let mut initial_selection_time = Some(now_epoch_ms);
    let mut provider_request_snapshot;
    let mut active_episode = None::<V3ActiveKeyEpisode>;
    let allowed_modes = direct_runtime_allowed_execution_modes(manifest, &standardized.server_id);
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
                        &hook_registry,
                    );
                }
            }
        };
        let active_dispatch_clock = std::time::Instant::now();
        let (selected, planned_decision): (
            routecodex_v3_target::V3Target10ConcreteProviderSelected,
            Option<V3Execution11ProtocolDecision>,
        ) = {
            let pinned = pinned_selected.take();
            let preferred = pinned
                .as_ref()
                .cloned()
                .or_else(|| initial_selected_target.take())
                .or_else(|| retry_selected.take());
            if let Some(source) = target_source.as_ref() {
                let expands_target = matches!(
                    source,
                    crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::OpaqueHit(
                        _
                    )
                );
                match crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
                    attempt_budget.residence_deadline(),
                    crate::operation_runner::plan_execution::run_v3_plan_execution_operator_with_probes_active_keys(
                        attempt_budget.clone(),
                    std::mem::take(&mut standardized.body),
                    manifest,
                    source.clone(),
                    &direct_failure_session_scope,
                    &provider_health,
                    active_keys.clone(),
                    &failed_candidates,
                    &request_local_busy_candidates,
                    now_epoch_ms,
                    0,
                    allow_exhaustion_rescue_probe,
                    preferred.map(|s| crate::operation_runner::plan_execution::V3PreferredSelection::pending(s, active_episode.as_ref())),
                    crate::operation_runner::plan_execution::V3PlanExecutionModePolicy::responses_entry(
                        allowed_modes.clone(), standardized.request_purpose,
                    ),
                    transport.is_offline(),
                ))
                .await
                {
                    Ok((planned_request, plan)) => {
                        standardized.body = planned_request;
                        failed_candidates = plan.request_local_excluded_candidates;
                        expanded = Some(plan.expanded.clone());
                        target_source = Some(crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::Expanded(plan.expanded));
                        if expands_target { trace.extend(["V3Target08KindClassified", "V3Target09CandidateSetExpanded"]); }
                        (plan.selected, Some(plan.protocol_decision))
                    }
                    Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::Failed(source)) => {
                        return error_output(source, trace, &hook_registry);
                    }
                    Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::OperatorFault(fault)) => {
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
                    Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::Exhausted { exhaustion: error, source, .. }) => {
                        let detail = if error.attempted_candidates.is_empty() {
                            "no candidates".to_string()
                        } else {
                            error.attempted_candidates.join(", ")
                        };
                        let exhausted_observability = V3RuntimeObservability {
                            entry_protocol: "responses".to_string(),
                            routing_group_id: Some(error.route.routing_group_id.clone()),
                            pool_id: Some(error.route.pool_id.clone()),
                            attempts: Some(total_attempts(&accumulator, send_attempts)),
                            provider_failure_events: provider_failure_events.clone(),
                            timing: runtime_timing
                                .finish_runtime_nonfatal(&standardized.request_id, "direct_exhausted"),
                            response_status: Some("error".to_string()),
                            unavailable_candidates: error.attempted_candidates.clone(),
                            ..V3RuntimeObservability::default()
                        };
                        let (_, source, witness) = request_execution_control.take_failure_for_exhaustion(source);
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
                }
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
                match v3_direct_admit_pinned_target(selected) {
                    Ok(selected) => (selected, None),
                    Err(output) => return *output,
                }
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
            }
        };
        if active_episode.as_ref().map(|episode| &episode.selection)
            != selected.active_selection.as_ref()
        {
            active_episode = selected
                .active_selection
                .clone()
                .map(V3ActiveKeyEpisode::new);
        }
        trace.push("V3Target10ConcreteProviderSelected");
        if let Some(sink) = route_selection_event_sink.as_ref() {
            let transport_label = if standardized
                .body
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
                "responses",
                transport_label,
                None,
                "in_progress",
                provider_failure_events.clone(),
            );
            observability.attempts = Some(total_attempts(&accumulator, send_attempts));
            sink(&observability);
        }
        let selected_available = v3_direct_selected_available_for_send(
            &selected,
            expanded.as_ref(),
            &availability,
            &provider_health,
            &failed_candidates,
            now_epoch_ms,
        );
        if !selected_available {
            failed_candidates.insert(
                candidate_key(&selected.candidate),
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
            retry_selected = None;
            continue;
        }
        if !matches!(
            crate::provider_failure_runtime_policy::wait_before_candidate_attempt(
                &selected,
                &failed_candidates,
                &provider_health,
                now_epoch_ms,
                &mut retry_backoff_step,
                attempt_budget.residence_deadline(),
            )
            .await,
            crate::provider_failure_runtime_policy::V3RetryBackoffOutcome::Ready
        ) {
            let mut observability = build_v3_direct_runtime_observability(
                &selected,
                "responses",
                "json",
                last_external_http.as_ref().map(|w| w.status()),
                "failed",
                provider_failure_events,
            );
            observability.attempts = Some(total_attempts(&accumulator, send_attempts));
            if let Ok(summary) = runtime_timing.finish_runtime() {
                observability.timing = Some(summary);
            }
            return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                runtime_source("V3AttemptBudget", "residence_deadline_exceeded"),
                last_external_http,
                trace,
                &hook_registry,
                Some(observability),
                None,
                None,
            );
        }
        let decision = match planned_decision.map(Ok).unwrap_or_else(|| {
            build_v3_execution_11_protocol_decision_from_v3_target_10(
                selected.clone(),
                "responses",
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
                failed_candidates.clone(),
                request_local_busy_candidates.clone(),
                route_policy_pending.clone(),
                Some(route_policy_scope.clone()),
                trace,
                provider_failure_events.clone(),
                accumulator.with_additional_attempts(send_attempts),
                request_execution_control,
                active_keys.clone(),
            );
        }
        // Responses direct has a protocol-specific kernel, so it must enter the
        // same Req04 tool-thinking hook explicitly as the generic direct kernel.
        // Keep the injection owner in the shared Responses Direct hook; this call
        // only wires the direct lifecycle edge before policy and provider wire
        // projection.
        if let Err(source) = crate::hooks::responses_direct_prepare_before_send(
            manifest,
            &standardized_server_id,
            &mut standardized,
            request_execution_control.image_history.as_ref(),
        ) {
            return direct_runtime_helpers_stream::source_failure_output(
                source,
                last_external_http.clone(),
                trace,
                &hook_registry,
            );
        }

        let policy = hook_registry.run_route(selected, &standardized);
        trace.push("V3ResponsesDirect11Policy");

        // stage-3 丢弃上下文：请求身份 + 入口端口 + 客户端原始 payload 句柄 +
        // 独立丢弃日志路径。
        let projection_drop_context = crate::projection_drop_log::V3ProjectionDropContext::new(
            standardized_request_id.clone(),
            standardized
                .port
                .map(|port| port.to_string())
                .unwrap_or_default(),
            manifest.debug.projection_drop_log_file.clone(),
            client_original_body.clone(),
        );
        macro_rules! recover_post_selection_build_error {
            ($source_res:expr, $stage:expr) => {{
                let source = match $source_res {
                    Ok(source) => source,
                    Err(fault) => {
                        return direct_runtime_helpers_stream::source_failure_output(
                            Err(fault),
                            last_external_http.clone(),
                            trace,
                            &hook_registry,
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
                        &hook_registry,
                    );
                }
                let source = if matches!(source.source_kind, V3ErrorSourceKind::RuntimeFailure) {
                    match self::build_v3_direct_source_raised_external(
                        V3ErrorSourceKind::ProviderFailure,
                        $stage,
                        source.code.clone(),
                        source.message.clone(),
                        V3ExternalErrorLink {
                            kind: V3ExternalErrorKind::Provider,
                            status: None,
                            code: Some(source.code),
                            provider_id: Some(policy.target.candidate.provider_id.clone()),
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
                                &hook_registry,
                            );
                        }
                    }
                } else {
                    source
                };
                let policy_result = match run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch(
                    &V3DirectProviderFailurePolicyContext {
                        manifest: Some(manifest),
                        failure_session_scope: &direct_failure_session_scope,
                        provider_health: &provider_health,
                        recovery_control: Some(&request_execution_control),
                        availability: &availability,
                        expanded: expanded.as_ref(),
                    },
                    &policy.target,
                    source,
                    502,
                    &mut V3DirectProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                    },
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    last_external_http.as_ref(),
                    false,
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
                };
                match apply_v3_direct_policy_result(
                    policy_result,
                    &policy.target,
                    "responses",
                    "json",
                    provider_failure_event_sink.as_ref(),
                    &mut provider_failure_events,
                    total_attempts(&accumulator, send_attempts),
                    last_external_http.clone(),
                    &trace,
                    None,
                    None,
                    runtime_source(
                        $stage,
                        "post-selection request build failure entered non-provider Error05 lane",
                    ),
                    &hook_registry,
                ) {
                    V3DirectPolicyStepOutcome::Retry(next) => {
                        retry_selected = next;
                        continue;
                    }
                    V3DirectPolicyStepOutcome::Return(output) => return output,
                }
            }};
        }
        let retain_request_cipher = expanded
            .as_ref()
            .map(|expanded| {
                crate::hub_v1::is_v3_retain_response_cipher(
                    expanded.candidates.len(),
                    &policy.target.candidate.model_id,
                )
            })
            .unwrap_or(false);
        use crate::operation_runner::provider_request::V3DirectProviderRequestError;
        let observe = manifest.debug.snapshots || manifest.debug.codex_samples;
        let request = match hook_registry.run_provider_request(
            &policy,
            &projection_drop_context,
            retain_request_cipher,
            observe.then_some(&mut trace),
        ) {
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
        let custom_tool_function_binding = request.custom_tool_function_binding;
        let ns_tool_identities = request.namespace_identities;
        let transport_request = request
            .transport
            .with_client_identity_headers(&client_identity_headers);
        let handoff_scope = match (
            standardized.pipeline_id.clone(),
            standardized.port,
            standardized
                .failure_session_scope
                .transport_handoff_scope()
                .map(|(_, _, generation)| generation),
        ) {
            (Some(pipeline_id), Some(port), Some(runtime_generation)) => {
                routecodex_v3_provider_responses::V3ProviderTransportHandoffScope {
                    pipeline_id,
                    server_id: standardized.server_id.clone(),
                    port,
                    session_scope: format!(
                        "{}:{}:{}",
                        standardized.failure_session_scope.server_id(),
                        standardized.failure_session_scope.routing_group(),
                        standardized.failure_session_scope.session_id()
                    ),
                    runtime_generation,
                }
            }
            _ => {
                recover_post_selection_build_error!(
                    runtime_source(
                        "V3Transport13ResponsesHttpRequest",
                        "provider transport handoff scope is missing",
                    ),
                    "V3Transport13ResponsesHttpRequest"
                )
            }
        };
        let transport_request = match transport_request.with_handoff_scope(handoff_scope) {
            Ok(request) => request,
            Err(error) => {
                recover_post_selection_build_error!(
                    runtime_source("V3Transport13ResponsesHttpRequest", error),
                    "V3Transport13ResponsesHttpRequest"
                )
            }
        };
        trace.push("V3Transport13ResponsesHttpRequest");
        provider_request_snapshot =
            crate::attempt_recovery::ProviderRequestEvidence::retain(&transport_request);
        let attempt_images = request_execution_control
            .image_history
            .as_ref()
            .map(|history| {
                history.capture_attempt(
                    transport_request.body(),
                    crate::hub_v1::V3HubProviderWireProtocol::Responses,
                )
            });

        if !request_is_compaction
            && provider_health.provider_blocked_until_compact(
                &direct_failure_session_scope,
                &policy.target.candidate.provider_id,
            )
        {
            failed_candidates.insert(
                candidate_key(&policy.target.candidate),
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
            continue;
        }
        match crate::provider_failure_runtime_policy::prepare_selected_dispatch(
            &policy.target,
            expanded.as_ref(),
            active_keys.as_deref(),
            active_episode.as_mut(),
            &request_execution_control,
            &provider_health,
            &direct_failure_session_scope,
            &mut failed_candidates,
            now_epoch_ms.saturating_add(active_dispatch_clock.elapsed().as_millis() as u64),
            transport.is_offline(),
        ) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3ProviderHealthStateMutated", error),
                    None,
                    trace,
                    &hook_registry,
                )
            }
        }
        runtime_timing.start_external_nonfatal(&standardized.request_id, "direct_send");
        use crate::provider_failure_runtime_policy::account_rotation;
        let (transport_request, rotation_started) = account_rotation::bind_dispatch(
            transport_request,
            &policy.target,
            active_keys.as_ref(),
            &request_execution_control,
        );
        let mut transport_result = tokio::time::timeout(
            default_transport::responses_direct_transport_send_timeout(
                manifest,
                &policy.target.candidate.provider_id,
                transport_request.stream_intent(),
            ),
            crate::attempt_recovery::send_with_recovery(
                transport,
                transport_request,
                manifest,
                &policy.target.candidate,
                &provider_health,
                &direct_failure_session_scope,
                &request_execution_control,
            ),
        )
        .await
        .unwrap_or_else(|_elapsed| {
            // provider 挂起（响应头等待超时）：归一化为 transport 错误进入错误链
            // （reselect 切 provider + health 记录 + 3 次拉黑 15 分钟），避免客户端
            // 无限重试命中同一挂起 provider；错误只反映 provider 行为。
            Err(V3ProviderError::Transport {
                request_id: standardized.request_id.clone(),
                provider_id: policy.target.candidate.provider_id.clone(),
                reason: default_transport::V3_DIRECT_TRANSPORT_HANG_REASON.to_string(),
            })
        });
        match account_rotation::observe_dispatch_result(
            &mut transport_result,
            &policy.target,
            active_keys.as_deref(),
            &request_execution_control,
            rotation_started.as_deref(),
            &mut failed_candidates,
        ) {
            Ok(true) => {}
            Ok(false) => {
                runtime_timing.finish_external_nonfatal(&standardized.request_id, "direct_send");
                continue;
            }
            Err(error) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3ProviderHealthStateMutated", error),
                    last_external_http,
                    trace,
                    &hook_registry,
                )
            }
        }
        let dispatched = account_rotation::dispatch_started(rotation_started.as_deref());
        if dispatched {
            last_external_http = None;
            send_attempts = match attempt_budget.admit_transport_attempt() {
                Ok(attempts) => attempts,
                Err(error) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        direct_runtime_helpers_stream::direct_attempt_budget_error_source(error),
                        None,
                        trace,
                        &hook_registry,
                    )
                }
            };
        }
        let provider_raw = match transport_result {
            Ok(raw) => raw,
            Err(error) => {
                let failed_attempt_evidence = {
                    crate::hub_v1::build_v3_runtime_provider_failed_attempt_evidence_from_error(
                        total_attempts(&accumulator, send_attempts),
                        Some(provider_request_snapshot.value()),
                        &error,
                    )
                };
                if let Some(witness) =
                    crate::hub_v1::external_http_witness_from_provider_error(&error)
                {
                    last_external_http = Some(witness);
                }
                runtime_timing
                    .finish_external_nonfatal(&standardized.request_id, "direct_transport_error");
                let hang = matches!(
                    &error,
                    V3ProviderError::Transport { reason, .. }
                        if reason == default_transport::V3_DIRECT_TRANSPORT_HANG_REASON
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
                            &policy.target,
                            "responses",
                            if standardized
                                .body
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
                        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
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
                    && !routecodex_v3_error::is_v3_recoverable_response_processing_source(&source)
                {
                    return error_output(source, trace, &hook_registry);
                }
                // 挂起由错误处理中心按「transport 阶段 + 专属 code」判定为瞬态
                // （health-neutral 重试 3 次），不在构造处打标记。
                let source = if hang {
                    let mut source = source;
                    source.code = V3_TRANSIENT_TRANSPORT_HANG_CODE.to_string();
                    source
                } else {
                    source
                };
                let policy_result = match run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch(
                    &V3DirectProviderFailurePolicyContext {
                        manifest: Some(manifest),
                        failure_session_scope: &direct_failure_session_scope,
                        provider_health: &provider_health,
                        recovery_control: Some(&request_execution_control),
                        availability: &availability,
                        expanded: expanded.as_ref(),
                    },
                    &policy.target,
                    source,
                    502,
                    &mut V3DirectProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                    },
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    last_external_http.as_ref().filter(|_| dispatched),
                    dispatched,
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
                        )
                    }
                };
                if let Some(mut event) = policy_result.event.clone() {
                    event.failed_attempt_evidence = failed_attempt_evidence;
                    provider_failure_events.push(event.clone());
                    publish_v3_direct_provider_failure_event(
                        provider_failure_event_sink.as_ref(),
                        &policy.target,
                        "responses",
                        "json",
                        event.external_error_status,
                        &provider_failure_events,
                        &event,
                        total_attempts(&accumulator, send_attempts),
                    );
                }
                match &policy_result.decision.action {
                    V3Error05ExecutionAction::ReevaluateTarget => {
                        retry_selected = None;
                        continue;
                    }
                    V3Error05ExecutionAction::Reselect => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        if policy_result.retryable_transient {
                            // 瞬态失败切走：不经过 provider action gate，立即重选。
                            continue;
                        }
                        continue;
                    }
                    V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        if policy_result.retryable_transient {
                            // 瞬态失败重试同一 provider：不经过 provider action
                            // gate（无 health 记录可等），立即重发。
                            continue;
                        }
                        continue;
                    }
                    V3Error05ExecutionAction::ProjectTerminal => {
                        let mut observability = build_v3_direct_runtime_observability(
                            &policy.target,
                            "responses",
                            "json",
                            policy_result.event.as_ref().map(|event| event.status),
                            "failed",
                            provider_failure_events.clone(),
                        );
                        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
                        if let Ok(summary) = runtime_timing.finish_runtime() {
                            observability.timing = Some(summary);
                        }
                        return direct_runtime_helpers_stream::provider_terminal_output(
                            policy_result.decision,
                            last_external_http,
                            trace,
                            Some(observability),
                            Some(provider_request_snapshot.value()),
                            None,
                        );
                    }
                    V3Error05ExecutionAction::ClientDisconnected => {
                        return direct_runtime_helpers_stream::client_disconnect_terminal_output(
                            policy_result.decision,
                            trace,
                            None,
                        );
                    }
                    V3Error05ExecutionAction::RejectNonProviderError => {
                        return direct_runtime_helpers_stream::source_failure_output(
                            runtime_source(
                                "V3Error05ExecutionDecision",
                                "provider failure entered a non-provider Error05 lane",
                            ),
                            last_external_http.clone(),
                            trace,
                            &hook_registry,
                        )
                    }
                }
            }
        };
        let provider_response_is_stream =
            provider_raw.body_kind() == V3ProviderResponseBodyKind::Sse;
        // The upstream answered: from this instant its head is real evidence,
        // whatever the body turns out to be. Recorded before the body is
        // interpreted so a stream whose payload never decodes is never reported
        // as if no response had arrived. A branch below that can read a body
        // replaces this with the fuller witness.
        last_external_http = Some(crate::hub_v1::external_http_witness_head(&provider_raw));
        if !provider_response_is_stream {
            runtime_timing
                .finish_external_nonfatal(&standardized.request_id, "direct_nonstream_response");
        }
        let provider_status = provider_raw.status();
        trace.push("V3ProviderResp14Raw");
        let mut provider_response_snapshot = None;
        let mut json_has_source_summary = false;
        if let Some(body) = provider_raw.json_body() {
            let capture_snapshot =
                crate::attempt_recovery::capture_snapshot_stage(manifest, "provider-response")
                    || crate::attempt_recovery::diagnostics_triggered(&request_execution_control);
            if let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(body) {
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
            // The real upstream response is retained even when it is not
            // eligible for client projection (bug `705d624` keeps HTTP 502 out
            // of any client response). Evidence capture is decoupled from that
            // rule, so the status and body are never dropped.
            last_external_http = Some(V3ExternalHttpWitness::new(
                provider_status,
                provider_raw
                    .headers()
                    .iter()
                    .map(|header| (header.name.clone(), header.value.clone()))
                    .collect(),
                body.to_vec(),
            ));
        }

        let direct_dsml_context =
            crate::direct_response_hooks::V3DirectDsmlContext::from_request_with_aliases(
                &standardized.body,
                &ns_tool_identities,
            );
        let compat_context = match v3_direct_protocol_codec::build_direct_response_compat_context(
            &policy.target,
            ns_tool_identities.clone(),
            crate::hub_v1::v3_tool_thinking_enabled_for_server(manifest, &standardized.server_id),
            standardized.tool_thinking_turn_context.clone(),
            custom_tool_function_binding,
        ) {
            Ok(context) => context,
            Err(error) => {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3DirectResp14ProviderCompat", error),
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                )
            }
        };

        let mut response_projection = match hook_registry
            .run_response_projection_with_context(provider_raw, compat_context)
            .await
        {
            Ok(projection) => projection,
            Err(Err(fault)) => {
                return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                    Err(fault),
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                    None,
                    Some(provider_request_snapshot.value()),
                    None,
                )
            }
            Err(Ok(source)) => {
                let _transport_source = source.clone();
                if provider_response_is_stream {
                    runtime_timing.finish_external_nonfatal(
                        &standardized.request_id,
                        "direct_stream_projection_error",
                    );
                }
                if !matches!(source.source_kind, V3ErrorSourceKind::ProviderFailure)
                    && !routecodex_v3_error::is_v3_recoverable_response_processing_source(&source)
                {
                    return direct_runtime_helpers_stream::source_failure_output_with_observability_and_snapshots(
                        Ok(source),
                        last_external_http.clone(),
                        trace,
                        &hook_registry,
                        None,
                        Some(provider_request_snapshot.value()),
                        None,
                    );
                }
                let policy_result = match run_v3_direct_provider_failure_policy_with_active_keys(
                    &V3DirectProviderFailurePolicyContext {
                        manifest: Some(manifest),
                        failure_session_scope: &direct_failure_session_scope,
                        provider_health: &provider_health,
                        recovery_control: Some(&request_execution_control),
                        availability: &availability,
                        expanded: expanded.as_ref(),
                    },
                    &policy.target,
                    source,
                    provider_status,
                    &mut V3DirectProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                    },
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    last_external_http.as_ref(),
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
                        )
                    }
                };
                if let Some(event) = policy_result.event.clone() {
                    provider_failure_events.push(event.clone());
                    publish_v3_direct_provider_failure_event(
                        provider_failure_event_sink.as_ref(),
                        &policy.target,
                        "responses",
                        if provider_response_is_stream {
                            "sse"
                        } else {
                            "json"
                        },
                        event.external_error_status,
                        &provider_failure_events,
                        &event,
                        total_attempts(&accumulator, send_attempts),
                    );
                }
                match &policy_result.decision.action {
                    V3Error05ExecutionAction::ReevaluateTarget => {
                        retry_selected = None;
                        continue;
                    }
                    V3Error05ExecutionAction::Reselect => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        if policy_result.retryable_transient {
                            // 瞬态失败切走：不经过 provider action gate，立即重选。
                            continue;
                        }
                        continue;
                    }
                    V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        if policy_result.retryable_transient {
                            // 瞬态失败重试同一 provider：不经过 provider action
                            // gate（无 health 记录可等），立即重发。
                            continue;
                        }
                        continue;
                    }
                    V3Error05ExecutionAction::ProjectTerminal => {
                        let mut observability = build_v3_direct_runtime_observability(
                            &policy.target,
                            "responses",
                            if provider_response_is_stream {
                                "sse"
                            } else {
                                "json"
                            },
                            policy_result.event.as_ref().map(|event| event.status),
                            "failed",
                            provider_failure_events.clone(),
                        );
                        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
                        return direct_runtime_helpers_stream::provider_terminal_output(
                            policy_result.decision,
                            last_external_http,
                            trace,
                            Some(observability),
                            Some(provider_request_snapshot.value()),
                            None,
                        );
                    }
                    V3Error05ExecutionAction::ClientDisconnected => {
                        return direct_runtime_helpers_stream::client_disconnect_terminal_output(
                            policy_result.decision,
                            trace,
                            None,
                        );
                    }
                    V3Error05ExecutionAction::RejectNonProviderError => {
                        return direct_runtime_helpers_stream::source_failure_output(
                            runtime_source(
                                "V3Error05ExecutionDecision",
                                "provider failure entered a non-provider Error05 lane",
                            ),
                            last_external_http.clone(),
                            trace,
                            &hook_registry,
                        )
                    }
                }
            }
        };
        trace.push("V3DirectResp14ProviderProjectionPrepared");
        // 响应侧密文保留判定（唯一策略）：仅 gpt 模型且当前候选集合只有单一
        // provider 时保留 `encrypted_content` 给 Codex 客户端（客户端用自己的
        // 官方密文重建 reasoning 历史）；其余场景一律在进入客户端前剥离。
        // 与 relay 响应侧共用同一判定与唯一剥离 hook（apply_v3_response_cipher_policy）。
        let retain_response_cipher = expanded
            .as_ref()
            .map(|expanded| {
                crate::hub_v1::is_v3_retain_response_cipher(
                    expanded.candidates.len(),
                    &policy.target.candidate.model_id,
                )
            })
            .unwrap_or(false);
        if let V3ProviderAttemptBody::Json(body) = &mut response_projection.attempt_payload.body {
            let normalization = hook_registry
                .project_complete_direct_json(body, &direct_dsml_context)
                .map_err(crate::hooks::direct_complete_response_error_source);
            if let Err(source) = normalization.and_then(|()| {
                crate::direct_response_hooks::project_v3_direct_json_response(
                    body,
                    crate::shared_parts::v3_strip_client_response_id_enabled_for_server(
                        manifest,
                        &standardized.server_id,
                    ),
                    retain_response_cipher,
                    response_projection.compat_plan.provider_protocol,
                )?;
                let framed_body = prepare_direct_json_response_frame(
                    std::mem::take(body),
                    response_projection.compat_plan.provider_protocol,
                    policy.target.candidate.provider_id.clone(),
                    provider_status,
                )?;
                *body = framed_body;
                trace.push("V3ServerRespOutbound06ClientFrame");
                Ok(())
            }) {
                runtime_timing.finish_external_if_active_nonfatal(
                    &standardized.request_id,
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
                let policy_result = match run_v3_direct_provider_failure_policy_with_active_keys(
                    &V3DirectProviderFailurePolicyContext {
                        manifest: Some(manifest),
                        failure_session_scope: &direct_failure_session_scope,
                        provider_health: &provider_health,
                        recovery_control: Some(&request_execution_control),
                        availability: &availability,
                        expanded: expanded.as_ref(),
                    },
                    &policy.target,
                    source,
                    frame_failure_status,
                    &mut V3DirectProviderFailurePolicyState {
                        failed_candidates: &mut failed_candidates,
                        trace: &mut trace,
                    },
                    active_keys.as_deref(),
                    active_episode.as_mut(),
                    last_external_http.as_ref(),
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
                        )
                    }
                };
                if let Some(event) = policy_result.event.clone() {
                    provider_failure_events.push(event.clone());
                    publish_v3_direct_provider_failure_event(
                        provider_failure_event_sink.as_ref(),
                        &policy.target,
                        "responses",
                        "json",
                        event.external_error_status,
                        &provider_failure_events,
                        &event,
                        total_attempts(&accumulator, send_attempts),
                    );
                }
                match &policy_result.decision.action {
                    V3Error05ExecutionAction::ReevaluateTarget => {
                        retry_selected = None;
                        continue;
                    }
                    V3Error05ExecutionAction::Reselect => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        continue;
                    }
                    V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
                        retry_selected = policy_result.retry_selected.map(|selected| *selected);
                        continue;
                    }
                    V3Error05ExecutionAction::ProjectTerminal => {
                        let mut observability = build_v3_direct_runtime_observability(
                            &policy.target,
                            "responses",
                            "json",
                            policy_result.event.as_ref().map(|event| event.status),
                            "failed",
                            provider_failure_events.clone(),
                        );
                        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
                        return direct_runtime_helpers_stream::provider_terminal_output(
                            policy_result.decision,
                            last_external_http,
                            trace,
                            Some(observability),
                            Some(provider_request_snapshot.value()),
                            None,
                        );
                    }
                    V3Error05ExecutionAction::ClientDisconnected => {
                        return direct_runtime_helpers_stream::client_disconnect_terminal_output(
                            policy_result.decision,
                            trace,
                            None,
                        );
                    }
                    V3Error05ExecutionAction::RejectNonProviderError => {
                        return direct_runtime_helpers_stream::source_failure_output(
                            runtime_source(
                                "V3Error05ExecutionDecision",
                                "post-hook admission entered a non-provider Error05 lane",
                            ),
                            last_external_http.clone(),
                            trace,
                            &hook_registry,
                        )
                    }
                }
            }
        }
        let attempt_body = std::mem::replace(
            &mut response_projection.attempt_payload.body,
            V3ProviderAttemptBody::Bytes(Vec::new()),
        );
        let committed_client_sse = matches!(&attempt_body, V3ProviderAttemptBody::Sse(_));
        let (client_body, attempt_success_receipt) = match attempt_body {
            V3ProviderAttemptBody::Sse(stream) => {
                let stream_observation = response_projection
                    .stream_observation
                    .clone()
                    .unwrap_or_default();
                response_projection.stream_observation = Some(stream_observation.clone());
                let committed =
                    match direct_runtime_helpers_stream::project_and_collect_direct_sse_attempt(
                        stream,
                        stream_observation,
                        runtime_timing.clone(),
                        manifest,
                        &standardized.server_id,
                        &standardized.request_id,
                        retain_response_cipher,
                        &response_projection.compat_plan,
                        &direct_dsml_context,
                        ns_tool_identities.clone(),
                        &hook_registry,
                        &direct_failure_session_scope,
                        attempt_budget.clone(),
                    )
                    .await
                    {
                        Ok(committed) => committed,
                        Err(Err(fault)) => {
                            runtime_timing.finish_external_if_active_nonfatal(
                                &standardized.request_id,
                                "direct_stream_fault",
                            );
                            return direct_runtime_helpers_stream::source_failure_output(
                                Err(fault),
                                last_external_http.clone(),
                                trace,
                                &hook_registry,
                            );
                        }
                        Err(Ok(source))
                            if source.source_kind != V3ErrorSourceKind::ProviderFailure
                                && !routecodex_v3_error::is_v3_recoverable_response_processing_source(&source) =>
                        {
                            runtime_timing.finish_external_if_active_nonfatal(
                                &standardized.request_id,
                                "direct_stream_unrecoverable",
                            );
                            return direct_runtime_helpers_stream::source_failure_output(
                                Ok(source),
                                last_external_http.clone(),
                                trace,
                                &hook_registry,
                            );
                        }
                        Err(Ok(source)) => {
                            runtime_timing.finish_external_if_active_nonfatal(
                                &standardized.request_id,
                                "direct_stream_recoverable",
                            );
                            // A provider SSE that ends without its protocol
                            // terminal is a recoverable provider failure: the
                            // policy reselects immediately when another
                            // candidate exists, and with no replacement the
                            // request ends the client transport without an
                            // error payload instead of sleeping to a deadline.
                            let mut policy_result = match run_v3_direct_provider_failure_policy_with_active_keys(
                                &V3DirectProviderFailurePolicyContext {
                                    manifest: Some(manifest),
                                    failure_session_scope: &direct_failure_session_scope,
                                    provider_health: &provider_health,
                                    recovery_control: Some(&request_execution_control),
                                    availability: &availability,
                                    expanded: expanded.as_ref(),
                                            },
                                &policy.target,
                                source,
                                provider_status,
                                &mut V3DirectProviderFailurePolicyState {
                                    failed_candidates: &mut failed_candidates,
                                    trace: &mut trace,
                                },
                                active_keys.as_deref(),
                                active_episode.as_mut(),
                                last_external_http.as_ref(),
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
                                    )
                                }
                            };
                            if let Err(failure) =
                                policy_result.exhaust_if_residence_expired(&attempt_budget)
                            {
                                return direct_runtime_helpers_stream::policy_failure_output_with_observability(
                                    failure,
                                    last_external_http,
                                    trace,
                                    None,
                                );
                            }
                            if let Some(event) = policy_result.event.clone() {
                                provider_failure_events.push(event.clone());
                                publish_v3_direct_provider_failure_event(
                                    provider_failure_event_sink.as_ref(),
                                    &policy.target,
                                    "responses",
                                    "sse",
                                    event.external_error_status,
                                    &provider_failure_events,
                                    &event,
                                    total_attempts(&accumulator, send_attempts),
                                );
                            }
                            match &policy_result.decision.action {
                                V3Error05ExecutionAction::ReevaluateTarget => {
                                    retry_selected = None;
                                    continue;
                                }
                                V3Error05ExecutionAction::Reselect => {
                                    retry_selected = policy_result.retry_selected.map(|selected| *selected);
                                    continue;
                                }
                                V3Error05ExecutionAction::WaitThenRetrySame { .. } => {
                                    retry_selected =
                                        policy_result.retry_selected.map(|selected| *selected);
                                    continue;
                                }
                                V3Error05ExecutionAction::ProjectTerminal => {
                                    let mut observability = build_v3_direct_runtime_observability(
                                        &policy.target,
                                        "responses",
                                        "sse",
                                        policy_result.event.as_ref().map(|event| event.status),
                                        "failed",
                                        provider_failure_events.clone(),
                                    );
                                    observability.attempts =
                                        Some(total_attempts(&accumulator, send_attempts));
                                    return direct_runtime_helpers_stream::provider_terminal_output(
                                        policy_result.decision,
                                        last_external_http,
                                        trace,
                                        Some(observability),
                                        Some(provider_request_snapshot.value()),
                                        None,
                                    );
                                }
                                V3Error05ExecutionAction::ClientDisconnected => {
                                    return direct_runtime_helpers_stream::client_disconnect_terminal_output(
                                        policy_result.decision,
                                        trace,
                                        None,
                                    );
                                }
                                V3Error05ExecutionAction::RejectNonProviderError => {
                                    return direct_runtime_helpers_stream::source_failure_output(
                                        runtime_source(
                                            "V3Error05ExecutionDecision",
                                            "provider failure entered a non-provider Error05 lane",
                                        ),
                                        last_external_http.clone(),
                                        trace,
                                        &hook_registry,
                                    )
                                }
                            }
                        }
                    };
                let receipt = V3AttemptSuccessReceipt::from_sealed_sse_attempt(&committed);
                (V3ClientBody::CommittedSse(committed), receipt)
            }
            V3ProviderAttemptBody::Json(body) => (
                V3ClientBody::Json(body),
                V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
            ),
            V3ProviderAttemptBody::Bytes(body) => (
                V3ClientBody::Bytes(body),
                V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
            ),
        };
        let client_payload = V3Resp15ClientPayload {
            status: response_projection.attempt_payload.status,
            headers: std::mem::take(&mut response_projection.attempt_payload.headers),
            body: client_body,
        };
        let live_client_sse = matches!(&client_payload.body, V3ClientBody::Sse(_));
        if !live_client_sse && !committed_client_sse {
            let _ = &attempt_success_receipt;
        }
        if !provider_health_neutral {
            if let Err(source) = record_v3_direct_provider_success(
                &attempt_success_receipt,
                &provider_health,
                &request_execution_control,
                &direct_failure_session_scope,
                &policy.target,
                now_epoch_ms,
            ) {
                return direct_runtime_helpers_stream::source_failure_output(
                    source,
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                );
            }
        }
        if let (Some(state), Some(episode)) = (active_keys.as_ref(), active_episode.as_mut()) {
            if let Err(error) = state.accepted_success(episode) {
                return direct_runtime_helpers_stream::source_failure_output(
                    runtime_source("V3ActiveKeyAcceptedSuccess", error),
                    last_external_http.clone(),
                    trace,
                    &hook_registry,
                );
            }
        }
        if provider_status < 400 {
            crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                active_keys.as_deref(),
                &direct_failure_session_scope,
                &policy.target,
                now_epoch_ms,
            );
        }
        if let Err(error) = commit_route_policy(&attempt_success_receipt) {
            return direct_runtime_helpers_stream::source_failure_output(
                runtime_source("V3Router06RoutePoolResolved", error),
                last_external_http.clone(),
                trace,
                &hook_registry,
            );
        }
        trace.push("V3DirectResp15ClientPayloadReady");
        trace.push("V3Resp15ClientPayload");
        let timing = match finish_v3_direct_runtime_timing(
            committed_client_sse,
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
        if let Some(generation) = compaction_turn_limit_generation.filter(|_| {
            !provider_health_neutral
                && direct_compaction_completed(&client_payload.body, standardized.request_purpose)
        }) {
            provider_health.clear_turn_limits_after_compaction(
                &direct_failure_session_scope,
                generation,
                &attempt_success_receipt,
            );
        }
        let mut observability = build_v3_direct_runtime_observability(
            &policy.target,
            "responses",
            v3_direct_client_transport_label(&client_payload),
            Some(provider_status),
            "completed",
            provider_failure_events.clone(),
        );
        observability.attempts = Some(total_attempts(&accumulator, send_attempts));
        observability.timing = timing;

        if let Err(error) =
            request_execution_control.store_refill_excluded_candidates(failed_candidates)
        {
            return direct_runtime_helpers_stream::source_failure_output(
                runtime_source("V3ExecutionAttemptBudget", error.to_string()),
                None,
                trace,
                &hook_registry,
            );
        }
        if !live_client_sse {
            if let (Some(history), Some(images)) =
                (&request_execution_control.image_history, attempt_images)
            {
                history.record_success(&attempt_success_receipt, images);
            }
        }
        if json_has_source_summary {
            bind_direct_sse_stream_observation(&mut response_projection.stream_observation)
                .record_source_summary_observed();
        }
        return V3ResponsesDirectRuntimeOutput {
            observability: Some(observability),
            terminal_disposition: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation: response_projection.stream_observation.clone(),
            client_payload,
            provider_request_snapshot: crate::attempt_recovery::capture_snapshot_stage(
                manifest,
                "provider-request",
            )
            .then(|| provider_request_snapshot.value()),
            provider_response_snapshot,
            node_trace: trace,
            error_chain: None,
            protocol_relay_handoff: None,
            request_execution_control: Some(request_execution_control),
        };
    }
}

mod direct_runtime_helpers;
mod v3_direct_core;
use direct_runtime_helpers::{
    apply_v3_direct_policy_result, build_v3_direct_runtime_observability,
    build_v3_direct_source_raised_external, direct_compaction_completed,
    publish_v3_direct_provider_failure_event, record_v3_direct_provider_success,
    run_v3_direct_provider_failure_policy_with_active_keys,
    run_v3_direct_provider_failure_policy_with_active_keys_and_dispatch,
    v3_direct_admit_pinned_target, v3_direct_client_transport_label,
    v3_direct_retired_continuation_error, v3_direct_selected_available_for_send,
    v3_direct_selection_now_ms, V3DirectPolicyStepOutcome, V3DirectProviderFailurePolicyContext,
    V3DirectProviderFailurePolicyState,
};
use v3_direct_core::{
    bind_direct_sse_stream_observation, direct_json_frame_failure_status,
    prepare_direct_json_response_frame,
};
pub use v3_direct_core::{
    execute_v3_direct_runtime_kernel_core, execute_v3_direct_runtime_kernel_core_with_active_keys,
    execute_v3_direct_runtime_kernel_core_with_key_catalog,
};
#[cfg(test)]
mod tests;
