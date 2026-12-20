use super::direct_runtime_helpers_stream::{
    candidate_key, client_payload_debug_value, debug_error_output, runtime_source,
};
use super::direct_state::{
    V3DirectDebugNodePublication, V3ResponsesDirectRuntimeCoreState,
    V3ResponsesDirectRuntimeOutput, V3ResponsesProtocolExecutionPlan,
    V3ResponsesProtocolExecutionPlanFailure,
};
use super::execute_v3_responses_direct_runtime_kernel_core;
use super::{
    async_trait, json, Arc, BTreeSet, Mutex, ResponsesTransport, V3Config05ManifestPublished,
    V3DebugError, V3DebugRuntime, V3DryRunFixture, V3Error01SourceRaised, V3ErrorSourceKind,
    V3HookRegistry, V3ProviderError, V3ProviderFailureRuntimeHealth, V3ProviderFailureSessionScope,
    V3ProviderResp14Raw, V3ProviderResponseHeader, V3Transport13ResponsesHttpRequest, Value,
};

/// Plan immediately under the request's original execution control.
use crate::nodes::*;
use futures_util::StreamExt;
pub async fn plan_v3_responses_protocol_execution_with_recovery(
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    provider_health: impl Into<V3ProviderFailureRuntimeHealth>,
    now_epoch_ms: u64,
    image_history: Option<crate::V3ImageHistoryView>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<
    (V3ResponsesProtocolExecutionPlan, V3RequestExecutionControl),
    V3ResponsesProtocolExecutionPlanFailure,
> {
    let control = V3RequestExecutionControl::from_manifest(manifest, &raw.server_id)
        .map_err(|error| {
            protocol_plan_source_failure(
                runtime_source("V3RequestExecutionControl", error.to_string()),
                vec!["V3Config05ManifestPublished", "V3Server03HttpRequestRaw"],
            )
        })?
        .with_image_history(image_history);
    let provider_health: V3ProviderFailureRuntimeHealth = provider_health.into();
    let tracker =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared();
    let residence_deadline =
        tokio::time::Instant::from_std(control.attempt_budget().residence_deadline());
    let mut ticket = None;
    let mut local_wait_guard = None;
    let mut wait_deadline: Option<tokio::time::Instant> = None;
    let plan = loop {
        if let Some(t) = ticket.as_ref() {
            if local_wait_guard.is_none() {
                local_wait_guard = Some(control.enter_local_unbounded_wait());
            }
            tracker.wait_until_fifo_head(t).await;
            while let Some(until) = tracker.local_backoff_until(t.queue_key()) {
                tokio::time::sleep_until(until).await;
            }
        }
        let notified = tracker.slot_released_notified();
        tokio::pin!(notified);
        let tried_as_head = ticket.as_ref().is_some_and(|t| tracker.is_fifo_head(t));
        let attempt = tracker.with_active_fifo_ticket(ticket.as_ref(), || {
            plan_v3_responses_protocol_execution_with_captured_target(
                manifest,
                raw.clone(),
                provider_health.clone(),
                now_epoch_ms,
                &mut None,
                control.image_history.as_ref(),
                active_keys.clone(),
            )
        });
        match attempt {
            Ok(plan) => {
                if let Some(t) = ticket.take() {
                    control.store_fifo_ticket(t);
                }
                drop(local_wait_guard);
                break plan;
            }
            Err(failure) => {
                let Some(policy) = failure.concurrency_wait_policy.clone() else {
                    return Err(failure);
                };
                if policy.wait_until_slot {
                    if local_wait_guard.is_none() {
                        local_wait_guard = Some(control.enter_local_unbounded_wait());
                    }
                    if ticket
                        .as_ref()
                        .is_none_or(|t| t.queue_key() != policy.queue_key)
                    {
                        ticket = Some(tracker.enqueue_fifo_waiter(&policy.queue_key));
                    }
                    if !tried_as_head {
                        continue;
                    }
                    if let Some(t) = ticket.as_ref() {
                        if let Some(until) = tracker.local_backoff_until(t.queue_key()) {
                            tokio::time::sleep_until(until).await;
                            continue;
                        }
                    }
                    notified.await;
                    continue;
                }
                let deadline = *wait_deadline.get_or_insert_with(|| {
                    let acquire_deadline = tokio::time::Instant::now()
                        + std::time::Duration::from_millis(policy.acquire_timeout_ms);
                    acquire_deadline.min(residence_deadline)
                });
                if tokio::time::Instant::now() >= deadline {
                    return Err(failure);
                }
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    return tracker
                        .with_active_fifo_ticket(ticket.as_ref(), || {
                            plan_v3_responses_protocol_execution_with_captured_target(
                                manifest,
                                raw,
                                provider_health,
                                now_epoch_ms,
                                &mut None,
                                control.image_history.as_ref(),
                                active_keys,
                            )
                        })
                        .map(|plan| (plan, control));
                }
            }
        }
    };
    Ok((plan, control))
}

