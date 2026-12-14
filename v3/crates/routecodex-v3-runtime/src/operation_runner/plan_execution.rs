use super::{OperationRunnerError, V3Err01SourceInput};
use crate::hub_v1::{V3HubEntryProtocol, V3HubExecutionMode};
use crate::nodes::V3Execution11ProtocolDecisionMode;
use crate::provider_failure_runtime_policy::{
    expand_v3_relay_target_candidates_from_opaque_hit, raise_v3_source_via_err01,
    V3ProviderFailureRuntimeHealth,
};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{
    V3Error01SourceRaised, V3ErrorSourceKind, V3ProviderFailureSessionScope,
};
use routecodex_v3_target::{
    V3ActiveKeySelectionContext, V3ActiveKeySelectionState, V3Target09CandidateSetExpanded,
    V3Target10ConcreteProviderSelected, V3TargetExhaustion, V3TargetInterpreter,
};
use routecodex_v3_virtual_router::V3Router07OpaqueTargetHitOnce;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(crate) const PLANNING_RESIDENCE_DEADLINE_EXCEEDED: &str = "request_residence_deadline_exceeded";

#[derive(Clone)]
pub(crate) enum V3PreferredSelection {
    Fresh(V3Target10ConcreteProviderSelected),
    FailedRetry(V3Target10ConcreteProviderSelected),
}

impl V3PreferredSelection {
    pub(crate) fn pending(
        selected: V3Target10ConcreteProviderSelected,
        episode: Option<&routecodex_v3_target::V3ActiveKeyEpisode>,
    ) -> Self {
        if episode.is_some_and(|episode| {
            episode.can_retry(true)
                && selected.active_selection.as_ref() == Some(&episode.selection)
        }) {
            Self::FailedRetry(selected)
        } else {
            Self::Fresh(selected)
        }
    }
}

#[derive(Clone)]
pub(crate) enum V3PlanExecutionTargetSource {
    OpaqueHit(V3Router07OpaqueTargetHitOnce),
    Expanded(V3Target09CandidateSetExpanded),
}

#[derive(Clone)]
pub(crate) enum V3PlanExecutionModePolicy {
    RelayOnly {
        entry_protocol: V3HubEntryProtocol,
    },
    DirectEntry {
        entry_protocol: V3HubEntryProtocol,
        allowed_modes: Vec<String>,
    },
    NativeResponsesCompact {
        allowed_modes: Vec<String>,
    },
}

impl V3PlanExecutionModePolicy {
    pub(crate) fn responses_entry(
        allowed_modes: Vec<String>,
        purpose: crate::nodes::V3RequestPurpose,
    ) -> Self {
        if purpose == crate::nodes::V3RequestPurpose::NativeCompaction {
            Self::NativeResponsesCompact { allowed_modes }
        } else {
            Self::DirectEntry {
                entry_protocol: V3HubEntryProtocol::Responses,
                allowed_modes,
            }
        }
    }
}

#[derive(Clone, Copy)]
enum V3PlanExecutionPhase {
    AdmitAtExecution,
    PreplanWithoutAdmission,
}

pub(crate) struct V3PlanExecutionCompleted {
    pub(crate) expanded: V3Target09CandidateSetExpanded,
    pub(crate) selected: V3Target10ConcreteProviderSelected,
    pub(crate) request_local_excluded_candidates: BTreeMap<String, u8>,
    pub(crate) execution_mode: V3HubExecutionMode,
    pub(crate) protocol_decision: crate::nodes::V3Execution11ProtocolDecision,
}

pub(crate) enum V3PlanExecutionStop {
    Exhausted {
        expanded: Box<V3Target09CandidateSetExpanded>,
        exhaustion: Box<V3TargetExhaustion>,
        source: Option<V3Error01SourceRaised>,
    },
    Failed(V3Error01SourceRaised),
    OperatorFault(crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault),
}

