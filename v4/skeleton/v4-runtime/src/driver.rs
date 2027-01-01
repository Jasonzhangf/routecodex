//! External retry loop shell driving `RequestExecution` FSM and SESE circuits.
//! Registered in `.appsdk/shell-manifest.json`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use pipeline_runtime::ontology::CompositeChip;
use serde_json::Value;
use tokio::sync::Notify;
use uuid::Uuid;
use v4_compat::{v4_compat_apply_circuit, CompatApplyInput, DEFAULT_COMPAT_APPLY_POLICY};
use v4_config::{CompiledProvider, ConfigManifest};
use v4_error::{
    v4_error_adjudicate_circuit, ErrorSettlementOutcome, ErrorSourceFacts, ErrorSourceKind,
    DEFAULT_ERROR_ADJUDICATE_POLICY,
};
use v4_ontology::sealed::{AttemptId, ProviderId, SealedState};
use v4_ontology::states::{RequestExecutionEvent, RequestExecutionState, REQUEST_EXECUTION_TRANSITIONS};
use v4_protocol::{
    normalize_upstream_response, project_client_response, v4_protocol_harvest_tools_circuit,
    v4_protocol_project_request_circuit, v4_protocol_settle_response_circuit,
    DeliverySettlementOutcome, RawResponseInput, RequestProjectInput, SseFrame, ToolHarvestInput,
    ToolHarvestOutcome, WireProtocol, DEFAULT_PROTOCOL_HARVEST_POLICY,
    DEFAULT_PROTOCOL_PROJECT_POLICY, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use v4_router::{
    v4_router_select_circuit, HealthStore, ProviderHealthEvent, RouteSelectInput,
    RouteSelectOutcome, DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{execute_attempt, resolve_static_credential, ProviderAttemptOutcome, ProviderWireRequest};

use crate::candidate_plan::{
    classify_route, expand_all_tiers, extract_session_key, find_interface_override,
    has_remaining_after, ordered_pool_names, plan_attempt_candidates, resolve_effective_target,
    success_health_event,
};

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_ATTEMPTS: usize = 32;

/// Shared immutable config manifest, mutable health store, and per-connection abort table.
pub struct AppState {
    pub manifest: Arc<ConfigManifest>,
    pub health_store: Arc<HealthStore>,
    pub abort_map: Arc<Mutex<HashMap<SocketAddr, Arc<Notify>>>>,
    pub generation: u64,
    pub supervisor_pid: u32,
}

impl AppState {
    pub fn new(manifest: ConfigManifest, generation: u64, supervisor_pid: u32) -> Self {
        Self { manifest: Arc::new(manifest), health_store: Arc::new(HealthStore::new()), abort_map: Arc::new(Mutex::new(HashMap::new())), generation, supervisor_pid }
    }
}

/// Terminal outcome returned by [`handle_proxy_request`] to HTTP/WS shells.
#[derive(Debug)]
pub enum DriverOutcome {
    Json { status: u16, body: Value },
    Sse(Vec<SseFrame>),
    TransportAbort { reason: String },
}

enum ResponsePipeOutcome {
    Deliver(DriverOutcome),
    Empty502,
    Fatal(String),
}

enum AttemptStep {
    Retry(SealedState<RequestExecutionState>),
    Done(DriverOutcome),
}

struct RequestCtx<'a> {
    state: &'a AppState,
    entry_protocol: WireProtocol,
    requested_model: Option<&'a str>,
    req_body: &'a Value,
    want_stream: bool,
    session_key: Option<&'a str>,
    ordered_pools: &'a [String],
    rotation_cursor: usize,
    requires_vision: bool,
}

fn warn_err<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) {
    if let Err(err) = res {
        tracing::warn!(%err, "{ctx}");
    }
}

fn step_exec(
    state: SealedState<RequestExecutionState>,
    event: RequestExecutionEvent,
) -> Result<SealedState<RequestExecutionState>, String> {
    state.advance(REQUEST_EXECUTION_TRANSITIONS, event).map(|(next, _)| next).map_err(|e| format!("EXEC_FSM_INVALID: {e}"))
}

