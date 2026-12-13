use routecodex_v3_config::{
    V3Config05ManifestPublished, V3ProviderDispositionStepManifest,
    V3ProviderErrorActionPolicyManifest, V3ProviderErrorActionScope,
};
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    build_v3_error_01_source_raised_internal, build_v3_provider_global_failure_policy,
    is_v3_provider_pool_exhausted, V3Error01SourceRaised, V3Error05ExecutionDecision,
    V3Error05RecoveryAdmissionWitness, V3Error06ClientProjected, V3ErrorActionScope,
    V3ErrorHandlingCenter, V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink,
    V3ExternalHttpWitness, V3ProviderFailureSessionScope, V3ProviderHealthScope,
    V3ProviderTerminalDisposition,
};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityProjection, V3ProviderAvailabilityReader, V3ProviderError,
    V3ProviderFailureAction, V3ProviderFailureCooldownScope, V3ProviderFailurePolicy,
    V3ProviderFailureRecord, V3ProviderHealthStore, V3ProviderRecoveryKind,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
    V3ProviderSessionAvailabilityReader, V3ResponsesProviderTarget,
};
use routecodex_v3_target::{
    V3ActiveKeySelectionContext, V3Target09CandidateSetExpanded,
    V3Target10ConcreteProviderSelected, V3TargetCandidate, V3TargetExhaustion, V3TargetInterpreter,
};
use routecodex_v3_virtual_router::{V3Router07OpaqueTargetHitOnce, V3VirtualRouter};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;

pub(crate) mod account_rotation;

use crate::hub_v1::V3RuntimeProviderFailedAttemptEvidence;
use crate::operation_runner::{
    run_v3_err01_source_raised_operator, run_v3_error_02_to_05_decision_operators,
    run_v3_error_06_terminal_projection_operator, V3Err01SourceInput,
};
#[cfg(test)]
use crate::provider_action_gate::V3ProviderActionGate;
use crate::provider_error_policy_matching::provider_error_policy_matches_source_message;
pub use crate::provider_failure_global_probe::build_v3_provider_global_probe_target;
pub(crate) use crate::provider_failure_global_probe::probe_v3_provider_global_target_impl;
pub(crate) use events::v3_relay_provider_policy_now_epoch_ms;
#[cfg(test)]
pub(crate) use probe_lifecycle::V3ProbeInitiation;
pub use probe_lifecycle::V3ProviderDiagnosticOutcome;
pub(crate) use {
    configured::configured_retry_backoff_ms,
    events::{
        build_v3_relay_provider_failure_policy_event, V3RelayProviderFailurePolicyEventInput,
    },
    health::classify_v3_provider_health_source_via_err02,
    probe_lifecycle::complete_v3_provider_health_probe,
};

pub(crate) struct V3ProviderProbeCancellationGuard {
    store: V3ProviderHealthStore,
    permit: routecodex_v3_provider_responses::V3ProviderHealthProbePermit,
}

pub(crate) const V3_PROVIDER_HEALTH_PROBE_MAX_CONCURRENCY: usize = 4;

#[derive(Debug)]
pub enum V3ProviderHealthProbeFailure {
    Provider(V3ProviderError),
    Internal(String),
    ConcurrencyBusy,
}

pub(crate) fn execute_provider_health_probe<F, Fut>(
    store: V3ProviderHealthStore,
    permit: routecodex_v3_provider_responses::V3ProviderHealthProbePermit,
    probe: F,
) -> impl Future<
    Output = (
        V3ProviderProbeCancellationGuard,
        Result<(), V3ProviderHealthProbeFailure>,
    ),
>
where
    F: Fn(String, String, Option<String>, Option<String>) -> Fut,
    Fut: Future<Output = Result<(), V3ProviderHealthProbeFailure>>,
{
    let provider_id = permit.provider_id().to_string();
    let interface_id = permit.interface_id().to_string();
    let auth_alias = permit.auth_alias().map(str::to_string);
    let model_id = permit.model_id().map(str::to_string);
    let cancellation = V3ProviderProbeCancellationGuard { store, permit };
    async move {
        let result = probe(
            provider_id.clone(),
            interface_id.clone(),
            auth_alias.clone(),
            model_id.clone(),
        )
        .await;
        (cancellation, result)
    }
}

impl Drop for V3ProviderProbeCancellationGuard {
    fn drop(&mut self) {
        let _ = self.store.cancel_provider_cooldown_probe(&self.permit);
    }
}

pub async fn probe_v3_provider_global_target(
    target: V3ResponsesProviderTarget,
) -> Result<(), V3ProviderHealthProbeFailure> {
    probe_v3_provider_global_target_impl(target).await
}

/// Resolve the typed health action for the complete provider identity via a
/// pure 2-level lookup table: (recovery_kind, global_status_policy, threshold_unset).
/// Store owns consecutive observations and cooldown state.
pub(crate) fn apply_v3_internal_provider_failure_policy(
    mut action: V3ProviderFailureAction,
    _source_stage: &str,
    status: u16,
    _code: &str,
) -> V3ProviderFailureAction {
    let global_policy = build_v3_provider_global_failure_policy(status);
    match (
        action.recovery,
        global_policy,
        action.failure_threshold == 0,
    ) {
        (
            V3ProviderRecoveryKind::NotProviderHealth
            | V3ProviderRecoveryKind::HealthNeutralTransient,
            _,
            _,
        ) => {}
        (V3ProviderRecoveryKind::RecoverableCounted, Some(policy), _) => {
            action.failure_threshold = policy.failure_threshold;
            action.cooldown_ms = policy.cooldown_ms;
            action.long_probe_backoff = matches!(status, 401 | 402 | 403 | 503);
            action.scope = V3ProviderHealthScope::GlobalProviderKey;
        }
        (V3ProviderRecoveryKind::IrrecoverableGlobalCooldown, _, true) => {
            action.failure_threshold = routecodex_v3_config::internal::v3_internal_health_policy()
                .auth_quota_streak_threshold;
        }
        (V3ProviderRecoveryKind::RecoverableCounted, None, true) => {
            action.failure_threshold =
                routecodex_v3_error::V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD;
        }
        (_, _, false) => {}
    }
    action
}

pub(crate) fn provider_runtime_failure_stage(error: &V3ProviderError) -> &'static str {
    match error {
        V3ProviderError::UnexpectedContentType { .. }
        | V3ProviderError::ResponseBody { .. }
        | V3ProviderError::MalformedSse { .. }
        | V3ProviderError::WebSocketProtocol { .. }
        | V3ProviderError::WebSocketProviderEvent { .. } => "V3ProviderRespInbound01Raw",
        _ => "V3ProviderReqOutbound09TransportRequest",
    }
}

const HEALTH_NEUTRAL_REQUEST_COMPAT_ERROR_TYPES: &[&str] = &[
    "provider_request_compat_error",
    "invalid_request_error",
    "provider_response_header_timeout",
    "provider_request_budget_exhausted",
    "provider_timeout",
    "provider_transport_error",
];

/// Request/provider compatibility failures are health-neutral. Exclusion is
/// exact-identity for every failure class; this classifier only decides whether
/// the exact failed identity is recorded in provider health.
pub(crate) fn is_health_neutral_request_compat_failure(
    source_stage: &str,
    error_type: Option<&str>,
) -> bool {
    source_stage == "ProviderReqCompat06ProviderCompat"
        || error_type.is_some_and(|kind| HEALTH_NEUTRAL_REQUEST_COMPAT_ERROR_TYPES.contains(&kind))
}

/// A Relay Error-operator contract failure. This is a typed control resource:
/// the SDK did not produce a usable Error06, and the original Source remains
/// available as evidence when it already existed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RelayErrorOperatorFault {
    pub policy_failure: Box<V3Error01SourceRaised>,
    pub original_source: Option<Box<V3Error01SourceRaised>>,
}

/// Run the canonical Source01 SDK once and preserve its two successful side
/// outputs. If the SDK cannot raise the source, keep the reconstructed origin
/// as diagnostic evidence and report the SDK failure separately.
pub(crate) fn raise_v3_source_via_err01(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    source_input: V3Err01SourceInput,
) -> Result<(Value, V3Error01SourceRaised), V3RelayErrorOperatorFault> {
    let code = code.into();
    let message = message.into();
    let original_source = match &source_input {
        V3Err01SourceInput::Plain => build_v3_error_01_source_raised(
            source_kind.clone(),
            source_stage,
            code.clone(),
            message.clone(),
        ),
        V3Err01SourceInput::Internal(internal_code) => build_v3_error_01_source_raised_internal(
            source_kind.clone(),
            source_stage,
            code.clone(),
            message.clone(),
            *internal_code,
        ),
        V3Err01SourceInput::ClientFrameStore(cause) => {
            routecodex_v3_error::build_v3_relay_client_frame_store_source(cause.clone())
        }
        V3Err01SourceInput::External(external_error) => build_v3_error_01_source_raised_external(
            source_kind.clone(),
            source_stage,
            code.clone(),
            message.clone(),
            external_error.clone(),
        ),
    };

    run_v3_err01_source_raised_operator(source_kind, source_stage, code, message, source_input)
        .map_err(|runner_error| {
            relay_error_operator_fault_from_err01_source(
                source_stage,
                original_source,
                runner_error,
            )
        })
}

fn relay_error_operator_fault(
    code: &str,
    message: impl Into<String>,
    original_source: Option<V3Error01SourceRaised>,
) -> V3RelayErrorOperatorFault {
    V3RelayErrorOperatorFault {
        policy_failure: Box::new(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Error06ClientProjected",
            code,
            message,
        )),
        original_source: original_source.map(Box::new),
    }
}

pub(crate) fn sdk_fault_terminal_evidence(
    disposition: Option<V3ProviderTerminalDisposition>,
    last_http: Option<V3ExternalHttpWitness>,
) -> V3ProviderTerminalDisposition {
    let witness = match disposition {
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
        | Some(V3ProviderTerminalDisposition::ProjectExternalHttp(witness)) => Some(witness),
        Some(V3ProviderTerminalDisposition::NoResponse) | None => last_http,
    };
    witness.map_or(
        V3ProviderTerminalDisposition::NoResponse,
        V3ProviderTerminalDisposition::ExternalHttp,
    )
}

pub(crate) fn relay_error_operator_fault_from_err01_source(
    source_stage: &'static str,
    original_source: V3Error01SourceRaised,
    runner_error: crate::operation_runner::OperationRunnerError,
) -> V3RelayErrorOperatorFault {
    V3RelayErrorOperatorFault {
        policy_failure: Box::new(build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3Error01SourceRaised",
            "err01_source_operator_sdk_failure",
            format!(
                "Err01 operator failed ({}) while raising {source_stage}:{}",
                runner_error.message, original_source.code
            ),
        )),
        original_source: Some(Box::new(original_source)),
    }
}

/// Convert the canonical Error06 SDK result without inventing a projection or
/// recursively invoking the SDK. Both an SDK error and a missing terminal
/// projection are typed operator faults.
pub(crate) fn finish_v3_relay_error_projection(
    original_source: V3Error01SourceRaised,
    result: Result<
        Option<(Value, V3Error06ClientProjected)>,
        crate::operation_runner::OperationRunnerError,
    >,
) -> Result<V3Error06ClientProjected, V3RelayErrorOperatorFault> {
    match result {
        Ok(Some((_, projected))) => Ok(projected),
        Ok(None) => Err(relay_error_operator_fault(
            "relay_error_projection_nonterminal",
            "Error06 SDK completed without a terminal client projection",
            Some(original_source),
        )),
        Err(error) => Err(relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            error.message,
            Some(original_source),
        )),
    }
}

