//! Thin single-attempt selection, preparation, slot acquisition, and upstream
//! wire execution shell for `driver`.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pipeline_runtime::ontology::CompositeChip;
use serde_json::Value;
use uuid::Uuid;
use v4_config::CompiledProvider;
use v4_error::resolve_slot_backoff_ms;
use v4_ontology::sealed::{AttemptId, DispatchAuth, ProviderId, SealedState};
use v4_ontology::states::{RequestExecutionEvent, RequestExecutionState};
use v4_protocol::{StreamTranslator, WireProtocol};
use v4_router::{
    v4_router_select_circuit, RouteSelectOutcome, SelectedDispatch, DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{
    execute_attempt, execute_streaming_attempt_with_options, ProviderAttemptOutcome,
    ProviderWireRequest, StreamUsageSummary,
};

use crate::candidate_plan::{
    expand_all_tiers_with_context, find_interface_override, has_remaining_after,
    has_unsaturated_remaining_after, is_direct_streaming_eligible,
    plan_attempt_candidates_with_saturation, resolve_effective_target_for_entry,
    should_stream_upstream, ExpandedCandidate,
};
use crate::slot_store::{acquire_provider_slot_for_key, SlotLeaseGuard};

use super::driver_pipe::{
    build_outbound_request_pure, build_route_select_input, empty_502_facts,
    is_relay_streaming_eligible, select_attempt_body, transport_facts, LogRecordSpec,
    OutboundRequestSpec, ProtocolSseTranslator,
};
use super::driver_settle::settle_attempt_outcome;
use super::{
    abort_outcome, apply_recovery_directive, capture_sample, exhausted_reason, log_event,
    recover_or_abort, resolve_provider_key, retry_route, step_exec, AppState, DriverOutcome,
};

pub(super) struct RequestCtx {
    pub state: Arc<AppState>,
    pub req_seq: u64,
    pub started: Instant,
    pub entry_protocol: WireProtocol,
    pub want_stream: bool,
    pub requested_model: Option<String>,
    pub session_key: Option<String>,
    pub project: Option<String>,
    pub color_key: Option<String>,
    pub default_timeout_ms: u64,
    pub request_deadline: tokio::time::Instant,
    pub primary_pool: String,
    pub requires_vision: bool,
    pub ordered_pools: Vec<String>,
    pub estimated_turns: u64,
    pub now_ms: u64,
    pub rotation_cursor: usize,
    pub effective_req_body: Value,
    pub history_items: Vec<Value>,
}

pub(super) struct LoopState {
    pub excluded_providers: Vec<ProviderId>,
    pub failed_models: Vec<(ProviderId, String)>,
    pub model_overrides: HashMap<ProviderId, String>,
    pub refill_count: u8,
    pub conflict_streak: u32,
    pub sibling_retries: u32,
    pub slot_wait_attempt: u32,
    pub last_failed_provider: Option<ProviderId>,
}

impl LoopState {
    pub fn new() -> Self {
        Self {
            excluded_providers: Vec::new(), failed_models: Vec::new(), model_overrides: HashMap::new(),
            refill_count: 0, conflict_streak: 0, sibling_retries: 0, slot_wait_attempt: 0,
            last_failed_provider: None,
        }
    }
}

pub(super) enum AttemptStep {
    Retry(SealedState<RequestExecutionState>),
    Return(DriverOutcome),
}

pub(super) struct PreparedAttemptMeta {
    pub provider_id: ProviderId,
    pub key_alias: String,
    pub effective_model: String,
    pub target_protocol: WireProtocol,
    pub compat_profile: Option<String>,
    pub has_remaining: bool,
    pub attempt_body: Value,
}

struct PreparedAttempt {
    meta: PreparedAttemptMeta,
    direct_stream: bool,
    relay_stream: bool,
    commit_on_sse_headers: bool,
    wire_req: ProviderWireRequest,
    auth: DispatchAuth,
}

struct AttemptContext {
    tiers: Vec<Vec<ExpandedCandidate>>,
    saturated: HashSet<(ProviderId, String)>,
    all_saturated: bool,
    pinned: Option<(ProviderId, String, String)>,
}

impl RequestCtx {
    pub fn emit(
        &self,
        event: &str,
        provider_id: &str,
        model: &str,
        key_alias: &str,
        stream: bool,
        status: u16,
        usage: Option<&StreamUsageSummary>,
        error_hint: Option<&str>,
    ) {
        log_event(
            &self.state.event_ring,
            &LogRecordSpec {
                event, req_seq: self.req_seq, server_id: self.state.server.id().as_str(),
                port: self.state.server.port(), entry_protocol: self.entry_protocol,
                route_pool: &self.primary_pool, project: self.project.as_deref(),
                color_key: self.color_key.as_deref(), session_id: self.session_key.as_deref(),
                provider_id, model, key_alias, stream, status,
                latency_ms: self.started.elapsed().as_millis() as u64, usage, error_hint,
            },
        );
    }

    pub fn capture(&self, prov: &str, model: &str, status: u16, hint: &str, req: &Value, body: &str) {
        capture_sample(
            self.req_seq, self.state.server.port(), self.entry_protocol,
            prov, model, status, hint, req, body,
        );
    }
}

fn build_prepared_wire(
    ctx: &RequestCtx,
    cfg: &CompiledProvider,
    iface: Option<&str>,
    key_alias: &str,
    effective_model: &str,
    attempt_body: &Value,
) -> Result<(WireProtocol, Option<String>, bool, ProviderWireRequest), String> {
    let (target_protocol, base_url, compat_profile, timeout_ms) =
        resolve_effective_target_for_entry(cfg, iface, ctx.entry_protocol, ctx.default_timeout_ms)?;
    let upstream_stream = should_stream_upstream(cfg.upstream_stream_mode(), ctx.want_stream, target_protocol);
    let api_key = resolve_provider_key(cfg, key_alias)?;
    let wire_req = build_outbound_request_pure(OutboundRequestSpec {
        entry_protocol: ctx.entry_protocol, target_protocol, base_url: &base_url,
        compat_profile: compat_profile.as_deref(), timeout_ms,
        sse_first_frame_timeout_ms: cfg.sse_first_frame_timeout_ms(),
        headers: cfg.headers().to_vec(), model: effective_model,
        req_body: attempt_body, api_key, upstream_stream,
    })?;
    Ok((target_protocol, compat_profile, upstream_stream, wire_req))
}

fn prepare_provider_attempt(
    ctx: &RequestCtx,
    dispatch: SelectedDispatch,
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    effective_model: String,
    attempt_body: Value,
) -> Result<PreparedAttempt, (ProviderId, String, String, Value)> {
    let provider_id = dispatch.provider_id;
    let has_remaining = has_remaining_after(tiers, excluded, &provider_id);
    let iface = find_interface_override(tiers, &provider_id, &dispatch.key_alias, &dispatch.model);
    let Some(cfg) = ctx.state.manifest.provider(&provider_id) else {
        return Err((provider_id, effective_model, "PROVIDER_NOT_FOUND".to_owned(), attempt_body));
    };
    let (target_protocol, compat_profile, upstream_stream, wire_req) =
        match build_prepared_wire(ctx, cfg, iface, &dispatch.key_alias, &effective_model, &attempt_body) {
            Ok(v) => v,
            Err(err) => return Err((provider_id, effective_model, err, attempt_body)),
        };
    let direct_stream = is_direct_streaming_eligible(
        ctx.entry_protocol, target_protocol, ctx.want_stream, upstream_stream, compat_profile.as_deref(),
    );
    let relay_stream = is_relay_streaming_eligible(
        direct_stream, ctx.entry_protocol, target_protocol, ctx.want_stream, upstream_stream, compat_profile.as_deref(),
    );
    let commit_on_sse_headers = cfg.is_local() && !has_remaining;
    let meta = PreparedAttemptMeta {
        provider_id, key_alias: dispatch.key_alias, effective_model,
        target_protocol, compat_profile, has_remaining, attempt_body,
    };
    Ok(PreparedAttempt { meta, direct_stream, relay_stream, commit_on_sse_headers, wire_req, auth: dispatch.auth })
}

async fn wait_all_saturated_slot(ctx: &RequestCtx, cfg: &CompiledProvider, actx: &AttemptContext, excluded: &[ProviderId]) {
    let ticket = ctx.state.slot_store.enqueue_pool_waiter(&ctx.primary_pool);
    let mut attempt: u32 = 0;
    loop {
        ctx.state.slot_store.wait_until_fifo_head(&ticket).await;
        let notified = ctx.state.slot_store.slot_released_notified();
        tokio::pin!(notified);
        let fresh = ctx.state.slot_store.saturated_keys_for_manifest(&ctx.state.manifest);
        let (_, _, still_all_sat) = plan_attempt_candidates_with_saturation(&actx.tiers, excluded, &fresh, ctx.requires_vision, actx.pinned.as_ref());
        if !still_all_sat { return; }
        attempt = attempt.saturating_add(1);
        let wait_ms = resolve_slot_backoff_ms(attempt, cfg.concurrency().backoff_ladder_ms());
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
        }
    }
}

