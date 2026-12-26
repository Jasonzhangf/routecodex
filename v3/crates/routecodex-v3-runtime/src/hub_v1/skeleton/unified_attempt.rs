//! Request-local attempt state shared by Direct and Relay. Target and Error
//! remain the policy owners; protocol stages remain in their existing callers.
use std::collections::BTreeSet;
use std::marker::PhantomData;

use routecodex_v3_error::V3ProviderFailureSessionScope;
#[cfg(test)]
use routecodex_v3_provider_responses::V3ProviderAvailabilityReader;
use routecodex_v3_target::V3Target10ConcreteProviderSelected;

use crate::nodes::{V3AttemptSuccessReceipt, V3RequestExecutionControl};
use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;

pub(crate) trait V3WireDialect {
    fn candidate_key(selected: &V3Target10ConcreteProviderSelected) -> String;

    #[cfg(test)]
    fn candidate_is_busy(key: &str, busy_candidates: &BTreeSet<String>) -> bool {
        busy_candidates.contains(key)
    }

    #[cfg(test)]
    fn candidate_is_in_cooldown_pool(
        selected: &V3Target10ConcreteProviderSelected,
        health: &V3ProviderFailureRuntimeHealth,
        now_ms: u64,
    ) -> bool {
        !health
            .availability_for_interface(
                &selected.candidate.provider_id,
                &selected.candidate.interface_id,
                Some(&selected.candidate.auth_alias),
                Some(&selected.candidate.model_id),
                now_ms,
            )
            .available
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AttemptCandidateFacts {
    pub(crate) key: String,
    pub(crate) busy: bool,
    pub(crate) in_cooldown_pool: bool,
}

/// Both execution modes already use the same concrete Target identity.
pub(crate) struct V3SelectedWireDialect;

impl V3WireDialect for V3SelectedWireDialect {
    fn candidate_key(selected: &V3Target10ConcreteProviderSelected) -> String {
        crate::provider_failure_runtime_policy::v3_relay_provider_candidate_key(&selected.candidate)
    }
}

pub(crate) struct V3UnifiedAttemptSkeleton<D: V3WireDialect> {
    pub(crate) busy_candidates: BTreeSet<String>,
    dialect: PhantomData<D>,
}

impl<D: V3WireDialect> V3UnifiedAttemptSkeleton<D> {
    pub(crate) fn new(busy_candidates: BTreeSet<String>) -> Self {
        Self {
            busy_candidates,
            dialect: PhantomData,
        }
    }

    pub(crate) fn clear_busy_candidates(&mut self) {
        self.busy_candidates.clear();
    }

    #[cfg(test)]
    pub(crate) fn candidate_facts(
        &self,
        selected: &V3Target10ConcreteProviderSelected,
        health: &V3ProviderFailureRuntimeHealth,
        now_ms: u64,
    ) -> V3AttemptCandidateFacts {
        let key = D::candidate_key(selected);
        V3AttemptCandidateFacts {
            busy: D::candidate_is_busy(&key, &self.busy_candidates),
            in_cooldown_pool: D::candidate_is_in_cooldown_pool(selected, health, now_ms),
            key,
        }
    }

    /// Caller must first finish governance and seal the complete business result.
    pub(crate) fn settle_success(
        &mut self,
        receipt: &V3AttemptSuccessReceipt,
        health: &V3ProviderFailureRuntimeHealth,
        control: &V3RequestExecutionControl,
        scope: &V3ProviderFailureSessionScope,
        selected: &V3Target10ConcreteProviderSelected,
        now_ms: u64,
    ) -> Result<(), String> {
        health.record_provider_success_with_business_recovery(
            control,
            receipt,
            scope,
            &selected.candidate.provider_id,
            &selected.candidate.interface_id,
            Some(&selected.candidate.auth_alias),
            Some(&selected.candidate.model_id),
            now_ms,
        )?;
        self.busy_candidates.remove(&D::candidate_key(selected));
        Ok(())
    }

    /// Shared Direct + Relay full attempt success settlement:
    /// health recovery (when enabled), active-key episode success,
    /// route affinity recording, and non-fatal route-policy commit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_attempt_success_full(
        &mut self,
        receipt: &V3AttemptSuccessReceipt,
        health: &V3ProviderFailureRuntimeHealth,
        control: &V3RequestExecutionControl,
        scope: &V3ProviderFailureSessionScope,
        selected: &V3Target10ConcreteProviderSelected,
        active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
        active_episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
        route_policy_pending: Option<&crate::route_policy::V3RoutePolicyPendingGuard>,
        request_id: &str,
        timing_stage: &str,
        now_ms: u64,
        record_health: bool,
        record_affinity: bool,
    ) -> Result<(), (&'static str, String)> {
        if record_health {
            self.settle_success(receipt, health, control, scope, selected, now_ms)
                .map_err(|error| ("V3ProviderHealthStateMutated", error))?;
        }
        if let (Some(state), Some(episode)) = (active_keys, active_episode) {
            state
                .accepted_success(episode)
                .map_err(|error| ("V3ActiveKeyAcceptedSuccess", error.to_string()))?;
        }
        if record_affinity {
            crate::provider_failure_runtime_policy::record_v3_route_affinity_success(
                active_keys,
                scope,
                selected,
                now_ms,
            );
        }
        if selected.candidate.is_local && selected.candidate.concurrency_wait_until_slot {
            let key = format!(
                "{}:{}",
                selected.candidate.provider_id, selected.candidate.auth_alias
            );
            routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared(
            )
            .record_local_success(&key);
        }
        commit_route_policy_pending_nonfatal(route_policy_pending, request_id, timing_stage);
        Ok(())
    }

    /// Shared Direct + Relay pre-send & transport dispatch stage.
    ///
    /// Owns compact-block skip, `prepare_selected_dispatch`, external timing,
    /// account rotation bind/observe, and `send_with_recovery` with timeout.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn prepare_and_dispatch_provider_attempt<T>(
        &mut self,
        transport: &T,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        request_id: &str,
        timing_stage: &str,
        timeout_reason: &str,
        selected: &V3Target10ConcreteProviderSelected,
        expanded: Option<&routecodex_v3_target::V3Target09CandidateSetExpanded>,
        active_keys: Option<&std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
        active_episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
        request_execution_control: &V3RequestExecutionControl,
        provider_health: &V3ProviderFailureRuntimeHealth,
        failure_session_scope: &V3ProviderFailureSessionScope,
        runtime_timing: &crate::runtime_timing::V3RuntimeTimingState,
        now_ms: u64,
        _check_compact_block: bool,
        attempt_timeout: std::time::Duration,
        transport_request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
    ) -> Result<V3SharedDispatchOutcome, String>
    where
        T: routecodex_v3_provider_responses::ResponsesTransport + ?Sized,
    {
        if !crate::provider_failure_runtime_policy::prepare_selected_dispatch(
            selected,
            expanded,
            active_keys.map(std::sync::Arc::as_ref),
            active_episode,
            request_execution_control,
            provider_health,
            failure_session_scope,
            now_ms,
            transport.is_offline(),
        )? {
            request_execution_control.release_reserved_in_flight();
            return Ok(V3SharedDispatchOutcome::SkipCandidate);
        }
        runtime_timing.start_external_nonfatal(request_id, timing_stage);
        let attempt_deadline = tokio::time::Instant::now() + attempt_timeout;
        use crate::provider_failure_runtime_policy::account_rotation;
        let (mut transport_request, rotation_started) = account_rotation::bind_dispatch(
            transport_request,
            selected,
            active_keys,
            request_execution_control,
        );
        if let Some(guard) =
            request_execution_control.take_reserved_in_flight(&transport_request.provider_key())
        {
            transport_request.attach_in_flight_guard(guard);
        }
        let mut transport_result = tokio::time::timeout_at(
            attempt_deadline,
            crate::attempt_recovery::send_with_recovery(
                transport,
                transport_request,
                manifest,
                &selected.candidate,
                provider_health,
                failure_session_scope,
                request_execution_control,
            ),
        )
        .await
        .unwrap_or_else(|_elapsed| {
            Err(
                routecodex_v3_provider_responses::V3ProviderError::Transport {
                    request_id: request_id.to_string(),
                    provider_id: selected.candidate.provider_id.clone(),
                    reason: timeout_reason.to_string(),
                },
            )
        });
        if !account_rotation::observe_dispatch_result(
            &mut transport_result,
            selected,
            active_keys.map(std::sync::Arc::as_ref),
            request_execution_control,
            rotation_started.as_deref(),
        )? {
            runtime_timing.finish_external_nonfatal(request_id, timing_stage);
            return Ok(V3SharedDispatchOutcome::SkipCandidate);
        }
        let dispatched = account_rotation::dispatch_started(rotation_started.as_deref());
        Ok(V3SharedDispatchOutcome::Completed {
            result: transport_result,
            dispatched,
            attempt_deadline,
        })
    }
}