pub(crate) fn project_v3_relay_error_source(
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
    source_status: Option<u16>,
) -> Result<V3Error06ClientProjected, V3RelayErrorOperatorFault> {
    let source_projection = serde_json::to_value(&source).map_err(|error| {
        relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            format!("failed to serialize V3Error01SourceRaised: {error}"),
            Some(source.clone()),
        )
    })?;
    project_v3_relay_error_source_with_projection(
        source,
        source_projection,
        scope,
        candidates_remaining,
        source_status,
    )
}

fn project_v3_relay_error_source_with_projection(
    source: V3Error01SourceRaised,
    source_projection: Value,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
    source_status: Option<u16>,
) -> Result<V3Error06ClientProjected, V3RelayErrorOperatorFault> {
    let original_source = source.clone();
    let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
        source_projection,
        source,
        scope,
        candidates_remaining,
        false,
        false,
        None,
    )
    .map_err(|error| {
        relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            error.message,
            Some(original_source.clone()),
        )
    })?;
    let mut projected = finish_v3_relay_error_projection(
        original_source.clone(),
        run_v3_error_06_terminal_projection_operator(decision_projection, decision),
    )?;

    let internal_runtime_failure = original_source.source_kind == V3ErrorSourceKind::RuntimeFailure;
    let target_pool_exhausted =
        original_source.source_kind == V3ErrorSourceKind::TargetPoolExhausted;
    if !internal_runtime_failure && !target_pool_exhausted {
        let linked_status = projected
            .body
            .pointer("/error/external_error/status")
            .and_then(serde_json::Value::as_u64)
            .and_then(|status| u16::try_from(status).ok())
            .filter(|status| *status >= 400);
        if let Some(status) = source_status
            .filter(|status| *status >= 400)
            .or(linked_status)
        {
            projected.status = status;
        }
    }

    Ok(projected)
}

pub(crate) fn project_v3_client_disconnect(
    provider_id: &str,
    source_stage: &'static str,
    message: impl Into<String>,
) -> Result<V3Error06ClientProjected, V3RelayErrorOperatorFault> {
    let message = message.into();
    let (source_projection, source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::ClientDisconnect,
        source_stage,
        "client_disconnect",
        message.clone(),
        V3Err01SourceInput::Plain,
    )?;
    let original_source = source.clone();
    let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
        source_projection,
        source,
        V3ErrorActionScope::ProviderInstance {
            provider_id: provider_id.to_string(),
        },
        0,
        false,
        false,
        None,
    )
    .map_err(|error| {
        relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            error.message,
            Some(original_source.clone()),
        )
    })?;
    finish_v3_relay_error_projection(
        original_source,
        run_v3_error_06_terminal_projection_operator(decision_projection, decision),
    )
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct V3RelayProviderFailureRetryPolicy {
    pub(crate) same_candidate_retries: usize,
}

#[cfg(test)]
impl V3RelayProviderFailureRetryPolicy {
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        // Every provider failure changes the candidate. RetrySame is retained
        // only as a config compatibility enum and never grants production
        // same-candidate retries.
        let _ = manifest;
        Self {
            same_candidate_retries: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3RelayProviderFailurePolicyEvent {
    pub(crate) candidate: V3TargetCandidate,
    pub(crate) status: u16,
    /// The upstream provider's real HTTP status; `None` when no HTTP response was
    /// received. Distinct from `status`, which is the observed/projection status.
    pub(crate) provider_status: Option<u16>,
    pub(crate) error_type: Option<String>,
    pub(crate) message: String,
    pub(crate) health_record: V3ProviderFailureRecord,
    pub(crate) action: String,
    pub(crate) next_provider_key: Option<String>,
    pub(crate) wait_ms: Option<u64>,
    /// The original typed Error01 source of the provider attempt that started
    /// this policy run. It is carried so a later target-resolution failure can
    /// never erase the provider cause that actually began the attempt.
    pub(crate) diagnostic_source: V3Error01SourceRaised,
    /// Attempt-local transport evidence attached beside the typed failure. It is
    /// diagnostic only and never participates in policy decisions.
    pub(crate) failed_attempt_evidence: Option<Arc<V3RuntimeProviderFailedAttemptEvidence>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3RelayProviderFailurePolicyResult {
    pub(crate) decision: V3Error05ExecutionDecision,
    pub(crate) retry_selected: Option<Box<V3Target10ConcreteProviderSelected>>,
    pub(crate) terminal_projection: Option<V3Error06ClientProjected>,
    pub(crate) terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub(crate) event: V3RelayProviderFailurePolicyEvent,
}

pub(crate) struct V3RelayProviderFailurePolicyContext<'ctx> {
    pub(crate) manifest: &'ctx V3Config05ManifestPublished,
    pub(crate) captured_target_09: Option<&'ctx V3Target09CandidateSetExpanded>,
    pub(crate) failure_session_scope: V3ProviderFailureSessionScope,
    pub(crate) provider_health: &'ctx V3ProviderFailureRuntimeHealth,
    pub(crate) recovery_control: Option<&'ctx crate::execution_control::V3RequestExecutionControl>,
    pub(crate) deterministic_sample: u64,
}

#[cfg(test)]
pub(crate) fn record_candidate_attempt_failure(
    failed_candidates: &mut BTreeMap<String, u8>,
    candidate_key: String,
) -> u8 {
    let count = failed_candidates.entry(candidate_key).or_insert(0);
    *count = count.saturating_add(1);
    *count
}

pub(crate) fn blocked_compact_providers_for_target(
    expanded: &V3Target09CandidateSetExpanded,
    health: &V3ProviderFailureRuntimeHealth,
    scope: &V3ProviderFailureSessionScope,
) -> BTreeSet<String> {
    if expanded.route.estimated_history_turns.is_none() {
        return BTreeSet::new();
    }
    expanded
        .candidates
        .iter()
        .map(|candidate| candidate.provider_id.as_str())
        .filter(|provider_id| health.provider_blocked_until_compact(scope, provider_id))
        .map(str::to_string)
        .collect()
}

pub(crate) fn candidate_attempt_counts_for_target(
    expanded: &V3Target09CandidateSetExpanded,
    failed_candidates: &BTreeMap<String, u8>,
) -> BTreeMap<routecodex_v3_target::V3ActiveKeyIdentity, u8> {
    expanded
        .candidates
        .iter()
        .filter_map(|candidate| {
            let count = failed_candidates
                .get(&v3_relay_provider_candidate_key(candidate))
                .copied()
                .unwrap_or(0);
            (count > 0).then(|| (candidate.active_key_identity(), count))
        })
        .collect()
}

pub(crate) struct V3RelayProviderFailurePolicyState<'state> {
    pub(crate) failed_candidates: &'state mut BTreeMap<String, u8>,
    pub(crate) trace: &'state mut Vec<&'static str>,
    pub(crate) last_external_http: &'state mut Option<routecodex_v3_error::V3ExternalHttpWitness>,
}

#[cfg(test)]
pub(crate) struct V3RelayProviderTargetResolutionInput<'input> {
    pub(crate) manifest: &'input V3Config05ManifestPublished,
    pub(crate) server_id: &'input str,
    pub(crate) entry_kind: &'input str,
    pub(crate) endpoint_path: &'input str,
    pub(crate) body: &'input Value,
    pub(crate) request_local_excluded_candidates: &'input BTreeMap<String, u8>,
    pub(crate) failure_session_scope: &'input V3ProviderFailureSessionScope,
    pub(crate) provider_health: &'input V3ProviderFailureRuntimeHealth,
    pub(crate) now_ms: u64,
    pub(crate) deterministic_sample: u64,
}

pub(crate) enum V3RelayProviderTargetResolution {
    Selected(V3Target10ConcreteProviderSelected),
    Exhausted {
        #[cfg(test)]
        attempted_candidates: Vec<String>,
    },
    Failed(V3RelayProviderTargetResolutionFailure),
    OperatorFault(V3RelayErrorOperatorFault),
}

/// A target-resolution failure carries both side outputs from the canonical
/// Err01 node: the typed source used by the decision operators and the exact
/// projection that node emitted. The projection must not be reconstructed by
/// serializing the source at a later stage.
#[derive(Debug, Clone)]
pub(crate) struct V3RelayProviderTargetResolutionFailure {
    pub(crate) projection: Value,
    pub(crate) source: routecodex_v3_error::V3Error01SourceRaised,
}

enum V3RelayProviderSuccessorObservation {
    Eligible {
        candidate: V3TargetCandidate,
        default_pool: bool,
    },
    Resolution(V3RelayProviderTargetResolution),
}

