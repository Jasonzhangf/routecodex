use super::direct_protocol_plan::execute_v3_responses_direct_runtime_kernel_with_transport_debug_core;
use super::direct_runtime_helpers_stream::runtime_source;
use super::direct_state::{
    V3ResponsesDirectRefillFacts, V3ResponsesDirectRuntimeCoreState,
    V3ResponsesDirectRuntimeOutput, V3ResponsesDirectRuntimeSharedState,
    V3ResponsesProtocolExecutionPlan,
};
use super::execute_v3_responses_direct_runtime_kernel_core;
use super::{
    default_responses_transport, direct_runtime_helpers_stream, ResponsesTransport,
    V3Config05ManifestPublished, V3DebugRuntime, V3HookRegistry, V3ProviderFailureRuntimeHealth,
    V3RuntimeObservability, V3RuntimeObservabilityAccumulator, V3RuntimeProviderFailureObservation,
    Value,
};
use crate::hub_v1::V3ResponsesRefillPrefix;

use crate::nodes::*;
use futures_util::StreamExt;
pub async fn execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug(
    shared_state: V3ResponsesDirectRuntimeSharedState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    debug: &V3DebugRuntime,
    now_epoch_ms: u64,
) -> V3ResponsesDirectRuntimeOutput {
    execute_v3_responses_direct_runtime_kernel_with_refill(
        shared_state,
        manifest,
        raw,
        hook_registry,
        debug,
        now_epoch_ms,
        None,
        None,
        None,
    )
    .await
}
pub async fn execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target(
    shared_state: V3ResponsesDirectRuntimeSharedState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    debug: &V3DebugRuntime,
    now_epoch_ms: u64,
    initial_plan: &V3ResponsesProtocolExecutionPlan,
    observability_accumulator: Option<V3RuntimeObservabilityAccumulator>,
    request_execution_control: Option<V3RequestExecutionControl>,
) -> V3ResponsesDirectRuntimeOutput {
    execute_v3_responses_direct_runtime_kernel_with_refill(
        shared_state,
        manifest,
        raw,
        hook_registry,
        debug,
        now_epoch_ms,
        Some(initial_plan),
        observability_accumulator,
        request_execution_control,
    )
    .await
}