pub(crate) enum V3PlanExecutionOutcome {
    Selected {
        execution_planned_request: Value,
        plan: V3PlanExecutionCompleted,
    },
    Exhausted {
        expanded: V3Target09CandidateSetExpanded,
        exhaustion: V3TargetExhaustion,
        source: Option<V3Error01SourceRaised>,
    },
    Failed(V3Error01SourceRaised),
    OperatorFault(crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault),
}

enum PlanExecutionOperatorOutput {
    Preplanned {
        expanded: V3Target09CandidateSetExpanded,
        decision: crate::nodes::V3Execution11ProtocolDecision,
        request_local_excluded_candidates: BTreeMap<String, u8>,
    },
    Selected {
        expanded: V3Target09CandidateSetExpanded,
        decision: crate::nodes::V3Execution11ProtocolDecision,
        request_local_excluded_candidates: BTreeMap<String, u8>,
    },
    Exhausted {
        expanded: V3Target09CandidateSetExpanded,
        exhaustion: V3TargetExhaustion,
        source: Option<V3Error01SourceRaised>,
    },
    Failed(V3Error01SourceRaised),
    OperatorFault(crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault),
}

struct PlanExecutionOperator {
    phase: V3PlanExecutionPhase,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_local_excluded_candidates: BTreeMap<String, u8>,
    request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    preferred_selected: Option<V3PreferredSelection>,
    mode_policy: V3PlanExecutionModePolicy,
    transport_is_offline: bool,
}

impl PlanExecutionOperator {
    #[allow(clippy::too_many_arguments)]
    fn new(
        phase: V3PlanExecutionPhase,
        manifest: V3Config05ManifestPublished,
        target_source: V3PlanExecutionTargetSource,
        failure_session_scope: V3ProviderFailureSessionScope,
        provider_health: V3ProviderFailureRuntimeHealth,
        active_keys: Option<Arc<V3ActiveKeySelectionState>>,
        request_local_excluded_candidates: BTreeMap<String, u8>,
        request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
        now_ms: u64,
        deterministic_sample: u64,
        preferred_selected: Option<V3PreferredSelection>,
        mode_policy: V3PlanExecutionModePolicy,
        transport_is_offline: bool,
    ) -> Self {
        Self {
            phase,
            manifest,
            target_source,
            failure_session_scope,
            provider_health,
            active_keys,
            request_local_excluded_candidates,
            request_execution_control,
            now_ms,
            deterministic_sample,
            preferred_selected,
            mode_policy,
            transport_is_offline,
        }
    }

    fn decide_execution_mode(
        &self,
        selected: V3Target10ConcreteProviderSelected,
    ) -> crate::shared_parts::V3DirectSourceResult<crate::nodes::V3Execution11ProtocolDecision>
    {
        let (entry_protocol, allowed_modes) = match &self.mode_policy {
            V3PlanExecutionModePolicy::RelayOnly { entry_protocol } => {
                (*entry_protocol, vec!["relay".to_string()])
            }
            V3PlanExecutionModePolicy::DirectEntry {
                entry_protocol,
                allowed_modes,
            } => (*entry_protocol, allowed_modes.clone()),
            V3PlanExecutionModePolicy::NativeResponsesCompact { allowed_modes } => {
                let direct_allowed = allowed_modes
                    .iter()
                    .any(|mode| mode.eq_ignore_ascii_case("direct"));
                let relay_allowed = allowed_modes
                    .iter()
                    .any(|mode| mode.eq_ignore_ascii_case("relay"));
                let mode = super::resolve_execution_mode_plan(&super::V3ExecutionModePlanContext {
                    entry_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
                    selected_provider_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
                    direct_allowed,
                    relay_allowed,
                    responses_process_requires_relay: false,
                    native_compact: true,
                })
                .map_err(|rejection| {
                    crate::shared_parts::direct_plain_error(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3Execution11ProtocolDecision",
                        rejection.code,
                        rejection.message,
                    )
                })?;
                // Native compact is a Responses endpoint with its own
                // response object. The ordinary Responses Chat process
                // setting cannot represent that compact object.
                return Ok(crate::nodes::V3Execution11ProtocolDecision {
                    mode,
                    entry_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
                    selected_provider_protocol: crate::hub_v1::V3HubProviderWireProtocol::Responses,
                    target: selected,
                });
            }
        };
        let entry_protocol = match entry_protocol {
            V3HubEntryProtocol::Responses => "responses",
            V3HubEntryProtocol::Anthropic => "anthropic_messages",
            V3HubEntryProtocol::Gemini => "gemini",
            V3HubEntryProtocol::OpenAiChat => "openai_chat",
        };
        crate::nodes::build_v3_execution_11_protocol_decision_from_v3_target_10(
            selected,
            entry_protocol,
            &allowed_modes,
        )
        .map_err(crate::nodes::raise_v3_execution_11_protocol_decision_failure)
    }

