//! Request-local attempt state shared by Direct and Relay. Target and Error
//! remain the policy owners; protocol stages remain in their existing callers.
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::pin::Pin;
use std::time::Instant;

use routecodex_v3_error::V3ProviderFailureSessionScope;
#[cfg(test)]
use routecodex_v3_provider_responses::V3ProviderAvailabilityReader;
use routecodex_v3_target::V3Target10ConcreteProviderSelected;

use crate::nodes::{V3AttemptSuccessReceipt, V3RequestExecutionControl};
#[cfg(test)]
use crate::provider_failure_runtime_policy::record_candidate_attempt_failure;
use crate::provider_failure_runtime_policy::{
    wait_before_candidate_attempt, V3ProviderFailureRuntimeHealth, V3RetryBackoffOutcome,
};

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
    failures: BTreeMap<String, u8>,
    pub(crate) busy_candidates: BTreeSet<String>,
    retry_backoff_step: usize,
    dialect: PhantomData<D>,
}

impl<D: V3WireDialect> V3UnifiedAttemptSkeleton<D> {
    pub(crate) fn new(failures: BTreeMap<String, u8>, busy_candidates: BTreeSet<String>) -> Self {
        Self {
            failures,
            busy_candidates,
            retry_backoff_step: 0,
            dialect: PhantomData,
        }
    }

    pub(crate) fn apply_plan_exclusions(&mut self, failures: BTreeMap<String, u8>) {
        self.failures = failures;
        self.busy_candidates.clear();
    }

    #[cfg(test)]
    pub(crate) fn record_failure(&mut self, selected: &V3Target10ConcreteProviderSelected) -> u8 {
        record_candidate_attempt_failure(&mut self.failures, D::candidate_key(selected))
    }

    pub(crate) fn exclude_candidate(
        &mut self,
        selected: &V3Target10ConcreteProviderSelected,
        attempts: u8,
    ) {
        self.failures.insert(D::candidate_key(selected), attempts);
    }

    pub(crate) fn remove_failure(&mut self, selected: &V3Target10ConcreteProviderSelected) {
        self.failures.remove(&D::candidate_key(selected));
    }

    pub(crate) fn into_failures(self) -> BTreeMap<String, u8> {
        self.failures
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

    pub(crate) async fn prepare_candidate(
        &mut self,
        selected: &V3Target10ConcreteProviderSelected,
        health: &V3ProviderFailureRuntimeHealth,
        now_ms: u64,
        residence_deadline: Instant,
        cancel: Option<Pin<&mut (dyn Future<Output = ()> + Send)>>,
    ) -> V3RetryBackoffOutcome {
        let wait = wait_before_candidate_attempt(
            selected,
            &self.failures,
            health,
            now_ms,
            &mut self.retry_backoff_step,
            residence_deadline,
        );
        Self::prepare_wait(wait, cancel).await
    }

    async fn prepare_wait<F>(
        wait: F,
        cancel: Option<Pin<&mut (dyn Future<Output = ()> + Send)>>,
    ) -> V3RetryBackoffOutcome
    where
        F: Future<Output = V3RetryBackoffOutcome>,
    {
        match cancel {
            Some(cancel) => tokio::select! {
                biased;
                _ = cancel => V3RetryBackoffOutcome::ClientDisconnected,
                outcome = wait => outcome,
            },
            None => wait.await,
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
        self.remove_failure(selected);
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
        check_compact_block: bool,
        attempt_timeout: std::time::Duration,
        transport_request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
    ) -> Result<V3SharedDispatchOutcome, String>
    where
        T: routecodex_v3_provider_responses::ResponsesTransport + ?Sized,
    {
        if check_compact_block
            && provider_health.provider_blocked_until_compact(
                failure_session_scope,
                &selected.candidate.provider_id,
            )
        {
            self.exclude_candidate(
                selected,
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
            return Ok(V3SharedDispatchOutcome::SkipCandidate);
        }
        if !crate::provider_failure_runtime_policy::prepare_selected_dispatch(
            selected,
            expanded,
            active_keys.map(std::sync::Arc::as_ref),
            active_episode,
            request_execution_control,
            provider_health,
            failure_session_scope,
            self,
            now_ms,
            transport.is_offline(),
        )? {
            return Ok(V3SharedDispatchOutcome::SkipCandidate);
        }
        runtime_timing.start_external_nonfatal(request_id, timing_stage);
        let attempt_deadline = tokio::time::Instant::now() + attempt_timeout;
        use crate::provider_failure_runtime_policy::account_rotation;
        let (transport_request, rotation_started) = account_rotation::bind_dispatch(
            transport_request,
            selected,
            active_keys,
            request_execution_control,
        );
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
            self,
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
        let _ = driver.enter_attempt_cycle(format!("{cycle_prefix}-{admitted}"));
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
    failed_candidates: &mut V3UnifiedAttemptSkeleton<D>,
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
        crate::operation_runner::plan_execution::await_v3_plan_execution_with_deadline(
            attempt_budget.residence_deadline(),
            crate::operation_runner::plan_execution::run_v3_plan_execution_operator_with_probes_active_keys(
                attempt_budget.clone(),
                request_body,
                manifest,
                source.clone(),
                scope,
                health,
                active_keys,
                failed_candidates,
                &failed_candidates.busy_candidates,
                now_ms,
                deterministic_sample,
                allow_exhaustion_rescue_probe,
                preferred_selection,
                mode_policy,
                offline,
            ),
        )
        .await?;
    failed_candidates.apply_plan_exclusions(plan.request_local_excluded_candidates.clone());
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

pub(crate) fn settle_transport_result_witness(
    transport_result: Result<
        routecodex_v3_provider_responses::V3ProviderResp14Raw,
        routecodex_v3_provider_responses::V3ProviderError,
    >,
    attempt: usize,
    provider_request_snapshot: serde_json::Value,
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
                    Some(provider_request_snapshot),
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
                    Some(provider_request_snapshot),
                    &error,
                );
            if let Some(stage) = err_timing_stage {
                runtime_timing.finish_external_nonfatal(request_id, stage);
            }
            Err(V3SettledTransportError::Other { error, evidence })
        }
    }
}
impl<D: V3WireDialect> Deref for V3UnifiedAttemptSkeleton<D> {
    type Target = BTreeMap<String, u8>;
    fn deref(&self) -> &Self::Target {
        &self.failures
    }
}
impl<D: V3WireDialect> DerefMut for V3UnifiedAttemptSkeleton<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.failures
    }
}

#[cfg(test)]
#[path = "unified_attempt/tests.rs"]
mod tests;