pub fn plan_v3_responses_protocol_execution_with_provider_health(
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    provider_health: impl Into<V3ProviderFailureRuntimeHealth>,
    now_epoch_ms: u64,
) -> Result<V3ResponsesProtocolExecutionPlan, V3ResponsesProtocolExecutionPlanFailure> {
    plan_v3_responses_protocol_execution_with_captured_target(
        manifest,
        raw,
        provider_health,
        now_epoch_ms,
        &mut None,
        None,
        None,
    )
}

fn plan_v3_responses_protocol_execution_with_captured_target(
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    provider_health: impl Into<V3ProviderFailureRuntimeHealth>,
    now_epoch_ms: u64,
    captured_target: &mut Option<crate::operation_runner::V3ResolveTargetSideOutput>,
    image_history: Option<&crate::V3ImageHistoryView>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<V3ResponsesProtocolExecutionPlan, V3ResponsesProtocolExecutionPlanFailure> {
    let mut trace = vec!["V3Config05ManifestPublished", "V3Server03HttpRequestRaw"];
    struct DirectPlanPreparation {
        allowed_modes: Vec<String>,
        entry_protocol: &'static str,
        request_is_compaction: bool,
        has_history_images: bool,
    }

    let captured = captured_target.take();
    let planned_manifest = std::sync::Arc::new(manifest.clone());
    let prepared_manifest = std::sync::Arc::clone(&planned_manifest);
    let image_history = image_history.cloned();
    let ingress = match crate::operation_runner::run_v3_direct_request_ingress(
        raw,
        crate::operation_runner::V3RequestOriginKind::ClientEntry,
        build_v3_req_04_standardized_responses_from_v3_server_03,
        |standardized| &mut standardized.body,
        move |standardized| {
            if standardized
                .body
                .get("previous_response_id")
                .is_some_and(|value| !value.is_null())
            {
                return Err(runtime_source(
                    "V3HubReqInbound02Normalized",
                    "protocol execution plan only handles non-continuation responses requests",
                ));
            }
            let allowed_modes = match prepared_manifest
                .servers
                .get(&standardized.server_id)
                .and_then(|server| server.execution.as_ref())
            {
                Some(execution) => execution.allowed_modes.clone(),
                None => {
                    return Err(runtime_source(
                        "V3Execution11ProtocolDecision",
                        format!(
                            "server {} lacks execution allowed_modes",
                            standardized.server_id
                        ),
                    ))
                }
            };
            let request_is_compaction = standardized.request_purpose.is_compaction()
                || standardized
                    .endpoint
                    .trim_end_matches('/')
                    .ends_with("/responses/compact");
            let entry_protocol = if standardized.endpoint.starts_with("/v1/messages") {
                "anthropic"
            } else {
                "responses"
            };
            let has_history_images = entry_protocol == "responses"
                && crate::image_history::has_unprojected_history_images(
                    &standardized.body,
                    image_history.as_ref(),
                );
            Ok(DirectPlanPreparation {
                allowed_modes,
                entry_protocol,
                request_is_compaction,
                has_history_images,
            })
        },
        move |standardized, prepared| {
            if let Some(target) = captured.clone() {
                crate::operation_runner::V3ResolveTargetExecutionMode::CapturedHandoff {
                    opaque_hit: target.opaque_hit,
                    route_policy_pending: target.route_policy_pending,
                    route_policy_scope: target.route_policy_scope,
                }
            } else {
                crate::operation_runner::V3ResolveTargetExecutionMode::DirectFresh {
                    manifest: std::sync::Arc::clone(&planned_manifest),
                    server_id: standardized.server_id.clone(),
                    endpoint_path: standardized.endpoint.clone(),
                    entry_protocol: prepared.entry_protocol.to_string(),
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
            }
        },
        |_, prepared| prepared.has_history_images,
    ) {
        Ok(ingress) => ingress,
        Err(crate::operation_runner::V3DirectRequestIngressError::Normalize(error)) => {
            trace.push("V3Req04StandardizedResponses");
            return Err(protocol_plan_source_failure(
                runtime_source("V3Req04StandardizedResponses", error),
                trace,
            ));
        }
        Err(crate::operation_runner::V3DirectRequestIngressError::Prepare(error)) => {
            trace.push("V3Req04StandardizedResponses");
            return Err(protocol_plan_source_failure(error, trace));
        }
        Err(crate::operation_runner::V3DirectRequestIngressError::Resolve(
            crate::operation_runner::V3ResolveTargetOperatorError::Typed(source),
        )) => {
            trace.push("V3Req04StandardizedResponses");
            return Err(protocol_plan_failure(source, trace));
        }
        Err(crate::operation_runner::V3DirectRequestIngressError::Resolve(
            crate::operation_runner::V3ResolveTargetOperatorError::OperatorFault(fault),
        )) => {
            trace.push("V3Req04StandardizedResponses");
            return Err(crate::kernel::protocol_plan_operator_fault(fault, trace));
        }
    };
    trace.push("V3Req04StandardizedResponses");
    let allowed_modes = ingress.prepared.allowed_modes.clone();
    let standardized = ingress.standardized;
    let resolved_target = ingress.target;
    // Retain the route hit and its pending observation through recovery rounds.
    // Capacity/health changes may reselect a target, never re-enter the Router.
    *captured_target = Some(crate::operation_runner::V3ResolveTargetSideOutput {
        opaque_hit: resolved_target.opaque_hit.clone(),
        route_policy_pending: resolved_target.route_policy_pending.clone(),
        route_policy_scope: resolved_target.route_policy_scope.clone(),
    });
    trace.extend([
        "V3Router05RequestClassified",
        "V3Router06RoutePoolResolved",
        "V3Router07OpaqueTargetHitOnce",
    ]);
    let deterministic_sample =
        crate::provider_failure_runtime_policy::v3_relay_provider_target_selection_sample(
            &standardized.request_id,
        );
    let provider_health = provider_health.into();
    let preplan =
        match crate::operation_runner::plan_execution::run_v3_plan_execution_preplan_operator_with_active_keys(
            standardized.body.clone(),
            manifest.clone(),
            crate::operation_runner::plan_execution::V3PlanExecutionTargetSource::OpaqueHit(
                resolved_target.opaque_hit,
            ),
            standardized.failure_session_scope.clone(),
            provider_health,
            active_keys,
            now_epoch_ms,
            deterministic_sample,
            crate::operation_runner::plan_execution::V3PlanExecutionModePolicy::responses_entry(
                allowed_modes.clone(), standardized.request_purpose,
            ),
        ) {
            Ok(preplan) => preplan,
            Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::Exhausted {
                expanded,
                exhaustion,
                ..
            }) => {
                let mut failure = protocol_plan_source_failure(
                    crate::shared_parts::direct_plain_error(
                        V3ErrorSourceKind::TargetPoolExhausted,
                        "V3Target10ConcreteProviderSelected",
                        "selected_target_exhausted",
                        format!(
                            "{} candidates unavailable",
                            exhaustion.attempted_candidates.len()
                        ),
                    ),
                    trace,
                );
                if exhaustion.has_concurrency_saturated() {
                    failure.concurrency_wait_policy = Some(
                        crate::operation_runner::plan_execution::saturated_wait_policy(
                            &expanded,
                            &exhaustion,
                        ),
                    );
                }
                failure.recovery_candidates = Some(expanded);
                return Err(failure);
            }
            Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::Failed(source)) => {
                return Err(protocol_plan_failure(source, trace))
            }
            Err(crate::operation_runner::plan_execution::V3PlanExecutionStop::OperatorFault(
                fault,
            )) => return Err(crate::kernel::protocol_plan_operator_fault(fault, trace)),
        };
    trace.push("V3Target08KindClassified");
    trace.push("V3Target09CandidateSetExpanded");
    trace.push("V3Target10ConcreteProviderSelected");
    trace.push("V3Execution11ProtocolDecision");
    let protocol_candidate_keys =
        if standardized.request_purpose == crate::nodes::V3RequestPurpose::NativeCompaction {
            preplan
                .expanded
                .candidates
                .iter()
                .map(candidate_key)
                .collect()
        } else {
            match protocol_candidate_keys_for_decision_mode(
                &preplan.expanded,
                "responses",
                &allowed_modes,
                preplan.protocol_decision.mode,
            ) {
                Ok(keys) => keys,
                Err(source) => return Err(protocol_plan_source_failure(source, trace)),
            }
        };
    Ok(V3ResponsesProtocolExecutionPlan {
        request_origin_kind: crate::operation_runner::V3RequestOriginKind::ClientEntry,
        refill_prefix: Default::default(),
        native_ingress: Some(standardized),
        decision: preplan.protocol_decision,
        node_trace: trace,
        expanded: preplan.expanded,
        protocol_candidate_keys,
        request_local_busy_candidates: BTreeSet::new(),
        _route_policy_pending: resolved_target.route_policy_pending,
        _route_policy_scope: resolved_target.route_policy_scope,
    })
}