    fn execute_plan(&self) -> PlanExecutionOperatorOutput {
        let mut expanded = match &self.target_source {
            V3PlanExecutionTargetSource::Expanded(expanded) => expanded.clone(),
            V3PlanExecutionTargetSource::OpaqueHit(hit) => {
                match expand_v3_relay_target_candidates_from_opaque_hit(
                    &self.manifest,
                    hit.clone(),
                    self.deterministic_sample,
                ) {
                    Ok(expanded) => expanded,
                    Err(Ok(source)) => return PlanExecutionOperatorOutput::Failed(source),
                    Err(Err(fault)) => return PlanExecutionOperatorOutput::OperatorFault(fault),
                }
            }
        };
        if matches!(
            self.mode_policy,
            V3PlanExecutionModePolicy::NativeResponsesCompact { .. }
        ) {
            let incompatible: BTreeSet<_> = expanded
                .candidates
                .iter()
                .filter(|candidate| {
                    !(crate::hub_v1::provider_wire_protocol_for_selected_candidate(candidate)
                        .is_ok_and(|protocol| {
                            protocol == crate::hub_v1::V3HubProviderWireProtocol::Responses
                        })
                        && candidate.responses_transport
                            == routecodex_v3_config::V3ResponsesTransportKind::Http)
                })
                .map(|candidate| candidate.active_key_identity())
                .collect();
            expanded
                .protocol_incompatible_identities
                .extend(incompatible);
        }
        // Selection remains immediate and never waits. Declared candidates are
        // not excluded by local capacity state; a real Provider failure switches
        // to the next declared candidate on the following iteration.
        let exclusions = self.request_local_excluded_candidates.clone();
        let mut local_skipped_identities = BTreeSet::new();
        let mut preferred = self.preferred_selected.clone();
        let selected = loop {
            let failed_retry = matches!(preferred, Some(V3PreferredSelection::FailedRetry(_)));
            let choice = match preferred.take() {
                Some(
                    V3PreferredSelection::Fresh(choice) | V3PreferredSelection::FailedRetry(choice),
                ) => choice,
                None => {
                    let excluded_active = self.active_keys.as_ref().map(|_| {
                        let mut excluded: BTreeSet<_> = expanded
                            .candidates
                            .iter()
                            .filter(|candidate| {
                                exclusions
                                    .get(&crate::provider_failure_runtime_policy::v3_relay_provider_candidate_key(candidate))
                                    .copied()
                                    .unwrap_or(0)
                                    >= routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
                                    || self.request_execution_control.as_ref().is_some_and(|control| {
                                        control
                                            .dispatched_failed_providers()
                                            .contains(&candidate.provider_id)
                                            || control
                                                .undispatched_skipped_identities()
                                                .contains(&candidate.active_key_identity())
                                    })
                            })
                            .map(|candidate| candidate.active_key_identity())
                            .collect();
                        excluded.extend(local_skipped_identities.iter().cloned());
                        excluded
                    });
                    let active_context =
                        match (self.active_keys.as_deref(), excluded_active.as_ref()) {
                            (Some(state), Some(excluded)) => Some(V3ActiveKeySelectionContext {
                                listener_id: self.failure_session_scope.server_id(),
                                session_id: self
                                    .failure_session_scope
                                    .is_client_session()
                                    .then_some(self.failure_session_scope.session_id()),
                                state,
                                excluded,
                            }),
                            _ => None,
                        };
                    match crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global_and_skips(
                        &V3TargetInterpreter::default(),
                        expanded.clone(),
                        &self.failure_session_scope,
                        &self
                            .provider_health
                            .session_bound_availability(&self.failure_session_scope),
                        &self.provider_health,
                        &exclusions,
                        self.request_execution_control.as_ref(),
                        Some(&local_skipped_identities),
                        self.now_ms,
                        self.deterministic_sample,
                        active_context.as_ref(),
                    ) {
                        Ok(selected) => selected,
                        Err(exhaustion) => {
                            return PlanExecutionOperatorOutput::Exhausted {
                                expanded,
                                exhaustion,
                                source: None,
                            }
                        }
                    }
                }
            };
            let identity = choice.candidate.active_key_identity();
            let candidate_key =
                crate::provider_failure_runtime_policy::v3_relay_provider_candidate_key(
                    &choice.candidate,
                );
            let already_excluded = local_skipped_identities.contains(&identity)
                || exclusions.get(&candidate_key).copied().unwrap_or(0)
                    >= routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
                || self
                    .request_execution_control
                    .as_ref()
                    .is_some_and(|control| {
                        control
                            .dispatched_failed_providers()
                            .contains(&choice.candidate.provider_id)
                            || control
                                .undispatched_skipped_identities()
                                .contains(&identity)
                    });
            if already_excluded {
                continue;
            }
            if !V3TargetInterpreter::candidate_within_turn_limit(
                &self.manifest,
                &expanded.route,
                &choice.candidate,
            ) {
                if let Some(control) = self.request_execution_control.as_ref() {
                    control.record_undispatched_identity_skip(identity.clone());
                }
                local_skipped_identities.insert(identity);
                continue;
            }
            let observation = crate::provider_failure_runtime_policy::refresh_selected_dispatch(
                &choice,
                Some(&expanded),
                self.active_keys.as_deref(),
                self.request_execution_control.as_ref(),
                &self.provider_health,
                &self.failure_session_scope,
                &exclusions,
                Some(&local_skipped_identities),
                self.now_ms,
                self.transport_is_offline,
            );
            let Err(reason) = observation else {
                break choice;
            };
            if failed_retry
                || reason
                    == crate::provider_failure_runtime_policy::V3SelectionInvalidation::Unavailable
            {
                if let Some(control) = self.request_execution_control.as_ref() {
                    control.record_undispatched_identity_skip(identity.clone());
                }
                local_skipped_identities.insert(identity);
            }
        };
        let decision = match self.decide_execution_mode(selected) {
            Ok(decision) => decision,
            Err(Ok(source)) => return PlanExecutionOperatorOutput::Failed(source),
            Err(Err(fault)) => return PlanExecutionOperatorOutput::OperatorFault(fault),
        };
        match self.phase {
            V3PlanExecutionPhase::PreplanWithoutAdmission => {
                PlanExecutionOperatorOutput::Preplanned {
                    expanded,
                    decision,
                    request_local_excluded_candidates: exclusions,
                }
            }
            V3PlanExecutionPhase::AdmitAtExecution => PlanExecutionOperatorOutput::Selected {
                expanded,
                decision,
                request_local_excluded_candidates: exclusions,
            },
        }
    }
}