/// Observe captured occurrence eligibility without selecting, assigning sticky
/// affinity or consuming an active queue turn.
pub(crate) fn observe_v3_target_successors(
    expanded: &V3Target09CandidateSetExpanded,
    session: &dyn V3ProviderAvailabilityReader,
    health: &V3ProviderFailureRuntimeHealth,
    failed: &BTreeMap<String, u8>,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    scope: &V3ProviderFailureSessionScope,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    now_ms: u64,
) -> Vec<routecodex_v3_target::V3TargetOccurrenceEligibility> {
    let attempt_counts = candidate_attempt_counts_for_target(expanded, failed);
    let excluded_provider_ids = recovery_control
        .map(|control| control.dispatched_failed_providers())
        .unwrap_or_default();
    let undispatched_skipped_identities = recovery_control
        .map(|control| control.undispatched_skipped_identities())
        .unwrap_or_default();
    let blocked_compact_providers = blocked_compact_providers_for_target(expanded, health, scope);
    let request_scope = routecodex_v3_target::V3RequestFactScope {
        excluded_provider_ids: &excluded_provider_ids,
        undispatched_skipped_identities: &undispatched_skipped_identities,
        blocked_compact_providers: &blocked_compact_providers,
        attempt_counts: &attempt_counts,
    };
    let excluded: BTreeSet<_> = attempt_counts
        .iter()
        .filter_map(|(id, count)| {
            (*count >= routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST)
                .then_some(id.clone())
        })
        .collect();
    let active = keys.map(|state| V3ActiveKeySelectionContext {
        listener_id: scope.server_id(),
        session_id: scope.is_client_session().then_some(scope.session_id()),
        state,
        excluded: &excluded,
    });
    let reader = V3SessionGlobalSchedulingReader {
        session,
        global: health,
    };
    V3TargetInterpreter::default().observe_eligible_occurrences_with_scope(
        expanded,
        &reader,
        now_ms,
        &request_scope,
        scope.server_id(),
        active.as_ref(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3SelectionInvalidation {
    OccurrenceChanged,
    Unavailable,
}

pub(crate) fn selection_invalidation(
    selected: &V3Target10ConcreteProviderSelected,
    expanded: &V3Target09CandidateSetExpanded,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    health: &V3ProviderFailureRuntimeHealth,
    session: &V3ProviderFailureSessionScope,
    now_ms: u64,
    transport_is_offline: bool,
) -> Option<V3SelectionInvalidation> {
    let captured = expanded.candidates.iter().any(|candidate| {
        candidate.active_key_identity() == selected.candidate.active_key_identity()
            && candidate.occurrences.contains(&selected.occurrence)
    });
    if !captured
        || !V3TargetInterpreter::candidate_admitted(&selected.candidate, now_ms)
        || (expanded.route.estimated_history_turns.is_some()
            && health.provider_blocked_until_compact(session, &selected.candidate.provider_id))
    {
        return Some(V3SelectionInvalidation::OccurrenceChanged);
    }
    if let Some(initial_alias) = expanded
        .account_rotation_initial_aliases
        .get(&selected.candidate.provider_id)
    {
        let current = match (keys, selected.account_rotation.as_ref()) {
            (Some(keys), Some(selection)) => {
                keys.provider_account_selection_current(selection, std::time::Instant::now())
            }
            (None, _) if !transport_is_offline => {
                return Some(V3SelectionInvalidation::Unavailable);
            }
            // Target uses the declared first account for a stateless preview.
            (None, None) => &selected.candidate.auth_alias == initial_alias,
            _ => false,
        };
        if !current {
            return Some(V3SelectionInvalidation::OccurrenceChanged);
        }
    }
    if expanded
        .active_pools
        .contains_key(&selected.occurrence.pool_id)
    {
        let (Some(keys), Some(witness)) = (keys, selected.active_selection.as_ref()) else {
            return Some(V3SelectionInvalidation::OccurrenceChanged);
        };
        if witness.scope.listener_id != session.server_id()
            || witness.scope.routing_group_id != expanded.route.routing_group_id
            || witness.scope.pool_id != selected.occurrence.pool_id
            || witness.identity != selected.candidate.active_key_identity()
        {
            return Some(V3SelectionInvalidation::OccurrenceChanged);
        }
        active_selection_invalidation(
            witness,
            &selected.candidate,
            Some(expanded),
            keys,
            health,
            session,
            now_ms,
        )
    } else {
        selected
            .active_selection
            .is_some()
            .then_some(V3SelectionInvalidation::OccurrenceChanged)
    }
}

/// Revalidate selection after recovery acquisition without rejecting the
/// request's own health trial. A rejected send releases matching custody.
pub(crate) fn prepare_selected_dispatch(
    selected: &V3Target10ConcreteProviderSelected,
    expanded: Option<&V3Target09CandidateSetExpanded>,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
    control: &crate::execution_control::V3RequestExecutionControl,
    health: &V3ProviderFailureRuntimeHealth,
    session: &V3ProviderFailureSessionScope,
    exclusions: &mut BTreeMap<String, u8>,
    now_ms: u64,
    transport_is_offline: bool,
) -> Result<bool, String> {
    let started = std::time::Instant::now();
    let candidate = &selected.candidate;
    let failed_retry = episode
        .as_ref()
        .is_some_and(|episode| episode.can_retry(true));
    if let Some(reason) = expanded.and_then(|expanded| {
        selection_invalidation(
            selected,
            expanded,
            keys,
            health,
            session,
            now_ms,
            transport_is_offline,
        )
    }) {
        if failed_retry || reason == V3SelectionInvalidation::Unavailable {
            control.record_undispatched_identity_skip(candidate.active_key_identity());
        }
        return Ok(false);
    }
    let attempt_counts = expanded
        .map(|expanded| candidate_attempt_counts_for_target(expanded, exclusions))
        .unwrap_or_default();
    let excluded_provider_ids = control.dispatched_failed_providers();
    let undispatched_skipped_identities = control.undispatched_skipped_identities();
    let blocked_compact_providers = match expanded {
        Some(expanded) => blocked_compact_providers_for_target(expanded, health, session),
        None => {
            if selected.route.estimated_history_turns.is_some()
                && health.provider_blocked_until_compact(session, &candidate.provider_id)
            {
                BTreeSet::from([candidate.provider_id.clone()])
            } else {
                BTreeSet::new()
            }
        }
    };
    let request_scope = routecodex_v3_target::V3RequestFactScope {
        excluded_provider_ids: &excluded_provider_ids,
        undispatched_skipped_identities: &undispatched_skipped_identities,
        blocked_compact_providers: &blocked_compact_providers,
        attempt_counts: &attempt_counts,
    };
    let session_reader = health.session_bound_availability(session);
    let scheduling_reader = V3SessionGlobalSchedulingReader {
        session: &session_reader,
        global: health,
    };
    let active_excluded: BTreeSet<_> = attempt_counts
        .iter()
        .filter_map(|(id, count)| {
            (*count >= routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST)
                .then_some(id.clone())
        })
        .collect();
    let active_ctx = keys.map(|state| routecodex_v3_target::V3ActiveKeySelectionContext {
        listener_id: session.server_id(),
        session_id: session.is_client_session().then_some(session.session_id()),
        state,
        excluded: &active_excluded,
    });
    let rotation_preview = keys.map(|state| {
        let mut provider_ids: Vec<&String> = vec![&candidate.provider_id];
        if let Some(expanded) = expanded {
            for other in &expanded.candidates {
                provider_ids.push(&other.provider_id);
            }
        }
        state.preview_provider_accounts(provider_ids.into_iter(), std::time::Instant::now())
    });
    let account_allowed = match (&selected.account_rotation, &rotation_preview) {
        (Some(_), Some(rotation)) => rotation
            .get(&candidate.provider_id)
            .is_none_or(|sel| sel.alias() == candidate.auth_alias),
        _ => true,
    };
    let (facts, _, _, _) = routecodex_v3_target::collect_v3_candidate_live_facts(
        expanded,
        candidate,
        &selected.occurrence,
        &scheduling_reader,
        now_ms,
        account_allowed,
        active_ctx.as_ref(),
        Some(&request_scope),
    );
    let base_verdict = routecodex_v3_target::resolve_candidate_eligibility(&facts);
    let decision = routecodex_v3_target::resolve_cooldown_revival_decision(
        base_verdict,
        facts.health_block_kind,
        selected.selected_via_auto_cooldown_revival,
    );
    let normal_alternative_recovered = selected.selected_via_auto_cooldown_revival
        && expanded.is_some_and(|expanded| {
            expanded.candidates.iter().any(|other| {
                other.active_key_identity() != candidate.active_key_identity()
                    && other.occurrences.first().is_some_and(|occ| {
                        let other_account_allowed = rotation_preview
                            .as_ref()
                            .and_then(|rotation| rotation.get(&other.provider_id))
                            .is_none_or(|sel| sel.alias() == other.auth_alias);
                        let (other_facts, _, _, _) =
                            routecodex_v3_target::collect_v3_candidate_live_facts(
                                Some(expanded),
                                other,
                                occ,
                                &scheduling_reader,
                                now_ms,
                                other_account_allowed,
                                active_ctx.as_ref(),
                                Some(&request_scope),
                            );
                        routecodex_v3_target::resolve_candidate_eligibility(&other_facts)
                            == routecodex_v3_target::V3CandidateEligibilityVerdict::Eligible
                    })
            })
        });
    let ready_by_facts = !normal_alternative_recovered
        && matches!(
            decision,
            routecodex_v3_target::V3CooldownRevivalDecision::AdmittedNormal
                | routecodex_v3_target::V3CooldownRevivalDecision::AdmittedCooldownRevival { .. }
        );
    if !ready_by_facts {
        control.record_undispatched_identity_skip(candidate.active_key_identity());
        return Ok(false);
    }
    if !selected.selected_via_auto_cooldown_revival
        && !health.acquire_business_recovery_trial(
            control,
            &candidate.provider_id,
            &candidate.interface_id,
            &candidate.auth_alias,
            &candidate.model_id,
            now_ms,
        )?
    {
        control.record_undispatched_identity_skip(candidate.active_key_identity());
        return Ok(false);
    }
    let ready = begin_v3_active_dispatch(
        selected,
        keys,
        episode,
        control,
        now_ms.saturating_add(started.elapsed().as_millis() as u64),
    )?;
    if !ready && failed_retry {
        control.record_undispatched_identity_skip(candidate.active_key_identity());
    }
    Ok(ready)
}

pub(crate) fn begin_v3_active_dispatch(
    selected: &V3Target10ConcreteProviderSelected,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    mut episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
    control: &crate::execution_control::V3RequestExecutionControl,
    now_ms: u64,
) -> Result<bool, String> {
    let current = V3TargetInterpreter::candidate_admitted(&selected.candidate, now_ms)
        && match episode.as_deref_mut() {
            Some(episode) => {
                keys.is_some_and(|keys| {
                    selected.active_selection.as_ref() == Some(&episode.selection)
                        && keys.selection_current(&episode.selection)
                }) && episode.begin_attempt().is_some()
            }
            None => selected.active_selection.is_none(),
        };
    if !current {
        control
            .cancel_business_recovery_trial(
                &selected.candidate.provider_id,
                &selected.candidate.interface_id,
                &selected.candidate.auth_alias,
                &selected.candidate.model_id,
            )
            .map_err(|error| error.to_string())?;
        if let Some(episode) = episode {
            episode.cancel();
        }
    }
    Ok(current)
}

/// Selection storage is an internal control diagnostic, never another
/// provider delivery or health observation.
pub(crate) fn active_key_durability_diagnostic(
    selected: &V3Target10ConcreteProviderSelected,
    error: Option<String>,
) -> Option<crate::hub_v1::V3RuntimeProviderFailureObservation> {
    error.map(
        |message| crate::hub_v1::V3RuntimeProviderFailureObservation {
            provider_key: v3_relay_provider_candidate_key(&selected.candidate),
            provider_id: selected.candidate.provider_id.clone(),
            auth_alias: Some(selected.candidate.auth_alias.clone()),
            model_id: selected.candidate.model_id.clone(),
            message,
            internal_code: Some("active_key_hold_persistence_failed".into()),
            action: "active_key_durability_failure".into(),
            ..Default::default()
        },
    )
}

pub(crate) enum V3ActiveKeyDeliverySettlement {
    NoEpisode,
    NeutralCancelled,
    Recorded {
        durability_diagnostic: Option<crate::hub_v1::V3RuntimeProviderFailureObservation>,
    },
}

/// Shared Direct + Relay active-key failure delivery settlement.
pub(crate) fn settle_v3_active_key_failure_delivery(
    selected: &V3Target10ConcreteProviderSelected,
    source: &V3Error01SourceRaised,
    dispatched: bool,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
) -> Result<V3ActiveKeyDeliverySettlement, (&'static str, String)> {
    use routecodex_v3_error::{classify_v3_active_key_failure, V3ActiveKeyFailureClass};

    let (Some(active_keys), Some(episode)) = (active_keys, episode) else {
        return Ok(V3ActiveKeyDeliverySettlement::NoEpisode);
    };
    if classify_v3_active_key_failure(source, dispatched) == V3ActiveKeyFailureClass::Neutral {
        episode.cancel();
        return Ok(V3ActiveKeyDeliverySettlement::NeutralCancelled);
    }
    let feedback = active_keys
        .record_delivery_failure(episode)
        .map_err(|error| ("V3ActiveKeyDeliveryFailure", error.to_string()))?;
    let durability_diagnostic =
        active_key_durability_diagnostic(selected, feedback.durability_error);
    active_keys
        .close_failure(episode)
        .map_err(|error| ("V3ActiveKeyEpisodeClosed", error.to_string()))?;
    Ok(V3ActiveKeyDeliverySettlement::Recorded {
        durability_diagnostic,
    })
}

pub(crate) fn settle_relay_fault_delivery(
    fault: &V3RelayErrorOperatorFault,
    selected: &V3Target10ConcreteProviderSelected,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
    dispatched: bool,
) -> Option<crate::hub_v1::V3RuntimeProviderFailureObservation> {
    let (Some(active_keys), Some(episode)) = (active_keys, episode) else {
        return None;
    };
    let Some(source) = fault.original_source.as_deref() else {
        episode.cancel();
        return None;
    };
    match settle_v3_active_key_failure_delivery(
        selected,
        source,
        dispatched,
        Some(active_keys),
        Some(episode),
    ) {
        Ok(V3ActiveKeyDeliverySettlement::Recorded {
            durability_diagnostic,
        }) => durability_diagnostic,
        Ok(_) => None,
        Err((_stage, error)) => active_key_durability_diagnostic(selected, Some(error)),
    }
}

pub(crate) fn record_v3_route_affinity_success(
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    failure_session_scope: &V3ProviderFailureSessionScope,
    selected: &V3Target10ConcreteProviderSelected,
    now_ms: u64,
) {
    let Some(state) = active_keys else {
        return;
    };
    if !failure_session_scope.is_client_session() {
        return;
    }
    state.record_route_affinity_success(
        failure_session_scope.server_id(),
        &selected.route.routing_group_id,
        &selected.route.pool_id,
        failure_session_scope.session_id(),
        &selected.candidate.active_key_identity(),
        now_ms,
    );
}

pub(crate) fn select_v3_target_with_session_then_global(
    target: &V3TargetInterpreter,
    expanded: V3Target09CandidateSetExpanded,
    failure_session_scope: &V3ProviderFailureSessionScope,
    session_availability: &dyn V3ProviderAvailabilityReader,
    global_availability: &V3ProviderFailureRuntimeHealth,
    request_local_excluded_candidates: &BTreeMap<String, u8>,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    active: Option<&V3ActiveKeySelectionContext<'_>>,
) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
    select_v3_target_with_session_then_global_and_skips(
        target,
        expanded,
        failure_session_scope,
        session_availability,
        global_availability,
        request_local_excluded_candidates,
        recovery_control,
        None,
        now_ms,
        deterministic_sample,
        active,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn select_v3_target_with_session_then_global_and_skips(
    target: &V3TargetInterpreter,
    expanded: V3Target09CandidateSetExpanded,
    failure_session_scope: &V3ProviderFailureSessionScope,
    session_availability: &dyn V3ProviderAvailabilityReader,
    global_availability: &V3ProviderFailureRuntimeHealth,
    request_local_excluded_candidates: &BTreeMap<String, u8>,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    extra_skipped_identities: Option<&BTreeSet<routecodex_v3_target::V3ActiveKeyIdentity>>,
    now_ms: u64,
    deterministic_sample: u64,
    active: Option<&V3ActiveKeySelectionContext<'_>>,
) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
    let attempt_counts =
        candidate_attempt_counts_for_target(&expanded, request_local_excluded_candidates);
    let excluded_provider_ids = recovery_control
        .map(|control| control.dispatched_failed_providers())
        .unwrap_or_default();
    let mut undispatched_skipped_identities = recovery_control
        .map(|control| control.undispatched_skipped_identities())
        .unwrap_or_default();
    if let Some(extra) = extra_skipped_identities {
        undispatched_skipped_identities.extend(extra.iter().cloned());
    }
    let blocked_compact_providers =
        blocked_compact_providers_for_target(&expanded, global_availability, failure_session_scope);
    let request_scope = routecodex_v3_target::V3RequestFactScope {
        excluded_provider_ids: &excluded_provider_ids,
        undispatched_skipped_identities: &undispatched_skipped_identities,
        blocked_compact_providers: &blocked_compact_providers,
        attempt_counts: &attempt_counts,
    };
    let reader = V3SessionGlobalSchedulingReader {
        session: session_availability,
        global: global_availability,
    };
    target.select_available_with_health_and_request_scope(
        expanded,
        &reader,
        now_ms,
        deterministic_sample,
        active,
        &request_scope,
    )
}

fn active_selection_invalidation(
    selection: &routecodex_v3_target::V3ActiveKeySelection,
    candidate: &V3TargetCandidate,
    expanded: Option<&V3Target09CandidateSetExpanded>,
    keys: &routecodex_v3_target::V3ActiveKeySelectionState,
    health: &V3ProviderFailureRuntimeHealth,
    session: &V3ProviderFailureSessionScope,
    now_ms: u64,
) -> Option<V3SelectionInvalidation> {
    let session_reader = health.session_bound_availability(session);
    let reader = V3SessionGlobalSchedulingReader {
        session: &session_reader,
        global: health,
    };
    let projection = reader.scheduling_projection_for_interface(
        routecodex_v3_provider_responses::V3ProviderKeyRef::new(
            &candidate.provider_id,
            &candidate.auth_alias,
            &candidate.model_id,
        ),
        &candidate.interface_id,
        candidate.priority,
        candidate.weight,
        now_ms,
    );
    let cooled_fallback_allowed = !projection.available
        && V3TargetInterpreter::ignores_single_candidate_automatic_cooldown(
            1,
            &projection.blocked_scopes,
        )
        && expanded.is_some_and(|expanded| {
            let selected_key = v3_relay_provider_candidate_key(candidate);
            let admitted_count = V3TargetInterpreter::admitted_candidate_count(expanded, now_ms);
            let has_available_alternative = expanded.candidates.iter().any(|other| {
                v3_relay_provider_candidate_key(other) != selected_key
                    && V3TargetInterpreter::candidate_admitted(other, now_ms)
                    && reader
                        .scheduling_projection_for_interface(
                            routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                                &other.provider_id,
                                &other.auth_alias,
                                &other.model_id,
                            ),
                            &other.interface_id,
                            other.priority,
                            other.weight,
                            now_ms,
                        )
                        .available
            });
            admitted_count == 1 || !has_available_alternative
        });
    match (
        projection.available,
        cooled_fallback_allowed,
        keys.selection_current(selection),
    ) {
        (false, false, _) => Some(V3SelectionInvalidation::Unavailable),
        (_, _, false) => Some(V3SelectionInvalidation::OccurrenceChanged),
        (_, _, true) => None,
    }
}

struct V3SessionGlobalSchedulingReader<'health> {
    session: &'health dyn V3ProviderAvailabilityReader,
    global: &'health V3ProviderFailureRuntimeHealth,
}

impl V3ProviderSchedulingReader for V3SessionGlobalSchedulingReader<'_> {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let routecodex_v3_provider_responses::V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        let mut projection = self.global.scheduling_projection_for_interface(
            routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                provider_id,
                auth_alias,
                model_id,
            ),
            interface_id,
            priority,
            base_weight,
            now_ms,
        );
        let session = self.session.availability_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        );
        projection.blocked_scopes.extend(session.blocked_scopes);
        projection.available = projection.available && session.available;
        projection
    }

    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        self.global
            .scheduling_cooldown_until_ms_for_interface(key_ref, interface_id)
    }

    fn scheduling_is_manual_hold_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        self.global
            .scheduling_is_manual_hold_for_interface(key_ref, interface_id, now_ms)
    }

    fn scheduling_has_manual_hold_entry_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        self.global
            .scheduling_has_manual_hold_entry_for_interface(key_ref, interface_id)
    }

    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        self.scheduling_projection_for_interface(
            routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                provider_id,
                auth_alias,
                model_id,
            ),
            "default",
            priority,
            base_weight,
            now_ms,
        )
    }
}