enum SlotAcquireStep { Acquired(Option<SlotLeaseGuard>), RetryFast, Busy(&'static str) }

async fn acquire_attempt_slot(
    ctx: &RequestCtx, slot_wait_attempt: &mut u32, meta: &PreparedAttemptMeta, actx: &AttemptContext, excluded: &[ProviderId],
) -> SlotAcquireStep {
    let allow_wait = actx.all_saturated || !has_unsaturated_remaining_after(&actx.tiers, excluded, &actx.saturated, &meta.provider_id);
    let Some(cfg) = ctx.state.manifest.provider(&meta.provider_id) else { return SlotAcquireStep::Acquired(None); };
    if actx.all_saturated && meta.has_remaining && !cfg.concurrency().wait_until_slot() {
        wait_all_saturated_slot(ctx, cfg, actx, excluded).await;
        return SlotAcquireStep::RetryFast;
    }
    match acquire_provider_slot_for_key(&ctx.state.slot_store, cfg, &meta.provider_id, &meta.key_alias, allow_wait, Some(ctx.request_deadline)).await {
        Ok(guard) => { *slot_wait_attempt = 0; SlotAcquireStep::Acquired(guard) }
        Err("CONCURRENCY_SLOT_BUSY_FAST") => {
            *slot_wait_attempt = slot_wait_attempt.saturating_add(1);
            let wait_ms = resolve_slot_backoff_ms(*slot_wait_attempt, cfg.concurrency().backoff_ladder_ms());
            ctx.state.slot_store.wait_for_any_slot_release(Duration::from_millis(wait_ms)).await;
            SlotAcquireStep::RetryFast
        }
        Err(code) => SlotAcquireStep::Busy(code),
    }
}

async fn execute_provider_wire(ctx: &RequestCtx, attempt: PreparedAttempt) -> (ProviderAttemptOutcome, PreparedAttemptMeta) {
    let meta = attempt.meta;
    let outcome = if attempt.direct_stream || attempt.relay_stream {
        let model = ctx.requested_model.as_deref().unwrap_or(meta.effective_model.as_str());
        let tr = (!attempt.direct_stream).then(|| {
            Box::new(ProtocolSseTranslator(StreamTranslator::new(meta.target_protocol, ctx.entry_protocol, model)))
                as Box<dyn v4_transport::SseLineTranslator>
        });
        execute_streaming_attempt_with_options(attempt.auth, attempt.wire_req, tr, attempt.commit_on_sse_headers).await
    } else {
        execute_attempt(attempt.auth, attempt.wire_req).await
    };
    (outcome, meta)
}

fn select_route_dispatch(
    ctx: &RequestCtx,
    excluded: &[ProviderId],
    exec_state: SealedState<RequestExecutionState>,
) -> Result<(SelectedDispatch, Value, AttemptContext, SealedState<RequestExecutionState>), AttemptStep> {
    let tiers = expand_all_tiers_with_context(
        &ctx.state.manifest, &ctx.state.server, &ctx.state.health_store,
        &ctx.ordered_pools, ctx.estimated_turns, ctx.now_ms,
    );
    let pinned = ctx.session_key.as_deref().and_then(|sk| ctx.state.health_store.pinned_route(sk));
    let saturated = ctx.state.slot_store.saturated_keys_for_manifest(&ctx.state.manifest);
    let (cands, eff_vis, all_saturated) = plan_attempt_candidates_with_saturation(
        &tiers, excluded, &saturated, ctx.requires_vision, pinned.as_ref(),
    );
    let attempt_body = select_attempt_body(ctx.requires_vision, eff_vis, &ctx.effective_req_body);
    let attempt_id = match AttemptId::parse(&format!("att-{}", Uuid::new_v4().simple())) {
        Ok(id) => id,
        Err(err) => return Err(AttemptStep::Return(abort_outcome(exec_state, err.to_owned()))),
    };
    let input = build_route_select_input(cands, excluded.to_vec(), attempt_id, ctx.rotation_cursor, eff_vis, pinned.as_ref());
    let dispatch = match v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, input) {
        Ok(RouteSelectOutcome::Selected(d)) => d,
        Ok(RouteSelectOutcome::Exhausted) => {
            let reason = exhausted_reason();
            ctx.capture("none", "", 502, &reason, &attempt_body, &reason);
            return Err(AttemptStep::Return(abort_outcome(exec_state, reason)));
        }
        Err(err) => {
            ctx.capture("none", "", 502, &err, &attempt_body, &err);
            return Err(AttemptStep::Return(abort_outcome(exec_state, err.to_owned())));
        }
    };
    let actx = AttemptContext { tiers, saturated, all_saturated, pinned };
    Ok((dispatch, attempt_body, actx, exec_state))
}

fn handle_prepare_failure(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    tiers: &[Vec<ExpandedCandidate>],
    exec_state: SealedState<RequestExecutionState>,
    err_info: (ProviderId, String, String, Value),
) -> AttemptStep {
    let (pid, model, detail, body) = err_info;
    let has_remaining = has_remaining_after(tiers, &loop_state.excluded_providers, &pid);
    let facts = if detail.starts_with("COMPAT_") || detail.starts_with("PROJECT_") {
        empty_502_facts(has_remaining, pid.clone())
    } else {
        transport_facts(has_remaining, pid.clone())
    };
    match recover_or_abort(&ctx.state, exec_state, &mut loop_state.excluded_providers, facts, Some(&detail), ctx.session_key.as_deref()) {
        Ok(next) => AttemptStep::Retry(next),
        Err(outcome) => {
            ctx.capture(pid.as_str(), &model, 502, &detail, &body, &detail);
            AttemptStep::Return(outcome)
        }
    }
}

fn handle_slot_busy(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: PreparedAttemptMeta,
    is_strm: bool,
    code: &'static str,
    exec_state: SealedState<RequestExecutionState>,
) -> AttemptStep {
    ctx.emit("failed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, is_strm, 429, None, Some(code));
    if meta.has_remaining {
        apply_recovery_directive(&ctx.state, &mut loop_state.excluded_providers, Some(meta.provider_id), None, ctx.session_key.as_deref());
        return match retry_route(exec_state) {
            Ok(n) => AttemptStep::Retry(n),
            Err(o) => AttemptStep::Return(o),
        };
    }
    ctx.capture(meta.provider_id.as_str(), &meta.effective_model, 429, code, &meta.attempt_body, code);
    AttemptStep::Return(abort_outcome(exec_state, format!("{code}: provider slot busy")))
}

pub(super) async fn run_single_attempt(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    exec_state: SealedState<RequestExecutionState>,
) -> AttemptStep {
    let (dispatch, attempt_body, actx, exec_state) =
        match select_route_dispatch(ctx, &loop_state.excluded_providers, exec_state) {
            Ok(v) => v,
            Err(step) => return step,
        };
    let exec_state = match step_exec(exec_state, RequestExecutionEvent::Dispatch) {
        Ok(next) => next,
        Err(reason) => return AttemptStep::Return(DriverOutcome::TransportAbort { reason }),
    };
    let eff_model = loop_state.model_overrides.get(&dispatch.provider_id).cloned().unwrap_or_else(|| dispatch.model.clone());
    let prepared = match prepare_provider_attempt(ctx, dispatch, &actx.tiers, &loop_state.excluded_providers, eff_model, attempt_body) {
        Ok(p) => p,
        Err(err_info) => return handle_prepare_failure(ctx, loop_state, &actx.tiers, exec_state, err_info),
    };
    let is_strm = prepared.direct_stream || prepared.relay_stream || ctx.want_stream;
    let slot_guard = match acquire_attempt_slot(ctx, &mut loop_state.slot_wait_attempt, &prepared.meta, &actx, &loop_state.excluded_providers).await {
        SlotAcquireStep::Acquired(g) => g,
        SlotAcquireStep::RetryFast => {
            return match retry_route(exec_state) { Ok(n) => AttemptStep::Retry(n), Err(o) => AttemptStep::Return(o) };
        }
        SlotAcquireStep::Busy(code) => {
            return handle_slot_busy(ctx, loop_state, prepared.meta, is_strm, code, exec_state);
        }
    };
    ctx.emit("route_selected", prepared.meta.provider_id.as_str(), &prepared.meta.effective_model, &prepared.meta.key_alias, is_strm, 0, None, None);
    let (attempt_res, meta) = execute_provider_wire(ctx, prepared).await;
    settle_attempt_outcome(ctx, loop_state, meta, slot_guard, exec_state, attempt_res).await
}
