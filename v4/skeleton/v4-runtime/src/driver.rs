//! External retry loop shell driving `RequestExecution` FSM and SESE circuits.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipeline_runtime::ontology::CompositeChip;
use serde_json::Value;
use tokio::sync::{mpsc, Notify};
use v4_config::{CompiledProvider, CompiledServer, ConfigManifest};
use v4_error::{
    is_local_overload_retryable, v4_error_adjudicate_circuit, ErrorSettlementOutcome,
    ErrorSourceFacts, ErrorSourceKind, DEFAULT_ERROR_ADJUDICATE_POLICY,
};
use v4_ontology::sealed::{ProviderId, SealedState};
use v4_ontology::states::{
    RequestExecutionEvent, RequestExecutionState, REQUEST_EXECUTION_TRANSITIONS,
};
use v4_protocol::{
    v4_protocol_continuation_bind_circuit, ContinuationBindInput, ContinuationBindOutcome,
    SseFrame, WireProtocol, DEFAULT_CONTINUATION_BIND_POLICY,
};
use v4_router::{HealthStore, ProviderHealthEvent};
use v4_transport::{resolve_static_credential_for_provider, ProviderWireRequest};

use crate::access_log::{emit_access_log, next_req_seq, unix_ts_ms, AccessLogEntry};
use crate::candidate_plan::{
    classify_route, effective_request_deadline_ms, effective_residence_timeout_ms,
    extract_session_key, ordered_pool_names,
};
use crate::continuation_store::ContinuationStore;
use crate::event_ring::EventRing;
use crate::sample_capture::capture_failed_sample_async;
use crate::slot_store::SlotStore;

#[path = "driver_pipe.rs"]
mod driver_pipe;

#[path = "driver_attempt.rs"]
mod driver_attempt;

#[path = "driver_settle.rs"]
mod driver_settle;

use driver_attempt::{run_single_attempt, AttemptStep, LoopState, RequestCtx};
use driver_pipe::{
    append_assistant_reply, build_failed_sample, build_outbound_request_pure, build_recent_event,
    endpoint_for_protocol, extract_previous_response_id, merge_continuation_body,
    resolve_requested_model, resolve_want_stream, LogRecordSpec, OutboundRequestSpec,
};

const MAX_ATTEMPTS: usize = 32;

/// Per-listener runtime state sharing `ConfigManifest`, `HealthStore`, `ContinuationStore`, and `SlotStore`.
pub struct AppState {
    pub manifest: Arc<ConfigManifest>,
    pub server: CompiledServer,
    pub health_store: Arc<HealthStore>,
    pub continuation_store: Arc<ContinuationStore>,
    pub slot_store: Arc<SlotStore>,
    pub event_ring: Arc<EventRing>,
    pub abort_map: Arc<Mutex<HashMap<SocketAddr, Arc<Notify>>>>,
    pub active_requests: Arc<AtomicUsize>,
    pub drain_notify: Arc<Notify>,
    pub generation: u64,
    pub supervisor_pid: u32,
    pub config_path: Option<PathBuf>,
}

impl AppState {
    pub fn for_server(
        manifest: Arc<ConfigManifest>,
        server: CompiledServer,
        health_store: Arc<HealthStore>,
        continuation_store: Arc<ContinuationStore>,
        slot_store: Arc<SlotStore>,
        event_ring: Arc<EventRing>,
        generation: u64,
        supervisor_pid: u32,
        config_path: Option<PathBuf>,
    ) -> Self {
        Self {
            manifest, server, health_store, continuation_store, slot_store, event_ring,
            abort_map: Arc::new(Mutex::new(HashMap::new())),
            active_requests: Arc::new(AtomicUsize::new(0)),
            drain_notify: Arc::new(Notify::new()),
            generation, supervisor_pid, config_path,
        }
    }
}

/// Terminal outcome returned by [`handle_proxy_request`] to HTTP/WS shells.
#[derive(Debug)]
pub enum DriverOutcome {
    Json { status: u16, body: Value },
    Sse(Vec<SseFrame>),
    StreamingSse {
        status: u16,
        initial_chunks: Vec<Vec<u8>>,
        rx: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    },
    TransportAbort { reason: String },
}

pub(super) fn step_exec(
    state: SealedState<RequestExecutionState>,
    event: RequestExecutionEvent,
) -> Result<SealedState<RequestExecutionState>, String> {
    state.advance(REQUEST_EXECUTION_TRANSITIONS, event)
        .map(|(next, _)| next)
        .map_err(|err| format!("EXEC_FSM_INVALID: {err}"))
}