#[derive(Debug, Clone)]
pub struct V3ProviderFailureRuntimeHealth {
    store: V3ProviderHealthStore,
    #[cfg(test)]
    action_gate: V3ProviderActionGate,
    probe_owner: std::sync::Arc<std::sync::Mutex<Option<probe_lifecycle::V3ManagedProbeSender>>>,
    observation_clock: Option<Arc<dyn V3ProviderHealthObservationClock>>,
    turn_limits: Arc<std::sync::Mutex<V3ConversationTurnLimits>>,
    pub(crate) learned_compat:
        Arc<std::sync::Mutex<BTreeMap<String, Arc<provider_compat_core::LearnedCompatDenylist>>>>,
}

type V3TurnLimitScope = (String, String, String);

#[derive(Debug, Default)]
struct V3ConversationTurnLimits {
    generation: u64,
    blocked: BTreeMap<V3TurnLimitScope, BTreeMap<String, u64>>,
}

impl V3ConversationTurnLimits {
    fn scope_key(scope: &V3ProviderFailureSessionScope) -> V3TurnLimitScope {
        (
            scope.server_id().to_owned(),
            scope.routing_group().to_owned(),
            scope.session_id().to_owned(),
        )
    }
}

impl V3ProviderFailureRuntimeHealth {
    pub(crate) fn provider_blocked_until_compact(
        &self,
        scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
    ) -> bool {
        scope.is_client_session()
            && self
                .turn_limits
                .lock()
                .unwrap()
                .blocked
                .get(&V3ConversationTurnLimits::scope_key(scope))
                .is_some_and(|providers| providers.contains_key(provider_id))
    }

    pub(crate) fn record_session_turn_limit(
        &self,
        scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
    ) {
        if scope.is_client_session() {
            let mut limits = self.turn_limits.lock().unwrap();
            limits.generation += 1;
            let generation = limits.generation;
            limits
                .blocked
                .entry(V3ConversationTurnLimits::scope_key(scope))
                .or_default()
                .insert(provider_id.to_owned(), generation);
        }
    }

    pub(crate) fn compaction_turn_limit_generation(
        &self,
        scope: &V3ProviderFailureSessionScope,
    ) -> Option<u64> {
        scope
            .is_client_session()
            .then(|| self.turn_limits.lock().unwrap().generation)
    }

    pub(crate) fn clear_turn_limits_after_compaction(
        &self,
        scope: &V3ProviderFailureSessionScope,
        through_generation: u64,
        _receipt: &crate::nodes::V3AttemptSuccessReceipt,
    ) {
        let mut limits = self.turn_limits.lock().unwrap();
        let key = V3ConversationTurnLimits::scope_key(scope);
        if let Some(providers) = limits.blocked.get_mut(&key) {
            providers.retain(|_, generation| *generation > through_generation);
            if providers.is_empty() {
                limits.blocked.remove(&key);
            }
        }
    }
}

/// Observation time belongs to the health owner. Request residence and actual
/// transport time remain independent of this injected dependency.
pub trait V3ProviderHealthObservationClock: std::fmt::Debug + Send + Sync {
    fn now_epoch_ms(&self) -> u64;
}

impl V3ProviderFailureRuntimeHealth {
    pub fn with_observation_clock(
        mut self,
        clock: Arc<dyn V3ProviderHealthObservationClock>,
    ) -> Self {
        self.observation_clock = Some(clock);
        self
    }

    pub(crate) fn observation_now_ms(&self, supplied_now_ms: u64) -> u64 {
        self.observation_clock
            .as_ref()
            .map_or(supplied_now_ms, |clock| clock.now_epoch_ms())
    }
}

impl V3ProviderSchedulingReader for V3ProviderFailureRuntimeHealth {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let routecodex_v3_provider_responses::V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        let now_ms = self.observation_now_ms(now_ms);
        let mut projection = self.store.scheduling_projection_for_interface(
            routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                provider_id,
                auth_alias,
                model_id,
            ),
            interface_id,
            priority,
            base_weight,
            now_ms,
        );
        let availability = V3ProviderAvailabilityReader::availability_for_interface(
            self,
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        );
        if !availability.available {
            projection.available = false;
        }
        projection
            .blocked_scopes
            .extend(availability.blocked_scopes);
        projection
    }

    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        self.store
            .scheduling_cooldown_until_ms_for_interface(key_ref, interface_id)
    }

    fn scheduling_is_manual_hold_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        self.store
            .scheduling_is_manual_hold_for_interface(key_ref, interface_id, now_ms)
    }

    fn scheduling_has_manual_hold_entry_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        self.store
            .scheduling_has_manual_hold_entry_for_interface(key_ref, interface_id)
    }

    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        self.scheduling_projection_for_interface(
            routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                provider_id,
                auth_alias,
                model_id,
            ),
            "default",
            priority,
            base_weight,
            now_ms,
        )
    }
}

pub(crate) struct V3SessionGlobalAvailabilityReader {
    session: V3ProviderSessionAvailabilityReader,
    health: V3ProviderFailureRuntimeHealth,
}