async fn execute_v3_responses_direct_runtime_kernel_with_refill(
    shared_state: V3ResponsesDirectRuntimeSharedState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    debug: &V3DebugRuntime,
    now_epoch_ms: u64,
    initial_plan: Option<&V3ResponsesProtocolExecutionPlan>,
    observability_accumulator: Option<V3RuntimeObservabilityAccumulator>,
    request_execution_control: Option<V3RequestExecutionControl>,
) -> V3ResponsesDirectRuntimeOutput {
    let control = match request_execution_control.clone() {
        Some(control) => control,
        None => {
            match crate::nodes::V3RequestExecutionControl::from_manifest(manifest, &raw.server_id) {
                Ok(control) => control.with_image_history(shared_state.image_history.clone()),
                Err(error) => {
                    return direct_runtime_helpers_stream::source_failure_output(
                        direct_runtime_helpers_stream::runtime_source(
                            "V3ExecutionAttemptBudget",
                            error.to_string(),
                        ),
                        None,
                        vec![
                            "V3Config05ManifestPublished",
                            "V3Server03HttpRequestRaw",
                            "V3Req04StandardizedResponses",
                        ],
                        &hook_registry,
                    )
                }
            }
        }
    };

    let max_refills = crate::hub_v1::v3_chat_process_refill_max_consecutive();
    let mut owned_plan = initial_plan.cloned();
    let V3ResponsesRefillPrefix {
        items: mut accumulated_items,
        usage: mut accumulated_usage,
    } = owned_plan
        .as_mut()
        .map(|plan| std::mem::take(&mut plan.refill_prefix))
        .unwrap_or_default();
    let inherited_prefix = !accumulated_items.is_empty() || accumulated_usage.is_some();
    let mut payload = raw.body.clone();
    let mut accumulated_attempts: Option<usize> = None;
    let mut accumulated_timing: Option<crate::V3RuntimeTimingSummary> = None;
    let mut timing_complete = true;
    let mut accumulated_node_trace = Vec::new();
    let mut accumulated_failures = Vec::new();
    let mut delivered_sse_frames: Vec<Vec<u8>> = accumulated_items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            direct_runtime_helpers_stream::build_direct_sse_output_item_done_frame(index, item)
        })
        .collect();
    let mut synthesized_output_index = accumulated_items.len();
    let mut rounds = 0usize;
    let mut refill_state = crate::operation_runner::V3RefillChainState::InitialRound;
    let mut request_origin_kind = initial_plan.map_or(
        crate::operation_runner::V3RequestOriginKind::ClientEntry,
        |plan| plan.request_origin_kind,
    );

    loop {
        let mut round_raw = raw.clone();
        round_raw.body = payload.clone();

        let plan_for_round = owned_plan.as_ref().map(|plan| {
            let mut plan = plan.clone();
            if rounds > 0 {
                // Later rounds have a new body, so consume native ingress only
                // for the client round while retaining the captured route.
                plan.native_ingress = None;
                // The original client execution owns the route-policy commit.
                // A refill must not commit the same pending transaction twice.
                plan._route_policy_pending = None;
            }
            plan
        });

        let mut state = V3ResponsesDirectRuntimeCoreState::new()
            .with_client_identity_headers(shared_state.client_identity_headers.clone())
            .with_now_epoch_ms(now_epoch_ms)
            .with_provider_health(shared_state.provider_health.clone())
            .with_active_keys(shared_state.active_keys.clone())
            .with_provider_failure_event_sink(shared_state.provider_failure_event_sink.clone())
            .with_route_selection_event_sink(shared_state.route_selection_event_sink.clone())
            .with_request_execution_control(Some(control.clone()));
        if rounds == 0 {
            state = state.with_observability_accumulator(observability_accumulator.clone());
        }
        state.request_origin_kind = request_origin_kind;
        if let Some(plan) = plan_for_round.as_ref() {
            state = state.with_initial_plan(plan);
        }

        let mut output = execute_v3_responses_direct_runtime_kernel_with_transport_debug_core(
            state,
            manifest,
            round_raw,
            hook_registry,
            default_responses_transport(),
            debug,
            shared_state.debug_node_publication,
        )
        .await;

        if let Some(timing) = output
            .observability
            .as_ref()
            .and_then(|observability| observability.timing)
        {
            accumulated_timing = match accumulated_timing {
                Some(accumulated) => match (
                    accumulated.runtime_total.checked_add(timing.runtime_total),
                    accumulated.external.checked_add(timing.external),
                    accumulated.internal.checked_add(timing.internal),
                ) {
                    (Some(runtime_total), Some(external), Some(internal)) => {
                        Some(crate::V3RuntimeTimingSummary {
                            runtime_total,
                            external,
                            internal,
                        })
                    }
                    _ => {
                        timing_complete = false;
                        None
                    }
                },
                None => Some(timing),
            };
        } else {
            timing_complete = false;
        }

        if let Some(attempts) = output
            .observability
            .as_ref()
            .and_then(|observability| observability.attempts)
        {
            accumulated_attempts = Some(accumulated_attempts.unwrap_or(0).saturating_add(attempts));
        }

        let deliver_immediately = output.error_chain.is_some()
            || output.terminal_disposition.is_some()
            || output.protocol_relay_handoff.is_some();

        // Gather one typed disposition from the single shared policy owner.
        // The completion and tool facts come from the complete governed result.
        // Only the source-summary provenance still reads the native provider
        // observation, because the governed projection may already carry
        // RCC-synthesized reasoning summary content.
        let refill_failure = |error, trace| {
            direct_runtime_helpers_stream::source_failure_output(
                runtime_source("V3HubRespChatProcess03Governed", error),
                None,
                trace,
                &hook_registry,
            )
        };
        let (facts, finalized_response, is_sse) = match &output.client_payload.body {
            V3ClientBody::Json(body) => {
                let response_completed =
                    body.get("status").and_then(Value::as_str).map(str::trim) == Some("completed");
                let has_source_summary = output
                    .stream_observation
                    .as_ref()
                    .is_some_and(|observation| observation.has_source_summary_observed())
                    || output
                        .provider_response_snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.get("body"))
                        .map(crate::hub_v1::has_v3_source_explicit_nonempty_summary)
                        .unwrap_or(false);
                let tool_calls = match crate::hub_v1::collect_v3_governed_response_tool_calls(body)
                {
                    Ok(calls) => calls,
                    Err(error) => return refill_failure(error, accumulated_node_trace),
                };
                (
                    V3ResponsesDirectRefillFacts {
                        tool_calls,
                        has_source_summary,
                        response_completed,
                    },
                    Some(body.clone()),
                    false,
                )
            }
            V3ClientBody::CommittedSse(stream) => {
                let governed =
                    match direct_runtime_helpers_stream::inspect_direct_sse_governed_frames(
                        stream.sealed_frames().as_slice(),
                        output.stream_observation.as_ref(),
                    ) {
                        Ok(facts) => facts,
                        Err(error) => return refill_failure(error, accumulated_node_trace),
                    };
                // The attempt-scoped typed fact is recorded from the complete
                // native stream while each provider event is decoded. The raw
                // SSE snapshot is a 2 MiB diagnostic and a split UTF-8 chunk
                // can lose a terminal summary, so it must never decide refill.
                let has_source_summary = output
                    .stream_observation
                    .as_ref()
                    .is_some_and(|observation| observation.has_source_summary_observed());
                (
                    V3ResponsesDirectRefillFacts {
                        tool_calls: governed.tool_calls,
                        has_source_summary,
                        response_completed: governed.response_completed,
                    },
                    governed.finalized_response,
                    true,
                )
            }
            _ => (V3ResponsesDirectRefillFacts::default(), None, false),
        };

        let has_client_tools = crate::hub_v1::v3_chat_process_request_has_client_tools(&payload);
        let has_complete_nonempty_answer = facts.response_completed
            && (finalized_response
                .as_ref()
                .is_some_and(crate::hub_v1::v3_chat_process_response_has_complete_nonempty_answer)
                || output
                    .stream_observation
                    .as_ref()
                    .and_then(|observation| observation.has_provider_business_content().ok())
                    .unwrap_or(false));
        let refill_plan = crate::operation_runner::evaluate_refill_round(
            refill_state,
            &crate::operation_runner::V3RefillOpContext {
                has_tool_calls: !facts.tool_calls.is_empty(),
                has_source_summary: facts.has_source_summary,
                response_completed: facts.response_completed,
                deliver_immediately,
                has_client_tools,
                has_complete_nonempty_answer,
                refill_used: control.refill_used(),
                max_consecutive_refills: max_refills,
                has_finalized_response: finalized_response.is_some(),
                deadline_active: control.deadline_unix_ms().is_ok(),
            },
        );

        if matches!(
            refill_plan,
            crate::operation_runner::V3RefillTransitionPlan::ContinueRefill { .. }
        ) {
            if let Some(finalized) = finalized_response.as_ref() {
                if let Ok(next_payload) =
                    crate::hub_v1::build_v3_chat_process_refill_continuation_request(
                        crate::hub_v1::V3HubEntryProtocol::Responses,
                        &payload,
                        finalized,
                    )
                {
                    if control.try_admit_refill(max_refills) {
                        refill_state = crate::operation_runner::apply_refill_transition(
                            refill_state,
                            &refill_plan,
                        );
                        control.begin_refill_execution();
                        crate::hub_v1::accumulate_v3_chat_process_refill_usage(
                            &mut accumulated_usage,
                            crate::hub_v1::extract_v3_runtime_usage_summary(finalized),
                        );
                        accumulated_items.extend(
                            crate::hub_v1::collect_v3_chat_process_business_output_items(finalized),
                        );

                        if is_sse {
                            if let V3ClientBody::CommittedSse(stream) = std::mem::replace(
                                &mut output.client_payload.body,
                                V3ClientBody::Bytes(Vec::new()),
                            ) {
                                // Frames already handed to the live sink are
                                // irrevocable. Count the business items they
                                // carried so the assembly never synthesizes a
                                // second `output_item.done` for them.
                                let _sealed_frames = stream.sealed_frames();
                                let delivered_item_count = 0;
                                let chunks = collect_direct_committed_sse(stream).await;
                                let segments =
                                    direct_runtime_helpers_stream::split_direct_sse_committed_chunks(
                                        &chunks,
                                    );
                                append_direct_sse_intermediate_content(
                                    &segments,
                                    finalized,
                                    &mut delivered_sse_frames,
                                    &mut synthesized_output_index,
                                    delivered_item_count,
                                );
                            }
                        }

                        accumulated_node_trace.append(&mut output.node_trace);
                        if let Some(observability) = output.observability.as_mut() {
                            accumulated_failures.append(&mut observability.provider_failure_events);
                        }
                        (payload, request_origin_kind) =
                            match crate::operation_runner::capture_refill_client_json(
                                next_payload,
                                &raw.request_id,
                                control.refill_used(),
                            ) {
                                Ok(captured) => captured,
                                Err(error) => {
                                    return direct_runtime_helpers_stream::source_failure_output(
                                        runtime_source("capture_client_json", error.to_string()),
                                        None,
                                        accumulated_node_trace,
                                        &hook_registry,
                                    );
                                }
                            };
                        accumulated_node_trace.push("capture_client_json");
                        rounds += 1;
                        continue;
                    }
                }
            }
        }

        // No further execution: deliver the current real result. Fold the final
        // round into the accumulated chain before writing it back.
        if rounds > 0 || inherited_prefix {
            if !deliver_immediately {
                if let Some(finalized) = finalized_response.as_ref() {
                    crate::hub_v1::accumulate_v3_chat_process_refill_usage(
                        &mut accumulated_usage,
                        crate::hub_v1::extract_v3_runtime_usage_summary(finalized),
                    );
                }
                match &output.client_payload.body {
                    V3ClientBody::Json(_) => {
                        if let V3ClientBody::Json(mut body) = std::mem::replace(
                            &mut output.client_payload.body,
                            V3ClientBody::Bytes(Vec::new()),
                        ) {
                            crate::hub_v1::merge_v3_chat_process_refill_output_items(
                                &mut body,
                                &accumulated_items,
                            );
                            if let Some(usage) = accumulated_usage.as_ref() {
                                crate::hub_v1::write_v3_chat_process_refill_usage(&mut body, usage);
                            }
                            output.client_payload.body = V3ClientBody::Json(body);
                        }
                    }
                    V3ClientBody::CommittedSse(_) => {
                        if let V3ClientBody::CommittedSse(stream) = std::mem::replace(
                            &mut output.client_payload.body,
                            V3ClientBody::Bytes(Vec::new()),
                        ) {
                            let chunks = collect_direct_committed_sse(stream).await;
                            let segments =
                                direct_runtime_helpers_stream::split_direct_sse_committed_chunks(
                                    &chunks,
                                );
                            for segment in &segments {
                                let is_terminal = segment.value.as_ref().is_some_and(|value| {
                                    value.get("type").and_then(Value::as_str).is_some_and(
                                        |event_type| {
                                            routecodex_v3_config::table_fsm::contains_key(
                                                DIRECT_REFILL_TERMINAL_EVENT_TYPES,
                                                event_type,
                                            )
                                        },
                                    )
                                });
                                let bytes = if is_terminal {
                                    // The terminal response owns the whole
                                    // accumulated business list, not just the last
                                    // round.
                                    direct_runtime_helpers_stream::rewrite_direct_sse_terminal_output_items(
                                    &segment.bytes,
                                    &accumulated_items,
                                    accumulated_usage.as_ref(),
                                )
                                } else {
                                    // Prior rounds already occupy indexes
                                    // 0..accumulated; do not let this round reuse them.
                                    direct_runtime_helpers_stream::shift_direct_sse_output_index(
                                        &segment.bytes,
                                        accumulated_items.len(),
                                    )
                                };
                                delivered_sse_frames.push(bytes);
                            }
                            match crate::nodes::V3CommittedClientSseStream::assemble_refill_rounds(
                                &delivered_sse_frames,
                                control.attempt_budget(),
                            ) {
                                Ok(committed) => {
                                    output.client_payload.body =
                                        V3ClientBody::CommittedSse(committed);
                                }
                                Err(reason) => {
                                    // Assembling the multi-round delivery is the last
                                    // local step. A failure here is a real local
                                    // failure and must enter the typed Error chain;
                                    // it must never ship an empty 200 body as if the
                                    // request had succeeded.
                                    accumulated_node_trace.append(&mut output.node_trace);
                                    if let Some(observability) = output.observability.as_mut() {
                                        accumulated_failures
                                            .append(&mut observability.provider_failure_events);
                                    }
                                    let mut failure =
                                        direct_runtime_helpers_stream::source_failure_output(
                                            direct_runtime_helpers_stream::runtime_source(
                                                "V3ChatProcessRefillDeliveryAssembly",
                                                reason.to_string(),
                                            ),
                                            None,
                                            vec!["V3ChatProcessRefillDeliveryAssembly"],
                                            &hook_registry,
                                        );
                                    prepend_refill_observations(
                                        &mut failure,
                                        accumulated_node_trace,
                                        accumulated_failures,
                                    );
                                    return failure;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if let Some(observability) = output.observability.as_mut() {
                if accumulated_usage.is_some() {
                    observability.usage = accumulated_usage.clone();
                }
                if accumulated_attempts.is_some() {
                    observability.attempts = accumulated_attempts;
                }
            }
            if let (Some(stream_observation), Some(usage)) = (
                output.stream_observation.as_ref(),
                accumulated_usage.as_ref(),
            ) {
                let snapshot = crate::hub_v1::V3RuntimeStreamObservationSnapshot {
                    usage: Some(usage.clone()),
                    ..Default::default()
                };
                if let Err(error) = stream_observation.merge_snapshot(&snapshot) {
                    // Usage observation sync is diagnostic; preserve the completed
                    // business result and its original error/handoff disposition.
                    eprintln!("V3 refill usage observation failed: {error}");
                }
            }
            if timing_complete {
                if let Some(timing) = accumulated_timing {
                    if let Some(observability) = output.observability.as_mut() {
                        observability.timing = Some(timing);
                    }
                    if let Some(stream_observation) = output.stream_observation.as_ref() {
                        let snapshot = crate::hub_v1::V3RuntimeStreamObservationSnapshot {
                            timing: Some(timing),
                            ..Default::default()
                        };
                        if let Err(error) = stream_observation.merge_snapshot(&snapshot) {
                            // Timing is diagnostic. Preserve the completed business
                            // result and its original error/handoff disposition.
                            eprintln!("V3 refill timing observation failed: {error}");
                        }
                    }
                }
            }
        }

        if let Some(handoff) = output.protocol_relay_handoff.as_mut() {
            if request_origin_kind == crate::operation_runner::V3RequestOriginKind::InternalFollowup
            {
                handoff.refill_request = Some((payload, request_origin_kind));
                handoff.refill_prefix = V3ResponsesRefillPrefix {
                    items: accumulated_items,
                    usage: accumulated_usage,
                };
            }
        }
        prepend_refill_observations(&mut output, accumulated_node_trace, accumulated_failures);
        return output;
    }
}

const DIRECT_REFILL_TERMINAL_EVENT_TYPES: &[(&str, bool)] = &[
    ("response.completed", true),
    ("response.incomplete", true),
    ("response.done", true),
    ("response.failed", true),
];

// Completed rounds contribute returned diagnostics only. Never seed these
// observations into another round's accounting, provider policy or health sink.
fn prepend_refill_observations(
    output: &mut V3ResponsesDirectRuntimeOutput,
    mut prior_trace: Vec<&'static str>,
    mut prior_failures: Vec<V3RuntimeProviderFailureObservation>,
) {
    if let Some(handoff) = output.protocol_relay_handoff.as_mut() {
        let mut trace = prior_trace.clone();
        trace.append(&mut handoff.node_trace);
        handoff.node_trace = trace;
        let mut failures = prior_failures.clone();
        failures.append(&mut handoff.provider_failure_events);
        handoff.provider_failure_events = failures;
    }
    prior_trace.append(&mut output.node_trace);
    output.node_trace = prior_trace;
    if !prior_failures.is_empty() {
        let observability = output
            .observability
            .get_or_insert_with(V3RuntimeObservability::default);
        prior_failures.append(&mut observability.provider_failure_events);
        observability.provider_failure_events = prior_failures;
    }
}

async fn collect_direct_committed_sse(
    mut stream: crate::nodes::V3CommittedClientSseStream,
) -> Vec<bytes::Bytes> {
    let mut chunks = Vec::new();
    while let Some(chunk) = stream.next().await {
        chunks.push(chunk);
    }
    chunks
}

fn append_direct_sse_intermediate_content(
    segments: &[direct_runtime_helpers_stream::V3DirectSseFrameSegment],
    finalized: &Value,
    delivered: &mut Vec<Vec<u8>>,
    next_output_index: &mut usize,
    delivered_item_count: usize,
) {
    // `next_output_index` is the number of business items already accumulated
    // from earlier rounds. Offset this round's frames so two rounds cannot both
    // claim the same `output_index`.
    let offset = *next_output_index;
    let mut prepared: Vec<Vec<u8>> = Vec::new();
    let mut kept = 0usize;
    for segment in segments {
        let is_content = segment.value.as_ref().is_some_and(|value| {
            let Some(event_type) = value.get("type").and_then(Value::as_str) else {
                return false;
            };
            event_type.starts_with("response.output_item.")
                || event_type.starts_with("response.content_part.")
                || event_type == "response.output_text.delta"
        });
        if is_content {
            prepared.push(
                direct_runtime_helpers_stream::shift_direct_sse_output_index(
                    &segment.bytes,
                    offset,
                ),
            );
            kept += 1;
        }
    }

    let item_count = crate::hub_v1::collect_v3_chat_process_business_output_items(finalized).len();

    // A provider that streamed only a terminal event still owns real business
    // content. Surface it as output_item events so the client sees one stream
    // with all rounds' text instead of losing the intermediate round. Items
    // whose frames already reached the live sink are not synthesized again;
    // their bytes cannot be retracted.
    if kept == 0 {
        for (position, item) in
            crate::hub_v1::collect_v3_chat_process_business_output_items(finalized)
                .into_iter()
                .enumerate()
        {
            if position < delivered_item_count {
                continue;
            }
            if let Some(frame) =
                direct_runtime_helpers_stream::build_direct_sse_output_item_done_frame(
                    offset + position,
                    &item,
                )
            {
                prepared.push(frame);
            }
        }
    }

    delivered.extend(prepared);
    *next_output_index = offset + item_count;
}

pub async fn execute_v3_responses_direct_runtime_kernel<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
) -> V3ResponsesDirectRuntimeOutput {
    execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new().with_provider_health(
            V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(manifest),
        ),
        manifest,
        raw,
        hook_registry,
        transport,
    )
    .await
}
