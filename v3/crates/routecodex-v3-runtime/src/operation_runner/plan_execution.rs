use super::{OperationRunnerError, V3Err01SourceInput};
use crate::nodes::V3Execution11ProtocolDecisionMode;
use crate::policy_api::{
    expand_v3_relay_target_candidates_from_opaque_hit, raise_v3_source_via_err01,
    V3ProviderFailureRuntimeHealth,
};
use crate::protocol_contract::{
    provider_wire_protocol_for_selected_candidate, V3HubEntryProtocol, V3HubExecutionMode,
    V3HubProviderWireProtocol,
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
use std::collections::BTreeSet;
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
    OperatorFault(crate::policy_api::V3RelayErrorOperatorFault),
}

pub(crate) enum V3PlanExecutionOutcome {
    Selected {
        plan: V3PlanExecutionCompleted,
    },
    Exhausted {
        expanded: V3Target09CandidateSetExpanded,
        exhaustion: V3TargetExhaustion,
        source: Option<V3Error01SourceRaised>,
    },
    Failed(V3Error01SourceRaised),
    OperatorFault(crate::policy_api::V3RelayErrorOperatorFault),
}

enum PlanExecutionOperatorOutput {
    Preplanned {
        expanded: V3Target09CandidateSetExpanded,
        decision: crate::nodes::V3Execution11ProtocolDecision,
    },
    Selected {
        expanded: V3Target09CandidateSetExpanded,
        decision: crate::nodes::V3Execution11ProtocolDecision,
    },
    Exhausted {
        expanded: V3Target09CandidateSetExpanded,
        exhaustion: V3TargetExhaustion,
        source: Option<V3Error01SourceRaised>,
    },
    Failed(V3Error01SourceRaised),
    OperatorFault(crate::policy_api::V3RelayErrorOperatorFault),
}