fn resolve_provider_key(provider: &CompiledProvider, alias: &str) -> Result<String, String> {
    let entries = provider.auth_entries();
    if entries.is_empty() { return Ok(String::new()); }
    let entry = entries.iter().find(|e| e.alias() == alias).or_else(|| entries.first())
        .ok_or_else(|| format!("CRED_NO_ENTRY: provider `{}`", provider.id().as_str()))?;
    resolve_static_credential(entry.alias(), entry.env(), entry.api_key(), entry.token_file(), entry.secret_file(), entry.secret_key())
}

fn apply_recovery_directive(
    state: &AppState,
    excluded: &mut Vec<ProviderId>,
    exclude_provider: Option<ProviderId>,
    health_event: Option<ProviderHealthEvent>,
    session_key: Option<&str>,
) {
    let Some(pid) = exclude_provider else { return };
    if let Some(sk) = session_key {
        if state.health_store.pinned_route(sk).map(|(p, _, _)| p).as_ref() == Some(&pid) {
            state.health_store.clear_pin(sk);
        }
    }
    if let Some(event) = health_event {
        warn_err(state.health_store.apply_event(&pid, event), "health apply_event failed");
    }
    if !excluded.contains(&pid) {
        excluded.push(pid);
    }
}

fn adjudicate_error(facts: ErrorSourceFacts) -> Result<ErrorSettlementOutcome, String> {
    v4_error_adjudicate_circuit().run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts).map_err(|e| format!("ERROR_CIRCUIT_FAILED: {e}"))
}

fn abort_outcome(exec_state: SealedState<RequestExecutionState>, reason: String) -> DriverOutcome {
    warn_err(step_exec(exec_state, RequestExecutionEvent::FailTerminal), "exec FailTerminal failed");
    DriverOutcome::TransportAbort { reason }
}

fn recover_or_abort(
    state: &AppState,
    exec_state: SealedState<RequestExecutionState>,
    excluded: &mut Vec<ProviderId>,
    facts: ErrorSourceFacts,
    detail: Option<&str>,
    session_key: Option<&str>,
) -> AttemptStep {
    match adjudicate_error(facts) {
        Ok(ErrorSettlementOutcome::RecoverNextProvider { exclude_provider, health_event, .. }) => {
            apply_recovery_directive(state, excluded, exclude_provider, health_event, session_key);
            match step_exec(exec_state, RequestExecutionEvent::Recover).and_then(|s| step_exec(s, RequestExecutionEvent::RetryRoute)) {
                Ok(next) => AttemptStep::Retry(next),
                Err(reason) => AttemptStep::Done(DriverOutcome::TransportAbort { reason }),
            }
        }
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => {
            let reason = match detail {
                Some(extra) => format!("{}: {extra} ({})", term.code(), term.message()),
                None => format!("{}: {}", term.code(), term.message()),
            };
            AttemptStep::Done(abort_outcome(exec_state, reason))
        }
        Err(reason) => AttemptStep::Done(abort_outcome(exec_state, reason)),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_outbound_request(
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    base_url: &str,
    compat_profile: Option<&str>,
    timeout_ms: u64,
    model: &str,
    req_body: &Value,
    api_key: String,
) -> Result<ProviderWireRequest, String> {
    let projected = v4_protocol_project_request_circuit()
        .run(&DEFAULT_PROTOCOL_PROJECT_POLICY, RequestProjectInput { entry_protocol, target_protocol, body: req_body.clone(), model: model.to_owned() })
        .map_err(|err| format!("PROJECT_REQUEST_FAILED: {err}"))?;
    let mut body = v4_compat_apply_circuit()
        .run(&DEFAULT_COMPAT_APPLY_POLICY, CompatApplyInput { profile: compat_profile.map(str::to_owned), body: projected.body })
        .map_err(|err| format!("COMPAT_APPLY_FAILED: {err}"))?
        .body;
    if target_protocol != WireProtocol::GeminiChat {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("stream".to_owned(), Value::Bool(false));
        }
    }
    Ok(ProviderWireRequest { base_url: base_url.to_owned(), path: projected.path, api_key, body, timeout_ms })
}

fn settle_buffered_response(
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    body: Value,
    want_stream: bool,
    model: &str,
) -> ResponsePipeOutcome {
    let canonical = normalize_upstream_response(target_protocol, body);
    let harvested = match v4_protocol_harvest_tools_circuit().run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: canonical }) {
        Ok(ToolHarvestOutcome::Clean(v) | ToolHarvestOutcome::Harvested(v)) => v,
        Ok(ToolHarvestOutcome::MalformedLeakEmpty502 { .. }) => return ResponsePipeOutcome::Empty502,
        Err(err) => return ResponsePipeOutcome::Fatal(format!("HARVEST_FAILED: {err}")),
    };
    let settled = match v4_protocol_settle_response_circuit().run(&DEFAULT_PROTOCOL_SETTLE_POLICY, RawResponseInput { body_json: harvested, want_stream: false, model: model.to_owned() }) {
        Ok(DeliverySettlementOutcome::Json(v)) => v,
        Ok(DeliverySettlementOutcome::Empty502 { .. }) => return ResponsePipeOutcome::Empty502,
        Ok(DeliverySettlementOutcome::Sse(frames)) => return ResponsePipeOutcome::Deliver(DriverOutcome::Sse(frames)),
        Err(err) => return ResponsePipeOutcome::Fatal(format!("SETTLE_FAILED: {err}")),
    };
    match project_client_response(entry_protocol, settled, want_stream, model) {
        DeliverySettlementOutcome::Json(body) => ResponsePipeOutcome::Deliver(DriverOutcome::Json { status: 200, body }),
        DeliverySettlementOutcome::Sse(frames) => ResponsePipeOutcome::Deliver(DriverOutcome::Sse(frames)),
        DeliverySettlementOutcome::Empty502 { .. } => ResponsePipeOutcome::Empty502,
    }
}