impl V3ProviderAvailabilityReader for V3SessionGlobalAvailabilityReader {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.session.availability_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            self.health.observation_now_ms(now_ms),
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

#[path = "provider_failure_runtime_policy_health.rs"]
mod health;
#[path = "provider_precool_hold.rs"]
mod precool_hold;

impl From<V3ProviderHealthStore> for V3ProviderFailureRuntimeHealth {
    fn from(store: V3ProviderHealthStore) -> Self {
        Self {
            store,
            probe_owner: Default::default(),
            observation_clock: None,
            turn_limits: Default::default(),
            learned_compat: Default::default(),
            #[cfg(test)]
            action_gate: V3ProviderActionGate::default(),
        }
    }
}

impl V3ProviderAvailabilityReader for V3ProviderFailureRuntimeHealth {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            self.observation_now_ms(now_ms),
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

/// Shared Direct + Relay successor-candidate observation table.
/// Observes eligible untried successors without mutating queue turns or session choices.
pub(crate) struct V3FailureSuccessorObservation {
    pub(crate) remaining: usize,
    pub(crate) next_provider_key: Option<String>,
    pub(crate) retry_alternative: Option<V3Target10ConcreteProviderSelected>,
    pub(crate) eligible_active_candidate: Option<(V3TargetCandidate, bool)>,
    #[cfg(test)]
    pub(crate) exhausted_attempted_candidates: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn observe_v3_failure_successor_candidates<R: V3ProviderAvailabilityReader>(
    expanded: &V3Target09CandidateSetExpanded,
    availability: &R,
    provider_health: &V3ProviderFailureRuntimeHealth,
    failed_candidates: &BTreeMap<String, u8>,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    failure_session_scope: &V3ProviderFailureSessionScope,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    now_ms: u64,
    deterministic_sample: u64,
) -> V3FailureSuccessorObservation {
    if !expanded.active_pools.is_empty() || !expanded.account_rotation_initial_aliases.is_empty() {
        let observed = observe_v3_target_successors(
            expanded,
            availability,
            provider_health,
            failed_candidates,
            recovery_control,
            failure_session_scope,
            active_keys,
            now_ms,
        );
        let identities = observed
            .iter()
            .flat_map(|entry| entry.identities.iter())
            .collect::<BTreeSet<_>>();
        let next_provider_key = identities.first().map(|identity| {
            v3_relay_provider_candidate_key_parts_for_interface(
                &identity.provider_id,
                &identity.interface_id,
                Some(&identity.auth_alias),
                Some(&identity.model_id),
            )
        });
        let eligible_active_candidate = observed.iter().find_map(|entry| {
            expanded
                .candidates
                .iter()
                .find(|candidate| entry.identities.contains(&candidate.active_key_identity()))
                .map(|candidate| (candidate.clone(), entry.occurrence.pool_id == "default"))
        });
        return V3FailureSuccessorObservation {
            remaining: identities.len(),
            next_provider_key,
            retry_alternative: None,
            eligible_active_candidate,
            #[cfg(test)]
            exhausted_attempted_candidates: Vec::new(),
        };
    }
    match select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded.clone(),
        failure_session_scope,
        availability,
        provider_health,
        failed_candidates,
        recovery_control,
        now_ms,
        deterministic_sample,
        None,
    ) {
        Ok(selected) => V3FailureSuccessorObservation {
            remaining: 1,
            next_provider_key: Some(v3_relay_provider_candidate_key(&selected.candidate)),
            retry_alternative: Some(selected),
            eligible_active_candidate: None,
            #[cfg(test)]
            exhausted_attempted_candidates: Vec::new(),
        },
        Err(_exhausted) => V3FailureSuccessorObservation {
            remaining: 0,
            next_provider_key: None,
            retry_alternative: None,
            eligible_active_candidate: None,
            #[cfg(test)]
            exhausted_attempted_candidates: _exhausted.attempted_candidates,
        },
    }
}

async fn reselect_from_captured_target_plan(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: &V3Target10ConcreteProviderSelected,
    request_local_excluded_candidates: &mut BTreeMap<String, u8>,
    now_ms: u64,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
) -> V3RelayProviderSuccessorObservation {
    let expanded = match context.captured_target_09 {
        Some(expanded) => expanded.clone(),
        None => {
            let target = V3TargetInterpreter::default();
            let classified = target.classify_kind(selected.route.clone());
            match target.expand_candidates(
                context.manifest,
                classified,
                context.deterministic_sample,
            ) {
                Ok(expanded) => expanded,
                Err(error) => {
                    return V3RelayProviderSuccessorObservation::Resolution(
                        match target_resolution_source(
                            "V3Target09CandidateSetExpanded",
                            "captured_target_plan_expansion_failed",
                            error,
                        ) {
                            Ok(failure) => V3RelayProviderTargetResolution::Failed(failure),
                            Err(fault) => V3RelayProviderTargetResolution::OperatorFault(fault),
                        },
                    );
                }
            }
        }
    };
    if let Some(control) = context.recovery_control {
        control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    }
    let observed = observe_v3_failure_successor_candidates(
        &expanded,
        &context
            .provider_health
            .session_bound_availability(&context.failure_session_scope),
        context.provider_health,
        request_local_excluded_candidates,
        context.recovery_control,
        &context.failure_session_scope,
        active_keys,
        now_ms,
        context.deterministic_sample,
    );
    if let Some((candidate, default_pool)) = observed.eligible_active_candidate {
        return V3RelayProviderSuccessorObservation::Eligible {
            candidate,
            default_pool,
        };
    }
    V3RelayProviderSuccessorObservation::Resolution(match observed.retry_alternative {
        Some(selected) => V3RelayProviderTargetResolution::Selected(selected),
        None => V3RelayProviderTargetResolution::Exhausted {
            #[cfg(test)]
            attempted_candidates: observed.exhausted_attempted_candidates,
        },
    })
}

fn v3_relay_provider_policy_ordinary_error(
    error: impl Into<String>,
) -> Result<String, V3RelayErrorOperatorFault> {
    Ok(error.into())
}

#[cfg(test)]
pub(crate) async fn run_v3_relay_provider_failure_policy(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: V3Target10ConcreteProviderSelected,
    source_stage: &'static str,
    status: u16,
    error_type: Option<String>,
    message: String,
    matched_policy_directive: Option<&V3ProviderErrorActionPolicyManifest>,
    state: &mut V3RelayProviderFailurePolicyState<'_>,
) -> Result<V3RelayProviderFailurePolicyResult, Result<String, V3RelayErrorOperatorFault>> {
    run_v3_relay_provider_failure_policy_with_response_source(
        context,
        selected,
        source_stage,
        status,
        error_type,
        message,
        matched_policy_directive,
        state,
        None,
        None,
        None,
        None,
    )
    .await
}

#[cfg(test)]
pub(crate) async fn run_v3_relay_provider_failure_policy_with_response_source(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: V3Target10ConcreteProviderSelected,
    source_stage: &'static str,
    status: u16,
    error_type: Option<String>,
    message: String,
    matched_policy_directive: Option<&V3ProviderErrorActionPolicyManifest>,
    state: &mut V3RelayProviderFailurePolicyState<'_>,
    response_processing_code: Option<routecodex_v3_error::V3InternalErrorCode>,
    attempt_source: Option<V3Error01SourceRaised>,
    provider_status: Option<u16>,
    provider_body_read_failure: Option<&str>,
) -> Result<V3RelayProviderFailurePolicyResult, Result<String, V3RelayErrorOperatorFault>> {
    run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
        context,
        selected,
        source_stage,
        status,
        error_type,
        message,
        matched_policy_directive,
        state,
        response_processing_code,
        attempt_source,
        provider_status,
        provider_body_read_failure,
        None,
    )
    .await
}

pub(crate) struct V3SharedProviderFailureHealthInput<'a> {
    pub(crate) provider_health: &'a V3ProviderFailureRuntimeHealth,
    pub(crate) recovery_control: Option<&'a crate::execution_control::V3RequestExecutionControl>,
    pub(crate) selected: &'a V3Target10ConcreteProviderSelected,
    pub(crate) candidate_key: &'a str,
    pub(crate) source_kind: &'a V3ErrorSourceKind,
    pub(crate) provider_http_status: Option<u16>,
    pub(crate) is_response_processing_failure: bool,
    pub(crate) is_health_neutral_failure: bool,
    pub(crate) session_turn_limit_rejected: bool,
    pub(crate) cancel_recovery_trial: bool,
    pub(crate) has_alternative: bool,
    pub(crate) reason: Option<&'a str>,
    pub(crate) failure_now_ms: u64,
}

pub(crate) fn apply_v3_session_turn_limit_and_trial_cancel(
    provider_health: &V3ProviderFailureRuntimeHealth,
    failure_session_scope: &V3ProviderFailureSessionScope,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    selected: &V3Target10ConcreteProviderSelected,
    session_turn_limit_rejected: bool,
    cancel_recovery_trial: bool,
) -> Result<(), String> {
    if session_turn_limit_rejected {
        provider_health
            .record_session_turn_limit(failure_session_scope, &selected.candidate.provider_id);
    }
    if cancel_recovery_trial {
        if let Some(control) = recovery_control {
            control
                .cancel_business_recovery_trial(
                    &selected.candidate.provider_id,
                    &selected.candidate.interface_id,
                    &selected.candidate.auth_alias,
                    &selected.candidate.model_id,
                )
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderHealthDecisionFact {
    SessionTurnLimitRejected,
    ResponseProcessingFailure,
    RequestLocalProviderCompat,
    RecoveryTrialFailedWithAlternative,
    LastCandidateTerminal,
    RealFailureWithAlternative,
}

#[allow(dead_code)]
struct ProviderHealthDecisionRule {
    state: &'static str,
    fact: &'static str,
    op: &'static str,
    escalation: &'static str,
    fact_kind: ProviderHealthDecisionFact,
    neutral_state: Option<&'static str>,
}

// @table:decisions object=ProviderAttempt module=failure-policy
const PROVIDER_HEALTH_DECISION_TABLE: &[ProviderHealthDecisionRule] = &[
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "SessionTurnLimitRejected",
        op: "KeepHealthNeutral",
        escalation: "record_session_turn_limit",
        fact_kind: ProviderHealthDecisionFact::SessionTurnLimitRejected,
        neutral_state: Some("session_turn_limit_exceeded"),
    },
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "ResponseProcessingFailure",
        op: "KeepHealthNeutral",
        escalation: "none",
        fact_kind: ProviderHealthDecisionFact::ResponseProcessingFailure,
        neutral_state: Some("request_local_response_processing"),
    },
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "RequestLocalProviderCompat",
        op: "KeepHealthNeutral",
        escalation: "interrupt_http_403_streak_if_non_403",
        fact_kind: ProviderHealthDecisionFact::RequestLocalProviderCompat,
        neutral_state: Some("request_local_provider_compat"),
    },
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "RecoveryTrialFailedWithAlternative",
        op: "KeepHealthNeutral",
        escalation: "settle_business_recovery_failure",
        fact_kind: ProviderHealthDecisionFact::RecoveryTrialFailedWithAlternative,
        neutral_state: Some("recovery_trial_failed"),
    },
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "LastCandidateTerminal",
        op: "KeepHealthNeutral",
        escalation: "project_last_candidate_terminal",
        fact_kind: ProviderHealthDecisionFact::LastCandidateTerminal,
        neutral_state: Some("last_candidate_terminal"),
    },
    ProviderHealthDecisionRule {
        state: "AttemptFailed",
        fact: "RealFailureWithAlternative",
        op: "RecordProviderFailure",
        escalation: "mutate_provider_health",
        fact_kind: ProviderHealthDecisionFact::RealFailureWithAlternative,
        neutral_state: None,
    },
];