#[cfg(test)]
pub(crate) fn run_v3_plan_execution_operator(
    target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    request_local_excluded_candidates: BTreeMap<String, u8>,
    now_ms: u64,
    deterministic_sample: u64,
    preferred_selected: Option<V3Target10ConcreteProviderSelected>,
    mode_policy: V3PlanExecutionModePolicy,
) -> Result<V3PlanExecutionOutcome, OperationRunnerError> {
    run_v3_plan_execution_operator_with_selection_state(
        target_resolved_request,
        manifest,
        target_source,
        failure_session_scope,
        provider_health,
        None,
        request_local_excluded_candidates,
        None,
        now_ms,
        deterministic_sample,
        preferred_selected.map(V3PreferredSelection::Fresh),
        mode_policy,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_v3_plan_execution_operator_with_selection_state(
    target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_local_excluded_candidates: BTreeMap<String, u8>,
    request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    preferred_selected: Option<V3PreferredSelection>,
    mode_policy: V3PlanExecutionModePolicy,
    transport_is_offline: bool,
) -> Result<V3PlanExecutionOutcome, OperationRunnerError> {
    let operator = PlanExecutionOperator::new(
        V3PlanExecutionPhase::AdmitAtExecution,
        manifest,
        target_source,
        failure_session_scope,
        provider_health,
        active_keys,
        request_local_excluded_candidates,
        request_execution_control,
        now_ms,
        deterministic_sample,
        preferred_selected,
        mode_policy,
        transport_is_offline,
    );
    let output = operator.execute_plan();
    match output {
        PlanExecutionOperatorOutput::Failed(source) => Ok(V3PlanExecutionOutcome::Failed(source)),
        PlanExecutionOperatorOutput::OperatorFault(fault) => {
            Ok(V3PlanExecutionOutcome::OperatorFault(fault))
        }
        output => Ok(match output {
            PlanExecutionOperatorOutput::Preplanned { .. } => {
                return Err(OperationRunnerError::new(
                    "admitting plan_execution operator returned a preplanned output",
                ))
            }
            PlanExecutionOperatorOutput::Selected {
                expanded,
                decision,
                request_local_excluded_candidates,
            } => V3PlanExecutionOutcome::Selected {
                execution_planned_request: target_resolved_request,
                plan: V3PlanExecutionCompleted {
                    expanded,
                    selected: decision.target.clone(),
                    request_local_excluded_candidates,
                    execution_mode: match decision.mode {
                        V3Execution11ProtocolDecisionMode::SameProtocolDirect => {
                            V3HubExecutionMode::Direct
                        }
                        V3Execution11ProtocolDecisionMode::HubRelay => V3HubExecutionMode::Relay,
                    },
                    protocol_decision: decision,
                },
            },
            PlanExecutionOperatorOutput::Exhausted {
                expanded,
                exhaustion,
                source,
            } => V3PlanExecutionOutcome::Exhausted {
                expanded,
                exhaustion,
                source,
            },
            PlanExecutionOperatorOutput::Failed(source) => V3PlanExecutionOutcome::Failed(source),
            PlanExecutionOperatorOutput::OperatorFault(fault) => {
                V3PlanExecutionOutcome::OperatorFault(fault)
            }
        }),
    }
}

pub(crate) struct V3PlanExecutionPreplan {
    pub(crate) expanded: V3Target09CandidateSetExpanded,
    pub(crate) protocol_decision: crate::nodes::V3Execution11ProtocolDecision,
    pub(crate) request_local_excluded_candidates: BTreeMap<String, u8>,
}

#[cfg(test)]
pub(crate) fn run_v3_plan_execution_preplan_operator(
    target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    request_local_excluded_candidates: BTreeMap<String, u8>,
    now_ms: u64,
    deterministic_sample: u64,
    mode_policy: V3PlanExecutionModePolicy,
) -> Result<V3PlanExecutionPreplan, V3PlanExecutionStop> {
    run_v3_plan_execution_preplan_operator_with_active_keys(
        target_resolved_request,
        manifest,
        target_source,
        failure_session_scope,
        provider_health,
        None,
        request_local_excluded_candidates,
        now_ms,
        deterministic_sample,
        mode_policy,
    )
}

pub(crate) fn run_v3_plan_execution_preplan_operator_with_active_keys(
    target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_local_excluded_candidates: BTreeMap<String, u8>,
    now_ms: u64,
    deterministic_sample: u64,
    mode_policy: V3PlanExecutionModePolicy,
) -> Result<V3PlanExecutionPreplan, V3PlanExecutionStop> {
    let operator = PlanExecutionOperator::new(
        V3PlanExecutionPhase::PreplanWithoutAdmission,
        manifest,
        target_source,
        failure_session_scope,
        provider_health,
        active_keys,
        request_local_excluded_candidates,
        None,
        now_ms,
        deterministic_sample,
        None,
        mode_policy,
        false,
    );
    super::provider_request::RequestStage::Plan
        .run(
            target_resolved_request,
            None,
            move |request| match operator.execute_plan() {
                PlanExecutionOperatorOutput::Preplanned {
                    expanded,
                    decision,
                    request_local_excluded_candidates,
                } => Ok((
                    request,
                    V3PlanExecutionPreplan {
                        expanded,
                        protocol_decision: decision,
                        request_local_excluded_candidates,
                    },
                )),
                PlanExecutionOperatorOutput::Exhausted {
                    expanded,
                    exhaustion,
                    source,
                    ..
                } => Err(V3PlanExecutionStop::Exhausted {
                    expanded: Box::new(expanded),
                    exhaustion: Box::new(exhaustion),
                    source,
                }),
                PlanExecutionOperatorOutput::Failed(source) => {
                    Err(V3PlanExecutionStop::Failed(source))
                }
                PlanExecutionOperatorOutput::OperatorFault(fault) => {
                    Err(V3PlanExecutionStop::OperatorFault(fault))
                }
                PlanExecutionOperatorOutput::Selected { .. } => Err(plan_execution_operator_error(
                    "preplanning plan_execution operator returned an admitting output",
                )),
            },
            plan_execution_operator_error,
        )
        .map(|(_, plan)| plan)
}

fn plan_execution_operator_error(message: impl Into<String>) -> V3PlanExecutionStop {
    match raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        "V3OperationRunnerPlanExecution",
        "plan_execution_operator_failed",
        message,
        V3Err01SourceInput::Plain,
    ) {
        Ok((_, source)) => V3PlanExecutionStop::Failed(source),
        Err(fault) => V3PlanExecutionStop::OperatorFault(fault),
    }
}

pub(crate) async fn await_v3_plan_execution_with_deadline<T, E: From<V3PlanExecutionStop>>(
    deadline: std::time::Instant,
    planning: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::time::timeout_at(tokio::time::Instant::from_std(deadline), planning)
        .await
        .unwrap_or_else(|_| {
            let stop = match raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                "V3OperationRunnerPlanExecution",
                PLANNING_RESIDENCE_DEADLINE_EXCEEDED,
                "target planning exceeded the request residence deadline",
                V3Err01SourceInput::Plain,
            ) {
                Ok((_, source)) => V3PlanExecutionStop::Failed(source),
                Err(fault) => V3PlanExecutionStop::OperatorFault(fault),
            };
            Err(stop.into())
        })
}