pub(crate) fn protocol_candidate_keys_for_decision_mode(
    expanded: &routecodex_v3_target::V3Target09CandidateSetExpanded,
    entry_protocol: &str,
    allowed_modes: &[String],
    mode: V3Execution11ProtocolDecisionMode,
) -> crate::shared_parts::V3DirectSourceResult<BTreeSet<String>> {
    let mut candidate_keys = BTreeSet::new();
    for candidate in &expanded.candidates {
        let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
            occurrence: candidate
                .occurrences
                .first()
                .expect("expanded occurrence")
                .clone(),
            route: expanded.route.clone(),
            candidate: candidate.clone(),
            candidate_count: expanded.candidates.len(),
            unavailable_candidates: Vec::new(),
            attempts: 1,
            default_floor_protected: false,
            active_selection: None,
            account_rotation: None,
            selected_via_auto_cooldown_revival: false,
        };
        match build_v3_execution_11_protocol_decision_from_v3_target_10(
            selected,
            entry_protocol,
            allowed_modes,
        ) {
            Ok(decision) if decision.mode == mode => {
                candidate_keys.insert(candidate_key(candidate));
            }
            Ok(_) => {}
            Err(source) if source.code == "protocol_mismatch_relay_not_allowed" => {}
            Err(source) if source.code == "responses_process_chat_relay_not_allowed" => {}
            Err(source) => {
                return Err(crate::nodes::raise_v3_execution_11_protocol_decision_failure(source));
            }
        }
    }
    if candidate_keys.is_empty() {
        return Err(crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Execution11ProtocolDecision",
            "protocol_mode_candidate_set_empty",
            "protocol decision produced no candidate keys for selected execution mode",
        ));
    }
    Ok(candidate_keys)
}

