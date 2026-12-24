use routecodex_v3_config::table_fsm;
use routecodex_v3_config::{
    V3Config05ManifestPublished, V3ProviderDispositionStepManifest,
    V3ProviderErrorActionPolicyManifest, V3ProviderErrorActionScope,
};
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    build_v3_error_01_source_raised_internal, is_v3_provider_pool_exhausted, V3Error01SourceRaised,
    V3Error05ExecutionDecision, V3Error06ClientProjected, V3ErrorActionScope,
    V3ErrorHandlingCenter, V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink,
    V3ExternalHttpWitness, V3ProviderFailureSessionScope, V3ProviderTerminalDisposition,
};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityProjection, V3ProviderAvailabilityReader, V3ProviderBodyReadFailure,
    V3ProviderBodyReadFailureOrigin, V3ProviderError, V3ProviderFailureAction,
    V3ProviderFailureCooldownScope, V3ProviderFailurePolicy, V3ProviderFailureRecord,
    V3ProviderHealthStore, V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
    V3ProviderSessionAvailabilityReader, V3ResponsesProviderTarget,
};
use routecodex_v3_target::{
    V3ActiveKeySelectionContext, V3Target09CandidateSetExpanded,
    V3Target10ConcreteProviderSelected, V3TargetCandidate, V3TargetExhaustion, V3TargetInterpreter,
};
use routecodex_v3_virtual_router::{V3Router07OpaqueTargetHitOnce, V3VirtualRouter};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) mod account_rotation;

pub use crate::global_probe_api::build_v3_provider_global_probe_target;
pub(crate) use crate::global_probe_api::probe_v3_provider_global_target_impl;
use crate::operation_runner::{
    run_v3_err01_source_raised_operator, run_v3_error_02_to_05_decision_operators,
    run_v3_error_06_terminal_projection_operator, V3Err01SourceInput,
};
use crate::provider_error_policy_matching::provider_error_policy_matches_source_message;
use crate::provider_failure_observation::V3RuntimeProviderFailedAttemptEvidence;
pub(crate) use events::v3_relay_provider_policy_now_epoch_ms;
pub use probe_lifecycle::V3ProviderDiagnosticOutcome;
pub(crate) use {
    events::{
        build_v3_relay_provider_failure_policy_event, V3RelayProviderFailurePolicyEventInput,
    },
    health::classify_v3_provider_health_source_via_err02,
};

pub(crate) const V3_PROVIDER_HEALTH_PROBE_MAX_CONCURRENCY: usize = 4;

#[derive(Debug)]
pub enum V3ProviderHealthProbeFailure {
    Provider(V3ProviderError),
    Internal(String),
    ConcurrencyBusy,
}

pub async fn probe_v3_provider_global_target(
    target: V3ResponsesProviderTarget,
) -> Result<(), V3ProviderHealthProbeFailure> {
    probe_v3_provider_global_target_impl(target).await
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

#[cfg(test)]
pub(crate) fn is_health_neutral_request_compat_failure(
    source_stage: &str,
    error_type: Option<&str>,
    provider_http_status: Option<u16>,
    session_turn_limit_rejected: bool,
    is_response_processing_failure: bool,
    body_read_failure: bool,
) -> bool {
    resolve_provider_health_decision(
        PROVIDER_HEALTH_DECISION_TABLE,
        source_stage,
        error_type,
        provider_http_status,
        session_turn_limit_rejected,
        is_response_processing_failure,
        body_read_failure
            .then(|| {
                V3ProviderBodyReadFailure::new(
                    "request_compat",
                    V3ProviderBodyReadFailureOrigin::UpstreamReadError,
                )
            })
            .as_ref(),
        false,
        false,
        false,
        false,
    )
    .expect("provider health decision table must have one winning rule")
    .request_local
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
            source_kind,
            source_stage,
            code.clone(),
            message.clone(),
        ),
        V3Err01SourceInput::Internal(internal_code) => build_v3_error_01_source_raised_internal(
            source_kind,
            source_stage,
            code.clone(),
            message.clone(),
            *internal_code,
        ),
        V3Err01SourceInput::ClientFrameStore(cause) => {
            routecodex_v3_error::build_v3_relay_client_frame_store_source(cause.clone())
        }
        V3Err01SourceInput::External(external_error) => build_v3_error_01_source_raised_external(
            source_kind,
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
    project_v3_relay_error_with_terminal(source, scope, candidates_remaining, source_status)
        .map(|(projected, _)| projected)
}

pub(crate) fn project_v3_relay_error_with_terminal(
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
    source_status: Option<u16>,
) -> Result<
    (
        V3Error06ClientProjected,
        routecodex_v3_error::V3Error05TerminalDecision,
    ),
    V3RelayErrorOperatorFault,
> {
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
) -> Result<
    (
        V3Error06ClientProjected,
        routecodex_v3_error::V3Error05TerminalDecision,
    ),
    V3RelayErrorOperatorFault,
> {
    let original_source = source.clone();
    let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
        source_projection,
        source,
        scope,
        candidates_remaining,
        false,
    )
    .map_err(|error| {
        relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            error.message,
            Some(original_source.clone()),
        )
    })?;
    let terminal = decision.try_into_terminal().map_err(|_| {
        relay_error_operator_fault(
            "relay_error_projection_nonterminal",
            "Error06 SDK completed without a terminal client projection",
            Some(original_source.clone()),
        )
    })?;
    let mut projected = finish_v3_relay_error_projection(
        original_source,
        crate::operation_runner::execute_v3_operation_runner_error_err06_client_projected(
            decision_projection,
            terminal.clone(),
        )
        .map(Some),
    )?;

    projected.apply_source_status(source_status);

    Ok((projected, terminal))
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

pub(crate) struct V3RelayProviderFailurePolicyState<'state> {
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
    pub(crate) failure_session_scope: &'input V3ProviderFailureSessionScope,
    pub(crate) provider_health: &'input V3ProviderFailureRuntimeHealth,
    pub(crate) now_ms: u64,
    pub(crate) deterministic_sample: u64,
}

#[cfg(test)]
pub(crate) enum V3RelayProviderTargetResolution {
    Selected(V3Target10ConcreteProviderSelected),
    Exhausted,
    Failed(V3RelayProviderTargetResolutionFailure),
    #[allow(dead_code)]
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

#[cfg(test)]
enum V3RelayProviderSuccessorObservation {
    #[allow(dead_code)]
    Eligible {
        candidate: V3TargetCandidate,
        default_pool: bool,
    },
    Resolution(V3RelayProviderTargetResolution),
}

struct RequestFactScopeOwned {
    excluded_provider_ids: BTreeSet<String>,
    undispatched_skipped_identities: BTreeSet<routecodex_v3_target::V3ActiveKeyIdentity>,
    blocked_compact_providers: BTreeSet<String>,
}

impl RequestFactScopeOwned {
    fn collect(
        expanded: Option<&V3Target09CandidateSetExpanded>,
        health: &V3ProviderFailureRuntimeHealth,
        session: &V3ProviderFailureSessionScope,
        recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
        extra_skipped: Option<&BTreeSet<routecodex_v3_target::V3ActiveKeyIdentity>>,
        fallback_compact_candidate: Option<(Option<u64>, &str)>,
    ) -> Self {
        let excluded_provider_ids = recovery_control
            .map(|c| c.dispatched_failed_providers())
            .unwrap_or_default();
        let mut undispatched_skipped_identities = recovery_control
            .map(|c| c.undispatched_skipped_identities())
            .unwrap_or_default();
        if let Some(extra) = extra_skipped {
            undispatched_skipped_identities.extend(extra.iter().cloned());
        }
        let blocked_compact_providers = match expanded {
            Some(e) => blocked_compact_providers_for_target(e, health, session),
            None => match fallback_compact_candidate {
                Some((Some(_), provider_id))
                    if health.provider_blocked_until_compact(session, provider_id) =>
                {
                    BTreeSet::from([provider_id.to_string()])
                }
                _ => BTreeSet::new(),
            },
        };
        Self {
            excluded_provider_ids,
            undispatched_skipped_identities,
            blocked_compact_providers,
        }
    }

    fn as_scope(&self) -> routecodex_v3_target::V3RequestFactScope<'_> {
        routecodex_v3_target::V3RequestFactScope {
            excluded_provider_ids: &self.excluded_provider_ids,
            undispatched_skipped_identities: &self.undispatched_skipped_identities,
            blocked_compact_providers: &self.blocked_compact_providers,
        }
    }
}

