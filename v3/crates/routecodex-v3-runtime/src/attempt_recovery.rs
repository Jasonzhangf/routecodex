//! Candidate-local wire replay. Error/Target settle only the returned failure.
use crate::{
    execution_control::V3RequestExecutionControl,
    provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth,
};
use bytes::Bytes;
use provider_compat_core::{recognize_unsupported_parameter, CompatPath, LearnedCompatDenylist};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_debug::{AttemptTraceRecord, CompatPatchSummary, FlightRecordTrigger};
use routecodex_v3_error::{V3AttemptRecoveryAction, V3ProviderFailureSessionScope};
use routecodex_v3_provider_responses::*;
use routecodex_v3_target::V3TargetCandidate;
use serde_json::Value;
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

tokio::task_local! {
    static SNAPSHOT_CAPTURE: (bool, bool);
}

pub(crate) async fn scope_snapshot_capture<F: std::future::Future>(
    request: bool,
    response: bool,
    future: F,
) -> F::Output {
    SNAPSHOT_CAPTURE.scope((request, response), future).await
}

pub(crate) fn capture_snapshot_stage(manifest: &V3Config05ManifestPublished, stage: &str) -> bool {
    SNAPSHOT_CAPTURE
        .try_with(|capture| {
            if stage == "provider-request" {
                capture.0
            } else {
                capture.1
            }
        })
        .unwrap_or_else(|_| {
            manifest.debug.snapshots
                && routecodex_v3_debug::should_capture_v3_snapshot_stage(
                    manifest.debug.snapshot_stages.as_deref(),
                    stage,
                )
        })
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AttemptRecoveryBudgetState {
    #[default]
    RecoveryBudgetFresh,
    RecoveryBudgetCompatUsed,
    RecoveryBudgetOAuthUsed,
    RecoveryBudgetExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttemptRecoveryBudgetOp {
    UseCompatReplay,
    UseOAuthReplay,
}

#[derive(Debug, Clone, Copy)]
struct AttemptRecoveryBudgetTransition {
    from: AttemptRecoveryBudgetState,
    op: AttemptRecoveryBudgetOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: AttemptRecoveryBudgetState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=AttemptRecoveryBudget module=runtime initial=RecoveryBudgetFresh terminal=RecoveryBudgetExhausted
const ATTEMPT_RECOVERY_BUDGET_TRANSITIONS: &[AttemptRecoveryBudgetTransition] = &[
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetFresh,
        op: AttemptRecoveryBudgetOp::UseCompatReplay,
        guard: "fresh_or_oauth_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed,
        emit: "attempt_recovery.compat_used",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetOAuthUsed,
        op: AttemptRecoveryBudgetOp::UseCompatReplay,
        guard: "fresh_or_oauth_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetExhausted,
        emit: "attempt_recovery.exhausted",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetFresh,
        op: AttemptRecoveryBudgetOp::UseOAuthReplay,
        guard: "fresh_or_compat_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetOAuthUsed,
        emit: "attempt_recovery.oauth_used",
    },
    AttemptRecoveryBudgetTransition {
        from: AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed,
        op: AttemptRecoveryBudgetOp::UseOAuthReplay,
        guard: "fresh_or_compat_used",
        to: AttemptRecoveryBudgetState::RecoveryBudgetExhausted,
        emit: "attempt_recovery.exhausted",
    },
];

fn attempt_recovery_budget_deny_reason(
    state: AttemptRecoveryBudgetState,
    op: AttemptRecoveryBudgetOp,
) -> String {
    if state == AttemptRecoveryBudgetState::RecoveryBudgetExhausted {
        return "attempt recovery replay budget exhausted".to_string();
    }
    match op {
        AttemptRecoveryBudgetOp::UseCompatReplay => {
            "compat replay already used in this episode".to_string()
        }
        AttemptRecoveryBudgetOp::UseOAuthReplay => {
            "oauth replay already used in this episode".to_string()
        }
    }
}

fn evaluate_attempt_recovery_budget_transition(
    state: AttemptRecoveryBudgetState,
    op: AttemptRecoveryBudgetOp,
) -> Result<AttemptRecoveryBudgetState, String> {
    routecodex_v3_config::table_fsm::decide_one(
        ATTEMPT_RECOVERY_BUDGET_TRANSITIONS,
        |row| row.from == state && row.op == op,
        |row| *row,
    )
    .map(|row| row.to)
    .map_err(|_| attempt_recovery_budget_deny_reason(state, op))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttemptRecoveryStatusClass {
    UnsupportedParameterCandidate,
    Unauthorized,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttemptRecoveryDecisionOp {
    None,
    StripUnsupportedOptionalParameter,
    RefreshOAuth,
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
struct AttemptRecoveryActionRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    complete: Option<bool>,
    status_class: Option<AttemptRecoveryStatusClass>,
    has_unsupported_path: Option<bool>,
    oauth: Option<bool>,
    budget_op: Option<AttemptRecoveryBudgetOp>,
    decision_op: AttemptRecoveryDecisionOp,
}

// @table:decisions object=AttemptRecoveryAction module=failure-policy
const ATTEMPT_RECOVERY_ACTION_RULES: &[AttemptRecoveryActionRule] = &[
    AttemptRecoveryActionRule {
        state: "Incomplete",
        fact: "incomplete_response",
        op: "None",
        complete: Some(false),
        status_class: None,
        has_unsupported_path: None,
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_400_or_422_unsupported_param",
        op: "StripUnsupportedOptionalParameter",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
        has_unsupported_path: Some(true),
        oauth: None,
        budget_op: Some(AttemptRecoveryBudgetOp::UseCompatReplay),
        decision_op: AttemptRecoveryDecisionOp::StripUnsupportedOptionalParameter,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_400_or_422_no_unsupported_param",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
        has_unsupported_path: Some(false),
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_401_oauth",
        op: "RefreshOAuth",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Unauthorized),
        has_unsupported_path: None,
        oauth: Some(true),
        budget_op: Some(AttemptRecoveryBudgetOp::UseOAuthReplay),
        decision_op: AttemptRecoveryDecisionOp::RefreshOAuth,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "http_401_non_oauth",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Unauthorized),
        has_unsupported_path: None,
        oauth: Some(false),
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
    AttemptRecoveryActionRule {
        state: "Complete",
        fact: "other_status",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Other),
        has_unsupported_path: None,
        oauth: None,
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    },
];

#[derive(Default)]
pub(crate) struct Episode {
    budget: AttemptRecoveryBudgetState,
}
// @table:decisions object=AttemptRecoveryStatusClass module=attempt-recovery
#[rustfmt::skip]
const ATTEMPT_RECOVERY_STATUS_CLASS_TABLE: &[(u16, AttemptRecoveryStatusClass)] = &[
    (400, AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
    (422, AttemptRecoveryStatusClass::UnsupportedParameterCandidate),
    (401, AttemptRecoveryStatusClass::Unauthorized),
];

fn attempt_recovery_status_class(status: u16) -> AttemptRecoveryStatusClass {
    routecodex_v3_config::table_fsm::select(ATTEMPT_RECOVERY_STATUS_CLASS_TABLE, |row| {
        row.0 == status
    })
    .map_or(AttemptRecoveryStatusClass::Other, |row| row.1)
}

impl Episode {
    fn try_consume(&mut self, op: AttemptRecoveryBudgetOp) -> bool {
        match evaluate_attempt_recovery_budget_transition(self.budget, op) {
            Ok(next) => {
                self.budget = next;
                true
            }
            Err(_) => false,
        }
    }

    fn action_with_rules(
        &mut self,
        rules: &[AttemptRecoveryActionRule],
        status: u16,
        complete: bool,
        body: &[u8],
        payload: &Value,
        oauth: bool,
    ) -> Result<V3AttemptRecoveryAction, routecodex_v3_config::table_fsm::DecisionError> {
        let status_class = attempt_recovery_status_class(status);
        let unsupported_path = (complete
            && status_class == AttemptRecoveryStatusClass::UnsupportedParameterCandidate)
            .then(|| {
                serde_json::from_slice(body)
                    .ok()
                    .and_then(|body| recognize_unsupported_parameter(status, &body, payload))
            })
            .flatten();
        let has_unsupported_path = unsupported_path.is_some();
        let rule = routecodex_v3_config::table_fsm::decide_one(
            rules,
            |row| {
                row.complete.is_none_or(|required| required == complete)
                    && row
                        .status_class
                        .is_none_or(|required| required == status_class)
                    && row
                        .has_unsupported_path
                        .is_none_or(|required| required == has_unsupported_path)
                    && row.oauth.is_none_or(|required| required == oauth)
            },
            |row| *row,
        )?;
        if let Some(op) = rule.budget_op {
            if !self.try_consume(op) {
                return Ok(V3AttemptRecoveryAction::None);
            }
        }
        Ok(match rule.decision_op {
            AttemptRecoveryDecisionOp::None => V3AttemptRecoveryAction::None,
            AttemptRecoveryDecisionOp::StripUnsupportedOptionalParameter => {
                match unsupported_path {
                    Some(path) => V3AttemptRecoveryAction::StripUnsupportedOptionalParameter {
                        path: path.as_str().into(),
                    },
                    None => V3AttemptRecoveryAction::None,
                }
            }
            AttemptRecoveryDecisionOp::RefreshOAuth => V3AttemptRecoveryAction::RefreshOAuth,
        })
    }

    fn action(
        &mut self,
        status: u16,
        complete: bool,
        body: &[u8],
        payload: &Value,
        oauth: bool,
    ) -> V3AttemptRecoveryAction {
        self.action_with_rules(
            ATTEMPT_RECOVERY_ACTION_RULES,
            status,
            complete,
            body,
            payload,
            oauth,
        )
        .expect("attempt recovery action decision table must resolve uniquely")
    }
}

struct ReplayTemplate {
    request_id: String,
    provider_id: String,
    url: String,
    body: Option<Value>,
    shared_json_body: Option<Bytes>,
    headers: Vec<V3ProviderRequestHeader>,
    profile: Option<String>,
    intent: V3ResponsesStreamIntent,
    auth: V3ProviderAuthHandle,
    timeout: Duration,
    acquire_ms: u64,
    first_frame_ms: Option<u64>,
    handoff: Option<V3ProviderTransportHandoffScope>,
    gemini_auth: Option<routecodex_v3_config::V3ProviderAuthType>,
}
impl ReplayTemplate {
    fn body_materialization_error(&self, error: impl std::fmt::Display) -> V3ProviderError {
        V3ProviderError::Transport {
            request_id: self.request_id.clone(),
            provider_id: self.provider_id.clone(),
            reason: format!("replay request body decode failed: {error}"),
        }
    }

    fn body_mut(&mut self) -> Result<&mut Value, V3ProviderError> {
        if self.body.is_none() {
            let bytes =
                self.shared_json_body
                    .clone()
                    .ok_or_else(|| V3ProviderError::Transport {
                        request_id: self.request_id.clone(),
                        provider_id: self.provider_id.clone(),
                        reason: "replay request body is missing".to_owned(),
                    })?;
            let parsed = serde_json::from_slice::<Value>(&bytes)
                .map_err(|error| self.body_materialization_error(error))?;
            self.body = Some(parsed);
        }
        Ok(self.body.as_mut().expect("replay body materialized above"))
    }

    fn build(&self) -> Result<V3Transport13ResponsesRequest, V3ProviderError> {
        let body = match &self.body {
            Some(body) => body.clone(),
            None => {
                let bytes =
                    self.shared_json_body
                        .as_ref()
                        .ok_or_else(|| V3ProviderError::Transport {
                            request_id: self.request_id.clone(),
                            provider_id: self.provider_id.clone(),
                            reason: "replay request body is missing".to_owned(),
                        })?;
                serde_json::from_slice::<Value>(bytes)
                    .map_err(|error| self.body_materialization_error(error))?
            }
        };
        let mut request =
            build_v3_transport_13_responses_http_request_from_parts_with_timeout_and_concurrency(
                &self.request_id,
                &self.provider_id,
                &self.url,
                self.auth.clone(),
                self.intent,
                body,
                self.headers.clone(),
                Some(self.timeout),
                self.acquire_ms,
                self.first_frame_ms,
            )?
            .with_compatibility_profile(self.profile.clone());
        if let Some(kind) = &self.gemini_auth {
            request = request.with_gemini_auth_kind(kind);
        }
        if let Some(scope) = &self.handoff {
            request = request
                .with_handoff_scope(scope.clone())
                .map_err(|reason| V3ProviderError::Transport {
                    request_id: self.request_id.clone(),
                    provider_id: self.provider_id.clone(),
                    reason,
                })?;
        }
        Ok(request)
    }
}

fn trigger(control: &V3RequestExecutionControl, value: FlightRecordTrigger) {
    if let Some(capture) = control
        .flight_record
        .lock()
        .expect("flight record custody")
        .as_mut()
    {
        capture.trigger(value);
    }
}

/// Runs before business frames can commit. Replays never enter routing, health,
/// active-key settlement, history normalization or tool execution.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn send_with_recovery<T: ResponsesTransport + ?Sized>(
    transport: &T,
    request: V3Transport13ResponsesRequest,
    manifest: &V3Config05ManifestPublished,
    selected: &V3TargetCandidate,
    health: &V3ProviderFailureRuntimeHealth,
    scope: &V3ProviderFailureSessionScope,
    control: &V3RequestExecutionControl,
) -> Result<V3ProviderResp14Raw, V3ProviderError> {
    if transport.is_offline() {
        return transport.send(request).await;
    }
    // WebSocket data is already encoded in an opaque Provider envelope. HTTP
    // rejections are the only recovery input; preserve the native WS transport.
    if request.transport_kind() != V3ProviderTransportKind::Http {
        control
            .wire_dispatch_ordinal
            .fetch_add(1, Ordering::Relaxed);
        return transport.send(request).await;
    }
    let target =
        crate::provider_target::provider_target(manifest, selected, None).map_err(|reason| {
            V3ProviderError::Transport {
                request_id: request.request_id().into(),
                provider_id: selected.provider_id.clone(),
                reason,
            }
        })?;
    let listener = format!(
        "{}:{:?}",
        scope.server_id(),
        scope
            .transport_handoff_scope()
            .map(|(_, port, generation)| (port, generation))
    );
    let learned = health
        .learned_compat
        .lock()
        .expect("learned compat custody")
        .entry(listener)
        .or_insert_with(|| Arc::new(LearnedCompatDenylist::default()))
        .clone();
    let shared_json_body = request.shared_json_body();
    let mut template = ReplayTemplate {
        request_id: request.request_id().into(),
        provider_id: request.provider_id().into(),
        url: request.url().into(),
        body: shared_json_body.is_none().then(|| request.body().clone()),
        shared_json_body,
        headers: request
            .provider_headers()
            .iter()
            .filter(|h| !h.name().eq_ignore_ascii_case("x-routecodex-debug"))
            .cloned()
            .collect(),
        profile: request.compatibility_profile().map(str::to_owned),
        intent: request.stream_intent(),
        auth: target.auth,
        timeout: Duration::from_millis(selected.request_timeout_ms),
        acquire_ms: selected.concurrency_acquire_timeout_ms,
        first_frame_ms: request.sse_first_frame_timeout_ms(),
        handoff: scope
            .transport_handoff_scope()
            .map(
                |(pipeline, port, generation)| V3ProviderTransportHandoffScope {
                    pipeline_id: pipeline.into(),
                    server_id: scope.server_id().into(),
                    port,
                    session_scope: format!(
                        "{}:{}:{}",
                        scope.server_id(),
                        scope.routing_group(),
                        scope.session_id()
                    ),
                    runtime_generation: generation,
                },
            ),
        gemini_auth: (selected.provider_type == "gemini").then(|| {
            manifest.providers[&selected.provider_id]
                .auth
                .auth_type
                .clone()
        }),
    };
    let debug_header = request
        .provider_headers()
        .iter()
        .any(|h| h.name().eq_ignore_ascii_case("x-routecodex-debug"));
    if request
        .provider_headers()
        .iter()
        .any(|h| h.name().eq_ignore_ascii_case("x-routecodex-debug") && h.value() == "1")
    {
        trigger(control, FlightRecordTrigger::ExplicitDebug);
    }
    let patched = if learned.has_entry(&selected.provider_id, &selected.model_id) {
        let body = template.body_mut()?;
        learned.apply(&selected.provider_id, &selected.model_id, body)
    } else {
        0
    };
    let mut request = if patched > 0 || debug_header {
        template.build()?
    } else {
        request
    };
    let mut auth = if selected.oauth_declaration.is_some() {
        Some(request.resolve_auth(Some(template.timeout)).await?)
    } else {
        None
    };
    let mut replaying = false;
    loop {
        if replaying {
            control
                .attempt_budget()
                .admit_transport_attempt()
                .map_err(|error| V3ProviderError::Transport {
                    request_id: template.request_id.clone(),
                    provider_id: template.provider_id.clone(),
                    reason: error.to_string(),
                })?;
        }
        if let Some(auth) = &auth {
            request = request.with_resolved_auth(auth.clone());
        }
        let ordinal = control
            .wire_dispatch_ordinal
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let request_bytes = control
            .flight_record
            .lock()
            .expect("flight record custody")
            .as_ref()
            .map(|_| {
                Arc::new(request.shared_json_body().unwrap_or_else(|| {
                    Bytes::from(serde_json::to_vec(request.body()).expect("JSON wire encoding"))
                }))
            });
        let result = transport.send(request).await;
        let status = match &result {
            Ok(raw) => Some(raw.status()),
            Err(V3ProviderError::HttpStatus { response }) => Some(response.status),
            _ => None,
        };
        let mut trace = AttemptTraceRecord {
            ordinal,
            provider: selected.provider_id.clone(),
            model: selected.model_id.clone(),
            interface: selected.interface_id.clone(),
            key_alias: selected.auth_alias.clone(),
            upstream_status: status,
            provider_request: request_bytes,
            ..Default::default()
        };
        if let Err(V3ProviderError::HttpStatus { response }) = &result {
            trace
                .provider_response
                .push(Arc::new(Bytes::copy_from_slice(&response.body)));
            trace.response_headers = response
                .headers
                .iter()
                .filter_map(|h| {
                    String::from_utf8(h.value.clone())
                        .ok()
                        .map(|v| (h.name.clone(), v))
                })
                .collect();
        }
        if status.is_some_and(|s| !(200..300).contains(&s)) {
            trigger(control, FlightRecordTrigger::ProviderHttpError);
        }
        let action = match &result {
            Err(V3ProviderError::HttpStatus { response }) => {
                let body = template.body_mut()?;
                control
                    .recovery_episodes
                    .lock()
                    .expect("candidate recovery custody")
                    .entry((
                        selected.provider_id.clone(),
                        selected.interface_id.clone(),
                        selected.model_id.clone(),
                        selected.auth_alias.clone(),
                    ))
                    .or_default()
                    .action(
                        response.status,
                        response.body_read_failure.is_none(),
                        &response.body,
                        body,
                        auth.as_ref().is_some_and(|a| a.is_oauth),
                    )
            }
            _ => V3AttemptRecoveryAction::None,
        };
        let replay = match action {
            V3AttemptRecoveryAction::StripUnsupportedOptionalParameter { path } => {
                trigger(control, FlightRecordTrigger::CompatSelfHeal);
                let path = CompatPath::new(path).expect("recognized path");
                let recorded = {
                    let body = template.body_mut()?;
                    learned.learn(&selected.provider_id, &selected.model_id, &path, body)
                        && path.remove(body)
                };
                if recorded {
                    trace.compat_patches.push(CompatPatchSummary {
                        path: path.as_str().into(),
                        action: "remove".into(),
                    });
                    Some(template.build())
                } else {
                    None
                }
            }
            V3AttemptRecoveryAction::RefreshOAuth => {
                let refresh_request = template.build()?;
                match refresh_request
                    .refresh_oauth_after_unauthorized(
                        401,
                        auth.as_ref().expect("OAuth generation"),
                        Some(template.timeout),
                    )
                    .await
                {
                    Ok(Some(refreshed)) => {
                        auth = Some(refreshed);
                        trace.refresh_replay_outcome = Some("refreshed".into());
                        Some(Ok(refresh_request))
                    }
                    Ok(None) => {
                        trace.refresh_replay_outcome = Some("not_eligible".into());
                        None
                    }
                    Err(error) => {
                        trace.refresh_replay_outcome = Some("refresh_failed".into());
                        trace
                            .routing_transitions
                            .push(format!("oauth_refresh_failed:{error}"));
                        // Refresh diagnostics must not replace the genuine HTTP
                        // witness or change Error's provider-health classification.
                        None
                    }
                }
            }
            V3AttemptRecoveryAction::None => None,
        };
        if result
            .as_ref()
            .err()
            .is_some_and(|e| !matches!(e, V3ProviderError::HttpStatus { .. }))
        {
            trigger(control, FlightRecordTrigger::AbnormalStreamTermination);
        }
        if let Some(capture) = control
            .flight_record
            .lock()
            .expect("flight record custody")
            .as_mut()
        {
            capture.record_attempt(trace);
        }
        match replay {
            Some(next) => {
                request = next?;
                replaying = true;
            }
            None => return result.map(|raw| retain_response(raw, control, ordinal)),
        }
    }
}

/// Retain shared handles into the existing Provider stream, including chunks
/// preceding a late failure. No second byte accumulator is created.
fn retain_response(
    raw: V3ProviderResp14Raw,
    control: &V3RequestExecutionControl,
    ordinal: u32,
) -> V3ProviderResp14Raw {
    use futures_util::StreamExt;
    if control
        .flight_record
        .lock()
        .expect("flight record custody")
        .is_none()
    {
        return raw;
    }
    let request_id = raw.request_id().to_owned();
    let provider_id = raw.provider_id().to_owned();
    let status = raw.status();
    let headers = raw.headers().to_vec();
    let profile = raw.compatibility_profile().map(str::to_owned);
    let timeout = raw.sse_first_frame_timeout_ms();
    let elapsed = raw.sse_first_frame_elapsed_ms();
    match raw.into_body() {
        V3ProviderResponseBody::Json(body) => {
            if let Some(capture) = control
                .flight_record
                .lock()
                .expect("flight record custody")
                .as_mut()
            {
                if let Some(attempt) = capture.attempts.iter_mut().find(|a| a.ordinal == ordinal) {
                    attempt.provider_response.push(Arc::new(body.clone()));
                }
            }
            V3ProviderResp14Raw::from_json(request_id, provider_id, status, headers, body)
                .with_compatibility_profile(profile)
                .with_sse_first_frame_timeout_ms(timeout)
                .with_sse_first_frame_elapsed_ms(elapsed)
        }
        V3ProviderResponseBody::Sse(stream) => {
            let capture = control.flight_record.clone();
            let retained = stream.inspect(move |item| {
                if let Some(capture) = capture.lock().expect("flight record custody").as_mut() {
                    match item {
                        Ok(bytes) => {
                            if let Some(attempt) =
                                capture.attempts.iter_mut().find(|a| a.ordinal == ordinal)
                            {
                                attempt.response_format =
                                    routecodex_v3_debug::FlightRecordResponseFormat::Sse;
                                attempt.provider_response.push(Arc::new(bytes.clone()));
                            }
                        }
                        Err(_) => capture.trigger(FlightRecordTrigger::AbnormalStreamTermination),
                    }
                }
            });
            V3ProviderResp14Raw::from_sse(
                request_id,
                provider_id,
                status,
                headers,
                Box::pin(retained),
            )
            .with_compatibility_profile(profile)
            .with_sse_first_frame_timeout_ms(timeout)
            .with_sse_first_frame_elapsed_ms(elapsed)
        }
    }
}

#[cfg(test)]
mod tests;

/// Encode the owned wire once; diagnostic JSON is assembled only on demand.
/// This never clones a business Value for an ordinary successful response.
#[derive(Clone)]
pub(crate) struct ProviderRequestEvidence {
    body: Bytes,
    provider: String,
    url: String,
    headers: Vec<V3ProviderRequestHeader>,
    intent: V3ResponsesStreamIntent,
}
impl ProviderRequestEvidence {
    pub(crate) fn retain(request: &mut V3Transport13ResponsesRequest) -> Self {
        let body = match request.shared_json_body() {
            Some(bytes) => bytes,
            None => {
                let bytes =
                    Bytes::from(serde_json::to_vec(request.body()).expect("JSON wire encoding"));
                request.attach_shared_json_body(bytes.clone());
                bytes
            }
        };
        Self {
            body,
            provider: request.provider_id().into(),
            url: request.url().into(),
            headers: request
                .provider_headers()
                .iter()
                .filter(|h| !h.name().eq_ignore_ascii_case("x-routecodex-debug"))
                .cloned()
                .collect(),
            intent: request.stream_intent(),
        }
    }
    pub(crate) fn value(&self) -> Value {
        let mut headers = serde_json::Map::new();
        headers.insert("content-type".into(), "application/json".into());
        headers.insert(
            "accept".into(),
            if self.intent == V3ResponsesStreamIntent::Sse {
                "text/event-stream"
            } else {
                "application/json"
            }
            .into(),
        );
        for header in &self.headers {
            headers.insert(header.name().into(), header.value().into());
        }
        serde_json::json!({"method":"POST", "providerId":self.provider, "url":self.url,
            "headers":headers, "body":serde_json::from_slice::<Value>(&self.body).expect("retained JSON wire"),
            "streamIntent":if self.intent == V3ResponsesStreamIntent::Sse {"sse"} else {"json"}})
    }
}

pub(crate) fn diagnostics_triggered(control: &V3RequestExecutionControl) -> bool {
    control
        .flight_record
        .lock()
        .expect("flight record custody")
        .as_ref()
        .is_some_and(|capture| !capture.triggers.is_empty())
}