fn protocol_plan_failure(
    source: V3Error01SourceRaised,
    node_trace: Vec<&'static str>,
) -> V3ResponsesProtocolExecutionPlanFailure {
    V3ResponsesProtocolExecutionPlanFailure {
        source: Box::new(source),
        node_trace,
        error_operator_fault: None,
        recovery_candidates: None,
        concurrency_wait_policy: None,
    }
}

pub(crate) fn protocol_plan_source_failure(
    source: crate::shared_parts::V3DirectSourceError,
    node_trace: Vec<&'static str>,
) -> V3ResponsesProtocolExecutionPlanFailure {
    match source {
        Ok(source) => protocol_plan_failure(source, node_trace),
        Err(fault) => crate::kernel::protocol_plan_operator_fault(fault, node_trace),
    }
}

pub(crate) async fn execute_v3_responses_direct_runtime_kernel_with_transport_debug_core<
    T: ResponsesTransport,
>(
    state: V3ResponsesDirectRuntimeCoreState,
    manifest: &V3Config05ManifestPublished,
    raw: V3Server03HttpRequestRaw,
    hook_registry: V3HookRegistry,
    transport: &T,
    debug: &V3DebugRuntime,
    node_publication: V3DirectDebugNodePublication,
) -> V3ResponsesDirectRuntimeOutput {
    let scope = match debug.start_trace(&raw.server_id, &raw.request_id, &raw.execution_id) {
        Ok(scope) => scope,
        Err(error) => {
            return debug_error_output("V3Debug01TraceContextStarted", error, &hook_registry)
        }
    };
    if let Err(error) = debug.capture_raw_request(&scope, raw.body.clone()) {
        return debug_error_output("V3Debug02RawRequestCaptured", error, &hook_registry);
    }

    let output = crate::attempt_recovery::scope_snapshot_capture(
        debug.should_capture_snapshot_stage("provider-request"),
        debug.should_capture_snapshot_stage("provider-response"),
        execute_v3_responses_direct_runtime_kernel_core(
            state,
            manifest,
            raw,
            hook_registry,
            transport,
        ),
    )
    .await;

    if node_publication == V3DirectDebugNodePublication::Runtime {
        for node_id in &output.node_trace {
            if let Err(error) = debug.record_node_event(
                &scope,
                *node_id,
                "executed",
                output
                    .error_chain
                    .as_ref()
                    .map(|chain| json!({"error_chain": chain})),
            ) {
                return debug_error_output("V3Debug01NodeEventRegistered", error, &hook_registry);
            }
        }
    }
    if let Err(error) =
        debug.capture_raw_response(&scope, client_payload_debug_value(&output.client_payload))
    {
        if node_publication == V3DirectDebugNodePublication::ServerCloseout {
            eprintln!("V3 Direct response capture failed; retaining the composed runtime outcome: {error}");
        } else {
            return debug_error_output("V3Debug03RawResponseCaptured", error, &hook_registry);
        }
    }
    output
}

