//! Thin response settlement, refill, and upstream error recovery shell for `driver`.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::time::Instant;

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::mux;
use serde_json::Value;
use v4_compat::restore_compat_response;
use v4_config::CompiledProvider;
use v4_error::{
    classify_upstream_error, resolve_consecutive_error_backoff_ms, ErrorSourceFacts,
    UpstreamErrorDisposition, UpstreamErrorKind,
};
use v4_ontology::sealed::SealedState;
use v4_ontology::states::RequestExecutionState;
use v4_protocol::{
    normalize_upstream_response, project_client_response, v4_protocol_continuation_bind_circuit,
    v4_protocol_harvest_tools_circuit, v4_protocol_settle_response_circuit, ContinuationBindInput,
    ContinuationBindOutcome, DeliverySettlementOutcome, RawResponseInput, ToolHarvestInput,
    ToolHarvestOutcome, WireProtocol, DEFAULT_CONTINUATION_BIND_POLICY,
    DEFAULT_PROTOCOL_HARVEST_POLICY, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use v4_transport::{extract_usage_from_value, ProviderAttemptOutcome, StreamSettlement};

use crate::access_log::sanitize_error_hint;
use crate::candidate_plan::{
    next_failover_model, provider_has_healthy_sibling_key, success_health_event,
};
use crate::slot_store::SlotLeaseGuard;

use super::driver_attempt::{AttemptStep, LoopState, PreparedAttemptMeta, RequestCtx};
use super::driver_pipe::{
    empty_502_facts, is_incomplete_body, transport_facts, upstream_http_facts, LogRecordSpec,
};
use super::{
    apply_failure_cooldown, apply_health_event, apply_recovery_directive, clear_pin_if_matches,
    commit_and_finish_exec, log_event, maybe_local_overload_sleep, recover_or_abort, retry_route,
    sleep_if_budget, store_continuation_snapshot, DriverOutcome,
};

enum ResponsePipeOutcome {
    Deliver(DriverOutcome),
    Empty502(String),
    Fatal(String),
}

enum OutcomeFlow {
    Step(AttemptStep),
    Adjudicate(SealedState<RequestExecutionState>, ErrorSourceFacts),
}

fn step_from_retry(res: Result<SealedState<RequestExecutionState>, DriverOutcome>) -> AttemptStep {
    match res {
        Ok(next) => AttemptStep::Retry(next),
        Err(outcome) => AttemptStep::Return(outcome),
    }
}

fn harvest_and_settle(body: Value, model: &str) -> Result<Value, ResponsePipeOutcome> {
    let harvested = match v4_protocol_harvest_tools_circuit()
        .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: body })
    {
        Ok(ToolHarvestOutcome::Clean(v) | ToolHarvestOutcome::Harvested(v)) => v,
        Ok(ToolHarvestOutcome::MalformedLeakEmpty502 { reason }) => {
            return Err(ResponsePipeOutcome::Empty502(reason.to_owned()))
        }
        Err(err) => return Err(ResponsePipeOutcome::Fatal(format!("HARVEST_FAILED: {err}"))),
    };
    match v4_protocol_settle_response_circuit().run(
        &DEFAULT_PROTOCOL_SETTLE_POLICY,
        RawResponseInput { body_json: harvested, want_stream: false, model: model.to_owned() },
    ) {
        Ok(DeliverySettlementOutcome::Json(v)) => Ok(v),
        Ok(DeliverySettlementOutcome::Empty502 { reason }) => {
            Err(ResponsePipeOutcome::Empty502(reason.to_owned()))
        }
        Ok(DeliverySettlementOutcome::Sse(frames)) => {
            Err(ResponsePipeOutcome::Deliver(DriverOutcome::Sse(frames)))
        }
        Err(err) => Err(ResponsePipeOutcome::Fatal(format!("SETTLE_FAILED: {err}"))),
    }
}

fn settle_buffered_response(
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    folded_from_sse: bool,
    compat_profile: Option<&str>,
    body: Value,
    want_stream: bool,
    model: &str,
) -> ResponsePipeOutcome {
    let norm_proto = if folded_from_sse { WireProtocol::OpenAiChat } else { target_protocol };
    let canonical = restore_compat_response(compat_profile, normalize_upstream_response(norm_proto, body));
    let settled = match harvest_and_settle(canonical, model) {
        Ok(v) => v,
        Err(early) => return early,
    };
    match project_client_response(entry_protocol, settled, want_stream, model) {
        DeliverySettlementOutcome::Json(body) => {
            ResponsePipeOutcome::Deliver(DriverOutcome::Json { status: 200, body })
        }
        DeliverySettlementOutcome::Sse(frames) => {
            ResponsePipeOutcome::Deliver(DriverOutcome::Sse(frames))
        }
        DeliverySettlementOutcome::Empty502 { reason } => {
            ResponsePipeOutcome::Empty502(reason.to_owned())
        }
    }
}