/// Shared Direct + Relay provider-failure health settlement precheck.
/// Settles any active business recovery trial, interrupts HTTP 403 streaks on
/// non-403 real HTTP responses when an alternative exists, and returns
/// `Ok(Some(neutral_record))` when health must stay neutral or `Ok(None)` when
/// the caller should record a real health mutation.
pub(crate) fn settle_v3_provider_failure_health_precheck(
    input: &V3SharedProviderFailureHealthInput<'_>,
) -> Result<Option<V3ProviderFailureRecord>, String> {
    let trial_failed = match input
        .recovery_control
        .filter(|_| !input.cancel_recovery_trial)
    {
        Some(control) if !matches!(input.source_kind, V3ErrorSourceKind::ClientDisconnect) => {
            input.provider_health.settle_business_recovery_failure(
                control,
                &input.selected.candidate.provider_id,
                &input.selected.candidate.interface_id,
                &input.selected.candidate.auth_alias,
                &input.selected.candidate.model_id,
                input.failure_now_ms,
                input.has_alternative,
            )?
        }
        _ => false,
    };
    if input.has_alternative
        && !trial_failed
        && !input.session_turn_limit_rejected
        && input.is_health_neutral_failure
        && matches!(input.provider_http_status, Some(400..=402 | 404..=599))
    {
        input.provider_health.store().interrupt_http_403_streak(
            &input.selected.candidate.provider_id,
            &input.selected.candidate.interface_id,
            &input.selected.candidate.auth_alias,
            &input.selected.candidate.model_id,
        )?;
    }
    let fact_kind = if input.session_turn_limit_rejected {
        ProviderHealthDecisionFact::SessionTurnLimitRejected
    } else if input.is_response_processing_failure {
        ProviderHealthDecisionFact::ResponseProcessingFailure
    } else if input.is_health_neutral_failure {
        ProviderHealthDecisionFact::RequestLocalProviderCompat
    } else if trial_failed && input.has_alternative {
        ProviderHealthDecisionFact::RecoveryTrialFailedWithAlternative
    } else if !input.has_alternative {
        ProviderHealthDecisionFact::LastCandidateTerminal
    } else {
        ProviderHealthDecisionFact::RealFailureWithAlternative
    };
    let neutral_state = PROVIDER_HEALTH_DECISION_TABLE
        .iter()
        .find(|row| row.fact_kind == fact_kind)
        .and_then(|row| row.neutral_state);
    Ok(neutral_state.map(|state| V3ProviderFailureRecord {
        scope_label: input.candidate_key.to_string(),
        provider_key: input.candidate_key.to_string(),
        state: state.to_string(),
        failure_count: 0,
        cooldown_until_ms: None,
        reason: input.reason.map(str::to_string),
    }))
}

pub(crate) struct V3DirectHealthAndSuccessorsInput<'a, R: V3ProviderAvailabilityReader + ?Sized> {
    pub(crate) manifest: Option<&'a V3Config05ManifestPublished>,
    pub(crate) failure_session_scope: &'a V3ProviderFailureSessionScope,
    pub(crate) provider_health: &'a V3ProviderFailureRuntimeHealth,
    pub(crate) recovery_control: Option<&'a crate::execution_control::V3RequestExecutionControl>,
    pub(crate) availability: &'a R,
    pub(crate) expanded: &'a V3Target09CandidateSetExpanded,
    pub(crate) selected: &'a V3Target10ConcreteProviderSelected,
    pub(crate) source: &'a V3Error01SourceRaised,
    pub(crate) status: u16,
    pub(crate) candidate_key: &'a str,
    pub(crate) failure_now_ms: u64,
    pub(crate) active_keys: Option<&'a routecodex_v3_target::V3ActiveKeySelectionState>,
    pub(crate) failed_candidates: &'a mut BTreeMap<String, u8>,
    pub(crate) session_turn_limit_rejected: bool,
    pub(crate) frame_failure: bool,
    pub(crate) is_response_processing_failure: bool,
    pub(crate) is_health_neutral_failure: bool,
    pub(crate) provider_http_status: Option<u16>,
}

pub(crate) struct V3DirectHealthAndSuccessorsOutcome {
    pub(crate) observed: V3FailureSuccessorObservation,
    pub(crate) health_record: V3ProviderFailureRecord,
}