pub(crate) enum V3SharedDispatchOutcome {
    SkipCandidate,
    Completed {
        result: Result<
            routecodex_v3_provider_responses::V3ProviderResp14Raw,
            routecodex_v3_provider_responses::V3ProviderError,
        >,
        dispatched: bool,
        attempt_deadline: tokio::time::Instant,
    },
}

pub(crate) fn sync_active_episode(
    active_episode: &mut Option<routecodex_v3_target::V3ActiveKeyEpisode>,
    selected: &V3Target10ConcreteProviderSelected,
) {
    if active_episode.as_ref().map(|episode| &episode.selection)
        != selected.active_selection.as_ref()
    {
        *active_episode = selected
            .active_selection
            .clone()
            .map(routecodex_v3_target::V3ActiveKeyEpisode::new);
    }
}

pub(crate) fn commit_route_policy_pending_nonfatal(
    pending: Option<&crate::route_policy::V3RoutePolicyPendingGuard>,
    request_id: &str,
    stage: &str,
) {
    if let Some(pending) = pending {
        if let Err(error) = pending.commit::<String>() {
            eprintln!(
                "[route-policy] non-fatal commit warning req={request_id} stage={stage}: {error}"
            );
        }
    }
}

pub(crate) fn should_capture_provider_snapshot(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    control: &V3RequestExecutionControl,
    stage: &str,
) -> bool {
    crate::attempt_recovery::capture_snapshot_stage(manifest, stage)
        || crate::attempt_recovery::diagnostics_triggered(control)
}