struct PlanExecutionOperator {
    phase: V3PlanExecutionPhase,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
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
    ) -> crate::direct_source_error_api::V3DirectSourceResult<
        crate::nodes::V3Execution11ProtocolDecision,
    > {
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
                    entry_protocol: V3HubProviderWireProtocol::Responses,
                    selected_provider_protocol: V3HubProviderWireProtocol::Responses,
                    direct_allowed,
                    relay_allowed,
                    responses_process_requires_relay: false,
                    native_compact: true,
                })
                .map_err(|rejection| {
                    crate::direct_source_error_api::direct_plain_error(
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
                    entry_protocol: V3HubProviderWireProtocol::Responses,
                    selected_provider_protocol: V3HubProviderWireProtocol::Responses,
                    target: selected,
                });
            }
        };
        let entry_protocol = match entry_protocol {
            V3HubEntryProtocol::Responses => "responses",
            V3HubEntryProtocol::Anthropic => "anthropic_messages",
            V3HubEntryProtocol::Gemini => "gemini",
            V3HubEntryProtocol::OpenAiChat => "openai_chat",
            V3HubEntryProtocol::OpenAiImages => "openai_images",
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
        crate::policy_api::apply_provider_model_failovers(
            &self.manifest,
            self.active_keys.as_deref(),
            &mut expanded,
        );
        if matches!(
            self.mode_policy,
            V3PlanExecutionModePolicy::NativeResponsesCompact { .. }
        ) {
            let incompatible: BTreeSet<_> = expanded
                .candidates
                .iter()
                .filter(|candidate| {
                    !(provider_wire_protocol_for_selected_candidate(candidate)
                        .is_ok_and(|protocol| protocol == V3HubProviderWireProtocol::Responses)
                        && candidate.responses_transport
                            == routecodex_v3_config::V3ResponsesTransportKind::Http)
                })
                .map(|candidate| candidate.active_key_identity())
                .collect();
            expanded
                .protocol_incompatible_identities
                .extend(incompatible);
        }
        V3TargetInterpreter::refresh_turn_limit_exclusions(&self.manifest, &mut expanded);
        // Selection remains immediate and never waits. Declared candidates are
        // not excluded by local capacity state; a real Provider failure switches
        // to the next declared candidate on the following iteration.
        let mut local_skipped_identities = BTreeSet::new();
        let mut remaining_occurrence_retries = expanded.candidates.len().saturating_mul(2).max(4);
        let mut preferred = self.preferred_selected.clone();
        let selected = loop {
            let was_preferred = preferred.is_some();
            let failed_retry = matches!(preferred, Some(V3PreferredSelection::FailedRetry(_)));
            let choice = match preferred.take() {
                Some(
                    V3PreferredSelection::Fresh(choice) | V3PreferredSelection::FailedRetry(choice),
                ) => {
                    if let Some(control) = self.request_execution_control.as_ref() {
                        if !crate::policy_api::try_reserve_preferred_in_flight(
                            control,
                            &choice.candidate,
                        ) {
                            continue;
                        }
                    }
                    choice
                }
                None => {
                    let excluded_active = self.active_keys.as_ref().map(|_| {
                        let mut excluded: BTreeSet<_> = expanded
                            .candidates
                            .iter()
                            .filter(|candidate| {
                                self.request_execution_control
                                    .as_ref()
                                    .is_some_and(|control| {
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
                                session_id: self.failure_session_scope.route_affinity_session_id(),
                                state,
                                excluded,
                            }),
                            _ => None,
                        };
                    match crate::policy_api::select_v3_target_with_session_then_global_and_skips(
                        &V3TargetInterpreter::default(),
                        expanded.clone(),
                        &self.failure_session_scope,
                        &self
                            .provider_health
                            .session_bound_availability(&self.failure_session_scope),
                        &self.provider_health,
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
            let observation = crate::policy_api::refresh_selected_dispatch(
                &choice,
                Some(&expanded),
                self.active_keys.as_deref(),
                self.request_execution_control.as_ref(),
                &self.provider_health,
                &self.failure_session_scope,
                Some(&local_skipped_identities),
                self.now_ms,
                self.transport_is_offline,
            );
            let Err(reason) = observation else {
                break choice;
            };
            if let Some(control) = self.request_execution_control.as_ref() {
                control.release_reserved_in_flight();
            }
            if failed_retry || reason == crate::policy_api::V3SelectionInvalidation::Unavailable {
                let in_flight_key = format!(
                    "{}:{}",
                    choice.candidate.provider_id, choice.candidate.auth_alias
                );
                let tracker =
                    routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared();
                let saturated_now = tracker.is_blocked_by_local_fifo_or_backoff(&in_flight_key)
                    || tracker.in_flight(&in_flight_key)
                        >= choice.candidate.initial_concurrency_budget as usize;
                if !(was_preferred && saturated_now && !failed_retry) {
                    if let Some(control) = self.request_execution_control.as_ref() {
                        control.record_undispatched_identity_skip(identity.clone());
                    }
                }
                local_skipped_identities.insert(identity);
            } else if remaining_occurrence_retries > 0 {
                remaining_occurrence_retries -= 1;
                crate::policy_api::apply_provider_model_failovers(
                    &self.manifest,
                    self.active_keys.as_deref(),
                    &mut expanded,
                );
                V3TargetInterpreter::refresh_turn_limit_exclusions(&self.manifest, &mut expanded);
            } else {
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
                PlanExecutionOperatorOutput::Preplanned { expanded, decision }
            }
            V3PlanExecutionPhase::AdmitAtExecution => {
                PlanExecutionOperatorOutput::Selected { expanded, decision }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_v3_plan_execution_operator_with_selection_state(
    _target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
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
            PlanExecutionOperatorOutput::Selected { expanded, decision } => {
                V3PlanExecutionOutcome::Selected {
                    plan: V3PlanExecutionCompleted {
                        expanded,
                        selected: decision.target.clone(),
                        execution_mode: match decision.mode {
                            V3Execution11ProtocolDecisionMode::SameProtocolDirect => {
                                V3HubExecutionMode::Direct
                            }
                            V3Execution11ProtocolDecisionMode::HubRelay => {
                                V3HubExecutionMode::Relay
                            }
                        },
                        protocol_decision: decision,
                    },
                }
            }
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
}

pub(crate) fn run_v3_plan_execution_preplan_operator_with_active_keys(
    target_resolved_request: Value,
    manifest: V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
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
                PlanExecutionOperatorOutput::Preplanned { expanded, decision } => Ok((
                    request,
                    V3PlanExecutionPreplan {
                        expanded,
                        protocol_decision: decision,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3SaturatedWaitPolicy {
    pub(crate) queue_key: String,
    pub(crate) acquire_timeout_ms: u64,
    pub(crate) wait_until_slot: bool,
    pub(crate) sticky_slot_wait_ms: Option<u64>,
}

/// Runtime planning entrypoint used by the Direct and Relay kernels.
///
/// Selection prefers any immediately eligible candidate/tier without waiting.
/// Only when all remaining candidates in the pool are unavailable and at least
/// one candidate is `ConcurrencySaturated` does planning wait on
/// `V3InFlightTracker` slot release before re-selecting. Declared
/// `local = true && wait_until_slot = true` candidates wait indefinitely in a
/// strict FIFO queue instead of exhausting at `acquire_timeout_ms`.
pub(crate) fn saturated_wait_policy(
    expanded: &V3Target09CandidateSetExpanded,
    exhaustion: &V3TargetExhaustion,
) -> V3SaturatedWaitPolicy {
    if let Some(hint) = exhaustion.sticky_slot_wait.as_ref() {
        return V3SaturatedWaitPolicy {
            queue_key: hint.queue_key.clone(),
            acquire_timeout_ms: hint.wait_ms,
            wait_until_slot: false,
            sticky_slot_wait_ms: Some(hint.wait_ms),
        };
    }
    let saturated_ids: BTreeSet<&str> = exhaustion
        .attempted_candidates
        .iter()
        .filter_map(|entry| entry.strip_suffix(":provider_concurrency_saturated"))
        .collect();
    let saturated: Vec<_> = expanded
        .candidates
        .iter()
        .filter(|candidate| {
            let key = format!(
                "{}:{}:{}:{}",
                candidate.provider_id,
                candidate.interface_id,
                candidate.auth_alias,
                candidate.model_id
            );
            saturated_ids.contains(key.as_str())
        })
        .collect();
    let wait_until_slot = saturated
        .iter()
        .any(|candidate| candidate.is_local && candidate.concurrency_wait_until_slot);
    let acquire_timeout_ms = saturated
        .iter()
        .map(|candidate| candidate.concurrency_acquire_timeout_ms)
        .max()
        .unwrap_or(60_000);
    let queue_key = saturated
        .iter()
        .find(|candidate| {
            !wait_until_slot || (candidate.is_local && candidate.concurrency_wait_until_slot)
        })
        .map(|candidate| format!("{}:{}", candidate.provider_id, candidate.auth_alias))
        .unwrap_or_else(|| "default".to_string());
    V3SaturatedWaitPolicy {
        queue_key,
        acquire_timeout_ms,
        wait_until_slot,
        sticky_slot_wait_ms: None,
    }
}

/// Bounds a plan execution by the request residence deadline.
///
/// `deadline` is `Some` only for the initial plan of a request: the first plan
/// is the only selection stage whose wait the declared residence budget bounds.
/// Successor selection passes `None`. Whether an untried eligible candidate may
/// still run after residence expiry is already decided by the typed Error chain
/// (`provider_failure_runtime_policy::attempt_recovery`): every provider
/// failure keeps the declared successor eligible past residence expiry, and the
/// successor owns its own Provider transport and stream timeouts. Bounding that
/// selection again by the expired request deadline would contradict that
/// decision and project `request_residence_deadline_exceeded` instead of the
/// declared successor.
pub(crate) async fn await_v3_plan_execution_with_control_deadline<
    T,
    E: From<V3PlanExecutionStop>,
>(
    deadline: Option<std::time::Instant>,
    control: Option<&crate::execution_control::V3RequestExecutionControl>,
    planning: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let Some(deadline) = deadline else {
        return planning.await;
    };
    tokio::pin!(planning);
    let timeout_fut = async {
        tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
        if let Some(ctrl) = control {
            if ctrl.is_local_unbounded_wait_active() {
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        biased;
        result = &mut planning => result,
        () = timeout_fut => {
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
        }
    }
}

pub(crate) async fn apply_consecutive_error_backoff(
    attempt_dispatched: bool,
    same_provider: bool,
    consecutive_errors: &mut u32,
    residence_deadline: std::time::Instant,
) {
    let pre_decision =
        routecodex_v3_error::backoff_chip::resolve_consecutive_error_backoff_decision(
            &routecodex_v3_error::backoff_chip::V3ConsecutiveBackoffFacts {
                attempt_dispatched,
                same_provider,
                has_budget_for_backoff: true,
            },
        );
    if !matches!(
        pre_decision,
        Ok(routecodex_v3_error::backoff_chip::V3ConsecutiveBackoffDecision::ApplyLadder)
    ) {
        return;
    }
    *consecutive_errors = consecutive_errors.saturating_add(1);
    let Ok(backoff_ms) = routecodex_v3_error::backoff_chip::resolve_consecutive_error_backoff_ms(
        *consecutive_errors,
    ) else {
        return;
    };
    if backoff_ms == 0 {
        return;
    }
    let backoff = std::time::Duration::from_millis(backoff_ms);
    let remaining = residence_deadline.saturating_duration_since(std::time::Instant::now());
    let budget_decision =
        routecodex_v3_error::backoff_chip::resolve_consecutive_error_backoff_decision(
            &routecodex_v3_error::backoff_chip::V3ConsecutiveBackoffFacts {
                attempt_dispatched,
                same_provider,
                has_budget_for_backoff: remaining > backoff,
            },
        );
    if matches!(
        budget_decision,
        Ok(routecodex_v3_error::backoff_chip::V3ConsecutiveBackoffDecision::ApplyLadder)
    ) {
        tokio::time::sleep(backoff).await;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct V3ConcurrencyWaitFacts {
    wait_until_slot: bool,
    has_matching_ticket: bool,
    tried_as_fifo_head: bool,
    has_active_local_backoff: bool,
    deadline_expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3ConcurrencyWaitAction {
    EnqueueFifoAndRetryLoop,
    RetryLoopAfterFifoHeadWait,
    SleepLocalBackoffThenRetry,
    AwaitSlotUnboundedThenRetry,
    FailDeadlineExpired,
    AwaitSlotUntilDeadline,
}

type V3ConcurrencyWaitRuleRow = (
    &'static str,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3ConcurrencyWaitAction,
);

// @table:decisions object=ConcurrencyWaitStep module=runtime-concurrency
#[rustfmt::skip]
const CONCURRENCY_WAIT_STEP_TABLE: &[V3ConcurrencyWaitRuleRow] = &[
    (
        "local_wait_enqueue_ticket",
        Some(true), Some(false), None, None, None,
        V3ConcurrencyWaitAction::EnqueueFifoAndRetryLoop,
    ),
    (
        "local_wait_not_tried_as_head",
        Some(true), Some(true), Some(false), None, None,
        V3ConcurrencyWaitAction::RetryLoopAfterFifoHeadWait,
    ),
    (
        "local_wait_sleep_active_backoff",
        Some(true), Some(true), Some(true), Some(true), None,
        V3ConcurrencyWaitAction::SleepLocalBackoffThenRetry,
    ),
    (
        "local_wait_await_slot_unbounded",
        Some(true), Some(true), Some(true), Some(false), None,
        V3ConcurrencyWaitAction::AwaitSlotUnboundedThenRetry,
    ),
    (
        "bounded_wait_deadline_expired",
        Some(false), None, None, None, Some(true),
        V3ConcurrencyWaitAction::FailDeadlineExpired,
    ),
    (
        "bounded_wait_await_slot_until_deadline",
        Some(false), None, None, None, Some(false),
        V3ConcurrencyWaitAction::AwaitSlotUntilDeadline,
    ),
];

fn concurrency_wait_rule_matches(
    row: &V3ConcurrencyWaitRuleRow,
    facts: &V3ConcurrencyWaitFacts,
) -> bool {
    let (_, wait_until_slot, has_matching_ticket, tried_as_fifo_head, active_backoff, deadline, _) =
        *row;
    let flag_matches = |expected: Option<bool>, actual: bool| expected.is_none_or(|v| v == actual);
    flag_matches(wait_until_slot, facts.wait_until_slot)
        && flag_matches(has_matching_ticket, facts.has_matching_ticket)
        && flag_matches(tried_as_fifo_head, facts.tried_as_fifo_head)
        && flag_matches(active_backoff, facts.has_active_local_backoff)
        && flag_matches(deadline, facts.deadline_expired)
}

fn resolve_concurrency_wait_step(facts: &V3ConcurrencyWaitFacts) -> V3ConcurrencyWaitAction {
    routecodex_v3_config::table_fsm::decide_one(
        CONCURRENCY_WAIT_STEP_TABLE,
        |row| concurrency_wait_rule_matches(row, facts),
        |&(_, _, _, _, _, _, action)| action,
    )
    .expect("ConcurrencyWaitStep table must match exactly one row")
}

/// Shared thin IO shell for both Direct preplanning and runtime candidate
/// selection. All discrete wait transitions are decided by
/// `CONCURRENCY_WAIT_STEP_TABLE` via `routecodex_v3_fsm::decide_one`.
pub(crate) async fn run_with_concurrency_wait_shell<T, E, F, P>(
    control: Option<&crate::execution_control::V3RequestExecutionControl>,
    residence_deadline: Option<tokio::time::Instant>,
    preserve_ticket_on_success: bool,
    mut attempt: F,
    mut saturated_policy: P,
) -> Result<T, E>
where
    F: FnMut() -> Result<T, E>,
    P: FnMut(&E) -> Option<V3SaturatedWaitPolicy>,
{
    let tracker =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared();
    let mut ticket = if preserve_ticket_on_success {
        None
    } else {
        control.and_then(|c| c.take_fifo_ticket())
    };
    let mut local_wait_guard = None;
    let mut wait_deadline: Option<tokio::time::Instant> = None;
    let mut sticky_wait_deadline: Option<tokio::time::Instant> = None;
    loop {
        if let Some(t) = ticket.as_ref() {
            if local_wait_guard.is_none() {
                if let Some(ctrl) = control {
                    local_wait_guard = Some(ctrl.enter_local_unbounded_wait());
                }
            }
            tracker.wait_until_fifo_head(t).await;
            while let Some(until) = tracker.local_backoff_until(t.queue_key()) {
                tokio::time::sleep_until(until).await;
            }
        }
        let slot_notified = tracker.slot_released_notified();
        tokio::pin!(slot_notified);
        let tried_as_head = ticket.as_ref().is_some_and(|t| tracker.is_fifo_head(t));
        let outcome = tracker.with_active_fifo_ticket(ticket.as_ref(), &mut attempt);
        match outcome {
            Ok(value) => {
                if preserve_ticket_on_success {
                    if let (Some(ctrl), Some(t)) = (control, ticket.take()) {
                        ctrl.store_fifo_ticket(t);
                    }
                } else {
                    drop(ticket);
                }
                drop(local_wait_guard);
                return Ok(value);
            }
            Err(err) => {
                let Some(policy) = saturated_policy(&err) else {
                    return Err(err);
                };
                if let Some(sticky_ms) = policy.sticky_slot_wait_ms {
                    let deadline = *sticky_wait_deadline.get_or_insert_with(|| {
                        let d = tokio::time::Instant::now()
                            + std::time::Duration::from_millis(sticky_ms);
                        match residence_deadline {
                            Some(cap) => d.min(cap),
                            None => d,
                        }
                    });
                    if tokio::time::Instant::now() >= deadline {
                        if let Some(ctrl) = control {
                            ctrl.mark_sticky_slot_wait_expired();
                        }
                        continue;
                    }
                    if tokio::time::timeout_at(deadline, slot_notified)
                        .await
                        .is_err()
                    {
                        if let Some(ctrl) = control {
                            ctrl.mark_sticky_slot_wait_expired();
                        }
                    }
                    continue;
                }
                let has_matching_ticket = ticket
                    .as_ref()
                    .is_some_and(|t| t.queue_key() == policy.queue_key);
                let has_active_local_backoff = ticket
                    .as_ref()
                    .and_then(|t| tracker.local_backoff_until(t.queue_key()))
                    .is_some();
                let deadline_expired = if policy.wait_until_slot {
                    false
                } else {
                    let deadline = *wait_deadline.get_or_insert_with(|| {
                        let acquire_deadline = tokio::time::Instant::now()
                            + std::time::Duration::from_millis(policy.acquire_timeout_ms);
                        match residence_deadline {
                            Some(cap) => acquire_deadline.min(cap),
                            None => acquire_deadline,
                        }
                    });
                    tokio::time::Instant::now() >= deadline
                };
                let step = resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
                    wait_until_slot: policy.wait_until_slot,
                    has_matching_ticket,
                    tried_as_fifo_head: tried_as_head,
                    has_active_local_backoff,
                    deadline_expired,
                });
                match step {
                    V3ConcurrencyWaitAction::EnqueueFifoAndRetryLoop => {
                        if local_wait_guard.is_none() {
                            if let Some(ctrl) = control {
                                local_wait_guard = Some(ctrl.enter_local_unbounded_wait());
                            }
                        }
                        ticket = Some(tracker.enqueue_fifo_waiter(&policy.queue_key));
                        continue;
                    }
                    V3ConcurrencyWaitAction::RetryLoopAfterFifoHeadWait => {
                        if local_wait_guard.is_none() {
                            if let Some(ctrl) = control {
                                local_wait_guard = Some(ctrl.enter_local_unbounded_wait());
                            }
                        }
                        continue;
                    }
                    V3ConcurrencyWaitAction::SleepLocalBackoffThenRetry => {
                        if let Some(until) = ticket
                            .as_ref()
                            .and_then(|t| tracker.local_backoff_until(t.queue_key()))
                        {
                            tokio::time::sleep_until(until).await;
                        }
                        continue;
                    }
                    V3ConcurrencyWaitAction::AwaitSlotUnboundedThenRetry => {
                        slot_notified.await;
                        continue;
                    }
                    V3ConcurrencyWaitAction::FailDeadlineExpired => {
                        return Err(err);
                    }
                    V3ConcurrencyWaitAction::AwaitSlotUntilDeadline => {
                        let deadline =
                            wait_deadline.expect("bounded wait always initializes deadline");
                        if tokio::time::timeout_at(deadline, slot_notified)
                            .await
                            .is_err()
                        {
                            return tracker.with_active_fifo_ticket(ticket.as_ref(), attempt);
                        }
                    }
                }
            }
        }
    }
}

/// Shared local overload backoff retry executor used by both Relay and Direct
/// kernels after `resolve_local_overload_retry` selects `RetryWithBackoff`.
pub(crate) async fn execute_local_overload_backoff_retry(
    control: &crate::execution_control::V3RequestExecutionControl,
    provider_id: &str,
    auth_alias: &str,
    custom_ladder: Option<&[u64]>,
) {
    let key = format!("{provider_id}:{auth_alias}");
    let (ordinal, delay) =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared()
            .record_local_overload(&key, custom_ladder, |ord, ladder| {
                routecodex_v3_error::backoff_chip::resolve_local_overload_backoff_ms(ord, ladder)
                    .unwrap_or(69_000)
            });
    eprintln!(
        "[local-overload-backoff] provider={} ordinal={} wait_ms={}",
        key,
        ordinal,
        delay.as_millis()
    );
    control.clear_dispatched_provider_failure(provider_id);
    tokio::time::sleep(delay).await;
}

pub(crate) async fn run_with_concurrency_wait<T, F>(
    control: Option<&crate::execution_control::V3RequestExecutionControl>,
    attempt: F,
) -> Result<T, V3PlanExecutionStop>
where
    F: FnMut() -> Result<T, V3PlanExecutionStop>,
{
    run_with_concurrency_wait_shell(control, None, false, attempt, |err| match err {
        V3PlanExecutionStop::Exhausted {
            expanded,
            exhaustion,
            ..
        } if exhaustion.has_concurrency_saturated() || exhaustion.sticky_slot_wait.is_some() => {
            Some(saturated_wait_policy(expanded, exhaustion))
        }
        _ => None,
    })
    .await
}

#[cfg(test)]
#[test]
fn concurrency_wait_step_table_covers_all_wait_states() {
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: true,
            has_matching_ticket: false,
            tried_as_fifo_head: false,
            has_active_local_backoff: false,
            deadline_expired: false,
        }),
        V3ConcurrencyWaitAction::EnqueueFifoAndRetryLoop
    );
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: true,
            has_matching_ticket: true,
            tried_as_fifo_head: false,
            has_active_local_backoff: false,
            deadline_expired: false,
        }),
        V3ConcurrencyWaitAction::RetryLoopAfterFifoHeadWait
    );
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: true,
            has_matching_ticket: true,
            tried_as_fifo_head: true,
            has_active_local_backoff: true,
            deadline_expired: false,
        }),
        V3ConcurrencyWaitAction::SleepLocalBackoffThenRetry
    );
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: true,
            has_matching_ticket: true,
            tried_as_fifo_head: true,
            has_active_local_backoff: false,
            deadline_expired: true,
        }),
        V3ConcurrencyWaitAction::AwaitSlotUnboundedThenRetry
    );
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: false,
            has_matching_ticket: false,
            tried_as_fifo_head: false,
            has_active_local_backoff: false,
            deadline_expired: true,
        }),
        V3ConcurrencyWaitAction::FailDeadlineExpired
    );
    assert_eq!(
        resolve_concurrency_wait_step(&V3ConcurrencyWaitFacts {
            wait_until_slot: false,
            has_matching_ticket: false,
            tried_as_fifo_head: false,
            has_active_local_backoff: false,
            deadline_expired: false,
        }),
        V3ConcurrencyWaitAction::AwaitSlotUntilDeadline
    );
}

#[cfg(test)]
#[test]
fn preplan_soft_drain_sticky_bound_rotated_account_terminates_without_spin() {
    use routecodex_v3_config::{
        compile_v3_config_05_manifest, parse_v3_config_02_authoring, V3ProviderAccountRotation,
    };
    use routecodex_v3_provider_responses::V3ProviderHealthStore;
    use routecodex_v3_target::{V3ActiveKeyIdentity, V3RouteAffinityConfig, V3RouteAffinityMode};
    use std::sync::mpsc;
    use std::time::Duration;

    let authoring = parse_v3_config_02_authoring(
        r#"
version = 3

[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
sticky_policy = "cache_lock"
sticky_long_context_tokens = 1
[servers.test.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json"]

[providers.xingchiapi]
type = "responses"
base_url = "http://xingchi.invalid/v1"
default_model = "gpt-6.3-astra"
cache_stable = true
auth = { type = "api_key", entries = [{ alias = "k1", env = "K1" }, { alias = "k2", env = "K2" }] }
[providers.xingchiapi.models."gpt-6.3-astra"]
wire_name = "gpt-6.3-astra"

[forwarders.responses]
model = "client-model"
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "xingchiapi", model = "gpt-6.3-astra", key = "k1", priority = 1 },
  { kind = "provider_model", provider = "xingchiapi", model = "gpt-6.3-astra", key = "k2", priority = 1 }
]

[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "responses", priority = 1 }]
"#,
    )
    .expect("parse authoring");
    let mut manifest = compile_v3_config_05_manifest(authoring).expect("compile manifest");
    manifest
        .providers
        .get_mut("xingchiapi")
        .expect("xingchiapi provider")
        .account_rotation = Some(V3ProviderAccountRotation {
        members: vec!["k1".to_string(), "k2".to_string()],
        period_ms: Some(600),
        active_size: Some(1),
    });
    let provider_health: V3ProviderFailureRuntimeHealth =
        V3ProviderHealthStore::from_manifest_without_persistence(&manifest).into();
    let active_keys = Arc::new(V3ActiveKeySelectionState::default());
    active_keys.enable_route_affinity(V3RouteAffinityConfig {
        mode: V3RouteAffinityMode::SessionCrossPool,
        ttl_ms: 3_600_000,
        max_entries: 64,
    });
    active_keys.configure_provider_accounts(&manifest.providers);
    let session_id = "ha-task-soft-drain";
    let scope = V3ProviderFailureSessionScope::new("test", "default", session_id)
        .expect("scope")
        .with_route_affinity_key(session_id)
        .expect("affinity key")
        .with_transport_handoff_scope(format!("pipe:{session_id}"), 4444, 1)
        .expect("handoff scope");
    let hit = routecodex_v3_virtual_router::V3Router07OpaqueTargetHitOnce {
        server_id: "test".to_string(),
        routing_group_id: "default".to_string(),
        pool_id: "default".to_string(),
        route_classification_reason: "pool:default".to_string(),
        target_index: 0,
        target_kind: routecodex_v3_config::V3RouteTargetKind::Forwarder,
        target_id: Some("responses".to_string()),
        target_plan: vec![
            routecodex_v3_virtual_router::V3Router07OpaqueTargetPlanEntry {
                tier_index: 0,
                pool_id: "default".to_string(),
                target_index: 0,
                target_kind: routecodex_v3_config::V3RouteTargetKind::Forwarder,
                target_id: Some("responses".to_string()),
                interface: None,
                priority: 1,
                weight: 1,
                direct_provider_model: None,
            },
        ],
        request_client_model: Some("client-model".to_string()),
        request_capabilities: BTreeSet::new(),
        request_input_tokens: 1024,
        estimated_history_turns: Some(1),
        is_compaction: false,
        hit_count: 1,
    };
    let k1 = V3ActiveKeyIdentity {
        provider_id: "xingchiapi".to_string(),
        interface_id: "default".to_string(),
        auth_alias: "k1".to_string(),
        model_id: "gpt-6.3-astra".to_string(),
    };
    active_keys.record_route_affinity_success("test", "default", "default", session_id, &k1, 100);
    let provider_id = "xingchiapi".to_string();
    let t0 = std::time::Instant::now();
    let initial = active_keys
        .preview_provider_accounts(std::iter::once(&provider_id), t0)
        .remove("xingchiapi")
        .expect("initial xingchiapi account");
    assert_eq!(initial.alias(), "k1");
    assert!(active_keys.begin_provider_account_dispatch(&initial, t0));
    std::thread::sleep(Duration::from_millis(650));
    let t1 = std::time::Instant::now();
    let rotated = active_keys
        .preview_provider_accounts(std::iter::once(&provider_id), t1)
        .remove("xingchiapi")
        .expect("rotated xingchiapi account");
    assert_eq!(rotated.alias(), "k2");
    // Do NOT call begin_provider_account_dispatch(&rotated, t1): the exact production
    // trigger is after period rollover when preview sees the rotated window (without k1)
    // while route affinity still holds k1 and soft_drain keeps k1 eligible with
    // selected.account_rotation = None.

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = run_v3_plan_execution_preplan_operator_with_active_keys(
            serde_json::json!({ "model": "client-model", "input": "hello" }),
            manifest,
            V3PlanExecutionTargetSource::OpaqueHit(hit),
            scope,
            provider_health,
            Some(active_keys),
            200,
            0,
            V3PlanExecutionModePolicy::responses_entry(
                vec!["direct".to_string()],
                crate::nodes::V3RequestPurpose::Conversation,
            ),
        );
        let chosen = match res {
            Ok(p) => Ok(p.protocol_decision.target.candidate.auth_alias),
            Err(V3PlanExecutionStop::Exhausted { exhaustion, .. }) => {
                Err(format!("exhausted: {:?}", exhaustion.attempted_candidates))
            }
            Err(V3PlanExecutionStop::Failed(source)) => Err(format!("failed: {source:?}")),
            Err(V3PlanExecutionStop::OperatorFault(fault)) => Err(format!("fault: {fault:?}")),
        };
        let _ = tx.send(chosen);
    });
    let chosen = rx
        .recv_timeout(Duration::from_millis(500))
        .expect("preplan must terminate instead of spinning on soft-drained sticky account")
        .expect("preplan must succeed on soft-drained sticky account");
    assert_eq!(
        chosen, "k1",
        "soft-drained cache_stable sticky-bound account must remain selected"
    );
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
        let mut plan_once = prepare_attempt_planning_once(
            manifest,
            target_source,
            failure_session_scope,
            provider_health,
            active_keys,
            request_execution_control.clone(),
            now_ms,
            deterministic_sample,
            preferred_selected,
            mode_policy,
            transport_is_offline,
        );
        let plan =
            run_with_concurrency_wait(request_execution_control.as_ref(), &mut plan_once).await?;
        super::provider_request::RequestStage::Plan.run(
            target_resolved_request,
            None,
            move |request| Ok((request, plan)),
            plan_execution_operator_error,
        )
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_attempt_planning_once(
    manifest: &V3Config05ManifestPublished,
    target_source: V3PlanExecutionTargetSource,
    failure_session_scope: &V3ProviderFailureSessionScope,
    provider_health: &V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<V3ActiveKeySelectionState>>,
    request_execution_control: Option<crate::execution_control::V3RequestExecutionControl>,
    now_ms: u64,
    deterministic_sample: u64,
    preferred_selected: Option<V3PreferredSelection>,
    mode_policy: V3PlanExecutionModePolicy,
    transport_is_offline: bool,
) -> impl FnMut() -> Result<V3PlanExecutionCompleted, V3PlanExecutionStop> + Send + 'static {
    let manifest = manifest.clone();
    let scope = failure_session_scope.clone();
    let health = provider_health.clone();
    move || {
        let outcome = run_v3_plan_execution_operator_with_selection_state(
            Value::Null,
            manifest.clone(),
            target_source.clone(),
            scope.clone(),
            health.clone(),
            active_keys.clone(),
            request_execution_control.clone(),
            now_ms,
            deterministic_sample,
            preferred_selected.clone(),
            mode_policy.clone(),
            transport_is_offline,
        )
        .map_err(|error| plan_execution_operator_error(error.message))?;
        match outcome {
            V3PlanExecutionOutcome::Selected { plan, .. } => Ok(plan),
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
