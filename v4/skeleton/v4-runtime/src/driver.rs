//! External retry loop shell driving `RequestExecution` FSM and SESE circuits.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use pipeline_runtime::ontology::CompositeChip;
use serde_json::{json, Value};
use tokio::sync::Notify;
use uuid::Uuid;
use v4_config::{CompiledProvider, ConfigManifest};
use v4_error::{
    v4_error_adjudicate_circuit, ErrorSettlementOutcome, ErrorSourceFacts, ErrorSourceKind,
    DEFAULT_ERROR_ADJUDICATE_POLICY,
};
use v4_ontology::sealed::{AttemptId, ProviderId, SealedState};
use v4_ontology::states::{
    RequestExecutionEvent, RequestExecutionState, REQUEST_EXECUTION_TRANSITIONS,
};
use v4_protocol::{
    v4_protocol_settle_response_circuit, DeliverySettlementOutcome, RawResponseInput, SseFrame,
    DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use v4_router::{
    v4_router_select_circuit, CandidateSpec, HealthStore, ProviderHealthEvent, ProviderHealthState,
    RouteSelectInput, RouteSelectOutcome, DEFAULT_ROUTER_SELECT_POLICY,
};
use v4_transport::{
    execute_attempt, resolve_static_credential, ProviderAttemptOutcome, ProviderWireRequest,
};

const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_ATTEMPTS: usize = 32;

/// Shared immutable config manifest, mutable health store, and per-connection abort table.
pub struct AppState {
    pub manifest: Arc<ConfigManifest>,
    pub health_store: Arc<HealthStore>,
    pub abort_map: Arc<Mutex<HashMap<SocketAddr, Arc<Notify>>>>,
}

impl AppState {
    pub fn new(manifest: ConfigManifest) -> Self {
        Self {
            manifest: Arc::new(manifest),
            health_store: Arc::new(HealthStore::new()),
            abort_map: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

/// Terminal outcome returned by [`handle_chat_completions`] to the HTTP shell.
#[derive(Debug)]
pub enum DriverOutcome {
    Json { status: u16, body: Value },
    Sse(Vec<SseFrame>),
    TransportAbort { reason: String },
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

fn build_candidates(manifest: &ConfigManifest, health: &HealthStore) -> Vec<CandidateSpec> {
    let Some(server) = manifest.primary_server() else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for tier in server.default_tiers() {
        for member in tier {
            let key_alias = manifest
                .provider(member.provider_id())
                .and_then(|p| p.auth_entries().first())
                .map(|entry| entry.alias().to_owned())
                .unwrap_or_default();
            candidates.push(CandidateSpec::new(
                member.provider_id().clone(),
                member.model().to_owned(),
                key_alias,
                health.state(member.provider_id()),
            ));
        }
    }
    candidates
}

fn is_eligible_health(state: ProviderHealthState) -> bool {
    matches!(
        state,
        ProviderHealthState::Healthy
            | ProviderHealthState::Degraded
            | ProviderHealthState::HalfOpenProbe
    )
}

fn has_remaining_after(
    candidates: &[CandidateSpec],
    excluded: &[ProviderId],
    current: &ProviderId,
) -> bool {
    candidates.iter().any(|cand| {
        cand.provider_id != *current
            && !excluded.contains(&cand.provider_id)
            && is_eligible_health(cand.health)
    })
}

fn resolve_provider_key(provider: &CompiledProvider, alias: &str) -> Result<String, String> {
    let entry = provider
        .auth_entries()
        .iter()
        .find(|e| e.alias() == alias)
        .or_else(|| provider.auth_entries().first())
        .ok_or_else(|| format!("CRED_NO_ENTRY: provider `{}`", provider.id().as_str()))?;
    resolve_static_credential(
        entry.alias(),
        entry.env(),
        entry.api_key(),
        entry.token_file(),
        entry.secret_file(),
        entry.secret_key(),
    )
}

fn apply_recovery_directive(
    state: &AppState,
    excluded: &mut Vec<ProviderId>,
    exclude_provider: Option<ProviderId>,
    health_event: Option<ProviderHealthEvent>,
) {
    if let Some(pid) = exclude_provider {
        if let Some(event) = health_event {
            let _ = state.health_store.apply_event(&pid, event);
        }
        if !excluded.contains(&pid) {
            excluded.push(pid);
        }
    }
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
) -> Result<SealedState<RequestExecutionState>, DriverOutcome> {
    match adjudicate_error(facts) {
        Ok(ErrorSettlementOutcome::RecoverNextProvider {
            exclude_provider,
            health_event,
            ..
        }) => {
            apply_recovery_directive(state, excluded, exclude_provider, health_event);
            step_exec(exec_state, RequestExecutionEvent::Recover)
                .and_then(|s| step_exec(s, RequestExecutionEvent::RetryRoute))
                .map_err(|reason| DriverOutcome::TransportAbort { reason })
        }
        Ok(ErrorSettlementOutcome::TerminalAbort(term)) => {
            let reason = match detail {
                Some(extra) => format!("{}: {extra} ({})", term.code(), term.message()),
                None => format!("{}: {}", term.code(), term.message()),
            };
            Err(abort_outcome(exec_state, reason))
        }
        Err(reason) => Err(abort_outcome(exec_state, reason)),
    }
}

fn build_wire_body(req_body: &Value, model: &str) -> Value {
    let mut body = req_body.clone();
    if let Some(map) = body.as_object_mut() {
        map.insert("model".to_owned(), Value::String(model.to_owned()));
        map.insert("stream".to_owned(), Value::Bool(false));
    } else {
        body = json!({ "model": model, "stream": false });
    }
    body
}

/// Handle a single `POST /v1/chat/completions` request via SESE circuits and FSM transitions.
pub async fn handle_chat_completions(state: Arc<AppState>, req_body: Value) -> DriverOutcome {
    let want_stream = req_body
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let requested_model = req_body
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let exec_state = SealedState::<RequestExecutionState>::init();
    let exec_state = match step_exec(exec_state, RequestExecutionEvent::Normalize) {
        Ok(next) => next,
        Err(reason) => return DriverOutcome::TransportAbort { reason },
    };
    let mut exec_state = match step_exec(exec_state, RequestExecutionEvent::Route) {
        Ok(next) => next,
        Err(reason) => return DriverOutcome::TransportAbort { reason },
    };

    let mut excluded_providers: Vec<ProviderId> = Vec::new();
    for _ in 0..MAX_ATTEMPTS {
        let candidates = build_candidates(&state.manifest, &state.health_store);
        let attempt_id = match AttemptId::parse(&format!("att-{}", Uuid::new_v4().simple())) {
            Ok(id) => id,
            Err(err) => return abort_outcome(exec_state, err.to_owned()),
        };

        let select_outcome = match v4_router_select_circuit().run(
            &DEFAULT_ROUTER_SELECT_POLICY,
            RouteSelectInput {
                candidates: candidates.clone(),
                excluded_providers: excluded_providers.clone(),
                attempt_id,
            },
        ) {
            Ok(out) => out,
            Err(err) => return abort_outcome(exec_state, err.to_owned()),
        };

        let dispatch = match select_outcome {
            RouteSelectOutcome::Exhausted => {
                let reason = match adjudicate_error(ErrorSourceFacts {
                    kind: ErrorSourceKind::UpstreamHttp,
                    status: None,
                    has_remaining_candidate: false,
                    provider_id: None,
                }) {
                    Ok(ErrorSettlementOutcome::TerminalAbort(term)) => {
                        format!("{}: {}", term.code(), term.message())
                    }
                    Ok(ErrorSettlementOutcome::RecoverNextProvider { reason_code, .. }) => {
                        reason_code.to_owned()
                    }
                    Err(err) => err,
                };
                return abort_outcome(exec_state, reason);
            }
            RouteSelectOutcome::Selected(dispatch) => dispatch,
        };

        exec_state = match step_exec(exec_state, RequestExecutionEvent::Dispatch) {
            Ok(next) => next,
            Err(reason) => return DriverOutcome::TransportAbort { reason },
        };

        let provider_id = dispatch.provider_id.clone();
        let has_remaining = has_remaining_after(&candidates, &excluded_providers, &provider_id);

        let Some(provider_cfg) = state.manifest.provider(&provider_id) else {
            let facts = ErrorSourceFacts {
                kind: ErrorSourceKind::TransportError,
                status: None,
                has_remaining_candidate: has_remaining,
                provider_id: Some(provider_id),
            };
            exec_state = match recover_or_abort(&state, exec_state, &mut excluded_providers, facts, None) {
                Ok(next) => next,
                Err(outcome) => return outcome,
            };
            continue;
        };

        let api_key = match resolve_provider_key(provider_cfg, &dispatch.key_alias) {
            Ok(key) => key,
            Err(err) => {
                let facts = ErrorSourceFacts {
                    kind: ErrorSourceKind::TransportError,
                    status: None,
                    has_remaining_candidate: has_remaining,
                    provider_id: Some(provider_id),
                };
                exec_state = match recover_or_abort(
                    &state,
                    exec_state,
                    &mut excluded_providers,
                    facts,
                    Some(&err),
                ) {
                    Ok(next) => next,
                    Err(outcome) => return outcome,
                };
                continue;
            }
        };

        let wire_req = ProviderWireRequest {
            base_url: provider_cfg.base_url().to_owned(),
            path: "/chat/completions".to_owned(),
            api_key,
            body: build_wire_body(&req_body, &dispatch.model),
            timeout_ms: DEFAULT_TIMEOUT_MS,
        };

        let error_facts = match execute_attempt(dispatch.auth, wire_req).await {
            ProviderAttemptOutcome::BufferedSuccess { body, .. } => {
                let model = if requested_model.is_empty() {
                    dispatch.model.clone()
                } else {
                    requested_model.clone()
                };
                match v4_protocol_settle_response_circuit().run(
                    &DEFAULT_PROTOCOL_SETTLE_POLICY,
                    RawResponseInput {
                        body_json: body,
                        want_stream,
                        model,
                    },
                ) {
                    Ok(DeliverySettlementOutcome::Json(json_body)) => {
                        let _ = step_exec(exec_state, RequestExecutionEvent::Commit)
                            .and_then(|s| step_exec(s, RequestExecutionEvent::Finish));
                        return DriverOutcome::Json {
                            status: 200,
                            body: json_body,
                        };
                    }
                    Ok(DeliverySettlementOutcome::Sse(frames)) => {
                        let _ = step_exec(exec_state, RequestExecutionEvent::Commit)
                            .and_then(|s| step_exec(s, RequestExecutionEvent::Finish));
                        return DriverOutcome::Sse(frames);
                    }
                    Ok(DeliverySettlementOutcome::Empty502 { .. }) => ErrorSourceFacts {
                        kind: ErrorSourceKind::EmptyResponse502,
                        status: Some(502),
                        has_remaining_candidate: has_remaining,
                        provider_id: Some(provider_id),
                    },
                    Err(err) => return abort_outcome(exec_state, err.to_owned()),
                }
            }
            ProviderAttemptOutcome::UpstreamHttpError { status, .. } => ErrorSourceFacts {
                kind: ErrorSourceKind::UpstreamHttp,
                status: Some(status),
                has_remaining_candidate: has_remaining,
                provider_id: Some(provider_id),
            },
            ProviderAttemptOutcome::TransportError { .. } => ErrorSourceFacts {
                kind: ErrorSourceKind::TransportError,
                status: None,
                has_remaining_candidate: has_remaining,
                provider_id: Some(provider_id),
            },
        };

        exec_state = match recover_or_abort(
            &state,
            exec_state,
            &mut excluded_providers,
            error_facts,
            None,
        ) {
            Ok(next) => next,
            Err(outcome) => return outcome,
        };
    }

    abort_outcome(exec_state, "ERR_MAX_ATTEMPTS_EXCEEDED".to_owned())
}