fn record_attempt_success(ctx: &RequestCtx, meta: &PreparedAttemptMeta) {
    ctx.state.slot_store.record_local_success(&meta.provider_id, &meta.key_alias);
    let ok_ev = success_health_event(ctx.state.health_store.state(&meta.provider_id));
    apply_health_event(&ctx.state.health_store, &meta.provider_id, ok_ev);
    if let Some(sk) = ctx.session_key.as_deref() {
        ctx.state.health_store.pin_route(
            sk, meta.provider_id.clone(), meta.effective_model.clone(), meta.key_alias.clone(),
        );
    }
}

fn spawn_stream_completion_log(
    ctx: &RequestCtx,
    meta: &PreparedAttemptMeta,
    slot_guard: Option<SlotLeaseGuard>,
    status: u16,
    settlement_rx: tokio::sync::oneshot::Receiver<StreamSettlement>,
) {
    let (srv_id, srv_port, req_seq, started, entry_protocol) = (
        ctx.state.server.id().as_str().to_owned(), ctx.state.server.port(),
        ctx.req_seq, ctx.started, ctx.entry_protocol,
    );
    let (pool, project, color, session) = (
        ctx.primary_pool.clone(), ctx.project.clone(), ctx.color_key.clone(), ctx.session_key.clone(),
    );
    let (prov, model, key, ring) = (
        meta.provider_id.as_str().to_owned(), meta.effective_model.clone(),
        meta.key_alias.clone(), ctx.state.event_ring.clone(),
    );
    tokio::spawn(async move {
        let _slot_guard = slot_guard;
        let settlement = settlement_rx.await.unwrap_or_default();
        let hint = settlement
            .terminal_error
            .as_deref()
            .map(sanitize_error_hint);
        log_event(
            &ring,
            &LogRecordSpec {
                event: mux::mux2(hint.is_some(), "failed", "completed"),
                req_seq, server_id: &srv_id, port: srv_port, entry_protocol,
                route_pool: &pool, project: project.as_deref(), color_key: color.as_deref(),
                session_id: session.as_deref(), provider_id: &prov, model: &model, key_alias: &key,
                stream: true, status, latency_ms: Instant::now().saturating_duration_since(started).as_millis() as u64,
                usage: Some(&settlement.usage), error_hint: hint.as_deref(),
            },
        );
    });
}

fn try_refill_empty_502(loop_state: &mut LoopState, is_incomplete: bool, has_remaining: bool) -> bool {
    if !is_incomplete && has_remaining {
        return false;
    }
    let input = ContinuationBindInput {
        has_previous_response_id: false,
        found_history: false,
        refill_count: loop_state.refill_count,
        needs_refill: true,
    };
    if let Ok(ContinuationBindOutcome::Refill { next_refill_count }) =
        v4_protocol_continuation_bind_circuit().run(&DEFAULT_CONTINUATION_BIND_POLICY, input)
    {
        loop_state.refill_count = next_refill_count;
        return true;
    }
    false
}