fn transport_facts(has_remaining_candidate: bool, provider_id: ProviderId) -> ErrorSourceFacts {
    ErrorSourceFacts { kind: ErrorSourceKind::TransportError, status: None, has_remaining_candidate, provider_id: Some(provider_id) }
}

fn prepare_provider_attempt(
    manifest: &ConfigManifest,
    entry_protocol: WireProtocol,
    provider_id: &ProviderId,
    key_alias: &str,
    model: &str,
    iface_override: Option<&str>,
    req_body: &Value,
) -> Result<(WireProtocol, ProviderWireRequest), (bool, String)> {
    let provider_cfg = manifest.provider(provider_id).ok_or_else(|| (true, "PROVIDER_NOT_FOUND".to_owned()))?;
    let (target_protocol, base_url, compat_profile, timeout_ms) =
        resolve_effective_target(provider_cfg, iface_override, DEFAULT_TIMEOUT_MS).map_err(|e| (true, e))?;
    if !provider_cfg.headers().is_empty() {
        tracing::debug!(provider = %provider_id.as_str(), header_count = provider_cfg.headers().len(), "provider static headers configured (wire injection pending M5)");
    }
    let api_key = resolve_provider_key(provider_cfg, key_alias).map_err(|e| (true, e))?;
    let wire_req = build_outbound_request(entry_protocol, target_protocol, &base_url, compat_profile.as_deref(), timeout_ms, model, req_body, api_key)
        .map_err(|e| (false, e))?;
    Ok((target_protocol, wire_req))
}

fn exhausted_reason() -> String {
    match adjudicate_error(ErrorSourceFacts { kind: ErrorSourceKind::UpstreamHttp, status: None, has_remaining_candidate: false, provider_id: None }) {
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => format!("{}: {}", term.code(), term.message()),
        Ok(ErrorSettlementOutcome::RecoverNextProvider { reason_code, .. }) => reason_code.to_owned(),
        Err(err) => err,
    }
}