/// Shared Direct failure health precheck, compact-block filtering, successor
/// observation, and health mutation entry.
pub(crate) fn settle_v3_direct_health_and_successors<R: V3ProviderAvailabilityReader>(
    input: V3DirectHealthAndSuccessorsInput<'_, R>,
) -> Result<
    V3DirectHealthAndSuccessorsOutcome,
    Result<(&'static str, String), V3RelayErrorOperatorFault>,
> {
    let cancel_recovery_trial = input.session_turn_limit_rejected || input.frame_failure;
    apply_v3_session_turn_limit_and_trial_cancel(
        input.provider_health,
        input.failure_session_scope,
        input.recovery_control,
        input.selected,
        input.session_turn_limit_rejected,
        cancel_recovery_trial,
    )
    .map_err(|error| Ok(("V3ProviderHealthStateMutated", error)))?;
    if let Some(control) = input.recovery_control {
        control.record_dispatched_provider_failure(&input.selected.candidate.provider_id);
    }
    let mut failed_with_current = input.failed_candidates.clone();
    if input.selected.route.estimated_history_turns.is_some() {
        for candidate in input.expanded.candidates.iter().filter(|candidate| {
            input
                .provider_health
                .provider_blocked_until_compact(input.failure_session_scope, &candidate.provider_id)
        }) {
            failed_with_current.insert(
                v3_relay_provider_candidate_key(candidate),
                routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
            );
        }
    }
    let observed = observe_v3_failure_successor_candidates(
        input.expanded,
        input.availability,
        input.provider_health,
        &failed_with_current,
        input.recovery_control,
        input.failure_session_scope,
        input.active_keys,
        input.failure_now_ms,
        0,
    );
    let final_eligible = observed.remaining == 0 && observed.next_provider_key.is_none();
    let reason = (!input.source.message.trim().is_empty()).then_some(input.source.message.as_str());
    let health_record =
        match settle_v3_provider_failure_health_precheck(&V3SharedProviderFailureHealthInput {
            provider_health: input.provider_health,
            recovery_control: input.recovery_control,
            selected: input.selected,
            candidate_key: input.candidate_key,
            source_kind: &input.source.source_kind,
            provider_http_status: input.provider_http_status,
            is_response_processing_failure: input.is_response_processing_failure,
            is_health_neutral_failure: input.is_health_neutral_failure,
            session_turn_limit_rejected: input.session_turn_limit_rejected,
            cancel_recovery_trial,
            has_alternative: !final_eligible,
            reason,
            failure_now_ms: input.failure_now_ms,
        })
        .map_err(|error| Ok(("V3ProviderHealthStateMutated", error)))?
        {
            Some(record) => record,
            None => input
                .provider_health
                .record_provider_failure_record_from_source_with_policy_for_interface(
                    input.manifest,
                    input.failure_session_scope,
                    &input.selected.candidate.provider_id,
                    &input.selected.candidate.interface_id,
                    Some(&input.selected.candidate.provider_type),
                    Some(&input.selected.candidate.auth_alias),
                    Some(&input.selected.candidate.model_id),
                    input.source,
                    input.status,
                    input.failure_now_ms,
                )
                .map_err(|msg| Ok(("V3ProviderHealthStateMutated", msg)))?,
        };
    Ok(V3DirectHealthAndSuccessorsOutcome {
        observed,
        health_record,
    })
}

pub(crate) async fn run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: V3Target10ConcreteProviderSelected,
    source_stage: &'static str,
    status: u16,
    error_type: Option<String>,
    message: String,
    matched_policy_directive: Option<&V3ProviderErrorActionPolicyManifest>,
    state: &mut V3RelayProviderFailurePolicyState<'_>,
    response_processing_code: Option<routecodex_v3_error::V3InternalErrorCode>,
    attempt_source: Option<V3Error01SourceRaised>,
    provider_status: Option<u16>,
    provider_body_read_failure: Option<&str>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
) -> Result<V3RelayProviderFailurePolicyResult, Result<String, V3RelayErrorOperatorFault>> {
    let candidate_key = v3_relay_provider_candidate_key(&selected.candidate);
    // The external classification belongs to a real upstream HTTP status: the
    // legacy source code is `provider_http_{status}` and the external link code
    // remains `HTTP_{status}`. Active episodes also retain the actual Provider
    // error category so Error can distinguish quota/auth from ordinary429.
    let is_real_http_failure = provider_status == Some(status);
    let ordinary_request = selected.route.estimated_history_turns.is_some();
    let session_turn_limit_rejected = ordinary_request
        && is_real_http_failure
        && state.last_external_http.as_ref().is_some_and(
            routecodex_v3_error::V3ExternalHttpWitness::is_session_turn_limit_rejection,
        );
    apply_v3_session_turn_limit_and_trial_cancel(
        context.provider_health,
        &context.failure_session_scope,
        context.recovery_control,
        &selected,
        session_turn_limit_rejected,
        session_turn_limit_rejected,
    )
    .map_err(v3_relay_provider_policy_ordinary_error)?;
    let external_error_type = if is_real_http_failure {
        if active_keys.is_some() && selected.active_selection.is_some() {
            error_type
                .clone()
                .or_else(|| Some(format!("provider_http_{status}")))
        } else {
            Some(format!("provider_http_{status}"))
        }
    } else {
        error_type.clone()
    };
    let external_link_code = is_real_http_failure.then(|| format!("HTTP_{status}"));
    // Permanent request exclusions are recorded only after classification.
    // Recoverable failures remain owned by typed observation/health state.
    // Preserve the original typed Error01 source of this provider attempt before
    // the Error05 decision consumes it, so a later target-resolution failure
    // cannot erase the provider cause that actually began this attempt.
    let (mut attempt_source_projection, mut attempt_source) =
        if let Some(mut source) = attempt_source {
            if let Some(external) = source.external_error.as_mut() {
                external.status = external.status.or(provider_status);
            }
            serde_json::to_value(&source)
                .map(|projection| (projection, source.clone()))
                .map_err(|error| {
                    relay_error_operator_fault(
                        "relay_error_operator_sdk_failure",
                        format!("failed to serialize V3Error01SourceRaised: {error}"),
                        Some(source),
                    )
                })
        } else if let Some(code) = response_processing_code {
            raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                source_stage,
                error_type
                    .as_deref()
                    .unwrap_or("relay_response_processing_failure"),
                &message,
                V3Err01SourceInput::Internal(code),
            )
        } else {
            build_v3_relay_provider_attempt_source(
                &selected,
                source_stage,
                external_error_type.as_deref(),
                &message,
                provider_status,
                external_link_code.as_deref(),
            )
        }
        .map_err(Err)?;
    if active_keys.is_some() && selected.active_selection.is_some() {
        attempt_source =
            routecodex_v3_error::normalize_v3_active_key_failure_source(attempt_source, true);
        attempt_source_projection = serde_json::to_value(&attempt_source).map_err(|error| {
            Err(relay_error_operator_fault(
                "relay_error_operator_sdk_failure",
                error.to_string(),
                Some(attempt_source.clone()),
            ))
        })?;
    }
    let matched_policy = matched_policy_directive.or_else(|| {
        find_matching_provider_error_policy(
            context.manifest,
            context.failure_session_scope.routing_group(),
            &selected.candidate.provider_id,
            Some(&selected.candidate.provider_type),
            Some(&selected.candidate.model_id),
            status,
            error_type.as_deref(),
            &message,
        )
    });
    let reason = (!message.trim().is_empty()).then_some(message.as_str());
    let is_response_processing_failure =
        routecodex_v3_error::is_v3_recoverable_response_processing_source(&attempt_source);
    let is_request_local_compat_failure = session_turn_limit_rejected
        || is_response_processing_failure
        || provider_body_read_failure.is_some()
        || (!(is_real_http_failure && status == 403)
            && is_health_neutral_request_compat_failure(source_stage, error_type.as_deref()));
    account_rotation::observe_upstream_stream_failure(
        &selected,
        active_keys,
        context.recovery_control,
        &attempt_source,
        state.failed_candidates,
    );
    let resolution = reselect_from_captured_target_plan(
        context,
        &selected,
        state.failed_candidates,
        v3_relay_provider_policy_now_epoch_ms().map_err(v3_relay_provider_policy_ordinary_error)?,
        active_keys,
    )
    .await;
    let has_alternative = matches!(
        &resolution,
        V3RelayProviderSuccessorObservation::Eligible { .. }
            | V3RelayProviderSuccessorObservation::Resolution(
                V3RelayProviderTargetResolution::Selected(_)
            )
    );
    // Resolve another eligible identity before any health mutation. A terminal
    // attempt publishes diagnostics only; it does not update health or actions.
    // The last or only eligible candidate stays health-neutral for every
    // provider failure class.
    let precheck_now_ms =
        v3_relay_provider_policy_now_epoch_ms().map_err(v3_relay_provider_policy_ordinary_error)?;
    let health_record =
        match settle_v3_provider_failure_health_precheck(&V3SharedProviderFailureHealthInput {
            provider_health: context.provider_health,
            recovery_control: context.recovery_control,
            selected: &selected,
            candidate_key: &candidate_key,
            source_kind: &attempt_source.source_kind,
            provider_http_status: is_real_http_failure.then_some(status),
            is_response_processing_failure,
            is_health_neutral_failure: is_request_local_compat_failure,
            session_turn_limit_rejected,
            cancel_recovery_trial: session_turn_limit_rejected,
            has_alternative,
            reason,
            failure_now_ms: precheck_now_ms,
        })
        .map_err(v3_relay_provider_policy_ordinary_error)?
        {
            Some(record) => record,
            None if is_real_http_failure && (400..=599).contains(&status) => {
                let health_source = V3Error01SourceRaised {
                    code: error_type
                        .as_deref()
                        .unwrap_or(&attempt_source.code)
                        .to_owned(),
                    ..attempt_source.clone()
                };
                context
                    .provider_health
                    .record_provider_failure_record_from_source_for_interface(
                        &context.failure_session_scope,
                        &selected.candidate.provider_id,
                        &selected.candidate.interface_id,
                        Some(&selected.candidate.auth_alias),
                        Some(&selected.candidate.model_id),
                        &health_source,
                        v3_relay_provider_policy_now_epoch_ms()
                            .map_err(v3_relay_provider_policy_ordinary_error)?,
                    )
                    .map_err(v3_relay_provider_policy_ordinary_error)?
            }
            None => context
                .provider_health
                .record_provider_failure_record_with_policy_for_interface(
                    matched_policy,
                    context.manifest,
                    &context.failure_session_scope,
                    &selected.candidate.provider_id,
                    &selected.candidate.interface_id,
                    Some(&selected.candidate.provider_type),
                    Some(&selected.candidate.auth_alias),
                    Some(&selected.candidate.model_id),
                    reason,
                    source_stage,
                    status,
                    error_type.as_deref(),
                    &message,
                    v3_relay_provider_policy_now_epoch_ms()
                        .map_err(v3_relay_provider_policy_ordinary_error)?,
                )?,
        };
    macro_rules! finish_relay_policy_result {
        (
            remaining: $remaining:expr,
            default_pool: $default_pool:expr,
            retry_selected: $retry_selected:expr,
            action: $action:expr,
            next_provider_key: $next_provider_key:expr $(,)?
        ) => {{
            let (decision_projection, decision) = build_v3_relay_provider_error_05_decision(
                &selected,
                attempt_source_projection,
                attempt_source.clone(),
                $remaining,
                $default_pool,
                false,
                None,
                false,
            )
            .map_err(Err)?;
            return Ok(V3RelayProviderFailurePolicyResult {
                terminal_projection: terminal_projection_for(
                    decision_projection,
                    &decision,
                    matched_policy,
                )
                .map_err(Err)?,
                terminal_disposition: terminal_disposition_for(
                    &decision,
                    state,
                    provider_body_read_failure,
                ),
                decision,
                retry_selected: $retry_selected,
                event: build_v3_relay_provider_failure_policy_event(
                    V3RelayProviderFailurePolicyEventInput {
                        candidate: selected.candidate,
                        status,
                        error_type,
                        message,
                        health_record,
                        action: $action,
                        next_provider_key: $next_provider_key,
                        wait_ms: None,
                        diagnostic_source: attempt_source,
                    },
                ),
            });
        }};
    }
    let resolution = match resolution {
        V3RelayProviderSuccessorObservation::Eligible {
            candidate,
            default_pool,
        } => {
            state.trace.push("V3TargetLocalReselected");
            // Observation never creates a dispatch target. Plan execution
            // obtains the supplying occurrence and witness from Target.
            finish_relay_policy_result!(
                remaining: usize::from(!default_pool),
                default_pool: default_pool,
                retry_selected: None,
                action: "switch_provider",
                next_provider_key: Some(v3_relay_provider_candidate_key(&candidate)),
            );
        }
        V3RelayProviderSuccessorObservation::Resolution(resolution) => resolution,
    };
    let route_resolution_proved_no_alternative = match resolution {
        V3RelayProviderTargetResolution::Selected(alternative) => {
            let alternative_key = v3_relay_provider_candidate_key(&alternative.candidate);
            if state
                .failed_candidates
                .get(&alternative_key)
                .copied()
                .unwrap_or(0)
                >= routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
            {
                return Err(v3_relay_provider_policy_ordinary_error(format!(
                    "provider failure reselection returned an exhausted candidate: {alternative_key}"
                )));
            }
            let default_pool = alternative.candidate.default_pool_member;
            state.trace.push("V3TargetLocalReselected");
            finish_relay_policy_result!(
                remaining: usize::from(!default_pool),
                default_pool: default_pool,
                retry_selected: Some(Box::new(alternative)),
                action: "switch_provider",
                next_provider_key: Some(alternative_key),
            );
        }
        V3RelayProviderTargetResolution::Exhausted { .. } => true,
        V3RelayProviderTargetResolution::Failed(source) => {
            let resolution_message = source.source.message.clone();
            let V3RelayProviderTargetResolutionFailure {
                projection: source_projection,
                source,
            } = source;
            let original_source = source.clone();
            let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
                source_projection,
                source,
                V3ErrorActionScope::None,
                0,
                false,
                false,
                None,
            )
            .map_err(|error| {
                Err(relay_error_operator_fault(
                    "relay_error_operator_sdk_failure",
                    error.message,
                    Some(original_source),
                ))
            })?;
            let terminal_projection =
                terminal_projection_for(decision_projection, &decision, matched_policy)
                    .map_err(Err)?;
            return Ok(V3RelayProviderFailurePolicyResult {
                terminal_projection,
                terminal_disposition: None,
                decision,
                retry_selected: None,
                event: build_v3_relay_provider_failure_policy_event(
                    V3RelayProviderFailurePolicyEventInput {
                        candidate: selected.candidate,
                        status: 500,
                        error_type: Some("target_resolution_failure".to_string()),
                        message: resolution_message,
                        health_record,
                        action: "project_target_resolution_failure",
                        next_provider_key: None,
                        wait_ms: None,
                        diagnostic_source: attempt_source.clone(),
                    },
                ),
            });
        }
        V3RelayProviderTargetResolution::OperatorFault(fault) => {
            return Err(Err(fault));
        }
    };
    if is_request_local_compat_failure {
        finish_relay_policy_result!(
            remaining: 0,
            default_pool: false,
            retry_selected: None,
            action: "terminal_request_local_provider_compat_exhausted",
            next_provider_key: None,
        );
    }
    if !route_resolution_proved_no_alternative {
        return Err(v3_relay_provider_policy_ordinary_error(
            "target resolution did not prove route/default exhaustion before terminal Error05"
                .to_string(),
        ));
    }
    finish_relay_policy_result!(
        remaining: 0,
        default_pool: false,
        retry_selected: None,
        action: "terminal_route_and_default_exhausted",
        next_provider_key: None,
    );
}

fn terminal_disposition_for(
    decision: &V3Error05ExecutionDecision,
    state: &V3RelayProviderFailurePolicyState<'_>,
    provider_body_read_failure: Option<&str>,
) -> Option<routecodex_v3_error::V3ProviderTerminalDisposition> {
    decision.clone().try_into_terminal().ok().map(|terminal| {
        if terminal
            .execution()
            .exhaustion
            .local_action
            .classified
            .source
            .source_kind
            != V3ErrorSourceKind::ProviderFailure
        {
            return routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse;
        }
        let witness =
            state
                .last_external_http
                .clone()
                .map(|witness| match provider_body_read_failure {
                    Some(reason) => witness.with_body_read_failure(reason),
                    None => witness,
                });
        V3ErrorHandlingCenter::provider_terminal_disposition(terminal, witness)
    })
}

fn terminal_projection_for(
    decision_projection: Value,
    decision: &V3Error05ExecutionDecision,
    matched_policy: Option<&V3ProviderErrorActionPolicyManifest>,
) -> Result<Option<V3Error06ClientProjected>, V3RelayErrorOperatorFault> {
    let Some((_, mut projected)) =
        run_v3_error_06_terminal_projection_operator(decision_projection, decision.clone())
            .map_err(|error| {
                relay_error_operator_fault(
                    "relay_error_operator_sdk_failure",
                    error.message,
                    Some(decision.exhaustion.local_action.classified.source.clone()),
                )
            })?
    else {
        // A failed terminal proof is a legal nonterminal Error05 outcome.
        // It never enters Error06 and never commits a client projection.
        return Ok(None);
    };
    if !is_v3_provider_pool_exhausted(&decision.exhaustion) {
        if let Some(V3ProviderDispositionStepManifest::Project {
            public_code: Some(public_code),
            ..
        }) = matched_policy.and_then(|policy| {
            policy
                .path
                .iter()
                .rev()
                .find(|step| matches!(step, V3ProviderDispositionStepManifest::Project { .. }))
        }) {
            // Error06 owns the terminal HTTP status. Policy projection may only
            // customize the public error code without changing routing truth.
            if let Some(error) = projected
                .body
                .as_object_mut()
                .and_then(|body| body.get_mut("error"))
                .and_then(Value::as_object_mut)
            {
                error.insert("code".to_string(), Value::String(public_code.clone()));
            }
        }
    }
    Ok(Some(projected))
}

pub(crate) fn find_matching_provider_error_policy<'manifest>(
    manifest: &'manifest V3Config05ManifestPublished,
    routing_group: &str,
    provider_id: &str,
    provider_type: Option<&str>,
    model_id: Option<&str>,
    status: u16,
    error_type: Option<&str>,
    message: &str,
) -> Option<&'manifest V3ProviderErrorActionPolicyManifest> {
    manifest
        .error
        .provider_error_action_policy
        .iter()
        .find(|policy| {
            provider_error_policy_matches_source_message(
                policy,
                routing_group,
                provider_id,
                provider_type,
                model_id,
                status,
                error_type,
                message,
            )
        })
}