fn handle_buffered_success(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: PreparedAttemptMeta,
    exec_state: SealedState<RequestExecutionState>,
    body: Value,
    folded_from_sse: bool,
) -> OutcomeFlow {
    let usage = extract_usage_from_value(&body);
    let is_incomplete = is_incomplete_body(&body);
    let model = ctx.requested_model.as_deref().unwrap_or(meta.effective_model.as_str());
    let pipe = if is_incomplete {
        ResponsePipeOutcome::Empty502(body.to_string())
    } else {
        settle_buffered_response(
            ctx.entry_protocol, meta.target_protocol, folded_from_sse,
            meta.compat_profile.as_deref(), body, ctx.want_stream, model,
        )
    };
    match pipe {
        ResponsePipeOutcome::Deliver(outcome) => {
            record_attempt_success(ctx, &meta);
            store_continuation_snapshot(&ctx.state, ctx.history_items.clone(), &outcome);
            ctx.emit("completed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, ctx.want_stream, 200, Some(&usage), None);
            commit_and_finish_exec(exec_state);
            OutcomeFlow::Step(AttemptStep::Return(outcome))
        }
        ResponsePipeOutcome::Empty502(raw_body) => {
            ctx.capture(meta.provider_id.as_str(), &meta.effective_model, 502, "EMPTY_MODEL_RESPONSE", &meta.attempt_body, &raw_body);
            if try_refill_empty_502(loop_state, is_incomplete, meta.has_remaining) {
                return OutcomeFlow::Step(step_from_retry(retry_route(exec_state)));
            }
            ctx.emit("failed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, ctx.want_stream, 502, None, Some("EMPTY_MODEL_RESPONSE"));
            OutcomeFlow::Adjudicate(exec_state, empty_502_facts(meta.has_remaining, meta.provider_id))
        }
        ResponsePipeOutcome::Fatal(reason) => {
            ctx.capture(meta.provider_id.as_str(), &meta.effective_model, 502, &reason, &meta.attempt_body, &reason);
            ctx.emit("failed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, ctx.want_stream, 502, None, Some(&reason));
            OutcomeFlow::Adjudicate(exec_state, empty_502_facts(meta.has_remaining, meta.provider_id))
        }
    }
}

async fn try_sibling_key_retry(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: &PreparedAttemptMeta,
    prov_cfg: Option<&CompiledProvider>,
    disp: &UpstreamErrorDisposition,
    exec_state: SealedState<RequestExecutionState>,
) -> Result<AttemptStep, SealedState<RequestExecutionState>> {
    let has_sib = prov_cfg.is_some_and(|c| {
        provider_has_healthy_sibling_key(c, &meta.provider_id, &meta.key_alias, &ctx.state.health_store)
    });
    let max_siblings = prov_cfg.map_or(0, |c| c.auth_entries().len().saturating_sub(1)) as u32;
    if !disp.prefer_sibling_key || !has_sib || loop_state.sibling_retries >= max_siblings {
        return Err(exec_state);
    }
    loop_state.sibling_retries += 1;
    if disp.apply_conflict_backoff || loop_state.last_failed_provider.as_ref() == Some(&meta.provider_id) {
        sleep_if_budget(ctx.request_deadline, resolve_consecutive_error_backoff_ms(loop_state.sibling_retries)).await;
    }
    loop_state.last_failed_provider = Some(meta.provider_id.clone());
    clear_pin_if_matches(&ctx.state, &meta.provider_id, ctx.session_key.as_deref());
    Ok(step_from_retry(retry_route(exec_state)))
}

async fn handle_sibling_or_cooldown(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: &PreparedAttemptMeta,
    prov_cfg: Option<&CompiledProvider>,
    disp: UpstreamErrorDisposition,
    exec_state: SealedState<RequestExecutionState>,
) -> Result<AttemptStep, SealedState<RequestExecutionState>> {
    if disp.key_cooldown_ms > 0 {
        ctx.state.health_store.mark_key_cooldown(&meta.provider_id, &meta.key_alias, disp.key_cooldown_ms);
    }
    let exec_state = match try_sibling_key_retry(ctx, loop_state, meta, prov_cfg, &disp, exec_state).await {
        Ok(step) => return Ok(step),
        Err(st) => st,
    };
    loop_state.sibling_retries = 0;
    apply_failure_cooldown(&ctx.state.health_store, &meta.provider_id, disp.provider_cooldown_floor_ms);
    if disp.apply_conflict_backoff {
        loop_state.conflict_streak = loop_state.conflict_streak.saturating_add(1);
        if loop_state.conflict_streak >= 2 {
            sleep_if_budget(ctx.request_deadline, resolve_consecutive_error_backoff_ms(loop_state.conflict_streak - 1)).await;
        }
    }
    loop_state.last_failed_provider = Some(meta.provider_id.clone());
    if meta.has_remaining {
        apply_recovery_directive(&ctx.state, &mut loop_state.excluded_providers, Some(meta.provider_id.clone()), None, ctx.session_key.as_deref());
        return Ok(step_from_retry(retry_route(exec_state)));
    }
    Err(exec_state)
}

fn try_model_failover(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: &PreparedAttemptMeta,
    prov_cfg: Option<&CompiledProvider>,
    exec_state: SealedState<RequestExecutionState>,
) -> Result<AttemptStep, SealedState<RequestExecutionState>> {
    ctx.state.health_store.mark_model_unavailable(&meta.provider_id, &meta.effective_model, 300_000);
    loop_state.failed_models.push((meta.provider_id.clone(), meta.effective_model.clone()));
    if let Some(fb) = prov_cfg.and_then(|c| next_failover_model(c, &meta.provider_id, &loop_state.failed_models)) {
        loop_state.model_overrides.insert(meta.provider_id.clone(), fb.to_owned());
        return Ok(step_from_retry(retry_route(exec_state)));
    }
    Err(exec_state)
}

async fn handle_upstream_http_error(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: PreparedAttemptMeta,
    exec_state: SealedState<RequestExecutionState>,
    status: u16,
    body: String,
) -> OutcomeFlow {
    let hint = sanitize_error_hint(&body);
    ctx.capture(meta.provider_id.as_str(), &meta.effective_model, status, &hint, &meta.attempt_body, &body);
    ctx.emit("failed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, ctx.want_stream, status, None, Some(&hint));
    if maybe_local_overload_sleep(&ctx.state, &meta.provider_id, &meta.key_alias, Some(status), meta.has_remaining).await {
        return OutcomeFlow::Step(step_from_retry(retry_route(exec_state)));
    }
    let prov_cfg = ctx.state.manifest.provider(&meta.provider_id);
    let disp = classify_upstream_error(Some(status), &body);
    let next_exec = match disp.kind {
        UpstreamErrorKind::ModelNotFound => match try_model_failover(ctx, loop_state, &meta, prov_cfg, exec_state) {
            Ok(step) => return OutcomeFlow::Step(step),
            Err(st) => st,
        },
        UpstreamErrorKind::HealthNeutralRequestScoped if meta.has_remaining => {
            apply_recovery_directive(&ctx.state, &mut loop_state.excluded_providers, Some(meta.provider_id), None, ctx.session_key.as_deref());
            return OutcomeFlow::Step(step_from_retry(retry_route(exec_state)));
        }
        UpstreamErrorKind::HealthNeutralRequestScoped => exec_state,
        _ => match handle_sibling_or_cooldown(ctx, loop_state, &meta, prov_cfg, disp, exec_state).await {
            Ok(step) => return OutcomeFlow::Step(step),
            Err(st) => st,
        },
    };
    OutcomeFlow::Adjudicate(next_exec, upstream_http_facts(status, meta.has_remaining, meta.provider_id))
}

async fn handle_transport_error(
    ctx: &RequestCtx,
    meta: PreparedAttemptMeta,
    exec_state: SealedState<RequestExecutionState>,
    message: String,
) -> OutcomeFlow {
    let hint = sanitize_error_hint(&message);
    ctx.capture(meta.provider_id.as_str(), &meta.effective_model, 502, &hint, &meta.attempt_body, &message);
    ctx.emit("failed", meta.provider_id.as_str(), &meta.effective_model, &meta.key_alias, ctx.want_stream, 502, None, Some(&hint));
    if maybe_local_overload_sleep(&ctx.state, &meta.provider_id, &meta.key_alias, None, meta.has_remaining).await {
        OutcomeFlow::Step(step_from_retry(retry_route(exec_state)))
    } else {
        OutcomeFlow::Adjudicate(exec_state, transport_facts(meta.has_remaining, meta.provider_id))
    }
}

pub(super) async fn settle_attempt_outcome(
    ctx: &RequestCtx,
    loop_state: &mut LoopState,
    meta: PreparedAttemptMeta,
    slot_guard: Option<SlotLeaseGuard>,
    exec_state: SealedState<RequestExecutionState>,
    attempt_res: ProviderAttemptOutcome,
) -> AttemptStep {
    let flow = match attempt_res {
        ProviderAttemptOutcome::StreamingSuccess { status, initial_chunks, rx, settlement_rx } => {
            record_attempt_success(ctx, &meta);
            spawn_stream_completion_log(ctx, &meta, slot_guard, status, settlement_rx);
            commit_and_finish_exec(exec_state);
            return AttemptStep::Return(DriverOutcome::StreamingSse { status, initial_chunks, rx });
        }
        ProviderAttemptOutcome::BufferedSuccess { body, folded_from_sse, .. } => {
            handle_buffered_success(ctx, loop_state, meta, exec_state, body, folded_from_sse)
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
            handle_upstream_http_error(ctx, loop_state, meta, exec_state, status, body).await
        }
        ProviderAttemptOutcome::TransportError { message } => {
            handle_transport_error(ctx, meta, exec_state, message).await
        }
    };
    match flow {
        OutcomeFlow::Step(step) => step,
        OutcomeFlow::Adjudicate(exec_state, facts) => step_from_retry(recover_or_abort(
            &ctx.state, exec_state, &mut loop_state.excluded_providers, facts, None, ctx.session_key.as_deref(),
        )),
    }
}