#[derive(Debug)]
struct V3DryRunNoNetworkTransport {
    response_payload: Value,
    captured_provider_request: Arc<Mutex<Option<Value>>>,
}

#[async_trait]
impl ResponsesTransport for V3DryRunNoNetworkTransport {
    fn is_offline(&self) -> bool {
        true
    }

    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        if let Ok(mut captured) = self.captured_provider_request.lock() {
            *captured = Some(request.provider_request_projection());
        }
        if let Some(response) =
            crate::hub_v1::captured_provider_response_for_dry_run(&request, &self.response_payload)
        {
            return response;
        }
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&self.response_payload).map_err(|error| {
                V3ProviderError::ResponseBody {
                    request_id: request.request_id().to_string(),
                    provider_id: request.provider_id().to_string(),
                    reason: error.to_string(),
                }
            })?,
        ))
    }
}

async fn collect_v3_response_dry_run_client_payload(
    payload: &mut V3Resp15ClientPayload,
) -> Result<Value, String> {
    let body = std::mem::replace(&mut payload.body, V3ClientBody::Bytes(Vec::new()));
    let body = match body {
        V3ClientBody::Json(body) => json!({"bodyKind": "json", "body": body}),
        V3ClientBody::Bytes(body) => json!({
            "bodyKind": "bytes",
            "rawBody": String::from_utf8_lossy(&body)
        }),
        V3ClientBody::Sse(mut stream) => {
            let mut raw_sse = Vec::new();
            while let Some(chunk) = stream.next().await {
                raw_sse.extend_from_slice(&chunk.map_err(|error| error.message)?);
            }
            json!({
                "bodyKind": "sse",
                "rawSse": String::from_utf8(raw_sse)
                    .map_err(|error| format!("projected client SSE is not UTF-8: {error}"))?
            })
        }
        V3ClientBody::CommittedSse(mut stream) => {
            let mut raw_sse = Vec::new();
            while let Some(chunk) = stream.next().await {
                raw_sse.extend_from_slice(&chunk);
            }
            json!({
                "bodyKind": "sse",
                "rawSse": String::from_utf8(raw_sse)
                    .map_err(|error| format!("projected client SSE is not UTF-8: {error}"))?
            })
        }
    };
    let mut projection = json!({
        "object": "routecodex.v3.client_response_snapshot",
        "stage": "client-response",
        "status": payload.status,
        "headers": payload.headers,
    });
    projection
        .as_object_mut()
        .expect("client response projection must be an object")
        .extend(
            body.as_object()
                .expect("client response body projection must be an object")
                .clone(),
        );
    Ok(projection)
}

pub async fn execute_v3_responses_direct_dry_run_runtime(
    fixture: V3DryRunFixture,
    manifest: &V3Config05ManifestPublished,
    debug: &V3DebugRuntime,
) -> crate::V3FoundationRuntimeOutput {
    execute_v3_responses_direct_dry_run_runtime_with_client_identity(
        fixture,
        manifest,
        debug,
        None,
        Vec::new(),
    )
    .await
}