pub(super) fn commit_and_finish_exec(exec_state: SealedState<RequestExecutionState>) {
    if let Err(err) = step_exec(exec_state, RequestExecutionEvent::Commit)
        .and_then(|s| step_exec(s, RequestExecutionEvent::Finish))
    {
        tracing::debug!(%err, "request execution commit/finish transition ignored");
    }
}

pub(super) fn apply_health_event(store: &HealthStore, pid: &ProviderId, ev: ProviderHealthEvent) {
    if let Err(err) = store.apply_event(pid, ev) {
        tracing::debug!(provider = %pid.as_str(), %err, "provider health transition ignored");
    }
}

pub(super) fn apply_failure_cooldown(store: &HealthStore, pid: &ProviderId, floor_ms: u64) {
    if let Err(err) = store.apply_failure_cooldown(pid, floor_ms) {
        tracing::debug!(provider = %pid.as_str(), %err, "provider failure cooldown ignored");
    }
}

pub(crate) fn resolve_provider_key(provider: &CompiledProvider, alias: &str) -> Result<String, String> {
    let entries = provider.auth_entries();
    if entries.is_empty() {
        return Ok(String::new());
    }
    let entry = entries
        .iter()
        .find(|e| e.alias() == alias)
        .or_else(|| entries.first())
        .ok_or_else(|| format!("CRED_NO_ENTRY: provider `{}`", provider.id().as_str()))?;
    resolve_static_credential_for_provider(
        Some(provider.id().as_str()), entry.alias(), entry.env(), entry.api_key(),
        entry.token_file(), entry.secret_file(), entry.secret_key(),
    )
}

pub(crate) fn build_outbound_request(
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    base_url: &str,
    compat_profile: Option<&str>,
    timeout_ms: u64,
    sse_first_frame_timeout_ms: u64,
    headers: Vec<(String, String)>,
    model: &str,
    req_body: &Value,
    api_key: String,
    upstream_stream: bool,
) -> Result<ProviderWireRequest, String> {
    build_outbound_request_pure(OutboundRequestSpec {
        entry_protocol, target_protocol, base_url, compat_profile, timeout_ms,
        sse_first_frame_timeout_ms, headers, model, req_body, api_key, upstream_stream,
    })
}

pub(super) fn clear_pin_if_matches(state: &AppState, pid: &ProviderId, session_key: Option<&str>) {
    if let Some(sk) = session_key {
        if state.health_store.pinned_route(sk).map(|(p, _, _)| p).as_ref() == Some(pid) {
            state.health_store.clear_pin(sk);
        }
    }
}

pub(super) fn retry_route(
    exec_state: SealedState<RequestExecutionState>,
) -> Result<SealedState<RequestExecutionState>, DriverOutcome> {
    step_exec(exec_state, RequestExecutionEvent::Recover)
        .and_then(|s| step_exec(s, RequestExecutionEvent::RetryRoute))
        .map_err(|reason| DriverOutcome::TransportAbort { reason })
}

pub(super) fn apply_recovery_directive(
    state: &AppState,
    excluded: &mut Vec<ProviderId>,
    exclude_provider: Option<ProviderId>,
    health_event: Option<ProviderHealthEvent>,
    session_key: Option<&str>,
) {
    if let Some(pid) = exclude_provider {
        clear_pin_if_matches(state, &pid, session_key);
        if health_event.is_some() {
            apply_failure_cooldown(&state.health_store, &pid, 0);
        }
        if !excluded.contains(&pid) {
            excluded.push(pid);
        }
    }
}