/// Runtime planning entrypoint used by the Direct and Relay kernels.
///
/// Selection is immediate and nonblocking. Declared candidates are not
/// excluded by local capacity state; no recovery, probe or Deferred wait exists
/// on the request path. The request budget is retained only for the original
/// residence deadline.
#[cfg(test)]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_v3_plan_execution_operator_with_probes<'a>(
    _attempt_budget: crate::execution_control::V3AttemptBudget,
    target_resolved_request: Value,
    manifest: &'a V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: &'a V3ProviderFailureSessionScope,
    provider_health: &'a V3ProviderFailureRuntimeHealth,
    request_local_excluded_candidates: &'a BTreeMap<String, u8>,
    request_local_busy_candidates: &'a BTreeSet<String>,
    now_ms: u64,
    deterministic_sample: u64,
    _allow_exhaustion_rescue_probe: bool,
    preferred_selected: Option<V3Target10ConcreteProviderSelected>,
    mode_policy: V3PlanExecutionModePolicy,
) -> std::pin::Pin<
    Box<
        impl std::future::Future<
                Output = Result<(Value, V3PlanExecutionCompleted), V3PlanExecutionStop>,
            > + Send
            + 'a,
    >,
> {
    run_v3_plan_execution_operator_with_probes_active_keys(
        _attempt_budget,
        target_resolved_request,
        manifest,
        target_source,
        failure_session_scope,
        provider_health,
        None,
        request_local_excluded_candidates,
        request_local_busy_candidates,
        None,
        now_ms,
        deterministic_sample,
        _allow_exhaustion_rescue_probe,
        preferred_selected.map(V3PreferredSelection::Fresh),
        mode_policy,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_v3_plan_execution_operator_with_probes_active_keys<'a>(
    _attempt_budget: crate::execution_control::V3AttemptBudget,
    target_resolved_request: Value,
    manifest: &'a V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: &'a V3ProviderFailureSessionScope,
    provider_health: &'a V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_local_excluded_candidates: &'a BTreeMap<String, u8>,
    request_local_busy_candidates: &'a BTreeSet<String>,
    request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    _allow_exhaustion_rescue_probe: bool,
    preferred_selected: Option<V3PreferredSelection>,
    mode_policy: V3PlanExecutionModePolicy,
    transport_is_offline: bool,
) -> std::pin::Pin<
    Box<
        impl std::future::Future<
                Output = Result<(Value, V3PlanExecutionCompleted), V3PlanExecutionStop>,
            > + Send
            + 'a,
    >,
> {
    Box::pin(async move {
        let _ = request_local_busy_candidates;
        super::provider_request::RequestStage::Plan.run(
            target_resolved_request,
            None,
            prepare_attempt_planning(
                manifest,
                target_source,
                failure_session_scope,
                provider_health,
                active_keys,
                request_local_excluded_candidates,
                request_execution_control,
                now_ms,
                deterministic_sample,
                preferred_selected,
                mode_policy,
                transport_is_offline,
            ),
            plan_execution_operator_error,
        )
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_attempt_planning(
    manifest: &V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: &V3ProviderFailureSessionScope,
    provider_health: &V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_local_excluded_candidates: &BTreeMap<String, u8>,
    request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    preferred_selected: Option<V3PreferredSelection>,
    mode_policy: V3PlanExecutionModePolicy,
    transport_is_offline: bool,
) -> impl FnOnce(Value) -> Result<(Value, V3PlanExecutionCompleted), V3PlanExecutionStop> + Send + 'static
{
    let manifest = manifest.clone();
    let scope = failure_session_scope.clone();
    let health = provider_health.clone();
    let exclusions = request_local_excluded_candidates.clone();
    move |request| {
        let outcome = run_v3_plan_execution_operator_with_selection_state(
            request,
            manifest,
            target_source,
            scope,
            health,
            active_keys,
            exclusions,
            request_execution_control,
            now_ms,
            deterministic_sample,
            preferred_selected,
            mode_policy,
            transport_is_offline,
        )
        .map_err(|error| plan_execution_operator_error(error.message))?;
        match outcome {
            V3PlanExecutionOutcome::Selected {
                execution_planned_request,
                plan,
            } => Ok((execution_planned_request, plan)),
            V3PlanExecutionOutcome::Exhausted {
                expanded,
                exhaustion,
                source,
            } => Err(V3PlanExecutionStop::Exhausted {
                expanded: Box::new(expanded),
                exhaustion: Box::new(exhaustion),
                source,
            }),
            V3PlanExecutionOutcome::Failed(source) => Err(V3PlanExecutionStop::Failed(source)),
            V3PlanExecutionOutcome::OperatorFault(fault) => {
                Err(V3PlanExecutionStop::OperatorFault(fault))
            }
        }
    }
}

#[cfg(test)]
#[path = "plan_execution/tests.rs"]
pub(crate) mod tests;
