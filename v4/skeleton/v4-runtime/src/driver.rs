//! External retry loop shell driving `RequestExecution` FSM and SESE circuits.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipeline_runtime::ontology::CompositeChip;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use uuid::Uuid;
use v4_compat::{
    normalize_responses_function_tools, restore_compat_response, strip_foreign_encrypted_content,
    v4_compat_apply_circuit, CompatApplyInput, DEFAULT_COMPAT_APPLY_POLICY,
};
use v4_config::{CompiledProvider, CompiledServer, ConfigManifest};
use v4_error::{
    classify_upstream_error, is_local_overload_retryable, resolve_consecutive_error_backoff_ms,
    v4_error_adjudicate_circuit, ErrorSettlementOutcome, ErrorSourceFacts, ErrorSourceKind,
    UpstreamErrorKind, DEFAULT_ERROR_ADJUDICATE_POLICY,
};
use v4_ontology::sealed::{AttemptId, ProviderId, SealedState};
use v4_ontology::states::{
    RequestExecutionEvent, RequestExecutionState, REQUEST_EXECUTION_TRANSITIONS,
};
use v4_protocol::{
    format_sse_frame, normalize_upstream_response, project_client_response,
    project_history_images_to_text, v4_protocol_continuation_bind_circuit,
    v4_protocol_harvest_tools_circuit, v4_protocol_project_request_circuit,
    v4_protocol_settle_response_circuit, ContinuationBindInput, ContinuationBindOutcome,
    DeliverySettlementOutcome, RawResponseInput, RequestProjectInput, SseFrame, StreamTranslator,
    ToolHarvestInput, ToolHarvestOutcome, WireProtocol, DEFAULT_CONTINUATION_BIND_POLICY,
    DEFAULT_PROTOCOL_HARVEST_POLICY, DEFAULT_PROTOCOL_PROJECT_POLICY,
    DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use v4_router::{
    v4_router_select_circuit, HealthStore, ProviderHealthEvent, RouteSelectInput,
    RouteSelectOutcome, DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{
    execute_attempt, execute_streaming_attempt, execute_streaming_attempt_with_translator,
    extract_usage_from_value, resolve_static_credential_for_provider, ProviderAttemptOutcome,
    ProviderWireRequest, SseLineTranslator, StreamUsageSummary,
};

fn frames_to_bytes(frames: Vec<SseFrame>) -> Vec<Vec<u8>> {
    frames
        .into_iter()
        .map(|frame| format_sse_frame(&frame).into_bytes())
        .collect()
}

struct ProtocolSseTranslator(StreamTranslator);

impl SseLineTranslator for ProtocolSseTranslator {
    fn translate_line(&mut self, line: &str) -> Vec<Vec<u8>> {
        frames_to_bytes(self.0.push_line(line))
    }

    fn finish(&mut self) -> Vec<Vec<u8>> {
        frames_to_bytes(self.0.finish())
    }
}

use crate::access_log::{emit_access_log, next_req_seq, sanitize_error_hint, unix_ts_ms, AccessLogEntry};
use crate::candidate_plan::{
    auth_scheme_for_protocol, classify_route, effective_residence_timeout_ms,
    expand_all_tiers_with_context, extract_session_key, find_interface_override,
    has_remaining_after, has_unsaturated_remaining_after, is_direct_streaming_eligible,
    next_failover_model, ordered_pool_names, plan_attempt_candidates_with_saturation,
    provider_has_healthy_sibling_key, resolve_effective_target_for_entry, should_stream_upstream,
    success_health_event,
};
use crate::continuation_store::ContinuationStore;
use crate::event_ring::{EventRing, RecentEvent};
use crate::sample_capture::{capture_failed_sample_async, OwnedFailedSample};
use crate::slot_store::{acquire_provider_slot_for_key, SlotStore};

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
    pub generation: u64,
    pub supervisor_pid: u32,
    pub config_path: Option<PathBuf>,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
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
            manifest,
            server,
            health_store,
            continuation_store,
            slot_store,
            event_ring,
            abort_map: Arc::new(Mutex::new(HashMap::new())),
            generation,
            supervisor_pid,
            config_path,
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

enum ResponsePipeOutcome {
    Deliver(DriverOutcome),
    Empty502(String),
    Fatal(String),
}

fn step_exec(
    state: SealedState<RequestExecutionState>,
    event: RequestExecutionEvent,
) -> Result<SealedState<RequestExecutionState>, String> {
    state
        .advance(REQUEST_EXECUTION_TRANSITIONS, event)
        .map(|(next, _)| next)
        .map_err(|err| format!("EXEC_FSM_INVALID: {err}"))
}

pub(crate) fn resolve_provider_key(
    provider: &CompiledProvider,
    alias: &str,
) -> Result<String, String> {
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
        Some(provider.id().as_str()),
        entry.alias(),
        entry.env(),
        entry.api_key(),
        entry.token_file(),
        entry.secret_file(),
        entry.secret_key(),
    )
}

fn clear_pin_if_matches(state: &AppState, pid: &ProviderId, session_key: Option<&str>) {
    if let Some(sk) = session_key {
        if state.health_store.pinned_route(sk).map(|(p, _, _)| p).as_ref() == Some(pid) {
            state.health_store.clear_pin(sk);
        }
    }
}

fn retry_route(
    exec_state: SealedState<RequestExecutionState>,
) -> Result<SealedState<RequestExecutionState>, DriverOutcome> {
    step_exec(exec_state, RequestExecutionEvent::Recover)
        .and_then(|s| step_exec(s, RequestExecutionEvent::RetryRoute))
        .map_err(|reason| DriverOutcome::TransportAbort { reason })
}

fn apply_recovery_directive(
    state: &AppState,
    excluded: &mut Vec<ProviderId>,
    exclude_provider: Option<ProviderId>,
    health_event: Option<ProviderHealthEvent>,
    session_key: Option<&str>,
) {
    if let Some(pid) = exclude_provider {
        clear_pin_if_matches(state, &pid, session_key);
        if health_event.is_some() {
            let _ = state.health_store.apply_failure_cooldown(&pid, 0);
        }
        if !excluded.contains(&pid) {
            excluded.push(pid);
        }
    }
}

async fn sleep_if_budget(deadline: tokio::time::Instant, wait_ms: u64) {
    let rem = deadline.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64;
    if wait_ms > 0 && rem > wait_ms.saturating_add(2_000) {
        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
    }
}

async fn maybe_local_overload_sleep(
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
    let (_, delay) = state
        .slot_store
        .record_local_overload(pid, key_alias, cfg.concurrency().backoff_ladder_ms());
    tokio::time::sleep(delay).await;
    true
}

fn adjudicate_error(facts: ErrorSourceFacts) -> Result<ErrorSettlementOutcome, String> {
    v4_error_adjudicate_circuit()
        .run(&DEFAULT_ERROR_ADJUDICATE_POLICY, facts)
        .map_err(|err| format!("ERROR_CIRCUIT_FAILED: {err}"))
}

fn abort_outcome(exec_state: SealedState<RequestExecutionState>, reason: String) -> DriverOutcome {
    let _ = step_exec(exec_state, RequestExecutionEvent::FailTerminal);
    DriverOutcome::TransportAbort { reason }
}

fn recover_or_abort(
    state: &AppState,
    exec_state: SealedState<RequestExecutionState>,
    excluded: &mut Vec<ProviderId>,
    facts: ErrorSourceFacts,
    detail: Option<&str>,
    session_key: Option<&str>,
) -> Result<SealedState<RequestExecutionState>, DriverOutcome> {
    match adjudicate_error(facts) {
        Ok(ErrorSettlementOutcome::RecoverNextProvider {
            exclude_provider,
            health_event,
            ..
        }) => {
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

fn req_turn_items(entry_protocol: WireProtocol, body: &Value) -> Vec<Value> {
    if entry_protocol == WireProtocol::OpenAiResponses {
        match body.get("input") {
            Some(Value::Array(arr)) => arr.clone(),
            Some(Value::String(s)) => vec![json!({ "role": "user", "content": s })],
            _ => Vec::new(),
        }
    } else {
        body.get("messages").and_then(Value::as_array).cloned().unwrap_or_default()
    }
}

fn bind_continuation_request(
    state: &AppState,
    entry_protocol: WireProtocol,
    req_body: &Value,
) -> (Value, Vec<Value>) {
    let prev_id = req_body
        .get("previous_response_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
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
    let mut effective = req_body.clone();
    let mut items = prior.unwrap_or_default();
    if matches!(outcome, Ok(ContinuationBindOutcome::BindHistory)) {
        items.extend(req_turn_items(entry_protocol, req_body));
        if let Some(obj) = effective.as_object_mut() {
            let key = if entry_protocol == WireProtocol::OpenAiResponses { "input" } else { "messages" };
            obj.insert(key.to_owned(), Value::Array(items.clone()));
        }
        (effective, items)
    } else {
        (effective, req_turn_items(entry_protocol, req_body))
    }
}

fn store_continuation_snapshot(state: &AppState, mut history: Vec<Value>, outcome: &DriverOutcome) {
    let DriverOutcome::Json { body, .. } = outcome else { return };
    let Some(resp_id) = body.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
        return;
    };
    let reply = body
        .get("output")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|it| it.get("type").and_then(Value::as_str) == Some("message")))
        .and_then(|msg| msg.get("content"))
        .and_then(Value::as_array)
        .and_then(|parts| parts.iter().find_map(|p| p.get("text").and_then(Value::as_str)))
        .or_else(|| {
            body.get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("message"))
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
        });
    if let Some(text) = reply.filter(|s| !s.is_empty()) {
        history.push(json!({ "role": "assistant", "content": text }));
    }
    state.continuation_store.put(resp_id.to_owned(), history);
}

#[allow(clippy::too_many_arguments)]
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
    let projected = v4_protocol_project_request_circuit()
        .run(&DEFAULT_PROTOCOL_PROJECT_POLICY, RequestProjectInput {
            entry_protocol, target_protocol, body: req_body.clone(), model: model.to_owned(),
        })
        .map_err(|err| format!("PROJECT_REQUEST_FAILED: {err}"))?;
    let compat_out = v4_compat_apply_circuit()
        .run(&DEFAULT_COMPAT_APPLY_POLICY, CompatApplyInput {
            profile: compat_profile.map(str::to_owned), body: projected.body,
        })
        .map_err(|err| format!("COMPAT_APPLY_FAILED: {err}"))?;
    let mut body = compat_out.body;
    if target_protocol == WireProtocol::OpenAiResponses {
        body = normalize_responses_function_tools(body);
        let strip_agent_cipher = compat_profile == Some("responses:xingchiapi-agent-message");
        body = strip_foreign_encrypted_content(body, strip_agent_cipher)?;
    }
    if target_protocol != WireProtocol::GeminiChat {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("stream".to_owned(), Value::Bool(upstream_stream));
        }
    }
    Ok(ProviderWireRequest {
        base_url: base_url.to_owned(), path: projected.path, api_key, body,
        timeout_ms, sse_first_frame_timeout_ms, headers, auth_scheme: auth_scheme_for_protocol(target_protocol),
    })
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
    let canonical = restore_compat_response(
        compat_profile,
        normalize_upstream_response(norm_proto, body),
    );
    let harvested = match v4_protocol_harvest_tools_circuit()
        .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: canonical })
    {
        Ok(ToolHarvestOutcome::Clean(v) | ToolHarvestOutcome::Harvested(v)) => v,
        Ok(ToolHarvestOutcome::MalformedLeakEmpty502 { reason }) => {
            return ResponsePipeOutcome::Empty502(reason.to_owned())
        }
        Err(err) => return ResponsePipeOutcome::Fatal(format!("HARVEST_FAILED: {err}")),
    };
    let settled = match v4_protocol_settle_response_circuit().run(
        &DEFAULT_PROTOCOL_SETTLE_POLICY,
        RawResponseInput { body_json: harvested, want_stream: false, model: model.to_owned() },
    ) {
        Ok(DeliverySettlementOutcome::Json(v)) => v,
        Ok(DeliverySettlementOutcome::Empty502 { reason }) => {
            return ResponsePipeOutcome::Empty502(reason.to_owned())
        }
        Ok(DeliverySettlementOutcome::Sse(frames)) => {
            return ResponsePipeOutcome::Deliver(DriverOutcome::Sse(frames));
        }
        Err(err) => return ResponsePipeOutcome::Fatal(format!("SETTLE_FAILED: {err}")),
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

fn transport_facts(has_remaining_candidate: bool, provider_id: ProviderId) -> ErrorSourceFacts {
    ErrorSourceFacts {
        kind: ErrorSourceKind::TransportError,
        status: None,
        has_remaining_candidate,
        provider_id: Some(provider_id),
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare_provider_attempt(
    manifest: &ConfigManifest,
    default_timeout_ms: u64,
    entry_protocol: WireProtocol,
    provider_id: &ProviderId,
    key_alias: &str,
    model: &str,
    iface_override: Option<&str>,
    req_body: &Value,
    want_stream: bool,
) -> Result<(WireProtocol, Option<String>, bool, ProviderWireRequest), (bool, String)> {
    let Some(provider_cfg) = manifest.provider(provider_id) else {
        return Err((true, "PROVIDER_NOT_FOUND".to_owned()));
    };
    let (target_protocol, base_url, compat_profile, timeout_ms) =
        resolve_effective_target_for_entry(
            provider_cfg,
            iface_override,
            entry_protocol,
            default_timeout_ms,
        )
        .map_err(|err| (true, err))?;
    let upstream_stream =
        should_stream_upstream(provider_cfg.upstream_stream_mode(), want_stream, target_protocol);
    let api_key = resolve_provider_key(provider_cfg, key_alias).map_err(|err| (true, err))?;
    let wire_req = build_outbound_request(
        entry_protocol, target_protocol, &base_url, compat_profile.as_deref(),
        timeout_ms, provider_cfg.sse_first_frame_timeout_ms(),
        provider_cfg.headers().to_vec(), model, req_body, api_key, upstream_stream,
    )
    .map_err(|err| (err.starts_with("COMPAT_INCOMPATIBLE_CIPHER_ONLY"), err))?;
    Ok((target_protocol, compat_profile, upstream_stream, wire_req))
}

fn exhausted_reason() -> String {
    match adjudicate_error(ErrorSourceFacts {
        kind: ErrorSourceKind::UpstreamHttp, status: None,
        has_remaining_candidate: false, provider_id: None,
    }) {
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => {
            format!("{}: {}", term.code(), term.message())
        }
        Ok(ErrorSettlementOutcome::RecoverNextProvider { reason_code, .. }) => {
            reason_code.to_owned()
        }
        Err(err) => err,
    }
}

fn endpoint_for_protocol(proto: WireProtocol) -> &'static str {
    match proto {
        WireProtocol::OpenAiChat => "/v1/chat/completions",
        WireProtocol::OpenAiResponses => "/v1/responses",
        WireProtocol::AnthropicMessages => "/v1/messages",
        WireProtocol::GeminiChat => "/v1beta/models",
    }
}

#[allow(clippy::too_many_arguments)]
fn log_event(
    event_ring: &EventRing, event: &str, req_seq: u64, server_id: &str, port: u16,
    entry_protocol: WireProtocol, route_pool: &str, project: Option<&str>, color_key: Option<&str>,
    session_id: Option<&str>, provider_id: &str, model: &str, key_alias: &str, stream: bool,
    status: u16, started: Instant, usage: Option<&StreamUsageSummary>, error_hint: Option<&str>,
) {
    let latency_ms = started.elapsed().as_millis() as u64;
    let endpoint = endpoint_for_protocol(entry_protocol);
    emit_access_log(&AccessLogEntry {
        event, req_seq: Some(req_seq), server_id, port, entry_protocol: entry_protocol.as_str(),
        route_pool: Some(route_pool), endpoint: Some(endpoint), project, color_key, session_id,
        target_provider: provider_id, target_model: model, key_alias, stream, status, latency_ms,
        finish_reason: usage.and_then(|u| u.finish_reason.as_deref()),
        usage_in: usage.and_then(|u| u.input_tokens), usage_out: usage.and_then(|u| u.output_tokens),
        usage_cached: usage.and_then(|u| u.cached_tokens), usage_total: usage.and_then(|u| u.total_tokens),
        error_hint,
    });
    event_ring.push(RecentEvent {
        ts: unix_ts_ms(), event: event.to_owned(), req_seq, server_id: server_id.to_owned(), port,
        entry_protocol: entry_protocol.as_str().to_owned(), route_pool: route_pool.to_owned(),
        endpoint: endpoint.to_owned(), project: project.map(str::to_owned),
        target_provider: provider_id.to_owned(), target_model: model.to_owned(),
        key_alias: key_alias.to_owned(), stream, status, latency_ms,
        finish_reason: usage.and_then(|u| u.finish_reason.clone()),
        usage_in: usage.and_then(|u| u.input_tokens), usage_out: usage.and_then(|u| u.output_tokens),
        usage_cached: usage.and_then(|u| u.cached_tokens), usage_total: usage.and_then(|u| u.total_tokens),
        error_hint: error_hint.map(str::to_owned),
    });
}

/// Handle a proxy request with full console display context (`session_id`, `project`, `color_key`).
#[allow(clippy::too_many_arguments)]
pub async fn handle_proxy_request_with_context(
    state: Arc<AppState>,
    entry_protocol: WireProtocol,
    model_hint: Option<String>,
    req_body: Value,
    force_stream: Option<bool>,
    header_session_id: Option<String>,
    project: Option<String>,
    color_key: Option<String>,
) -> DriverOutcome {
    let started = Instant::now();
    let req_seq = next_req_seq();
    let default_timeout_ms = effective_residence_timeout_ms(&state.server);
    let want_stream = force_stream
        .unwrap_or_else(|| req_body.get("stream").and_then(Value::as_bool).unwrap_or(false));
    let requested_model = model_hint
        .or_else(|| req_body.get("model").and_then(Value::as_str).map(str::to_owned))
        .filter(|m| !m.is_empty());
    let session_key = extract_session_key(header_session_id.as_deref(), &req_body);

    let exec_state = match step_exec(
        SealedState::<RequestExecutionState>::init(),
        RequestExecutionEvent::Normalize,
    ) {
        Ok(next) => next,
        Err(reason) => return DriverOutcome::TransportAbort { reason },
    };
    let mut exec_state = match step_exec(exec_state, RequestExecutionEvent::Route) {
        Ok(next) => next,
        Err(reason) => return DriverOutcome::TransportAbort { reason },
    };

    let srv_port = state.server.port();
    let capture = |prov: &str, model: &str, status: u16, hint: &str, req: &Value, body: &str| {
        capture_failed_sample_async(OwnedFailedSample::from_parts(
            req_seq, srv_port, entry_protocol.as_str(), prov, model, status, hint, req, body,
        ));
    };
    let (effective_req_body, history_items) =
        bind_continuation_request(&state, entry_protocol, &req_body);
    let classified = match classify_route(&state.server, entry_protocol, &effective_req_body) {
        Ok(out) => out,
        Err(reason) => {
            capture("none", "", 502, &reason, &effective_req_body, &reason);
            return abort_outcome(exec_state, reason);
        }
    };
    let ordered_pools = ordered_pool_names(&classified);
    let estimated_turns =
        v4_router::estimate_request_turns(entry_protocol.as_str(), &effective_req_body);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let rotation_cursor = state.health_store.next_rotation_index(&classified.primary_pool);
    let request_deadline = tokio::time::Instant::now() + Duration::from_millis(default_timeout_ms);
    let mut excluded_providers: Vec<ProviderId> = Vec::new();
    let mut failed_models: Vec<(ProviderId, String)> = Vec::new();
    let mut model_overrides: HashMap<ProviderId, String> = HashMap::new();
    let mut refill_count: u8 = 0;
    let mut conflict_streak: u32 = 0;
    let mut sibling_retries: u32 = 0;
    let mut last_failed_provider: Option<ProviderId> = None;

    for _ in 0..MAX_ATTEMPTS {
        let tiers = expand_all_tiers_with_context(
            &state.manifest, &state.server, &state.health_store, &ordered_pools,
            estimated_turns, now_ms,
        );
        let pinned = session_key.as_deref().and_then(|sk| state.health_store.pinned_route(sk));
        let saturated = state.slot_store.saturated_keys_for_manifest(&state.manifest);
        let (attempt_candidates, effective_vision, all_saturated) =
            plan_attempt_candidates_with_saturation(
                &tiers, &excluded_providers, &saturated, classified.requires_vision, pinned.as_ref(),
            );
        let attempt_body = if classified.requires_vision && !effective_vision {
            project_history_images_to_text(&effective_req_body)
        } else {
            effective_req_body.clone()
        };
        let attempt_id = match AttemptId::parse(&format!("att-{}", Uuid::new_v4().simple())) {
            Ok(id) => id,
            Err(err) => return abort_outcome(exec_state, err.to_owned()),
        };

        let mut select_input =
            RouteSelectInput::new(attempt_candidates, excluded_providers.clone(), attempt_id)
                .with_rotation(rotation_cursor)
                .with_vision_required(effective_vision);
        if let Some((ref pin_pid, _, ref pin_key)) = pinned {
            let key_opt = (!pin_key.is_empty()).then(|| pin_key.clone());
            select_input = select_input.with_affinity(pin_pid.clone(), key_opt);
        }

        let dispatch = match v4_router_select_circuit().run(&DEFAULT_ROUTER_SELECT_POLICY, select_input) {
            Ok(RouteSelectOutcome::Selected(dispatch)) => dispatch,
            Ok(RouteSelectOutcome::Exhausted) => {
                let reason = exhausted_reason();
                capture("none", "", 502, &reason, &attempt_body, &reason);
                return abort_outcome(exec_state, reason);
            }
            Err(err) => {
                capture("none", "", 502, &err, &attempt_body, &err);
                return abort_outcome(exec_state, err.to_owned());
            }
        };

        exec_state = match step_exec(exec_state, RequestExecutionEvent::Dispatch) {
            Ok(next) => next,
            Err(reason) => return DriverOutcome::TransportAbort { reason },
        };

        let (provider_id, has_remaining) = (
            dispatch.provider_id.clone(),
            has_remaining_after(&tiers, &excluded_providers, &dispatch.provider_id),
        );
        let effective_model = model_overrides
            .get(&provider_id)
            .cloned()
            .unwrap_or_else(|| dispatch.model.clone());
        let iface_override = find_interface_override(&tiers, &provider_id, &dispatch.key_alias, &dispatch.model);
        let (target_protocol, compat_profile, upstream_stream, wire_req) =
            match prepare_provider_attempt(
                &state.manifest, default_timeout_ms, entry_protocol, &provider_id,
                &dispatch.key_alias, &effective_model, iface_override, &attempt_body, want_stream,
            ) {
                Ok(prepared) => prepared,
                Err((true, detail)) => {
                    let facts = transport_facts(has_remaining, provider_id.clone());
                    exec_state = match recover_or_abort(
                        &state, exec_state, &mut excluded_providers, facts, Some(&detail),
                        session_key.as_deref(),
                    ) {
                        Ok(next) => next,
                        Err(outcome) => {
                            capture(provider_id.as_str(), &effective_model, 502, &detail, &attempt_body, &detail);
                            return outcome;
                        }
                    };
                    continue;
                }
                Err((false, err)) => {
                    capture(provider_id.as_str(), &effective_model, 502, &err, &attempt_body, &err);
                    return abort_outcome(exec_state, err);
                }
            };

        let direct_stream = is_direct_streaming_eligible(
            entry_protocol, target_protocol, want_stream, upstream_stream, compat_profile.as_deref(),
        );
        let relay_stream = !direct_stream
            && entry_protocol != target_protocol
            && want_stream
            && upstream_stream
            && compat_profile.is_none();
        let allow_wait = all_saturated
            || !has_unsaturated_remaining_after(&tiers, &excluded_providers, &saturated, &provider_id);
        let slot_res = match state.manifest.provider(&provider_id) {
            Some(cfg) if all_saturated && !cfg.concurrency().wait_until_slot() => {
                let ws = Instant::now();
                let rem = request_deadline.saturating_duration_since(tokio::time::Instant::now()).as_millis() as u64;
                let budget = cfg.concurrency().acquire_timeout_ms().min(rem);
                let mut busy = true;
                while (ws.elapsed().as_millis() as u64) < budget {
                    let left = budget.saturating_sub(ws.elapsed().as_millis() as u64);
                    state.slot_store.wait_for_any_slot_release(Duration::from_millis(left)).await;
                    let fresh = state.slot_store.saturated_keys_for_manifest(&state.manifest);
                    if !plan_attempt_candidates_with_saturation(&tiers, &excluded_providers, &fresh, classified.requires_vision, pinned.as_ref()).2 {
                        busy = false;
                        break;
                    }
                }
                if !busy {
                    exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                    continue;
                }
                Err("CONCURRENCY_SLOT_BUSY")
            }
            Some(cfg) => acquire_provider_slot_for_key(
                &state.slot_store, cfg, &provider_id, &dispatch.key_alias, allow_wait, Some(request_deadline),
            ).await,
            None => Ok(None),
        };
        let emit = |ev: &str, prov: &str, mdl: &str, key: &str, strm: bool, code: u16, u: Option<&StreamUsageSummary>, h: Option<&str>| {
            log_event(&state.event_ring, ev, req_seq, state.server.id().as_str(), state.server.port(),
                entry_protocol, &classified.primary_pool, project.as_deref(), color_key.as_deref(),
                session_key.as_deref(), prov, mdl, key, strm, code, started, u, h);
        };
        let slot_guard = match slot_res {
            Ok(guard) => guard,
            Err("CONCURRENCY_SLOT_BUSY_FAST") => {
                tokio::time::sleep(Duration::from_millis(25)).await;
                exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                continue;
            }
            Err(code) => {
                emit("failed", provider_id.as_str(), &effective_model, &dispatch.key_alias, direct_stream || relay_stream || want_stream, 429, None, Some(code));
                if has_remaining {
                    apply_recovery_directive(&state, &mut excluded_providers, Some(provider_id), None, session_key.as_deref());
                    exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                    continue;
                }
                capture(provider_id.as_str(), &effective_model, 429, code, &attempt_body, code);
                return abort_outcome(exec_state, format!("{code}: provider slot busy"));
            }
        };
        emit("route_selected", provider_id.as_str(), &effective_model, &dispatch.key_alias, direct_stream || relay_stream || want_stream, 0, None, None);
        let attempt_res = if direct_stream {
            execute_streaming_attempt(dispatch.auth, wire_req).await
        } else if relay_stream {
            let model = requested_model.as_deref().unwrap_or(effective_model.as_str());
            execute_streaming_attempt_with_translator(
                dispatch.auth,
                wire_req,
                Box::new(ProtocolSseTranslator(StreamTranslator::new(
                    target_protocol,
                    entry_protocol,
                    model,
                ))),
            )
            .await
        } else {
            execute_attempt(dispatch.auth, wire_req).await
        };

        let error_facts = match attempt_res {
            ProviderAttemptOutcome::StreamingSuccess { status, initial_chunks, rx, usage_rx } => {
                state.slot_store.record_local_success(&provider_id, &dispatch.key_alias);
                let ok_ev = success_health_event(state.health_store.state(&provider_id));
                let _ = state.health_store.apply_event(&provider_id, ok_ev);
                if let Some(sk) = session_key.as_deref() {
                    state.health_store.pin_route(sk, provider_id.clone(), effective_model.clone(), dispatch.key_alias.clone());
                }
                let srv_id = state.server.id().as_str().to_owned();
                let srv_port = state.server.port();
                let pool_owned = classified.primary_pool.clone();
                let project_owned = project.clone();
                let color_owned = color_key.clone();
                let session_owned = session_key.clone();
                let prov_owned = provider_id.as_str().to_owned();
                let model_owned = effective_model.clone();
                let key_owned = dispatch.key_alias.clone();
                let ring_owned = state.event_ring.clone();
                tokio::spawn(async move {
                    let _slot_guard = slot_guard;
                    let usage = usage_rx.await.unwrap_or_default();
                    log_event(
                        &ring_owned,
                        "completed", req_seq, &srv_id, srv_port,
                        entry_protocol, &pool_owned, project_owned.as_deref(), color_owned.as_deref(),
                        session_owned.as_deref(),
                        &prov_owned, &model_owned, &key_owned,
                        true, status, started, Some(&usage), None,
                    );
                });
                let _ = step_exec(exec_state, RequestExecutionEvent::Commit)
                    .and_then(|s| step_exec(s, RequestExecutionEvent::Finish));
                return DriverOutcome::StreamingSse { status, initial_chunks, rx };
            }
            ProviderAttemptOutcome::BufferedSuccess { body, folded_from_sse, .. } => {
                let usage = extract_usage_from_value(&body);
                let is_incomplete = matches!(
                    body.get("status").and_then(Value::as_str),
                    Some("incomplete" | "failed")
                );
                let model = requested_model.as_deref().unwrap_or(effective_model.as_str());
                let pipe_outcome = if is_incomplete {
                    ResponsePipeOutcome::Empty502(body.to_string())
                } else {
                    settle_buffered_response(
                        entry_protocol, target_protocol, folded_from_sse,
                        compat_profile.as_deref(), body, want_stream, model,
                    )
                };
                match pipe_outcome {
                    ResponsePipeOutcome::Deliver(outcome) => {
                        state.slot_store.record_local_success(&provider_id, &dispatch.key_alias);
                        let ok_ev = success_health_event(state.health_store.state(&provider_id));
                        let _ = state.health_store.apply_event(&provider_id, ok_ev);
                        if let Some(sk) = session_key.as_deref() {
                            state.health_store.pin_route(sk, provider_id.clone(), effective_model.clone(), dispatch.key_alias.clone());
                        }
                        store_continuation_snapshot(&state, history_items, &outcome);
                        emit("completed", provider_id.as_str(), &effective_model, &dispatch.key_alias, want_stream, 200, Some(&usage), None);
                        let _ = step_exec(exec_state, RequestExecutionEvent::Commit)
                            .and_then(|s| step_exec(s, RequestExecutionEvent::Finish));
                        return outcome;
                    }
                    ResponsePipeOutcome::Empty502(raw_body) => {
                        capture(provider_id.as_str(), &effective_model, 502, "EMPTY_MODEL_RESPONSE", &attempt_body, &raw_body);
                        if is_incomplete || !has_remaining {
                            if let Ok(ContinuationBindOutcome::Refill { next_refill_count }) =
                                v4_protocol_continuation_bind_circuit().run(
                                    &DEFAULT_CONTINUATION_BIND_POLICY,
                                    ContinuationBindInput {
                                        has_previous_response_id: false,
                                        found_history: false,
                                        refill_count,
                                        needs_refill: true,
                                    },
                                )
                            {
                                refill_count = next_refill_count;
                                exec_state = match retry_route(exec_state) {
                                    Ok(next) => next,
                                    Err(outcome) => return outcome,
                                };
                                continue;
                            }
                        }
                        emit("failed", provider_id.as_str(), &effective_model, &dispatch.key_alias, want_stream, 502, None, Some("EMPTY_MODEL_RESPONSE"));
                        ErrorSourceFacts {
                            kind: ErrorSourceKind::EmptyResponse502, status: Some(502),
                            has_remaining_candidate: has_remaining, provider_id: Some(provider_id),
                        }
                    }
                    ResponsePipeOutcome::Fatal(reason) => {
                        capture(provider_id.as_str(), &effective_model, 502, &reason, &attempt_body, &reason);
                        return abort_outcome(exec_state, reason);
                    }
                }
            }
            ProviderAttemptOutcome::UpstreamHttpError { status, body } => {
                let hint = sanitize_error_hint(&body);
                capture(provider_id.as_str(), &effective_model, status, &hint, &attempt_body, &body);
                emit("failed", provider_id.as_str(), &effective_model, &dispatch.key_alias, want_stream, status, None, Some(hint.as_str()));
                if maybe_local_overload_sleep(&state, &provider_id, &dispatch.key_alias, Some(status), has_remaining).await {
                    exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                    continue;
                }
                let prov_cfg = state.manifest.provider(&provider_id);
                let disp = classify_upstream_error(Some(status), &body);
                if disp.kind == UpstreamErrorKind::ModelNotFound {
                    state.health_store.mark_model_unavailable(&provider_id, &effective_model, 300_000);
                    failed_models.push((provider_id.clone(), effective_model.clone()));
                    if let Some(fb) = prov_cfg.and_then(|c| next_failover_model(c, &provider_id, &failed_models)) {
                        model_overrides.insert(provider_id, fb.to_owned());
                        exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                        continue;
                    }
                } else if disp.kind == UpstreamErrorKind::HealthNeutralRequestScoped {
                    if has_remaining {
                        apply_recovery_directive(&state, &mut excluded_providers, Some(provider_id), None, session_key.as_deref());
                        exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                        continue;
                    }
                } else {
                    if disp.key_cooldown_ms > 0 {
                        state.health_store.mark_key_cooldown(&provider_id, &dispatch.key_alias, disp.key_cooldown_ms);
                    }
                    let has_sib = prov_cfg.is_some_and(|c| provider_has_healthy_sibling_key(c, &provider_id, &dispatch.key_alias, &state.health_store));
                    if disp.prefer_sibling_key && has_sib && sibling_retries < 3 {
                        sibling_retries += 1;
                        if disp.apply_conflict_backoff || last_failed_provider.as_ref() == Some(&provider_id) {
                            sleep_if_budget(request_deadline, resolve_consecutive_error_backoff_ms(sibling_retries)).await;
                        }
                        last_failed_provider = Some(provider_id.clone());
                        clear_pin_if_matches(&state, &provider_id, session_key.as_deref());
                        exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                        continue;
                    }
                    sibling_retries = 0;
                    let _ = state.health_store.apply_failure_cooldown(&provider_id, disp.provider_cooldown_floor_ms);
                    if disp.apply_conflict_backoff {
                        conflict_streak = conflict_streak.saturating_add(1);
                        if conflict_streak >= 2 {
                            sleep_if_budget(request_deadline, resolve_consecutive_error_backoff_ms(conflict_streak - 1)).await;
                        }
                    }
                    last_failed_provider = Some(provider_id.clone());
                    if has_remaining {
                        apply_recovery_directive(&state, &mut excluded_providers, Some(provider_id), None, session_key.as_deref());
                        exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                        continue;
                    }
                }
                ErrorSourceFacts { kind: ErrorSourceKind::UpstreamHttp, status: Some(status), has_remaining_candidate: has_remaining, provider_id: Some(provider_id) }
            }
            ProviderAttemptOutcome::TransportError { message } => {
                let hint = sanitize_error_hint(&message);
                capture(provider_id.as_str(), &effective_model, 502, &hint, &attempt_body, &message);
                emit("failed", provider_id.as_str(), &effective_model, &dispatch.key_alias, want_stream, 502, None, Some(hint.as_str()));
                if maybe_local_overload_sleep(&state, &provider_id, &dispatch.key_alias, None, has_remaining).await {
                    exec_state = match retry_route(exec_state) { Ok(n) => n, Err(o) => return o };
                    continue;
                }
                transport_facts(has_remaining, provider_id)
            }
        };

        exec_state = match recover_or_abort(
            &state, exec_state, &mut excluded_providers, error_facts, None, session_key.as_deref(),
        ) {
            Ok(next) => next,
            Err(outcome) => return outcome,
        };
    }

    capture("none", "", 502, "ERR_MAX_ATTEMPTS_EXCEEDED", &effective_req_body, "ERR_MAX_ATTEMPTS_EXCEEDED");
    abort_outcome(exec_state, "ERR_MAX_ATTEMPTS_EXCEEDED".to_owned())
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
    handle_proxy_request_with_context(
        state, entry_protocol, model_hint, req_body, force_stream, header_session_id, None, None,
    )
    .await
}

/// Handle a proxy request for any supported entry protocol via SESE circuits and FSM transitions.
pub async fn handle_proxy_request(
    state: Arc<AppState>,
    entry_protocol: WireProtocol,
    model_hint: Option<String>,
    req_body: Value,
    force_stream: Option<bool>,
) -> DriverOutcome {
    handle_proxy_request_with_session(state, entry_protocol, model_hint, req_body, force_stream, None).await
}

/// Handle a single `POST /v1/chat/completions` request via [`handle_proxy_request`].
pub async fn handle_chat_completions(state: Arc<AppState>, req_body: Value) -> DriverOutcome {
    handle_proxy_request(state, WireProtocol::OpenAiChat, None, req_body, None).await
}