pub(super) async fn sleep_if_budget(deadline: tokio::time::Instant, wait_ms: u64) {
    let rem = deadline.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64;
    if wait_ms > 0 && rem > wait_ms.saturating_add(2_000) {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
}

pub(super) async fn maybe_local_overload_sleep(
    state: &AppState,
    pid: &ProviderId,
    key_alias: &str,
    status: Option<u16>,
    has_remaining: bool,
) -> bool {
    let Some(cfg) = state.manifest.provider(pid) else { return false };
    if has_remaining || !cfg.concurrency().wait_until_slot() || !is_local_overload_retryable(status) {
        return false;
    }
    let (_, delay) = state.slot_store.record_local_overload(pid, key_alias, cfg.concurrency().backoff_ladder_ms());
    tokio::time::sleep(delay).await;
    true
}

fn adjudicate_error(facts: ErrorSourceFacts) -> Result<ErrorSettlementOutcome, String> {
    v4_error_adjudicate_circuit()
        .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
        .map_err(|err| format!("ERROR_CIRCUIT_FAILED: {err}"))
}

pub(super) fn abort_outcome(exec_state: SealedState<RequestExecutionState>, reason: String) -> DriverOutcome {
    if let Err(err) = step_exec(exec_state, RequestExecutionEvent::FailTerminal) {
        tracing::debug!(%err, "request execution fail-terminal transition ignored");
    }
    DriverOutcome::TransportAbort { reason }
}

pub(super) fn recover_or_abort(
    state: &AppState,
    exec_state: SealedState<RequestExecutionState>,
    excluded: &mut Vec<ProviderId>,
    facts: ErrorSourceFacts,
    detail: Option<&str>,
    session_key: Option<&str>,
) -> Result<SealedState<RequestExecutionState>, DriverOutcome> {
    match adjudicate_error(facts) {
        Ok(ErrorSettlementOutcome::RecoverNextProvider { exclude_provider, health_event, .. }) => {
            apply_recovery_directive(state, excluded, exclude_provider, health_event, session_key);
            retry_route(exec_state)
        }
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => {
            apply_recovery_directive(state, excluded, term.health_event().and(term.provider_id()), term.health_event(), session_key);
            let reason = match detail {
                Some(extra) => format!("{}: {extra} ({})", term.code(), term.message()),
                None => format!("{}: {}", term.code(), term.message()),
            };
            Err(abort_outcome(exec_state, reason))
        }
        Err(reason) => Err(abort_outcome(exec_state, reason)),
    }
}

pub(super) fn exhausted_reason() -> String {
    match adjudicate_error(ErrorSourceFacts {
        kind: ErrorSourceKind::UpstreamHttp, status: None,
        has_remaining_candidate: false, provider_id: None,
    }) {
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => format!("{}: {}", term.code(), term.message()),
        Ok(ErrorSettlementOutcome::RecoverNextProvider { reason_code, .. }) => reason_code.to_owned(),
        Err(err) => err,
    }
}

fn bind_continuation_request(state: &AppState, entry_protocol: WireProtocol, req_body: &Value) -> (Value, Vec<Value>) {
    let prev_id = extract_previous_response_id(req_body);
    let prior = prev_id.and_then(|id| state.continuation_store.get(id));
    let outcome = v4_protocol_continuation_bind_circuit().run(
        &DEFAULT_CONTINUATION_BIND_POLICY,
        ContinuationBindInput {
            has_previous_response_id: prev_id.is_some(),
            found_history: prior.is_some(),
            refill_count: 0,
            needs_refill: false,
        },
    );
    let bind = matches!(outcome, Ok(ContinuationBindOutcome::BindHistory));
    merge_continuation_body(entry_protocol, req_body, prior.unwrap_or_default(), bind)
}

pub(super) fn store_continuation_snapshot(state: &AppState, history: Vec<Value>, outcome: &DriverOutcome) {
    let DriverOutcome::Json { body, .. } = outcome else { return };
    if let Some((resp_id, updated)) = append_assistant_reply(history, body) {
        state.continuation_store.put(resp_id, updated);
    }
}

pub(super) fn capture_sample(
    req_seq: u64, srv_port: u16, entry_protocol: WireProtocol, prov: &str, model: &str,
    status: u16, hint: &str, req: &Value, body: &str,
) {
    capture_failed_sample_async(build_failed_sample(req_seq, srv_port, entry_protocol, prov, model, status, hint, req, body));
}

fn log_event(event_ring: &EventRing, spec: &LogRecordSpec<'_>) {
    let endpoint = endpoint_for_protocol(spec.entry_protocol);
    emit_access_log(&AccessLogEntry {
        event: spec.event, req_seq: Some(spec.req_seq), server_id: spec.server_id, port: spec.port,
        entry_protocol: spec.entry_protocol.as_str(), route_pool: Some(spec.route_pool),
        endpoint: Some(endpoint), project: spec.project, color_key: spec.color_key,
        session_id: spec.session_id, target_provider: spec.provider_id, target_model: spec.model,
        key_alias: spec.key_alias, stream: spec.stream, status: spec.status, latency_ms: spec.latency_ms,
        finish_reason: spec.usage.and_then(|u| u.finish_reason.as_deref()),
        usage_in: spec.usage.and_then(|u| u.input_tokens), usage_out: spec.usage.and_then(|u| u.output_tokens),
        usage_cached: spec.usage.and_then(|u| u.cached_tokens), usage_total: spec.usage.and_then(|u| u.total_tokens),
        error_hint: spec.error_hint,
    });
    event_ring.push(build_recent_event(spec));
}

fn init_request_context(
    state: Arc<AppState>, entry_protocol: WireProtocol, model_hint: Option<String>, req_body: Value,
    force_stream: Option<bool>, header_session_id: Option<String>, project: Option<String>, color_key: Option<String>,
) -> Result<(RequestCtx, SealedState<RequestExecutionState>), DriverOutcome> {
    let (started, req_seq) = (Instant::now(), next_req_seq());
    let default_timeout_ms = effective_residence_timeout_ms(&state.server);
    let exec_state = step_exec(SealedState::<RequestExecutionState>::init(), RequestExecutionEvent::Normalize)
        .and_then(|s| step_exec(s, RequestExecutionEvent::Route))
        .map_err(|reason| DriverOutcome::TransportAbort { reason })?;
    let (effective_req_body, history_items) = bind_continuation_request(&state, entry_protocol, &req_body);
    let classified = match classify_route(&state.server, entry_protocol, &effective_req_body) {
        Ok(out) => out,
        Err(reason) => {
            capture_sample(req_seq, state.server.port(), entry_protocol, "none", "", 502, &reason, &effective_req_body, &reason);
            return Err(abort_outcome(exec_state, reason));
        }
    };
    let ordered_pools = ordered_pool_names(&classified);
    let deadline_ms = effective_request_deadline_ms(&state.manifest, &state.server, &ordered_pools);
    let estimated_turns = v4_router::estimate_request_turns(entry_protocol.as_str(), &effective_req_body);
    let rotation_cursor = state.health_store.next_rotation_index(&classified.primary_pool);
    let ctx = RequestCtx {
        state, req_seq, started, entry_protocol, want_stream: resolve_want_stream(force_stream, &req_body),
        requested_model: resolve_requested_model(model_hint, &req_body),
        session_key: extract_session_key(header_session_id.as_deref(), &req_body),
        project, color_key, default_timeout_ms,
        request_deadline: tokio::time::Instant::now() + Duration::from_millis(deadline_ms),
        primary_pool: classified.primary_pool, requires_vision: classified.requires_vision,
        ordered_pools, estimated_turns, now_ms: unix_ts_ms(), rotation_cursor, effective_req_body, history_items,
    };
    Ok((ctx, exec_state))
}

/// Handle a proxy request with full console display context (`session_id`, `project`, `color_key`).
pub async fn handle_proxy_request_with_context(
    state: Arc<AppState>, entry_protocol: WireProtocol, model_hint: Option<String>, req_body: Value,
    force_stream: Option<bool>, header_session_id: Option<String>, project: Option<String>, color_key: Option<String>,
) -> DriverOutcome {
    let (ctx, mut exec_state) = match init_request_context(
        state, entry_protocol, model_hint, req_body, force_stream, header_session_id, project, color_key,
    ) {
        Ok(pair) => pair,
        Err(outcome) => return outcome,
    };
    let mut loop_state = LoopState::new();
    for _ in 0..MAX_ATTEMPTS {
        match run_single_attempt(&ctx, &mut loop_state, exec_state).await {
            AttemptStep::Retry(next) => exec_state = next,
            AttemptStep::Return(outcome) => return outcome,
        }
    }
    ctx.capture("none", "", 502, "ERR_MAX_ATTEMPTS_EXCEEDED", &ctx.effective_req_body, "ERR_MAX_ATTEMPTS_EXCEEDED");
    abort_outcome(exec_state, "ERR_MAX_ATTEMPTS_EXCEEDED".to_owned())
}

/// Handle a proxy request with optional inbound session affinity header (`x-session-id`).
pub async fn handle_proxy_request_with_session(
    state: Arc<AppState>, entry_protocol: WireProtocol, model_hint: Option<String>,
    req_body: Value, force_stream: Option<bool>, header_session_id: Option<String>,
) -> DriverOutcome {
    handle_proxy_request_with_context(state, entry_protocol, model_hint, req_body, force_stream, header_session_id, None, None).await
}

/// Handle a proxy request for any supported entry protocol via SESE circuits and FSM transitions.
pub async fn handle_proxy_request(
    state: Arc<AppState>, entry_protocol: WireProtocol, model_hint: Option<String>,
    req_body: Value, force_stream: Option<bool>,
) -> DriverOutcome {
    handle_proxy_request_with_session(state, entry_protocol, model_hint, req_body, force_stream, None).await
}

/// Handle a single `POST /v1/chat/completions` request via [`handle_proxy_request`].
pub async fn handle_chat_completions(state: Arc<AppState>, req_body: Value) -> DriverOutcome {
    handle_proxy_request(state, WireProtocol::OpenAiChat, None, req_body, None).await
}
