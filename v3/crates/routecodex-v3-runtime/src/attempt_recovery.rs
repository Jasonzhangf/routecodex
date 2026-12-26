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

#[path = "attempt_recovery/chip.rs"]
mod chip;

use chip::{
    attempt_recovery_status_class, v3_runtime_attempt_recovery_policy_circuit,
    AttemptRecoveryBudgetState, AttemptRecoveryDecisionOp, AttemptRecoveryStatusClass,
    V3AttemptRecoveryHotInput, DEFAULT_ATTEMPT_RECOVERY_COLD_POLICY,
};
use pipeline_runtime::ontology::CompositeChip;

#[derive(Default)]
pub(crate) struct Episode {
    budget: AttemptRecoveryBudgetState,
}

impl Episode {
    fn action(
        &mut self,
        status: u16,
        complete: bool,
        body: &[u8],
        payload: &Value,
        oauth: bool,
    ) -> V3AttemptRecoveryAction {
        let status_class = attempt_recovery_status_class(status);
        let unsupported_path = (complete
            && status_class == AttemptRecoveryStatusClass::UnsupportedParameterCandidate)
            .then(|| {
                serde_json::from_slice(body)
                    .ok()
                    .and_then(|body| recognize_unsupported_parameter(status, &body, payload))
            })
            .flatten();
        let plan = v3_runtime_attempt_recovery_policy_circuit()
            .run(
                &DEFAULT_ATTEMPT_RECOVERY_COLD_POLICY,
                V3AttemptRecoveryHotInput {
                    budget: self.budget,
                    complete,
                    status_class,
                    has_unsupported_path: unsupported_path.is_some(),
                    oauth,
                },
            )
            .expect("attempt recovery policy circuit must resolve uniquely");
        self.budget = plan.next_budget;
        match (plan.decision_op, unsupported_path) {
            (AttemptRecoveryDecisionOp::StripUnsupportedOptionalParameter, Some(path)) => {
                V3AttemptRecoveryAction::StripUnsupportedOptionalParameter {
                    path: path.as_str().into(),
                }
            }
            (AttemptRecoveryDecisionOp::RefreshOAuth, _) => V3AttemptRecoveryAction::RefreshOAuth,
            _ => V3AttemptRecoveryAction::None,
        }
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