fn build_select_input(
    tiers: &[Vec<crate::candidate_plan::ExpandedCandidate>],
    excluded: &[ProviderId],
    requires_vision: bool,
    pinned: Option<&(ProviderId, String, String)>,
    rotation_cursor: usize,
) -> Result<RouteSelectInput, String> {
    let (candidates, effective_vision) = plan_attempt_candidates(tiers, excluded, requires_vision, pinned);
    let attempt_id = AttemptId::parse(&format!("att-{}", Uuid::new_v4().simple())).map_err(str::to_owned)?;
    let mut input = RouteSelectInput::new(candidates, excluded.to_vec(), attempt_id)
        .with_rotation(rotation_cursor)
        .with_vision_required(effective_vision);
    if let Some((pin_pid, _, pin_key)) = pinned {
        input = input.with_affinity(pin_pid.clone(), (!pin_key.is_empty()).then_some(pin_key.clone()));
    }
    Ok(input)
}

fn settle_attempt_outcome(
    ctx: &RequestCtx<'_>,
    exec_state: SealedState<RequestExecutionState>,
    excluded: &mut Vec<ProviderId>,
    pid: ProviderId,
    model: String,
    key_alias: String,
    target_proto: WireProtocol,
    has_rem: bool,
    outcome: ProviderAttemptOutcome,
) -> AttemptStep {
    let facts = match outcome {
        ProviderAttemptOutcome::BufferedSuccess { body, .. } => {
            let eff_model = ctx.requested_model.unwrap_or(model.as_str());
            match settle_buffered_response(ctx.entry_protocol, target_proto, body, ctx.want_stream, eff_model) {
                ResponsePipeOutcome::Deliver(out) => {
                    warn_err(ctx.state.health_store.apply_event(&pid, success_health_event(ctx.state.health_store.state(&pid))), "health success event failed");
                    if let Some(sk) = ctx.session_key { ctx.state.health_store.pin_route(sk, pid, model, key_alias); }
                    warn_err(step_exec(exec_state, RequestExecutionEvent::Commit).and_then(|s| step_exec(s, RequestExecutionEvent::Finish)), "exec commit/finish failed");
                    return AttemptStep::Done(out);
                }
                ResponsePipeOutcome::Empty502 => ErrorSourceFacts {
                    kind: ErrorSourceKind::EmptyResponse502, status: Some(502), has_remaining_candidate: has_rem, provider_id: Some(pid),
                },
                ResponsePipeOutcome::Fatal(reason) => return AttemptStep::Done(abort_outcome(exec_state, reason)),
            }
        }
        ProviderAttemptOutcome::UpstreamHttpError { status, .. } => ErrorSourceFacts {
            kind: ErrorSourceKind::UpstreamHttp, status: Some(status), has_remaining_candidate: has_rem, provider_id: Some(pid),
        },
        ProviderAttemptOutcome::TransportError { .. } => transport_facts(has_rem, pid),
    };
    recover_or_abort(ctx.state, exec_state, excluded, facts, None, ctx.session_key)
}