pub async fn execute_v3_responses_direct_dry_run_runtime_with_initial_target(
    fixture: V3DryRunFixture,
    manifest: &V3Config05ManifestPublished,
    debug: &V3DebugRuntime,
    initial_plan: &V3ResponsesProtocolExecutionPlan,
) -> crate::V3FoundationRuntimeOutput {
    execute_v3_responses_direct_dry_run_runtime_with_client_identity(
        fixture,
        manifest,
        debug,
        Some(initial_plan),
        Vec::new(),
    )
    .await
}

pub async fn execute_v3_responses_direct_dry_run_runtime_with_client_identity(
    fixture: V3DryRunFixture,
    manifest: &V3Config05ManifestPublished,
    debug: &V3DebugRuntime,
    initial_plan: Option<&V3ResponsesProtocolExecutionPlan>,
    client_identity_headers: Vec<(String, String)>,
) -> crate::V3FoundationRuntimeOutput {
    let response_replay =
        crate::hub_v1::is_captured_provider_response_for_dry_run(&fixture.response_payload);
    if let Err(error) = debug.register_dry_run_fixture(fixture.clone()) {
        return crate::project_v3_debug_failure("V3DryRunFixtureRegistered", error);
    }
    if let Err(error) = debug.build_dry_run_execution_plan(&fixture.fixture_id) {
        return crate::project_v3_debug_failure("V3DryRunExecutionPlanned", error);
    }
    let request_id = format!("dry-run-{}", fixture.fixture_id);
    let execution_id = format!("dry-run-exec-{}", fixture.fixture_id);
    let scope = match debug.start_trace(&fixture.server_id, &request_id, &execution_id) {
        Ok(scope) => scope,
        Err(error) => {
            return crate::project_v3_debug_failure("V3Debug01TraceContextStarted", error)
        }
    };
    let session_id = match debug.start_snapshot_session(&scope, "dry-run") {
        Ok(session_id) => session_id,
        Err(error) => return crate::project_v3_debug_failure("V3SnapshotSessionStarted", error),
    };
    let captured_provider_request = Arc::new(Mutex::new(None));
    let transport = V3DryRunNoNetworkTransport {
        response_payload: fixture.response_payload.clone(),
        captured_provider_request: Arc::clone(&captured_provider_request),
    };
    let dry_port = manifest
        .servers
        .get(&fixture.server_id)
        .map(|server| server.port);
    let dry_pipeline_id = format!("dry-pipeline-{}", fixture.fixture_id);
    // Normalize the fixture under its isolated identity while reusing routing.
    let core_state = match initial_plan {
        Some(plan) => V3ResponsesDirectRuntimeCoreState::new().with_initial_route(plan),
        None => V3ResponsesDirectRuntimeCoreState::new(),
    }
    .with_client_identity_headers(client_identity_headers)
    .with_provider_health_neutral()
    .with_exhaustion_rescue_probe_disabled();
    let mut output = execute_v3_responses_direct_runtime_kernel_with_transport_debug_core(
        core_state,
        manifest,
        V3Server03HttpRequestRaw {
            server_id: fixture.server_id.clone(),
            port: dry_port,
            // Dry Run still traverses the typed transport handoff. Its
            // pipeline identity belongs to the control carrier, not the
            // fixture request payload.
            pipeline_id: Some(dry_pipeline_id.clone()),
            failure_session_scope: V3ProviderFailureSessionScope::new(
                &fixture.server_id,
                manifest
                    .servers
                    .get(&fixture.server_id)
                    .map(|server| server.routing_group.as_str())
                    .unwrap_or("dry-run"),
                "dry-run",
            )
            .expect("dry-run failure session scope")
            .with_transport_handoff_scope(
                dry_pipeline_id,
                dry_port.expect("dry-run server port"),
                1,
            )
            .expect("dry-run transport handoff scope"),
            request_id,
            execution_id,
            method: fixture.method.clone(),
            path: fixture.path.clone(),
            request_purpose: crate::nodes::V3RequestPurpose::Conversation,
            body: fixture.request_payload.clone(),
        },
        crate::register_responses_direct_hooks(),
        &transport,
        debug,
        V3DirectDebugNodePublication::Runtime,
    )
    .await;
    if let Some(index) = output
        .node_trace
        .iter()
        .position(|node| *node == "V3Transport13ResponsesHttpRequest")
    {
        output
            .node_trace
            .insert(index + 1, "V3DryRunNoNetworkTerminalEffect");
    }
    let client_response = if response_replay {
        match collect_v3_response_dry_run_client_payload(&mut output.client_payload).await {
            Ok(client_response) => {
                output.node_trace.push("V3DryRunResponseReplayCaptured");
                Some(client_response)
            }
            Err(error) => {
                let _ = debug.release_snapshot_session(&scope, &session_id);
                return crate::project_v3_debug_failure(
                    "V3DryRunResponseReplayCaptured",
                    V3DebugError::MalformedFixture(error),
                );
            }
        }
    } else {
        None
    };
    output.node_trace.push("V3Server16HttpFrame");
    for node_id in ["V3DryRunNoNetworkTerminalEffect", "V3Server16HttpFrame"] {
        if let Err(error) = debug.record_node_event(
            &scope,
            node_id,
            "dry_run",
            Some(json!({"terminal_effect": "no_network_send"})),
        ) {
            let _ = debug.release_snapshot_session(&scope, &session_id);
            return crate::project_v3_debug_failure("V3Debug01NodeEventRegistered", error);
        }
    }
    for node_id in &output.node_trace {
        if let Err(error) = debug.record_snapshot(
            &scope,
            &session_id,
            *node_id,
            json!({"node_id": node_id, "dry_run": true}),
        ) {
            let _ = debug.release_snapshot_session(&scope, &session_id);
            return crate::project_v3_debug_failure("V3SnapshotNodeCaptured", error);
        }
    }
    let transient_snapshots = match debug.snapshots() {
        Ok(snapshots) => snapshots
            .into_iter()
            .filter(|snapshot| snapshot.session_id == session_id)
            .collect::<Vec<_>>(),
        Err(error) => {
            let _ = debug.release_snapshot_session(&scope, &session_id);
            return crate::project_v3_debug_failure("V3SnapshotProjectionRead", error);
        }
    };
    if let Err(error) = debug.release_snapshot_session(&scope, &session_id) {
        return crate::project_v3_debug_failure("V3SnapshotSessionReleased", error);
    }
    let response_payload = json!({
        "object": "routecodex.provider_request_dry_run_terminal",
        "terminal_effect": "no_network_send",
        "provider_network_send": false,
        "message": "routecodex provider-request dry-run stopped before provider send"
    });
    let provider_request = captured_provider_request
        .lock()
        .ok()
        .and_then(|captured| captured.clone())
        .map(|request| debug.project_verbatim(request))
        .unwrap_or_else(|| json!(null));
    let dry_run_status = if response_replay || provider_request.is_null() {
        output.client_payload.status
    } else {
        200
    };
    let kind = if response_replay {
        "provider_response"
    } else {
        "provider_request"
    };
    crate::V3FoundationRuntimeOutput {
        status: dry_run_status,
        body: json!({
            "object": "routecodex.pipeline_dry_run",
            "kind": kind,
            "dryRun": true,
            "evidence": {
                "stoppedBeforeProviderSend": true,
                "providerNetworkSend": false,
                "stoppedBeforeNetworkSend": true,
                "providerRequestCaptured": !provider_request.is_null(),
                "providerResponseConsumed": response_replay
            },
            "providerRequest": provider_request,
            "clientResponse": client_response,
            "dry_run": {
                "fixture_id": fixture.fixture_id,
                "server_id": fixture.server_id,
                "method": fixture.method,
                "path": fixture.path,
                "terminal_effect": "no_network_send",
                "provider_pipeline_executed": true,
                "provider_network_send": false,
                "stopped_before_network_send": true,
                "stopped_before_provider_send": true,
                "provider_request": provider_request,
                "node_ids": output.node_trace,
                "snapshots": transient_snapshots,
                "response_payload": debug.project_verbatim(response_payload)
            }
        }),
        debug_node: "V3DryRunNoNetworkTerminalEffect",
        error_node: output
            .error_chain
            .as_ref()
            .map_or("none", |_| "V3Error06ClientProjected"),
        error_chain: output.error_chain.unwrap_or_default(),
        node_trace: output.node_trace,
        stopped_before_provider_send: true,
        diagnostic_source: None,
        diagnostic_cause: None,
    }
}