/// Observe captured occurrence eligibility without selecting, assigning sticky
/// affinity or consuming an active queue turn.
pub(crate) fn observe_v3_target_successors(
    expanded: &V3Target09CandidateSetExpanded,
    session: &dyn V3ProviderAvailabilityReader,
    health: &V3ProviderFailureRuntimeHealth,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    scope: &V3ProviderFailureSessionScope,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    now_ms: u64,
) -> Vec<routecodex_v3_target::V3TargetOccurrenceEligibility> {
    let scope_owned =
        RequestFactScopeOwned::collect(Some(expanded), health, scope, recovery_control, None, None);
    let request_scope = scope_owned.as_scope();
    let active = keys.map(|state| V3ActiveKeySelectionContext {
        listener_id: scope.server_id(),
        session_id: scope.route_affinity_session_id(),
        state,
        excluded: &scope_owned.undispatched_skipped_identities,
    });
    let reader = V3SessionGlobalSchedulingReader {
        session,
        global: health,
        reserved_control: None,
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

fn selection_invalidation(
    selected: &V3Target10ConcreteProviderSelected,
    expanded: &V3Target09CandidateSetExpanded,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    session: &V3ProviderFailureSessionScope,
    transport_is_offline: bool,
) -> Option<V3SelectionInvalidation> {
    let captured = expanded.candidates.iter().any(|candidate| {
        candidate.active_key_identity() == selected.candidate.active_key_identity()
            && candidate.occurrences.contains(&selected.occurrence)
    });
    if !captured {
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
            // Target uses the declared active window for a stateless preview.
            (None, None) => expanded
                .account_rotation_initial_windows
                .get(&selected.candidate.provider_id)
                .filter(|window| window.len() > 1)
                .map_or_else(
                    || &selected.candidate.auth_alias == initial_alias,
                    |window| window.iter().any(|m| m == &selected.candidate.auth_alias),
                ),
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
        // Read the witness after the scheduling snapshot to catch a concurrent hold.
        (!keys.selection_current(witness)).then_some(V3SelectionInvalidation::OccurrenceChanged)
    } else {
        selected
            .active_selection
            .is_some()
            .then_some(V3SelectionInvalidation::OccurrenceChanged)
    }
}

/// Refresh the same Target decision at preplan and dispatch, without consuming a trial.
pub(crate) fn refresh_selected_dispatch(
    selected: &V3Target10ConcreteProviderSelected,
    expanded: Option<&V3Target09CandidateSetExpanded>,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    control: Option<&crate::execution_control::V3RequestExecutionControl>,
    health: &V3ProviderFailureRuntimeHealth,
    session: &V3ProviderFailureSessionScope,
    local_skips: Option<&BTreeSet<routecodex_v3_target::V3ActiveKeyIdentity>>,
    now_ms: u64,
    transport_is_offline: bool,
) -> Result<routecodex_v3_target::V3DispatchAuthorization, V3SelectionInvalidation> {
    let candidate = &selected.candidate;
    let scope_owned = RequestFactScopeOwned::collect(
        expanded,
        health,
        session,
        control,
        local_skips,
        Some((
            selected.route.estimated_history_turns,
            &candidate.provider_id,
        )),
    );
    let request_scope = scope_owned.as_scope();
    let session_reader = health.session_bound_availability(session);
    let scheduling_reader = V3SessionGlobalSchedulingReader {
        session: &session_reader,
        global: health,
        reserved_control: control,
    };
    let active_ctx = keys.map(|state| routecodex_v3_target::V3ActiveKeySelectionContext {
        listener_id: session.server_id(),
        session_id: session.route_affinity_session_id(),
        state,
        excluded: &scope_owned.undispatched_skipped_identities,
    });
    use routecodex_v3_target::V3DispatchAuthorization;
    let authorization = match expanded {
        Some(expanded) => V3TargetInterpreter::default().observe_dispatch_with_scope(
            expanded,
            &scheduling_reader,
            now_ms,
            &request_scope,
            active_ctx.as_ref(),
            selected,
        ),
        None => {
            // Stateless transports have only the selected occurrence. Preserve
            // its live account and health facts without inventing other routes.
            let account_allowed = match (keys, selected.account_rotation.as_ref()) {
                (Some(keys), Some(selection)) => {
                    keys.provider_account_selection_current(selection, std::time::Instant::now())
                }
                _ => true,
            };
            let (facts, _, _) = routecodex_v3_target::collect_v3_candidate_live_facts(
                None,
                candidate,
                &selected.occurrence,
                &scheduling_reader,
                now_ms,
                account_allowed,
                active_ctx.as_ref(),
                Some(&request_scope),
            );
            let verdict = routecodex_v3_target::resolve_candidate_eligibility(&facts);
            let decision = routecodex_v3_target::resolve_cooldown_revival_decision(
                verdict,
                facts.health_block_kind,
                selected.selected_via_auto_cooldown_revival,
            );
            let current_health = match decision {
                routecodex_v3_target::V3CooldownRevivalDecision::Rejected(_) => None,
                _ => Some(facts.health_available),
            };
            routecodex_v3_target::authorize_dispatch(
                selected.selected_via_auto_cooldown_revival,
                current_health,
                false,
            )
        }
    };
    if let Some(reason) = expanded.and_then(|expanded| {
        selection_invalidation(selected, expanded, keys, session, transport_is_offline)
    }) {
        return Err(reason);
    }
    match authorization {
        V3DispatchAuthorization::Reject => Err(V3SelectionInvalidation::Unavailable),
        action => Ok(action),
    }
}

pub(crate) fn prepare_selected_dispatch(
    selected: &V3Target10ConcreteProviderSelected,
    expanded: Option<&V3Target09CandidateSetExpanded>,
    keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    episode: Option<&mut routecodex_v3_target::V3ActiveKeyEpisode>,
    control: &crate::execution_control::V3RequestExecutionControl,
    health: &V3ProviderFailureRuntimeHealth,
    session: &V3ProviderFailureSessionScope,
    now_ms: u64,
    transport_is_offline: bool,
) -> Result<bool, String> {
    let started = std::time::Instant::now();
    let candidate = &selected.candidate;
    let failed_retry = episode
        .as_ref()
        .is_some_and(|episode| episode.can_retry(true));
    let authorization = match refresh_selected_dispatch(
        selected,
        expanded,
        keys,
        Some(control),
        health,
        session,
        None,
        now_ms,
        transport_is_offline,
    ) {
        Ok(action) => action,
        Err(reason) => {
            if failed_retry || reason == V3SelectionInvalidation::Unavailable {
                control.record_undispatched_identity_skip(candidate.active_key_identity());
            }
            return Ok(false);
        }
    };
    if authorization == routecodex_v3_target::V3DispatchAuthorization::AcquireTrial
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
) -> Option<crate::provider_failure_observation::V3RuntimeProviderFailureObservation> {
    error.map(
        |message| crate::provider_failure_observation::V3RuntimeProviderFailureObservation {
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
        durability_diagnostic:
            Option<crate::provider_failure_observation::V3RuntimeProviderFailureObservation>,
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
) -> Option<crate::provider_failure_observation::V3RuntimeProviderFailureObservation> {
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
    let Some(affinity_key) = failure_session_scope.route_affinity_session_id() else {
        return;
    };
    state.record_route_affinity_success(
        failure_session_scope.server_id(),
        &selected.route.routing_group_id,
        &selected.route.pool_id,
        affinity_key,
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
        recovery_control,
        None,
        now_ms,
        deterministic_sample,
        active,
    )
}

static TARGET_SELECTION_GATE: std::sync::OnceLock<std::sync::Mutex<()>> =
    std::sync::OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3PreferredInFlightReservationAction {
    KeepExisting,
    RejectSaturated,
    ReserveNew,
}

// @table:decisions object=PreferredInFlightReservation module=failure-policy
const PREFERRED_IN_FLIGHT_RESERVATION_TABLE: &[(
    bool,
    bool,
    bool,
    V3PreferredInFlightReservationAction,
)] = &[
    (
        true,
        false,
        false,
        V3PreferredInFlightReservationAction::KeepExisting,
    ),
    (
        true,
        false,
        true,
        V3PreferredInFlightReservationAction::KeepExisting,
    ),
    (
        true,
        true,
        false,
        V3PreferredInFlightReservationAction::KeepExisting,
    ),
    (
        true,
        true,
        true,
        V3PreferredInFlightReservationAction::KeepExisting,
    ),
    (
        false,
        true,
        false,
        V3PreferredInFlightReservationAction::RejectSaturated,
    ),
    (
        false,
        true,
        true,
        V3PreferredInFlightReservationAction::RejectSaturated,
    ),
    (
        false,
        false,
        true,
        V3PreferredInFlightReservationAction::RejectSaturated,
    ),
    (
        false,
        false,
        false,
        V3PreferredInFlightReservationAction::ReserveNew,
    ),
];

fn resolve_preferred_in_flight_reservation(
    already_reserved: bool,
    blocked_by_fifo_or_backoff: bool,
    slot_saturated: bool,
) -> V3PreferredInFlightReservationAction {
    table_fsm::decide_one(
        PREFERRED_IN_FLIGHT_RESERVATION_TABLE,
        |&(reserved, blocked, saturated, _)| {
            reserved == already_reserved
                && blocked == blocked_by_fifo_or_backoff
                && saturated == slot_saturated
        },
        |&(_, _, _, action)| action,
    )
    .expect("PreferredInFlightReservation table must cover all boolean combinations")
}

pub(crate) fn try_reserve_preferred_in_flight(
    control: &crate::execution_control::V3RequestExecutionControl,
    candidate: &V3TargetCandidate,
) -> bool {
    let key = format!("{}:{}", candidate.provider_id, candidate.auth_alias);
    let _selection_guard = TARGET_SELECTION_GATE
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let tracker =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared();
    let max_in_flight = candidate.initial_concurrency_budget as usize;
    let action = resolve_preferred_in_flight_reservation(
        control.has_reserved_in_flight(&key),
        tracker.is_blocked_by_local_fifo_or_backoff(&key),
        max_in_flight > 0 && tracker.in_flight(&key) >= max_in_flight,
    );
    match action {
        V3PreferredInFlightReservationAction::KeepExisting => true,
        V3PreferredInFlightReservationAction::RejectSaturated => false,
        V3PreferredInFlightReservationAction::ReserveNew => {
            control.reserve_in_flight(&key);
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn select_v3_target_with_session_then_global_and_skips(
    target: &V3TargetInterpreter,
    expanded: V3Target09CandidateSetExpanded,
    failure_session_scope: &V3ProviderFailureSessionScope,
    session_availability: &dyn V3ProviderAvailabilityReader,
    global_availability: &V3ProviderFailureRuntimeHealth,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    extra_skipped_identities: Option<&BTreeSet<routecodex_v3_target::V3ActiveKeyIdentity>>,
    now_ms: u64,
    deterministic_sample: u64,
    active: Option<&V3ActiveKeySelectionContext<'_>>,
) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
    let scope_owned = RequestFactScopeOwned::collect(
        Some(&expanded),
        global_availability,
        failure_session_scope,
        recovery_control,
        extra_skipped_identities,
        None,
    );
    let request_scope = scope_owned.as_scope();
    let reader = V3SessionGlobalSchedulingReader {
        session: session_availability,
        global: global_availability,
        reserved_control: None,
    };
    let _selection_guard = TARGET_SELECTION_GATE
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match target.select_available_with_health_and_request_scope(
        expanded,
        &reader,
        now_ms,
        deterministic_sample,
        active,
        &request_scope,
    ) {
        Ok(selected) => {
            if let Some(control) = recovery_control {
                let in_flight_key = format!(
                    "{}:{}",
                    selected.candidate.provider_id, selected.candidate.auth_alias
                );
                control.reserve_in_flight(&in_flight_key);
            }
            Ok(selected)
        }
        Err(exhaustion) => {
            if let Some(control) = recovery_control {
                control.release_reserved_in_flight();
            }
            Err(exhaustion)
        }
    }
}

struct V3SessionGlobalSchedulingReader<'health> {
    session: &'health dyn V3ProviderAvailabilityReader,
    global: &'health V3ProviderFailureRuntimeHealth,
    reserved_control: Option<&'health crate::execution_control::V3RequestExecutionControl>,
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

    fn in_flight_count(&self, provider_id: &str, auth_alias: &str) -> usize {
        let key = format!("{provider_id}:{auth_alias}");
        let tracker =
            routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared(
            );
        if self
            .reserved_control
            .is_some_and(|control| control.has_reserved_in_flight(&key))
        {
            return tracker.in_flight(&key).saturating_sub(1);
        }
        tracker.in_flight(&key)
    }

    fn local_fifo_or_backoff_blocked(&self, provider_id: &str, auth_alias: &str) -> bool {
        let key = format!("{provider_id}:{auth_alias}");
        if self
            .reserved_control
            .is_some_and(|control| control.has_reserved_in_flight(&key))
        {
            return false;
        }
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared()
            .is_blocked_by_local_fifo_or_backoff(&key)
    }
}

#[derive(Debug, Clone)]
pub struct V3ProviderFailureRuntimeHealth {
    store: V3ProviderHealthStore,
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
        _receipt: &crate::attempt_receipt::V3AttemptSuccessReceipt,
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
        let now_ms = self.observation_now_ms(now_ms);
        self.store.scheduling_projection_for_interface(
            key_ref,
            interface_id,
            priority,
            base_weight,
            now_ms,
        )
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

mod health;
mod precool_hold;

impl From<V3ProviderHealthStore> for V3ProviderFailureRuntimeHealth {
    fn from(store: V3ProviderHealthStore) -> Self {
        Self {
            store,
            probe_owner: Default::default(),
            observation_clock: None,
            turn_limits: Default::default(),
            learned_compat: Default::default(),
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
    #[cfg(test)]
    pub(crate) remaining: usize,
    pub(crate) next_provider_key: Option<String>,
    pub(crate) retry_alternative: Option<V3Target10ConcreteProviderSelected>,
    pub(crate) eligible_active_candidate: Option<(V3TargetCandidate, bool)>,
    #[cfg(test)]
    pub(crate) exhausted_attempted_candidates: Vec<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn observe_v3_failure_successor_candidates(
    expanded: &V3Target09CandidateSetExpanded,
    availability: &dyn V3ProviderAvailabilityReader,
    provider_health: &V3ProviderFailureRuntimeHealth,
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
            #[cfg(test)]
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
        recovery_control,
        now_ms,
        deterministic_sample,
        None,
    ) {
        Ok(selected) => V3FailureSuccessorObservation {
            #[cfg(test)]
            remaining: 1,
            next_provider_key: Some(v3_relay_provider_candidate_key(&selected.candidate)),
            retry_alternative: Some(selected),
            eligible_active_candidate: None,
            #[cfg(test)]
            exhausted_attempted_candidates: Vec::new(),
        },
        Err(_exhausted) => V3FailureSuccessorObservation {
            #[cfg(test)]
            remaining: 0,
            next_provider_key: None,
            retry_alternative: None,
            eligible_active_candidate: None,
            #[cfg(test)]
            exhausted_attempted_candidates: _exhausted.attempted_candidates,
        },
    }
}

#[cfg(test)]
async fn reselect_from_captured_target_plan(
    context: &V3RelayProviderFailurePolicyContext<'_>,
    selected: &V3Target10ConcreteProviderSelected,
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
        None => V3RelayProviderTargetResolution::Exhausted,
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
    provider_body_read_failure: Option<&V3ProviderBodyReadFailure>,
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
        false,
    )
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttemptRecovery {
    UseTarget,
    EndTimedOutTransport,
}

/// Only a real transport timeout can close a remaining path at residence expiry.
/// An exhausted target keeps its own terminal decision.
pub(crate) fn attempt_recovery(
    control: Option<&crate::execution_control::V3RequestExecutionControl>,
    timed_out: bool,
    has_alternative: bool,
) -> Result<AttemptRecovery, String> {
    use AttemptRecovery::{EndTimedOutTransport, UseTarget};
    // @table:decisions object=AttemptRecovery module=failure-policy
    // (alternative, actual transport timeout, expired residence) -> action
    const RECOVERY: &[((bool, bool, bool), AttemptRecovery)] = &[
        ((false, false, false), UseTarget),
        ((false, false, true), UseTarget),
        ((false, true, false), UseTarget),
        ((false, true, true), UseTarget),
        ((true, false, false), UseTarget),
        ((true, false, true), UseTarget),
        ((true, true, false), UseTarget),
        ((true, true, true), EndTimedOutTransport),
    ];
    let expired = control.is_some_and(|control| {
        std::time::Instant::now() >= control.attempt_budget().residence_deadline()
    });
    routecodex_v3_config::table_fsm::decide_one(
        RECOVERY,
        |(key, _)| *key == (has_alternative, timed_out, expired),
        |(_, action)| *action,
    )
    .map_err(|error| format!("attempt recovery policy: {error:?}"))
}

pub(crate) struct V3SharedProviderFailureHealthInput<'a> {
    pub(crate) provider_health: &'a V3ProviderFailureRuntimeHealth,
    pub(crate) recovery_control: Option<&'a crate::execution_control::V3RequestExecutionControl>,
    pub(crate) selected: &'a V3Target10ConcreteProviderSelected,
    pub(crate) candidate_key: &'a str,
    pub(crate) source_kind: &'a V3ErrorSourceKind,
    pub(crate) provider_http_status: Option<u16>,
    pub(crate) source_stage: &'a str,
    pub(crate) error_type: Option<&'a str>,
    pub(crate) body_read_failure: Option<&'a V3ProviderBodyReadFailure>,
    pub(crate) is_response_processing_failure: bool,
    pub(crate) has_matched_cooldown_policy: bool,
    pub(crate) session_turn_limit_rejected: bool,
    pub(crate) cancel_recovery_trial: bool,
    pub(crate) decision: &'a V3Error05ExecutionDecision,
    pub(crate) reason: Option<&'a str>,
    pub(crate) error_signature: Option<&'a str>,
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
pub(crate) enum ProviderHealthRuleKey {
    TurnLimit,
    ProcessingFailure,
    /// A real upstream read interruption whose response head arrived, and where
    /// the Error05 decision kept a usable successor candidate. The evidence is
    /// the typed body-read origin plus the Error04/Error05 successor facts.
    UpstreamBodyInterruption,
    /// Any body-read failure without interruption-with-successor evidence. It
    /// stays the neutral floor for a truncated response on its last candidate,
    /// on its only candidate, and for a local timer-driven wait.
    BodyReadFailure,
    HttpStatus(u16),
    Stage(&'static str),
    MatchedCooldownPolicy,
    ErrorType(&'static str),
    Ordinary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderHealthEffect {
    KeepNeutral(&'static str),
    RecordFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProviderHealthDecisionRule {
    pub(crate) rank: i32,
    pub(crate) key: ProviderHealthRuleKey,
    pub(crate) reselect_health_affecting: Option<bool>,
    pub(crate) trial_failed: Option<bool>,
    pub(crate) authorized: bool,
    pub(crate) request_local: bool,
    pub(crate) interrupt_403: bool,
    pub(crate) effect: ProviderHealthEffect,
}

impl ProviderHealthDecisionRule {
    const fn new(
        rank: i32,
        key: ProviderHealthRuleKey,
        reselect_health_affecting: Option<bool>,
        trial_failed: Option<bool>,
        authorized: bool,
        request_local: bool,
        interrupt_403: bool,
        effect: ProviderHealthEffect,
    ) -> Self {
        Self {
            rank,
            key,
            reselect_health_affecting,
            trial_failed,
            authorized,
            request_local,
            interrupt_403,
            effect,
        }
    }

    const fn neutral(rank: i32, key: ProviderHealthRuleKey, mode: u8) -> Self {
        match mode {
            0 => Self::new(
                rank,
                key,
                Some(true),
                Some(false),
                true,
                true,
                true,
                ProviderHealthEffect::KeepNeutral("request_local_provider_compat"),
            ),
            1 => Self::new(
                rank,
                key,
                Some(true),
                Some(true),
                true,
                true,
                false,
                ProviderHealthEffect::KeepNeutral("request_local_provider_compat"),
            ),
            _ => Self::new(
                rank,
                key,
                None,
                None,
                false,
                true,
                false,
                ProviderHealthEffect::KeepNeutral("request_local_provider_compat"),
            ),
        }
    }

    const fn chargeable(rank: i32, key: ProviderHealthRuleKey, mode: u8) -> Self {
        match mode {
            0 => Self::new(
                rank,
                key,
                Some(true),
                Some(true),
                true,
                false,
                false,
                ProviderHealthEffect::KeepNeutral("recovery_trial_failed"),
            ),
            1 => Self::new(
                rank,
                key,
                Some(true),
                Some(false),
                true,
                false,
                false,
                ProviderHealthEffect::RecordFailure,
            ),
            _ => Self::new(
                rank,
                key,
                None,
                None,
                false,
                false,
                false,
                ProviderHealthEffect::KeepNeutral("last_candidate_terminal"),
            ),
        }
    }
}

// Single unified precedence table governing request-compat neutrality, Error05
// health authorization, 403-streak interruption, and provider health settlement.
// @table:decisions object=ProviderAttempt module=failure-policy
#[rustfmt::skip]
const PROVIDER_HEALTH_DECISION_TABLE: &[ProviderHealthDecisionRule] = &[
    ProviderHealthDecisionRule::new(10, ProviderHealthRuleKey::TurnLimit, Some(true), None, true, true, false, ProviderHealthEffect::KeepNeutral("session_turn_limit_exceeded")),
    ProviderHealthDecisionRule::new(11, ProviderHealthRuleKey::TurnLimit, None, None, false, true, false, ProviderHealthEffect::KeepNeutral("session_turn_limit_exceeded")),
    ProviderHealthDecisionRule::new(20, ProviderHealthRuleKey::ProcessingFailure, Some(true), None, true, true, false, ProviderHealthEffect::KeepNeutral("request_local_response_processing")),
    ProviderHealthDecisionRule::new(21, ProviderHealthRuleKey::ProcessingFailure, None, None, false, true, false, ProviderHealthEffect::KeepNeutral("request_local_response_processing")),
    ProviderHealthDecisionRule::chargeable(25, ProviderHealthRuleKey::UpstreamBodyInterruption, 0),
    ProviderHealthDecisionRule::chargeable(26, ProviderHealthRuleKey::UpstreamBodyInterruption, 1),
    ProviderHealthDecisionRule::chargeable(27, ProviderHealthRuleKey::UpstreamBodyInterruption, 2),
    ProviderHealthDecisionRule::neutral(30, ProviderHealthRuleKey::BodyReadFailure, 0),
    ProviderHealthDecisionRule::neutral(31, ProviderHealthRuleKey::BodyReadFailure, 1),
    ProviderHealthDecisionRule::neutral(32, ProviderHealthRuleKey::BodyReadFailure, 2),
    ProviderHealthDecisionRule::chargeable(40, ProviderHealthRuleKey::HttpStatus(401), 0),
    ProviderHealthDecisionRule::chargeable(41, ProviderHealthRuleKey::HttpStatus(401), 1),
    ProviderHealthDecisionRule::chargeable(42, ProviderHealthRuleKey::HttpStatus(401), 2),
    ProviderHealthDecisionRule::chargeable(40, ProviderHealthRuleKey::HttpStatus(402), 0),
    ProviderHealthDecisionRule::chargeable(41, ProviderHealthRuleKey::HttpStatus(402), 1),
    ProviderHealthDecisionRule::chargeable(42, ProviderHealthRuleKey::HttpStatus(402), 2),
    ProviderHealthDecisionRule::chargeable(40, ProviderHealthRuleKey::HttpStatus(403), 0),
    ProviderHealthDecisionRule::chargeable(41, ProviderHealthRuleKey::HttpStatus(403), 1),
    ProviderHealthDecisionRule::chargeable(42, ProviderHealthRuleKey::HttpStatus(403), 2),
    ProviderHealthDecisionRule::chargeable(40, ProviderHealthRuleKey::HttpStatus(429), 0),
    ProviderHealthDecisionRule::chargeable(41, ProviderHealthRuleKey::HttpStatus(429), 1),
    ProviderHealthDecisionRule::chargeable(42, ProviderHealthRuleKey::HttpStatus(429), 2),
    ProviderHealthDecisionRule::neutral(50, ProviderHealthRuleKey::Stage("ProviderReqCompat06ProviderCompat"), 0),
    ProviderHealthDecisionRule::neutral(51, ProviderHealthRuleKey::Stage("ProviderReqCompat06ProviderCompat"), 1),
    ProviderHealthDecisionRule::neutral(52, ProviderHealthRuleKey::Stage("ProviderReqCompat06ProviderCompat"), 2),
    ProviderHealthDecisionRule::chargeable(55, ProviderHealthRuleKey::MatchedCooldownPolicy, 0),
    ProviderHealthDecisionRule::chargeable(56, ProviderHealthRuleKey::MatchedCooldownPolicy, 1),
    ProviderHealthDecisionRule::chargeable(57, ProviderHealthRuleKey::MatchedCooldownPolicy, 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("provider_request_compat_error"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("provider_request_compat_error"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("provider_request_compat_error"), 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("invalid_request_error"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("invalid_request_error"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("invalid_request_error"), 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("provider_response_header_timeout"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("provider_response_header_timeout"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("provider_response_header_timeout"), 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("provider_request_budget_exhausted"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("provider_request_budget_exhausted"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("provider_request_budget_exhausted"), 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("provider_timeout"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("provider_timeout"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("provider_timeout"), 2),
    ProviderHealthDecisionRule::neutral(60, ProviderHealthRuleKey::ErrorType("provider_transport_error"), 0),
    ProviderHealthDecisionRule::neutral(61, ProviderHealthRuleKey::ErrorType("provider_transport_error"), 1),
    ProviderHealthDecisionRule::neutral(62, ProviderHealthRuleKey::ErrorType("provider_transport_error"), 2),
    ProviderHealthDecisionRule::chargeable(70, ProviderHealthRuleKey::Ordinary, 0),
    ProviderHealthDecisionRule::chargeable(71, ProviderHealthRuleKey::Ordinary, 1),
    ProviderHealthDecisionRule::chargeable(72, ProviderHealthRuleKey::Ordinary, 2),
];

#[allow(clippy::too_many_arguments)]
fn resolve_provider_health_decision(
    rules: &[ProviderHealthDecisionRule],
    source_stage: &str,
    error_type: Option<&str>,
    provider_http_status: Option<u16>,
    session_turn_limit_rejected: bool,
    is_response_processing_failure: bool,
    body_read_failure: Option<&V3ProviderBodyReadFailure>,
    upstream_body_interruption_with_successor: bool,
    has_matched_cooldown_policy: bool,
    reselect_health_affecting: bool,
    trial_failed: bool,
) -> Result<ProviderHealthDecisionRule, String> {
    table_fsm::precedence(rules, |row| {
        let key_matches = match row.key {
            ProviderHealthRuleKey::TurnLimit => session_turn_limit_rejected,
            ProviderHealthRuleKey::ProcessingFailure => is_response_processing_failure,
            ProviderHealthRuleKey::UpstreamBodyInterruption => {
                upstream_body_interruption_with_successor
            }
            ProviderHealthRuleKey::BodyReadFailure => body_read_failure.is_some(),
            ProviderHealthRuleKey::HttpStatus(status) => provider_http_status == Some(status),
            ProviderHealthRuleKey::Stage(stage) => stage == source_stage,
            ProviderHealthRuleKey::MatchedCooldownPolicy => has_matched_cooldown_policy,
            ProviderHealthRuleKey::ErrorType(kind) => Some(kind) == error_type,
            ProviderHealthRuleKey::Ordinary => true,
        };
        let auth_matches = row
            .reselect_health_affecting
            .is_none_or(|expected| expected == reselect_health_affecting);
        let trial_matches = row
            .trial_failed
            .is_none_or(|expected| expected == trial_failed);
        (key_matches && auth_matches && trial_matches).then_some(row.rank)
    })
    .map_err(|_| "provider health decision table conflict".to_owned())?
    .copied()
    .ok_or_else(|| "missing provider failure health decision".to_owned())
}

/// The Error04/Error05 successor facts that authorize charging a real upstream
/// body-read interruption. `route_pool_remaining_after_exclusion` counts routed
/// candidates that survive exclusion; `default_pool_available` covers the
/// default-floor successor that Error05 also authorizes with `Reselect`. Together
/// they are exactly the two `Flow::Candidate` rows that grant `Reselect`, so a
/// terminal last or only candidate never qualifies.
fn upstream_body_interruption_with_successor(
    body_read_failure: Option<&V3ProviderBodyReadFailure>,
    decision: &V3Error05ExecutionDecision,
) -> bool {
    let interruption =
        body_read_failure.is_some_and(V3ProviderBodyReadFailure::is_upstream_interruption);
    interruption && successor_candidate_available(decision)
}

fn successor_candidate_available(decision: &V3Error05ExecutionDecision) -> bool {
    use routecodex_v3_error::V3Error05ExecutionAction as Action;
    decision.action == Action::Reselect
        && !decision.exhaustion.target_exhausted
        && (decision.exhaustion.route_pool_remaining_after_exclusion > 0
            || decision.exhaustion.default_pool_available)
}

pub(crate) struct V3ProviderHealthPrecheckOutcome {
    pub(crate) record: Option<V3ProviderFailureRecord>,
    pub(crate) request_local: bool,
}

/// Shared Direct + Relay provider-failure health settlement precheck.
/// Resolves request-compat neutrality and Error05 authorization from
/// `PROVIDER_HEALTH_DECISION_TABLE`, settles any active business recovery trial,
/// interrupts HTTP 403 streaks when authorized, and returns either a neutral record
/// or `None` when the caller should record a real health mutation.
pub(crate) fn settle_v3_provider_failure_health_precheck(
    input: &V3SharedProviderFailureHealthInput<'_>,
) -> Result<V3ProviderHealthPrecheckOutcome, String> {
    settle_v3_provider_failure_health_precheck_with_rules(input, PROVIDER_HEALTH_DECISION_TABLE)
}

fn settle_v3_provider_failure_health_precheck_with_rules(
    input: &V3SharedProviderFailureHealthInput<'_>,
    rules: &[ProviderHealthDecisionRule],
) -> Result<V3ProviderHealthPrecheckOutcome, String> {
    use routecodex_v3_error::V3Error05ExecutionAction as Action;
    let reselect_health_affecting = input.decision.action == Action::Reselect
        && input
            .decision
            .exhaustion
            .local_action
            .action
            .health_affecting;
    let upstream_body_interruption_with_successor =
        upstream_body_interruption_with_successor(input.body_read_failure, input.decision);
    let initial = resolve_provider_health_decision(
        rules,
        input.source_stage,
        input.error_type,
        input.provider_http_status,
        input.session_turn_limit_rejected,
        input.is_response_processing_failure,
        input.body_read_failure,
        upstream_body_interruption_with_successor,
        input.has_matched_cooldown_policy,
        reselect_health_affecting,
        false,
    )?;
    let trial_failed = match input
        .recovery_control
        .filter(|_| !input.cancel_recovery_trial)
    {
        Some(control) if !matches!(input.source_kind, V3ErrorSourceKind::ClientDisconnect) => input
            .provider_health
            .settle_business_recovery_failure_with_signature(
                control,
                &input.selected.candidate.provider_id,
                &input.selected.candidate.interface_id,
                &input.selected.candidate.auth_alias,
                &input.selected.candidate.model_id,
                input.failure_now_ms,
                initial.authorized,
                input.error_signature,
            )?,
        _ => false,
    };
    let outcome = if trial_failed {
        resolve_provider_health_decision(
            rules,
            input.source_stage,
            input.error_type,
            input.provider_http_status,
            input.session_turn_limit_rejected,
            input.is_response_processing_failure,
            input.body_read_failure,
            upstream_body_interruption_with_successor,
            input.has_matched_cooldown_policy,
            reselect_health_affecting,
            true,
        )?
    } else {
        initial
    };
    if outcome.interrupt_403
        && input
            .provider_http_status
            .is_some_and(|status| matches!(status, 400..=402 | 404..=599))
    {
        input.provider_health.store().interrupt_http_403_streak(
            &input.selected.candidate.provider_id,
            &input.selected.candidate.interface_id,
            &input.selected.candidate.auth_alias,
            &input.selected.candidate.model_id,
        )?;
    }
    let record = match outcome.effect {
        ProviderHealthEffect::KeepNeutral(state) => Some(V3ProviderFailureRecord {
            scope_label: input.candidate_key.to_string(),
            provider_key: input.candidate_key.to_string(),
            state: state.to_string(),
            failure_count: 0,
            cooldown_until_ms: None,
            reason: input.reason.map(str::to_string),
        }),
        ProviderHealthEffect::RecordFailure => None,
    };
    Ok(V3ProviderHealthPrecheckOutcome {
        record,
        request_local: outcome.request_local,
    })
}

pub(crate) enum V3OuterFailureSettlementError {
    MissingExpandedTarget,
    OperatorSdkFault {
        stage: &'static str,
        original_source: Box<V3Error01SourceRaised>,
        message: String,
    },
    TargetExpansionOperatorFault(Box<V3RelayErrorOperatorFault>),
    RecoveryOrHealth {
        stage: &'static str,
        message: String,
    },
}

pub(crate) struct V3SharedOuterFailureSettlementInput<'a> {
    pub(crate) manifest: Option<&'a V3Config05ManifestPublished>,
    pub(crate) captured_target_09: Option<&'a V3Target09CandidateSetExpanded>,
    pub(crate) allow_route_reexpansion: bool,
    pub(crate) failure_session_scope: &'a V3ProviderFailureSessionScope,
    pub(crate) provider_health: &'a V3ProviderFailureRuntimeHealth,
    pub(crate) availability: &'a dyn V3ProviderAvailabilityReader,
    pub(crate) recovery_control: Option<&'a crate::execution_control::V3RequestExecutionControl>,
    pub(crate) selected: &'a V3Target10ConcreteProviderSelected,
    pub(crate) active_keys: Option<&'a routecodex_v3_target::V3ActiveKeySelectionState>,
    pub(crate) deterministic_sample: u64,
    pub(crate) source_stage: &'static str,
    pub(crate) status: u16,
    pub(crate) error_type: Option<&'a str>,
    pub(crate) message: &'a str,
    pub(crate) matched_policy: Option<&'a V3ProviderErrorActionPolicyManifest>,
    pub(crate) health_error_code_override: Option<&'a str>,
    pub(crate) attempt_source: V3Error01SourceRaised,
    pub(crate) normalize_active_key_dispatched: Option<bool>,
    pub(crate) observe_stream_rotation_failure: bool,
    pub(crate) is_real_http_failure: bool,
    pub(crate) provider_http_status: Option<u16>,
    pub(crate) witness: Option<&'a V3ExternalHttpWitness>,
    pub(crate) body_read_failure: Option<&'a V3ProviderBodyReadFailure>,
    pub(crate) transport_timed_out: bool,
    pub(crate) frame_failure: bool,
    pub(crate) require_terminal_or_reselect: bool,
    pub(crate) record_error_chain_trace: bool,
    pub(crate) failure_now_ms: u64,
    pub(crate) trace: &'a mut Vec<&'static str>,
}

pub(crate) struct V3SharedOuterFailureSettlementOutcome {
    pub(crate) attempt_source: V3Error01SourceRaised,
    pub(crate) decision_projection: Value,
    pub(crate) decision: V3Error05ExecutionDecision,
    pub(crate) resolution_failure_message: Option<String>,
    pub(crate) action_label: &'static str,
    pub(crate) next_provider_key: Option<String>,
    pub(crate) retry_selected: Option<Box<V3Target10ConcreteProviderSelected>>,
    pub(crate) health_record: V3ProviderFailureRecord,
    pub(crate) is_request_local_compat_failure: bool,
}

fn observe_failure_target_plan(
    manifest: Option<&V3Config05ManifestPublished>,
    captured_target_09: Option<&V3Target09CandidateSetExpanded>,
    allow_route_reexpansion: bool,
    failure_session_scope: &V3ProviderFailureSessionScope,
    provider_health: &V3ProviderFailureRuntimeHealth,
    availability: &dyn V3ProviderAvailabilityReader,
    recovery_control: Option<&crate::execution_control::V3RequestExecutionControl>,
    selected: &V3Target10ConcreteProviderSelected,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    now_ms: u64,
    deterministic_sample: u64,
) -> Result<
    Result<V3FailureSuccessorObservation, V3RelayProviderTargetResolutionFailure>,
    V3OuterFailureSettlementError,
> {
    let expanded = match captured_target_09 {
        Some(expanded) => expanded.clone(),
        None if allow_route_reexpansion => {
            let manifest = manifest.ok_or(V3OuterFailureSettlementError::MissingExpandedTarget)?;
            let target = V3TargetInterpreter::default();
            let classified = target.classify_kind(selected.route.clone());
            match target.expand_candidates(manifest, classified, deterministic_sample) {
                Ok(expanded) => expanded,
                Err(error) => {
                    return match target_resolution_source(
                        "V3Target09CandidateSetExpanded",
                        "captured_target_plan_expansion_failed",
                        error,
                    ) {
                        Ok(failure) => Ok(Err(failure)),
                        Err(fault) => {
                            Err(V3OuterFailureSettlementError::TargetExpansionOperatorFault(
                                Box::new(fault),
                            ))
                        }
                    };
                }
            }
        }
        None => return Err(V3OuterFailureSettlementError::MissingExpandedTarget),
    };
    if let Some(control) = recovery_control {
        control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    }
    Ok(Ok(observe_v3_failure_successor_candidates(
        &expanded,
        availability,
        provider_health,
        recovery_control,
        failure_session_scope,
        active_keys,
        now_ms,
        deterministic_sample,
    )))
}

/// Shared Direct + Relay outer provider-failure settlement orchestrator.
/// Owns active-key failure normalization, stream rotation failure observation,
/// turn-limit detection, `record_dispatched_provider_failure`,
/// `observe_v3_failure_successor_candidates`, `attempt_recovery`, Error02–05
/// execution, and shared health settlement.
pub(crate) fn settle_v3_provider_failure_outer(
    input: V3SharedOuterFailureSettlementInput<'_>,
) -> Result<V3SharedOuterFailureSettlementOutcome, V3OuterFailureSettlementError> {
    let attempt_source = match input.normalize_active_key_dispatched {
        Some(dispatched) => routecodex_v3_error::normalize_v3_active_key_failure_source(
            input.attempt_source,
            dispatched,
        ),
        None => input.attempt_source,
    };
    let attempt_source_projection = serde_json::to_value(&attempt_source).map_err(|error| {
        V3OuterFailureSettlementError::OperatorSdkFault {
            stage: "V3Error02Classified",
            original_source: Box::new(attempt_source.clone()),
            message: format!("failed to serialize V3Error01SourceRaised: {error}"),
        }
    })?;
    if input.observe_stream_rotation_failure {
        account_rotation::observe_upstream_stream_failure(
            input.selected,
            input.active_keys,
            input.recovery_control,
            &attempt_source,
        );
    }
    let is_response_processing_failure =
        routecodex_v3_error::is_v3_recoverable_response_processing_source(&attempt_source);
    let ordinary_request = input.selected.route.estimated_history_turns.is_some();
    let session_turn_limit_rejected = ordinary_request
        && input.is_real_http_failure
        && input.provider_http_status == Some(400)
        && input
            .witness
            .is_some_and(V3ExternalHttpWitness::is_session_turn_limit_rejection);
    let reason = (!input.message.trim().is_empty()).then_some(input.message);
    let observation = observe_failure_target_plan(
        input.manifest,
        input.captured_target_09,
        input.allow_route_reexpansion,
        input.failure_session_scope,
        input.provider_health,
        input.availability,
        input.recovery_control,
        input.selected,
        input.active_keys,
        input.failure_now_ms,
        input.deterministic_sample,
    )?;
    let (observed, mut resolution_failure) = match observation {
        Ok(observed) => (Some(observed), None),
        Err(failure) => (None, Some(failure)),
    };
    let mut has_successor = observed
        .as_ref()
        .is_some_and(|o| o.eligible_active_candidate.is_some() || o.retry_alternative.is_some());
    let mut default_pool = observed
        .as_ref()
        .and_then(|o| {
            o.eligible_active_candidate
                .as_ref()
                .map(|(_, default_pool)| *default_pool)
                .or_else(|| {
                    o.retry_alternative
                        .as_ref()
                        .map(|alt| alt.candidate.default_pool_member)
                })
        })
        .unwrap_or(false);
    let timed_out_end = match attempt_recovery(
        input.recovery_control,
        input.transport_timed_out,
        has_successor,
    )
    .map_err(|message| V3OuterFailureSettlementError::RecoveryOrHealth {
        stage: "V3Error04TargetExhaustionDecision",
        message,
    })? {
        AttemptRecovery::UseTarget => false,
        AttemptRecovery::EndTimedOutTransport => true,
    };
    if timed_out_end {
        has_successor = false;
        default_pool = false;
    }
    let terminal_label = if timed_out_end {
        "terminal_no_response"
    } else {
        "terminal_default_floor_exhausted"
    };
    let resolution_failure_message = resolution_failure
        .as_ref()
        .map(|failure| failure.source.message.clone());
    let (decision_projection, decision) = if let Some(failure) = resolution_failure.take() {
        let original_source = failure.source.clone();
        run_v3_error_02_to_05_decision_operators(
            failure.projection,
            failure.source,
            V3ErrorActionScope::None,
            0,
            false,
        )
        .map_err(|error| V3OuterFailureSettlementError::OperatorSdkFault {
            stage: "V3Error05ExecutionDecision",
            original_source: Box::new(original_source),
            message: error.message,
        })?
    } else {
        let route_remaining = usize::from(has_successor && !default_pool);
        let default_available = has_successor && default_pool;
        run_v3_error_02_to_05_decision_operators(
            attempt_source_projection,
            attempt_source.clone(),
            V3ErrorActionScope::ProviderKeyModel {
                provider_id: input.selected.candidate.provider_id.clone(),
                auth_alias: input.selected.candidate.auth_alias.clone(),
                model_id: input.selected.candidate.model_id.clone(),
            },
            route_remaining,
            default_available,
        )
        .map_err(|error| V3OuterFailureSettlementError::OperatorSdkFault {
            stage: "V3Error05ExecutionDecision",
            original_source: Box::new(attempt_source.clone()),
            message: error.message,
        })?
    };
    let reselect = decision.action == routecodex_v3_error::V3Error05ExecutionAction::Reselect;
    let (trace_stage, next_provider_key, retry_selected) = if reselect {
        let Some(observed) = observed.filter(|_| has_successor) else {
            return Err(V3OuterFailureSettlementError::RecoveryOrHealth {
                stage: "V3Error05ExecutionDecision",
                message: "Error05 requested reselection without an eligible Target successor"
                    .to_string(),
            });
        };
        (
            "V3TargetLocalReselected",
            observed.next_provider_key,
            observed.retry_alternative.map(Box::new),
        )
    } else if input.require_terminal_or_reselect
        && decision.action != routecodex_v3_error::V3Error05ExecutionAction::ProjectTerminal
    {
        return Err(V3OuterFailureSettlementError::RecoveryOrHealth {
            stage: "V3Error05ExecutionDecision",
            message: format!(
                "provider failure produced invalid Error05 action {:?}",
                decision.action
            ),
        });
    } else {
        ("V3Error06ClientProjected", None, None)
    };
    if input.record_error_chain_trace {
        input.trace.extend(
            routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS
                .iter()
                .take(5)
                .copied(),
        );
        input.trace.push(trace_stage);
    } else if reselect {
        input.trace.push("V3TargetLocalReselected");
    }
    apply_v3_session_turn_limit_and_trial_cancel(
        input.provider_health,
        input.failure_session_scope,
        input.recovery_control,
        input.selected,
        session_turn_limit_rejected,
        session_turn_limit_rejected || input.frame_failure,
    )
    .map_err(|message| V3OuterFailureSettlementError::RecoveryOrHealth {
        stage: "V3ProviderHealthStateMutated",
        message,
    })?;
    let candidate_key = v3_relay_provider_candidate_key(&input.selected.candidate);
    let effective_matched_policy = input.matched_policy.or_else(|| {
        if input.is_real_http_failure {
            None
        } else {
            input.manifest.and_then(|manifest| {
                find_matching_provider_error_policy(
                    manifest,
                    input.failure_session_scope.routing_group(),
                    &input.selected.candidate.provider_id,
                    Some(&input.selected.candidate.provider_type),
                    Some(&input.selected.candidate.model_id),
                    input.status,
                    input.error_type.or(Some(attempt_source.code.as_str())),
                    &attempt_source.message,
                )
            })
        }
    });
    let has_matched_cooldown_policy = effective_matched_policy.is_some_and(|directive| {
        directive.path.iter().any(|step| {
            matches!(
                step,
                routecodex_v3_config::V3ProviderDispositionStepManifest::Cooldown { .. }
            )
        })
    });
    let mut health_classified =
        std::borrow::Cow::Borrowed(&decision.exhaustion.local_action.classified);
    if let Some(code_override) = input
        .health_error_code_override
        .filter(|code| *code != health_classified.source.code)
    {
        let mut overridden = health_classified.into_owned();
        overridden.source.code = code_override.to_owned();
        health_classified = std::borrow::Cow::Owned(overridden);
    }
    let failure_action = routecodex_v3_error::build_v3_provider_failure_action_from_v3_error_02(
        health_classified.as_ref(),
    );
    let correlation_signature =
        routecodex_v3_provider_responses::provider_correlation_signature(&failure_action);
    let precheck =
        settle_v3_provider_failure_health_precheck(&V3SharedProviderFailureHealthInput {
            provider_health: input.provider_health,
            recovery_control: input.recovery_control,
            selected: input.selected,
            candidate_key: &candidate_key,
            source_kind: &attempt_source.source_kind,
            provider_http_status: input.provider_http_status,
            source_stage: input.source_stage,
            error_type: input.error_type,
            body_read_failure: input.body_read_failure,
            is_response_processing_failure,
            has_matched_cooldown_policy,
            session_turn_limit_rejected,
            cancel_recovery_trial: session_turn_limit_rejected || input.frame_failure,
            decision: &decision,
            reason,
            error_signature: Some(&correlation_signature),
            failure_now_ms: input.failure_now_ms,
        })
        .map_err(|message| V3OuterFailureSettlementError::RecoveryOrHealth {
            stage: "V3ProviderHealthStateMutated",
            message,
        })?;
    let is_request_local_compat_failure = precheck.request_local;
    let c = &input.selected.candidate;
    let health_record = match precheck.record {
        Some(record) => record,
        None => input
            .provider_health
            .record_provider_failure_record_from_classified_with_policy_for_interface(
                input.manifest,
                effective_matched_policy,
                input.failure_session_scope,
                &c.provider_id,
                &c.interface_id,
                Some(&c.provider_type),
                Some(&c.auth_alias),
                Some(&c.model_id),
                health_classified.as_ref(),
                input.status,
                input.failure_now_ms,
            )
            .map_err(|message| V3OuterFailureSettlementError::RecoveryOrHealth {
                stage: "V3ProviderHealthStateMutated",
                message,
            })?,
    };
    // @table:decisions object=ProviderHealthRotationQueueStates module=provider-failure-policy
    const PROVIDER_HEALTH_ROTATION_QUEUE_STATES: &[(&str, bool)] =
        &[("cooldown", true), ("recovery_trial_failed", true)];
    if routecodex_v3_config::table_fsm::select(
        PROVIDER_HEALTH_ROTATION_QUEUE_STATES,
        |&(row, _)| row == health_record.state.as_str(),
    )
    .is_some()
        && input
            .selected
            .account_rotation
            .as_ref()
            .is_some_and(|rot| rot.active_size() > 1)
    {
        if let Some(keys) = input.active_keys {
            keys.evict_provider_account_to_tail(&c.provider_id, &c.auth_alias);
        }
    }
    let action_label = if reselect {
        "switch_provider"
    } else {
        terminal_label
    };
    Ok(V3SharedOuterFailureSettlementOutcome {
        attempt_source,
        decision_projection,
        decision,
        resolution_failure_message,
        action_label,
        next_provider_key,
        retry_selected,
        health_record,
        is_request_local_compat_failure,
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
    provider_body_read_failure: Option<&V3ProviderBodyReadFailure>,
    active_keys: Option<&routecodex_v3_target::V3ActiveKeySelectionState>,
    transport_timed_out: bool,
) -> Result<V3RelayProviderFailurePolicyResult, Result<String, V3RelayErrorOperatorFault>> {
    // The external classification belongs to a real upstream HTTP status: the
    // legacy source code is `provider_http_{status}` and the external link code
    // remains `HTTP_{status}`. Active episodes also retain the actual Provider
    // error category so Error can distinguish quota/auth from ordinary429.
    let is_real_http_failure = provider_status == Some(status);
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
    // Preserve the original typed Error01 source of this provider attempt before
    // the Error05 decision consumes it, so a later target-resolution failure
    // cannot erase the provider cause that actually began this attempt.
    let initial_source = if let Some(mut source) = attempt_source {
        if let Some(external) = source.external_error.as_mut() {
            external.status = external.status.or(provider_status);
        }
        source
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
        .map(|(_, source)| source)
        .map_err(Err)?
    } else {
        build_v3_relay_provider_attempt_source(
            &selected,
            source_stage,
            external_error_type.as_deref(),
            &message,
            provider_status,
            external_link_code.as_deref(),
        )
        .map(|(_, source)| source)
        .map_err(Err)?
    };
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
    let availability = context
        .provider_health
        .session_bound_availability(&context.failure_session_scope);
    let failure_now_ms =
        v3_relay_provider_policy_now_epoch_ms().map_err(v3_relay_provider_policy_ordinary_error)?;
    let settled = settle_v3_provider_failure_outer(V3SharedOuterFailureSettlementInput {
        manifest: Some(context.manifest),
        captured_target_09: context.captured_target_09,
        allow_route_reexpansion: true,
        failure_session_scope: &context.failure_session_scope,
        provider_health: context.provider_health,
        availability: &availability,
        recovery_control: context.recovery_control,
        selected: &selected,
        active_keys,
        deterministic_sample: context.deterministic_sample,
        source_stage,
        status,
        error_type: error_type.as_deref(),
        message: &message,
        matched_policy,
        health_error_code_override: (is_real_http_failure && (400..=599).contains(&status))
            .then_some(error_type.as_deref())
            .flatten(),
        attempt_source: initial_source,
        normalize_active_key_dispatched: (active_keys.is_some()
            && selected.active_selection.is_some())
        .then_some(true),
        observe_stream_rotation_failure: true,
        is_real_http_failure,
        provider_http_status: is_real_http_failure.then_some(status),
        witness: state.last_external_http.as_ref(),
        body_read_failure: provider_body_read_failure,
        transport_timed_out,
        frame_failure: false,
        require_terminal_or_reselect: false,
        record_error_chain_trace: false,
        failure_now_ms,
        trace: state.trace,
    })
    .map_err(|error| match error {
        V3OuterFailureSettlementError::MissingExpandedTarget => {
            v3_relay_provider_policy_ordinary_error("routed candidate set missing")
        }
        V3OuterFailureSettlementError::OperatorSdkFault {
            original_source,
            message,
            ..
        } => Err(relay_error_operator_fault(
            "relay_error_operator_sdk_failure",
            message,
            Some(*original_source),
        )),
        V3OuterFailureSettlementError::TargetExpansionOperatorFault(fault) => Err(*fault),
        V3OuterFailureSettlementError::RecoveryOrHealth { message, .. } => {
            v3_relay_provider_policy_ordinary_error(message)
        }
    })?;
    let terminal_projection = terminal_projection_for(
        settled.decision_projection,
        &settled.decision,
        matched_policy,
    )
    .map_err(Err)?;
    let terminal_disposition = if settled.resolution_failure_message.is_none() {
        terminal_disposition_for(
            &settled.decision,
            state,
            provider_body_read_failure.map(|failure| failure.reason.as_str()),
        )
    } else {
        None
    };
    let (status, error_type, message, action) = match settled.resolution_failure_message {
        Some(message) => (
            500,
            Some("target_resolution_failure".to_string()),
            message,
            "project_target_resolution_failure",
        ),
        None => (
            status,
            error_type,
            message,
            relay_failure_event_label(
                &settled.decision.action,
                settled.is_request_local_compat_failure,
            ),
        ),
    };
    Ok(V3RelayProviderFailurePolicyResult {
        terminal_projection,
        terminal_disposition,
        decision: settled.decision,
        retry_selected: settled.retry_selected,
        event: build_v3_relay_provider_failure_policy_event(
            V3RelayProviderFailurePolicyEventInput {
                candidate: selected.candidate,
                status,
                error_type,
                message,
                health_record: settled.health_record,
                action,
                next_provider_key: settled.next_provider_key,
                wait_ms: None,
                diagnostic_source: settled.attempt_source,
            },
        ),
    })
}

fn relay_failure_event_label(
    action: &routecodex_v3_error::V3Error05ExecutionAction,
    request_local: bool,
) -> &'static str {
    use routecodex_v3_error::V3Error05ExecutionAction as Action;
    // Relay diagnostics only. No row grants a retry or a health mutation.
    // @table:decisions object=RelayFailureDiagnosticLabel module=failure-policy
    const LABELS: &[(Action, Option<bool>, Option<&str>)] = &[
        (Action::Reselect, None, Some("switch_provider")),
        (
            Action::ProjectTerminal,
            Some(true),
            Some("terminal_request_local_provider_compat_exhausted"),
        ),
        (
            Action::ProjectTerminal,
            Some(false),
            Some("terminal_route_and_default_exhausted"),
        ),
        (Action::ClientDisconnected, None, None),
        (Action::RejectNonProviderError, None, None),
    ];
    routecodex_v3_config::table_fsm::decide_one(
        LABELS,
        |(kind, local, _)| kind == action && local.is_none_or(|required| required == request_local),
        |(_, _, label)| label.unwrap_or_else(|| action.observability_label()),
    )
    .expect("each Err05 action has one Relay event label")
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
            table_fsm::matching(&policy.path, |step| {
                matches!(step, V3ProviderDispositionStepManifest::Project { .. })
            })
            .next_back()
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
    table_fsm::ordered(&manifest.error.provider_error_action_policy, |policy| {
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
    action: &V3ProviderFailureAction,
) -> Result<Option<V3ProviderFailurePolicy>, String> {
    let Some((scope, duration_ms, until_restart, step_threshold)) =
        table_fsm::matching_map(&policy.path, |step| match step {
            V3ProviderDispositionStepManifest::Cooldown {
                scope,
                duration_ms,
                until_restart,
                failure_threshold,
                ..
            } => Some((*scope, *duration_ms, *until_restart, *failure_threshold)),
            _ => None,
        })
        .next()
    else {
        return Ok(None);
    };
    let default_threshold = if action.recovery
        == routecodex_v3_provider_responses::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
    {
        1
    } else {
        routecodex_v3_config::internal::v3_internal_health_policy().recoverable_streak_threshold
    };
    match scope {
        V3ProviderErrorActionScope::AuthKey | V3ProviderErrorActionScope::ProviderModel => {
            Ok(Some(V3ProviderFailurePolicy {
                failure_threshold: step_threshold.unwrap_or(default_threshold),
                cooldown_ms: duration_ms.unwrap_or(1),
                probe_interval_ms: 5_000,
                max_probe_interval_ms: None,
                long_probe_backoff: false,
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

#[cfg(test)]
fn build_v3_relay_provider_error_05_decision(
    selected: &V3Target10ConcreteProviderSelected,
    source_projection: Value,
    source: V3Error01SourceRaised,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
) -> Result<(Value, V3Error05ExecutionDecision), V3RelayErrorOperatorFault> {
    let original_source = source.clone();
    crate::operation_runner::run_v3_error_02_to_05_decision_operators(
        source_projection,
        source,
        V3ErrorActionScope::ProviderKeyModel {
            provider_id: selected.candidate.provider_id.clone(),
            auth_alias: selected.candidate.auth_alias.clone(),
            model_id: selected.candidate.model_id.clone(),
        },
        route_pool_remaining_after_exclusion,
        default_pool_available,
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
    let facts = crate::router_request_facts::build_v3_router_request_facts_for_resolve_target(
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
        None,
        input.now_ms,
        input.deterministic_sample,
        None,
    ) {
        Ok(selected) => V3RelayProviderTargetResolution::Selected(selected),
        Err(_exhausted) => V3RelayProviderTargetResolution::Exhausted,
    }
}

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

mod events;

/// 瞬态失败（SSE 流内/挂起）同 provider 重试预算：与
/// `V3_TRANSIENT_PROVIDER_RETRY_BUDGET` 一致（=2 次重试，
/// 共 3 次尝试）；第 3 次尝试仍失败才回报一次并切 provider。语义属于
/// provider 内部失败重试，与入口（direct/relay/chat）无关。
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod req03_opaque_owner_tests;

#[cfg(test)]
mod req04_target_owner_tests;