async fn run_one_attempt(
    ctx: &RequestCtx<'_>,
    exec_state: SealedState<RequestExecutionState>,
    excluded: &mut Vec<ProviderId>,
) -> AttemptStep {
    let tiers = expand_all_tiers(&ctx.state.manifest, &ctx.state.health_store, ctx.ordered_pools);
    let pinned = ctx.session_key.and_then(|sk| ctx.state.health_store.pinned_route(sk));
    let select_input = match build_select_input(&tiers, excluded, ctx.requires_vision, pinned.as_ref(), ctx.rotation_cursor) {
        Ok(input) => input,
        Err(err) => return AttemptStep::Done(abort_outcome(exec_state, err)),
    };
    let dispatch = match v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, select_input) {
        Ok(RouteSelectOutcome::Selected(d)) => d,
        Ok(RouteSelectOutcome::Exhausted) => return AttemptStep::Done(abort_outcome(exec_state, exhausted_reason())),
        Err(err) => return AttemptStep::Done(abort_outcome(exec_state, err.to_owned())),
    };
    let exec_state = match step_exec(exec_state, RequestExecutionEvent::Dispatch) {
        Ok(next) => next,
        Err(reason) => return AttemptStep::Done(DriverOutcome::TransportAbort { reason }),
    };
    let pid = dispatch.provider_id.clone();
    let has_rem = has_remaining_after(&tiers, excluded, &pid);
    let iface = find_interface_override(&tiers, &pid, &dispatch.key_alias, &dispatch.model);
    let (target_proto, wire_req) = match prepare_provider_attempt(
        &ctx.state.manifest, ctx.entry_protocol, &pid, &dispatch.key_alias, &dispatch.model, iface, ctx.req_body,
    ) {
        Ok(p) => p,
        Err((true, detail)) => return recover_or_abort(ctx.state, exec_state, excluded, transport_facts(has_rem, pid), Some(&detail), ctx.session_key),
        Err((false, err)) => return AttemptStep::Done(abort_outcome(exec_state, err)),
    };
    let outcome = execute_attempt(dispatch.auth, wire_req).await;
    settle_attempt_outcome(ctx, exec_state, excluded, pid, dispatch.model, dispatch.key_alias, target_proto, has_rem, outcome)
}

/// Handle a proxy request with optional inbound session affinity header (`x-session-id`).
pub async fn handle_proxy_request_with_session(
    state: Arc<AppState>,
    entry_protocol: WireProtocol,
    model_hint: Option<String>,
    req_body: Value,
    force_stream: Option<bool>,
    header_session_id: Option<String>,
) -> DriverOutcome {
    let want_stream = force_stream.unwrap_or_else(|| req_body.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let requested_model = model_hint.or_else(|| req_body.get("model").and_then(Value::as_str).map(str::to_owned)).filter(|m| !m.is_empty());
    let session_key = extract_session_key(header_session_id.as_deref(), &req_body);
    let init = step_exec(SealedState::<RequestExecutionState>::init(), RequestExecutionEvent::Normalize)
        .and_then(|s| step_exec(s, RequestExecutionEvent::Route));
    let mut exec_state = match init {
        Ok(s) => s,
        Err(reason) => return DriverOutcome::TransportAbort { reason },
    };
    let classified = match classify_route(&state.manifest, entry_protocol, &req_body) {
        Ok(out) => out,
        Err(reason) => return abort_outcome(exec_state, reason),
    };
    let ordered_pools = ordered_pool_names(&classified);
    let ctx = RequestCtx {
        state: &state, entry_protocol, requested_model: requested_model.as_deref(), req_body: &req_body,
        want_stream, session_key: session_key.as_deref(), ordered_pools: &ordered_pools,
        rotation_cursor: state.health_store.next_rotation_index(&classified.primary_pool),
        requires_vision: classified.requires_vision,
    };
    let mut excluded: Vec<ProviderId> = Vec::new();
    for _ in 0..MAX_ATTEMPTS {
        match run_one_attempt(&ctx, exec_state, &mut excluded).await {
            AttemptStep::Retry(next) => exec_state = next,
            AttemptStep::Done(outcome) => return outcome,
        }
    }
    abort_outcome(exec_state, "ERR_MAX_ATTEMPTS_EXCEEDED".to_owned())
}

/// Handle a proxy request for any supported entry protocol via SESE circuits and FSM transitions.
pub async fn handle_proxy_request(
    state: Arc<AppState>, entry_protocol: WireProtocol, model_hint: Option<String>, req_body: Value, force_stream: Option<bool>,
) -> DriverOutcome {
    handle_proxy_request_with_session(state, entry_protocol, model_hint, req_body, force_stream, None).await
}

/// Handle a single `POST /v1/chat/completions` request via [`handle_proxy_request`].
pub async fn handle_chat_completions(state: Arc<AppState>, req_body: Value) -> DriverOutcome {
    handle_proxy_request(state, WireProtocol::OpenAiChat, None, req_body, None).await
}