pub(crate) fn capture_attempt_images(
    control: &V3RequestExecutionControl,
    body: &serde_json::Value,
    protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> Option<crate::image_history::V3AttemptImageReferences> {
    control
        .image_history
        .as_ref()
        .map(|history| history.capture_attempt(body, protocol))
}

pub(crate) fn record_attempt_images_success(
    control: &V3RequestExecutionControl,
    receipt: &V3AttemptSuccessReceipt,
    images: Option<crate::image_history::V3AttemptImageReferences>,
) {
    if let (Some(history), Some(images)) = (&control.image_history, images) {
        history.record_success(receipt, images);
    }
}

pub(crate) fn admit_dispatched_attempt(
    dispatched: bool,
    last_external_http: &mut Option<routecodex_v3_error::V3ExternalHttpWitness>,
    attempt_budget: &crate::nodes::V3AttemptBudget,
    fsm_driver: Option<&mut crate::operation_runner::V3RequestExecutionDriver>,
    cycle_prefix: &str,
) -> Result<usize, crate::nodes::V3AttemptStoreError> {
    if !dispatched {
        return Ok(attempt_budget.transport_attempts());
    }
    *last_external_http = None;
    let admitted = attempt_budget.admit_transport_attempt()?;
    if let Some(driver) = fsm_driver {
        driver
            .enter_attempt_cycle(format!("{cycle_prefix}-{admitted}"))
            .map_err(|error| {
                crate::nodes::V3AttemptStoreError::InvalidAttemptState(error.to_string())
            })?;
    }
    Ok(admitted)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn plan_next_candidate_attempt<D: V3WireDialect>(
    attempt_budget: &crate::nodes::V3AttemptBudget,
    request_body: serde_json::Value,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    source: &crate::operation_runner::plan_execution::V3PlanExecutionTargetSource,
    scope: &V3ProviderFailureSessionScope,
    health: &V3ProviderFailureRuntimeHealth,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
    attempt_skeleton: &mut V3UnifiedAttemptSkeleton<D>,
    request_execution_control: Option<V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    allow_exhaustion_rescue_probe: bool,
    preferred: Option<V3Target10ConcreteProviderSelected>,
    active_episode: Option<&routecodex_v3_target::V3ActiveKeyEpisode>,
    mode_policy: crate::operation_runner::plan_execution::V3PlanExecutionModePolicy,
    offline: bool,
) -> Result<
    (
        serde_json::Value,
        crate::operation_runner::plan_execution::V3PlanExecutionCompleted,
    ),
    crate::operation_runner::plan_execution::V3PlanExecutionStop,
> {
    let preferred_selection = preferred.map(|s| {
        crate::operation_runner::plan_execution::V3PreferredSelection::pending(s, active_episode)
    });
    let (planned_request, plan) =
        crate::operation_runner::plan_execution::await_v3_plan_execution_with_control_deadline(
            // The first plan of a request is bounded by the declared residence
            // budget. Successor selection after a failed attempt is not re-bounded
            // by that deadline: the typed Error chain already decided that the
            // declared successor stays eligible after expiry, and the successor
            // owns its own Provider transport and stream timeouts.
            (attempt_budget.transport_attempts() == 0)
                .then(|| attempt_budget.residence_deadline()),
            request_execution_control.as_ref(),
            crate::operation_runner::plan_execution::run_v3_plan_execution_operator_with_probes_active_keys(
                attempt_budget.clone(),
                request_body,
                manifest,
                source.clone(),
                scope,
                health,
                active_keys,
                &attempt_skeleton.busy_candidates,
                request_execution_control.clone(),
                now_ms,
                deterministic_sample,
                allow_exhaustion_rescue_probe,
                preferred_selection,
                mode_policy,
                offline,
            ),
        )
        .await?;
    attempt_skeleton.clear_busy_candidates();
    Ok((planned_request, plan))
}

// Existing typed Error/Target APIs borrow the canonical failure map directly.
// No second map or policy translation is introduced at that boundary.

pub(crate) enum V3SettledTransportError {
    HttpStatus {
        response: routecodex_v3_provider_responses::V3ProviderHttpFailure,
        evidence: std::sync::Arc<crate::hub_v1::V3RuntimeProviderFailedAttemptEvidence>,
    },
    Other {
        error: routecodex_v3_provider_responses::V3ProviderError,
        evidence: Option<std::sync::Arc<crate::hub_v1::V3RuntimeProviderFailedAttemptEvidence>>,
    },
}

impl V3SettledTransportError {
    pub(crate) fn into_provider_error_and_evidence(
        self,
    ) -> (
        routecodex_v3_provider_responses::V3ProviderError,
        Option<std::sync::Arc<crate::hub_v1::V3RuntimeProviderFailedAttemptEvidence>>,
    ) {
        match self {
            Self::HttpStatus { response, evidence } => (
                routecodex_v3_provider_responses::V3ProviderError::HttpStatus {
                    response: Box::new(response),
                },
                Some(evidence),
            ),
            Self::Other { error, evidence } => (error, evidence),
        }
    }
}

#[allow(clippy::result_large_err)]
pub(crate) fn settle_transport_result_witness(
    transport_result: Result<
        routecodex_v3_provider_responses::V3ProviderResp14Raw,
        routecodex_v3_provider_responses::V3ProviderError,
    >,
    attempt: usize,
    provider_request: &crate::attempt_recovery::ProviderRequestEvidence,
    last_external_http: &mut Option<routecodex_v3_error::V3ExternalHttpWitness>,
    runtime_timing: &crate::runtime_timing::V3RuntimeTimingState,
    request_id: &str,
    ok_timing_stage: Option<&str>,
    err_timing_stage: Option<&str>,
) -> Result<routecodex_v3_provider_responses::V3ProviderResp14Raw, V3SettledTransportError> {
    match transport_result {
        Ok(raw) => {
            *last_external_http = Some(crate::hub_v1::external_http_witness_head(&raw));
            if let Some(stage) = ok_timing_stage {
                runtime_timing.finish_external_nonfatal(request_id, stage);
            }
            Ok(raw)
        }
        Err(routecodex_v3_provider_responses::V3ProviderError::HttpStatus { response }) => {
            *last_external_http = Some(crate::hub_v1::relay_runtime_shared::external_http_witness(
                &response,
            ));
            let evidence =
                crate::hub_v1::build_v3_runtime_provider_failed_attempt_evidence_from_response(
                    attempt,
                    Some(provider_request.value()),
                    response.status,
                    &response.headers,
                    &response.body,
                    response.body_read_failure.as_deref(),
                );
            if let Some(stage) = err_timing_stage {
                runtime_timing.finish_external_nonfatal(request_id, stage);
            }
            Err(V3SettledTransportError::HttpStatus {
                response: *response,
                evidence,
            })
        }
        Err(error) => {
            if let Some(witness) = crate::hub_v1::external_http_witness_from_provider_error(&error)
            {
                *last_external_http = Some(witness);
            }
            let evidence =
                crate::hub_v1::build_v3_runtime_provider_failed_attempt_evidence_from_error(
                    attempt,
                    Some(provider_request.value()),
                    &error,
                );
            if let Some(stage) = err_timing_stage {
                runtime_timing.finish_external_nonfatal(request_id, stage);
            }
            Err(V3SettledTransportError::Other { error, evidence })
        }
    }
}
pub(crate) struct V3AttemptRetryState {
    selected: Option<V3Target10ConcreteProviderSelected>,
    active_episode: Option<routecodex_v3_target::V3ActiveKeyEpisode>,
    send_attempts: usize,
    consecutive_errors: u32,
    last_external_http: Option<routecodex_v3_error::V3ExternalHttpWitness>,
}

impl V3AttemptRetryState {
    pub(crate) fn new(
        selected: Option<V3Target10ConcreteProviderSelected>,
        send_attempts: usize,
    ) -> Self {
        Self {
            selected,
            active_episode: None,
            send_attempts,
            consecutive_errors: 0,
            last_external_http: None,
        }
    }

    pub(crate) fn last_external_http(&self) -> Option<&routecodex_v3_error::V3ExternalHttpWitness> {
        self.last_external_http.as_ref()
    }

    pub(crate) fn last_external_http_mut(
        &mut self,
    ) -> &mut Option<routecodex_v3_error::V3ExternalHttpWitness> {
        &mut self.last_external_http
    }

    pub(crate) fn take_last_external_http(
        &mut self,
    ) -> Option<routecodex_v3_error::V3ExternalHttpWitness> {
        self.last_external_http.take()
    }

    pub(crate) fn set_last_external_http(
        &mut self,
        witness: Option<routecodex_v3_error::V3ExternalHttpWitness>,
    ) {
        self.last_external_http = witness;
    }

    pub(crate) fn active_episode(&self) -> Option<&routecodex_v3_target::V3ActiveKeyEpisode> {
        self.active_episode.as_ref()
    }

    pub(crate) fn active_episode_mut(
        &mut self,
    ) -> Option<&mut routecodex_v3_target::V3ActiveKeyEpisode> {
        self.active_episode.as_mut()
    }

    pub(crate) fn sync_active_episode(&mut self, selected: &V3Target10ConcreteProviderSelected) {
        sync_active_episode(&mut self.active_episode, selected);
    }

    pub(crate) fn selected_episode_http_mut(
        &mut self,
    ) -> (
        &mut Option<V3Target10ConcreteProviderSelected>,
        Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
        &mut Option<routecodex_v3_error::V3ExternalHttpWitness>,
    ) {
        (
            &mut self.selected,
            self.active_episode.as_mut(),
            &mut self.last_external_http,
        )
    }

    pub(crate) fn send_attempts(&self) -> usize {
        self.send_attempts
    }

    pub(crate) fn set_send_attempts(&mut self, attempts: usize) {
        self.send_attempts = attempts;
    }

    pub(crate) fn take(&mut self) -> Option<V3Target10ConcreteProviderSelected> {
        self.selected.take()
    }

    pub(crate) fn set(&mut self, selected: Option<V3Target10ConcreteProviderSelected>) {
        self.selected = selected;
    }

    pub(crate) fn selected_provider_id(&self) -> Option<&str> {
        self.selected
            .as_ref()
            .map(|selected| selected.candidate.provider_id.as_str())
    }

    pub(crate) async fn backoff(
        &mut self,
        dispatched: bool,
        same_provider: bool,
        residence_deadline: std::time::Instant,
    ) {
        crate::operation_runner::plan_execution::apply_consecutive_error_backoff(
            dispatched,
            same_provider,
            &mut self.consecutive_errors,
            residence_deadline,
        )
        .await;
    }
}

pub(crate) struct V3LocalOverloadRetry {
    pub(crate) provider_id: String,
    pub(crate) auth_alias: String,
    pub(crate) ladder_ms: Option<Vec<u64>>,
}

pub(crate) fn resolve_local_overload_retry(
    candidate: &routecodex_v3_target::V3TargetCandidate,
    is_terminal_exhaustion: bool,
    is_retryable_source: bool,
    status: Option<u16>,
) -> Option<V3LocalOverloadRetry> {
    let decision = routecodex_v3_error::backoff_chip::resolve_local_overload_retry(
        &routecodex_v3_error::backoff_chip::V3LocalOverloadRetryFacts {
            is_local: candidate.is_local,
            wait_until_slot: candidate.concurrency_wait_until_slot,
            is_terminal_exhaustion,
            is_retryable_source,
            status,
        },
    )
    .unwrap_or(routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::PreserveTerminal);
    (decision == routecodex_v3_error::backoff_chip::V3LocalOverloadRetryDecision::RetryWithBackoff)
        .then(|| V3LocalOverloadRetry {
            provider_id: candidate.provider_id.clone(),
            auth_alias: candidate.auth_alias.clone(),
            ladder_ms: candidate.concurrency_backoff_ladder_ms.clone(),
        })
}

pub(crate) async fn execute_local_overload_retry(
    control: &V3RequestExecutionControl,
    failed_candidates: &mut V3UnifiedAttemptSkeleton<V3SelectedWireDialect>,
    retry_state: &mut V3AttemptRetryState,
    retry: V3LocalOverloadRetry,
) {
    failed_candidates.clear_busy_candidates();
    retry_state.set(None);
    crate::operation_runner::plan_execution::execute_local_overload_backoff_retry(
        control,
        &retry.provider_id,
        &retry.auth_alias,
        retry.ladder_ms.as_deref(),
    )
    .await;
}

#[cfg(test)]
mod tests;