pub(crate) fn provider_failure_policy_from_error_policy_directive(
    policy: &V3ProviderErrorActionPolicyManifest,
    status: u16,
    recovery: V3ProviderRecoveryKind,
) -> Result<Option<V3ProviderFailurePolicy>, String> {
    let Some((scope, duration_ms, until_restart, step_threshold)) =
        policy.path.iter().find_map(|step| match step {
            V3ProviderDispositionStepManifest::Cooldown {
                scope,
                duration_ms,
                until_restart,
                failure_threshold,
                ..
            } => Some((*scope, *duration_ms, *until_restart, *failure_threshold)),
            _ => None,
        })
    else {
        return Ok(None);
    };
    let default_threshold = match recovery {
        V3ProviderRecoveryKind::IrrecoverableGlobalCooldown => {
            routecodex_v3_config::internal::v3_internal_health_policy().auth_quota_streak_threshold
        }
        _ => build_v3_provider_global_failure_policy(status)
            .map(|policy| policy.failure_threshold)
            .unwrap_or(routecodex_v3_error::V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD),
    };
    match scope {
        V3ProviderErrorActionScope::AuthKey | V3ProviderErrorActionScope::ProviderModel => {
            Ok(Some(V3ProviderFailurePolicy {
                failure_threshold: step_threshold.unwrap_or(default_threshold),
                cooldown_ms: duration_ms.unwrap_or(1),
                probe_interval_ms: 5_000,
                max_probe_interval_ms: None,
                long_probe_backoff: matches!(status, 401 | 402 | 403 | 503),
                until_restart: until_restart.unwrap_or(false),
                advisory_probe: false,
                cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
            }))
        }
        _ => Ok(None),
    }
}

fn build_v3_relay_provider_attempt_source(
    selected: &V3Target10ConcreteProviderSelected,
    source_stage: &'static str,
    error_type: Option<&str>,
    message: &str,
    provider_status: Option<u16>,
    external_link_code: Option<&str>,
) -> Result<(Value, V3Error01SourceRaised), V3RelayErrorOperatorFault> {
    let code = error_type.unwrap_or("provider_failure").to_string();
    // The numeric policy status also represents synthesized request/transport
    // failures. Only the separately captured HTTP witness proves an upstream
    // status, so Error01 must not claim this policy number as external HTTP.
    raise_v3_source_via_err01(
        V3ErrorSourceKind::ProviderFailure,
        source_stage,
        code.clone(),
        message,
        V3Err01SourceInput::External(V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: provider_status,
            code: Some(
                external_link_code
                    .map(str::to_string)
                    .unwrap_or_else(|| code.clone()),
            ),
            provider_id: Some(selected.candidate.provider_id.clone()),
            upstream_request_id: None,
            message: Some(message.to_string()),
        }),
    )
}

fn build_v3_relay_provider_error_05_decision(
    selected: &V3Target10ConcreteProviderSelected,
    source_projection: Value,
    source: V3Error01SourceRaised,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    recovery: Option<V3Error05RecoveryAdmissionWitness>,
    target_recovery_pending: bool,
) -> Result<(Value, V3Error05ExecutionDecision), V3RelayErrorOperatorFault> {
    let original_source = source.clone();
    crate::operation_runner::run_v3_error_02_to_05_decision_operators_with_target_recovery(
        source_projection,
        source,
        V3ErrorActionScope::ProviderKeyModel {
            provider_id: selected.candidate.provider_id.clone(),
            auth_alias: selected.candidate.auth_alias.clone(),
            model_id: selected.candidate.model_id.clone(),
        },
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        recovery,
        target_recovery_pending,
    )
    .map_err(|error| {
        relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            error.message,
            Some(original_source),
        )
    })
}

/// REQ03 Router owner: classify request facts and hit one opaque route target.
/// Target expands/selects concrete candidates afterward; this helper never reads health.
#[cfg(test)]
pub(crate) fn resolve_v3_relay_opaque_target_once(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    entry_kind: &str,
    endpoint_path: &str,
    body: &Value,
    deterministic_sample: u64,
) -> Result<V3Router07OpaqueTargetHitOnce, Result<V3Error01SourceRaised, V3RelayErrorOperatorFault>>
{
    resolve_v3_relay_opaque_target_with_history_images_with_projection(
        manifest,
        server_id,
        entry_kind,
        endpoint_path,
        body,
        deterministic_sample,
        false,
        false,
    )
    .map_err(|error| error.map(|failure| failure.source))
}

pub(crate) fn resolve_v3_relay_opaque_target_with_history_images(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    entry_kind: &str,
    endpoint_path: &str,
    body: &Value,
    deterministic_sample: u64,
    has_unprojected_history_images: bool,
    is_compaction: bool,
) -> Result<
    V3Router07OpaqueTargetHitOnce,
    Result<
        V3Error01SourceRaised,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
> {
    resolve_v3_relay_opaque_target_with_history_images_with_projection(
        manifest,
        server_id,
        entry_kind,
        endpoint_path,
        body,
        deterministic_sample,
        has_unprojected_history_images,
        is_compaction,
    )
    .map_err(|error| error.map(|failure| failure.source))
}

fn resolve_v3_relay_opaque_target_with_history_images_with_projection(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    entry_kind: &str,
    endpoint_path: &str,
    body: &Value,
    deterministic_sample: u64,
    has_unprojected_history_images: bool,
    is_compaction: bool,
) -> Result<
    V3Router07OpaqueTargetHitOnce,
    Result<
        V3RelayProviderTargetResolutionFailure,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
> {
    let facts = crate::nodes::build_v3_router_request_facts_for_resolve_target(
        body,
        entry_kind,
        endpoint_path,
        crate::configured_v3_longcontext_threshold_tokens(manifest, server_id),
        is_compaction,
        manifest,
    );
    let router = V3VirtualRouter::process_shared();
    let classified = router
        .classify_request_with_facts(manifest, server_id, endpoint_path, facts)
        .map_err(|error| {
            target_resolution_source(
                "V3Router05RequestClassified",
                "target_resolution_classification_failed",
                error,
            )
        })?;
    let plan = router
        .resolve_route_pool_plan_with_history_images(
            manifest,
            classified,
            has_unprojected_history_images,
        )
        .map_err(|error| {
            target_resolution_source(
                "V3Router06RoutePoolResolved",
                "target_resolution_route_plan_failed",
                error,
            )
        })?;
    router
        .hit_opaque_target_plan_once(plan, deterministic_sample)
        .map_err(|error| {
            target_resolution_source(
                "V3Router07OpaqueTargetHitOnce",
                "target_resolution_opaque_target_failed",
                error,
            )
        })
}

/// REQ04 expands an opaque Router hit through Target; no classification or route re-hit.
/// Health, probes, candidate selection and execution mode remain downstream.
pub(crate) fn expand_v3_relay_target_candidates_from_opaque_hit(
    manifest: &V3Config05ManifestPublished,
    hit: V3Router07OpaqueTargetHitOnce,
    deterministic_sample: u64,
) -> Result<V3Target09CandidateSetExpanded, Result<V3Error01SourceRaised, V3RelayErrorOperatorFault>>
{
    expand_v3_relay_target_candidates_from_opaque_hit_with_projection(
        manifest,
        hit,
        deterministic_sample,
    )
    .map_err(|error| error.map(|failure| failure.source))
}

fn expand_v3_relay_target_candidates_from_opaque_hit_with_projection(
    manifest: &V3Config05ManifestPublished,
    hit: V3Router07OpaqueTargetHitOnce,
    deterministic_sample: u64,
) -> Result<
    V3Target09CandidateSetExpanded,
    Result<
        V3RelayProviderTargetResolutionFailure,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
> {
    let target = V3TargetInterpreter::default();
    let kind = target.classify_kind(hit);
    target
        .expand_candidates(manifest, kind, deterministic_sample)
        .map_err(|error| {
            target_resolution_source(
                "V3Target09CandidateSetExpanded",
                "target_resolution_candidate_expansion_failed",
                error,
            )
        })
}

#[cfg(test)]
fn build_v3_relay_target_candidates(
    input: &V3RelayProviderTargetResolutionInput<'_>,
) -> Result<V3Target09CandidateSetExpanded, Box<V3RelayProviderTargetResolution>> {
    let hit = resolve_v3_relay_opaque_target_with_history_images_with_projection(
        input.manifest,
        input.server_id,
        input.entry_kind,
        input.endpoint_path,
        input.body,
        input.deterministic_sample,
        false,
        false,
    )
    .map_err(|error| {
        Box::new(match error {
            Ok(failure) => V3RelayProviderTargetResolution::Failed(failure),
            Err(fault) => V3RelayProviderTargetResolution::OperatorFault(fault),
        })
    })?;
    expand_v3_relay_target_candidates_from_opaque_hit_with_projection(
        input.manifest,
        hit,
        input.deterministic_sample,
    )
    .map_err(|error| {
        Box::new(match error {
            Ok(failure) => V3RelayProviderTargetResolution::Failed(failure),
            Err(fault) => V3RelayProviderTargetResolution::OperatorFault(fault),
        })
    })
}

#[cfg(test)]
pub(crate) fn resolve_v3_relay_target_outcome(
    input: V3RelayProviderTargetResolutionInput<'_>,
) -> V3RelayProviderTargetResolution {
    let expanded = match build_v3_relay_target_candidates(&input) {
        Ok(expanded) => expanded,
        Err(resolution) => return *resolution,
    };
    let target = V3TargetInterpreter::default();
    let session_availability = input
        .provider_health
        .session_bound_availability(input.failure_session_scope);
    match select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        input.failure_session_scope,
        &session_availability,
        input.provider_health,
        input.request_local_excluded_candidates,
        None,
        input.now_ms,
        input.deterministic_sample,
        None,
    ) {
        Ok(selected) => V3RelayProviderTargetResolution::Selected(selected),
        Err(exhausted) => V3RelayProviderTargetResolution::Exhausted {
            attempted_candidates: exhausted.attempted_candidates,
        },
    }
}

#[path = "provider_cooldown_rescue.rs"]
mod cooldown_rescue;
#[path = "provider_probe_lifecycle.rs"]
mod probe_lifecycle;

fn target_resolution_source(
    stage: &'static str,
    code: &'static str,
    error: impl std::fmt::Display,
) -> Result<
    V3RelayProviderTargetResolutionFailure,
    crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
> {
    raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        stage,
        code,
        error.to_string(),
        V3Err01SourceInput::Plain,
    )
    .map(|(projection, source)| V3RelayProviderTargetResolutionFailure { projection, source })
}

pub(crate) fn v3_relay_provider_target_selection_sample(request_id: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in request_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(crate) fn v3_relay_provider_candidate_key(candidate: &V3TargetCandidate) -> String {
    v3_relay_provider_candidate_key_parts(
        &candidate.provider_id,
        Some(&candidate.interface_id),
        Some(&candidate.auth_alias),
        Some(&candidate.model_id),
    )
}

pub(crate) fn v3_relay_provider_candidate_key_parts(
    provider_id: &str,
    interface_id: Option<&str>,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> String {
    v3_relay_provider_candidate_key_parts_for_interface(
        provider_id,
        interface_id.unwrap_or("default"),
        auth_alias,
        model_id,
    )
}

pub(crate) fn v3_relay_provider_candidate_key_parts_for_interface(
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> String {
    format!(
        "{}:{}:{}:{}",
        provider_id,
        interface_id,
        auth_alias.unwrap_or("-"),
        model_id.unwrap_or("-")
    )
}

#[path = "provider_failure_runtime_policy_events.rs"]
mod events;

#[path = "provider_failure_runtime_policy_configured.rs"]
mod configured;

/// 瞬态失败（SSE 流内/挂起）同 provider 重试预算：与
/// `V3_TRANSIENT_PROVIDER_RETRY_BUDGET` 一致（=2 次重试，
/// 共 3 次尝试）；第 3 次尝试仍失败才回报一次并切 provider。语义属于
/// provider 内部失败重试，与入口（direct/relay/chat）无关。
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
#[path = "provider_failure_runtime_policy/req03_opaque_owner_tests.rs"]
mod req03_opaque_owner_tests;

#[cfg(test)]
#[path = "provider_failure_runtime_policy/req04_target_owner_tests.rs"]
mod req04_target_owner_tests;
