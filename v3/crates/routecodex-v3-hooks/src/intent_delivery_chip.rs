// @chip:circuit-pure
//! Pure zero-branch hooks intent delivery circuit (`routecodex.v3.hooks.intent_delivery`)
//! backed by `@table:decisions` PLA/rule tables, shared `L0` chip
//! `routecodex.v3.l0.decide_flag_pla`, and AppSDK combinational operators
//! (`cmp`, `logic`, `lut`, `mux`).

use crate::{
    AppServerError, DispatchOutcome, MessageIntent, PersistedIntentRecord, SendAttemptEvidence,
    SendMode, SessionState, SessionStatus,
};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_fsm::decide_one;
use routecodex_v3_fsm::l0_chips::{l0_decide_flag_pla, V3L0FlagPlaPolicy, V3L0FlagPlaRow};
use std::ops::ControlFlow;

pub enum V3HooksIntentDeliveryState {
    DedupCheck {
        intent: MessageIntent,
        existing: Option<PersistedIntentRecord>,
    },
    ReadinessGate {
        intent: MessageIntent,
        status: SessionStatus,
        attempt_result: Option<Result<SendAttemptEvidence, AppServerError>>,
    },
    SettleTransport {
        intent_id: String,
        attempt_result: Result<SendAttemptEvidence, AppServerError>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum V3HooksIntentDeliveryPlan {
    RejectConflict(String),
    ReplayOutcome(DispatchOutcome),
    RejectPriorIncomplete(String),
    AdmitPending,
    DeferIdleOnly {
        outcome: DispatchOutcome,
    },
    ProceedToSend,
    CommitSent {
        attempt: SendAttemptEvidence,
        outcome: DispatchOutcome,
    },
    CommitUnknownDelivery {
        outcome: DispatchOutcome,
    },
    FailSession(AppServerError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HooksDedupPla {
    PassThrough,
    AdmitPending,
    RejectConflict,
    ReplayOutcome,
    RejectPriorIncomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HooksReadinessOutcome {
    DeferIdleOnly,
    FailUnknownSession,
    FailDisconnected,
    PassToSettle,
    ProceedToSend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HooksSettleOutcome {
    CommitSent,
    CommitUnknownDelivery,
    FailSession,
}

#[derive(Debug, Clone, Copy)]
pub struct V3HooksIntentDeliveryColdPolicy {
    pub dedup_pla_rows: &'static [V3L0FlagPlaRow<V3HooksDedupPla>],
    pub readiness_rules: &'static [V3HooksReadinessRuleRow],
    pub settle_rules: &'static [V3HooksSettleRuleRow],
}

impl Default for V3HooksIntentDeliveryColdPolicy {
    fn default() -> Self {
        Self {
            dedup_pla_rows: DEFAULT_HOOKS_DEDUP_PLA_ROWS,
            readiness_rules: DEFAULT_HOOKS_READINESS_RULES,
            settle_rules: DEFAULT_HOOKS_SETTLE_RULES,
        }
    }
}

type V3HooksReadinessRuleRow = (
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3HooksReadinessOutcome,
);

type V3HooksSettleRuleRow = (Option<bool>, Option<bool>, V3HooksSettleOutcome);

// @table:decisions object=HooksDedupAdmission module=hooks
#[rustfmt::skip]
const DEFAULT_HOOKS_DEDUP_PLA_ROWS: &[V3L0FlagPlaRow<V3HooksDedupPla>] = &[
    (&[Some(false), None,         None,         None       ], V3HooksDedupPla::PassThrough),
    (&[Some(true),  Some(false),  None,         None       ], V3HooksDedupPla::AdmitPending),
    (&[Some(true),  Some(true),   Some(false),  None       ], V3HooksDedupPla::RejectConflict),
    (&[Some(true),  Some(true),   Some(true),   Some(true) ], V3HooksDedupPla::ReplayOutcome),
    (&[Some(true),  Some(true),   Some(true),   Some(false)], V3HooksDedupPla::RejectPriorIncomplete),
];

// Flags: [defer_idle_only, state_unknown, state_disconnected, has_attempt_result]
// @table:decisions object=HooksReadinessGate module=hooks
#[rustfmt::skip]
const DEFAULT_HOOKS_READINESS_RULES: &[V3HooksReadinessRuleRow] = &[
    (Some(true),  None,         None,         None,        V3HooksReadinessOutcome::DeferIdleOnly),
    (Some(false), Some(true),   None,         None,        V3HooksReadinessOutcome::FailUnknownSession),
    (Some(false), Some(false),  Some(true),   None,        V3HooksReadinessOutcome::FailDisconnected),
    (Some(false), Some(false),  Some(false),  Some(true),  V3HooksReadinessOutcome::PassToSettle),
    (Some(false), Some(false),  Some(false),  Some(false), V3HooksReadinessOutcome::ProceedToSend),
];

// Flags: [attempt_ok, attempt_transport_timeout]
// @table:decisions object=HooksSettleTransport module=hooks
#[rustfmt::skip]
const DEFAULT_HOOKS_SETTLE_RULES: &[V3HooksSettleRuleRow] = &[
    (Some(true),  None,        V3HooksSettleOutcome::CommitSent),
    (Some(false), Some(true),  V3HooksSettleOutcome::CommitUnknownDelivery),
    (Some(false), Some(false), V3HooksSettleOutcome::FailSession),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HooksDedupProjectorKind {
    PassThrough,
    AdmitPending,
    RejectConflict,
    ReplayOutcome,
    RejectPriorIncomplete,
}

fn project_hooks_dedup(
    kind: HooksDedupProjectorKind,
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux2_lazy(
        cmp::eq(kind, HooksDedupProjectorKind::PassThrough),
        state,
        |state| project_dedup_pass_through(state),
        |state| {
            mux::mux2_lazy(
                cmp::eq(kind, HooksDedupProjectorKind::AdmitPending),
                state,
                |state| project_dedup_admit_pending(state),
                |state| {
                    mux::mux2_lazy(
                        cmp::eq(kind, HooksDedupProjectorKind::RejectConflict),
                        state,
                        |state| project_dedup_reject_conflict(state),
                        |state| {
                            mux::mux2_lazy(
                                cmp::eq(kind, HooksDedupProjectorKind::ReplayOutcome),
                                state,
                                |state| project_dedup_replay_outcome(state),
                                |state| project_dedup_reject_prior_incomplete(state),
                            )
                        },
                    )
                },
            )
        },
    )
}

fn project_dedup_pass_through(
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Continue(state))
}

fn project_dedup_admit_pending(
    _state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::AdmitPending))
}

fn project_dedup_reject_conflict(
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let V3HooksIntentDeliveryState::DedupCheck { intent, .. } = state else {
        return Err("V3_HOOKS_DEDUP_CONFLICT_STATE_MISMATCH".into());
    };
    Ok(ControlFlow::Break(
        V3HooksIntentDeliveryPlan::RejectConflict(intent.intent_id),
    ))
}

fn project_dedup_replay_outcome(
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let V3HooksIntentDeliveryState::DedupCheck { existing, .. } = state else {
        return Err("V3_HOOKS_DEDUP_REPLAY_STATE_MISMATCH".into());
    };
    let outcome = existing
        .and_then(|record| record.outcome)
        .ok_or_else(|| "V3_HOOKS_DEDUP_REPLAY_OUTCOME_MISSING".to_string())?;
    Ok(ControlFlow::Break(
        V3HooksIntentDeliveryPlan::ReplayOutcome(outcome),
    ))
}

fn project_dedup_reject_prior_incomplete(
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let V3HooksIntentDeliveryState::DedupCheck { existing, .. } = state else {
        return Err("V3_HOOKS_DEDUP_INCOMPLETE_STATE_MISMATCH".into());
    };
    let error = existing
        .and_then(|record| record.error)
        .unwrap_or_else(|| "previous intent attempt was not completed".to_string());
    Ok(ControlFlow::Break(
        V3HooksIntentDeliveryPlan::RejectPriorIncomplete(error),
    ))
}

// @table:decisions object=HooksDedupProjection module=hooks
const HOOKS_DEDUP_PROJECTORS: &[(V3HooksDedupPla, HooksDedupProjectorKind)] = &[
    (
        V3HooksDedupPla::PassThrough,
        HooksDedupProjectorKind::PassThrough,
    ),
    (
        V3HooksDedupPla::AdmitPending,
        HooksDedupProjectorKind::AdmitPending,
    ),
    (
        V3HooksDedupPla::RejectConflict,
        HooksDedupProjectorKind::RejectConflict,
    ),
    (
        V3HooksDedupPla::ReplayOutcome,
        HooksDedupProjectorKind::ReplayOutcome,
    ),
    (
        V3HooksDedupPla::RejectPriorIncomplete,
        HooksDedupProjectorKind::RejectPriorIncomplete,
    ),
];

impl
    V3L0FlagPlaPolicy<
        V3HooksIntentDeliveryState,
        ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>,
    > for V3HooksIntentDeliveryColdPolicy
{
    type Decision = V3HooksDedupPla;
    type Flags = [bool; 4];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.dedup_pla_rows
    }

    fn extract_flags(&self, input: &V3HooksIntentDeliveryState) -> Self::Flags {
        let V3HooksIntentDeliveryState::DedupCheck { intent, existing } = input else {
            return [false, false, false, false];
        };
        let existing_some = existing.is_some();
        let same_intent = existing
            .as_ref()
            .is_none_or(|record| cmp::eq(&record.intent, intent));
        let has_outcome = existing
            .as_ref()
            .is_some_and(|record| record.outcome.is_some());
        [true, existing_some, same_intent, has_outcome]
    }

    fn project_pla_output(
        &self,
        input: V3HooksIntentDeliveryState,
        decision: Self::Decision,
    ) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
        let projector = decide_one(
            HOOKS_DEDUP_PROJECTORS,
            |(tag, _)| cmp::eq(*tag, decision),
            |(_, kind)| *kind,
        )
        .map_err(|_| "hooks dedup projector table ambiguous".to_string())?;
        project_hooks_dedup(projector, input)
    }

    fn pla_error(&self) -> &'static str {
        "hooks dedup PLA table incomplete or ambiguous"
    }
}

type ReadinessData = (
    MessageIntent,
    SessionStatus,
    Option<Result<SendAttemptEvidence, AppServerError>>,
);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HooksReadinessProjectorKind {
    DeferIdleOnly,
    FailUnknownSession,
    FailDisconnected,
    PassToSettle,
    ProceedToSend,
}

fn project_hooks_readiness(
    kind: HooksReadinessProjectorKind,
    data: ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux2_lazy(
        cmp::eq(kind, HooksReadinessProjectorKind::DeferIdleOnly),
        data,
        |data| project_readiness_defer_idle_only(data),
        |data| {
            mux::mux2_lazy(
                cmp::eq(kind, HooksReadinessProjectorKind::FailUnknownSession),
                data,
                |data| project_readiness_fail_unknown(data),
                |data| {
                    mux::mux2_lazy(
                        cmp::eq(kind, HooksReadinessProjectorKind::FailDisconnected),
                        data,
                        |data| project_readiness_fail_disconnected(data),
                        |data| {
                            mux::mux2_lazy(
                                cmp::eq(kind, HooksReadinessProjectorKind::PassToSettle),
                                data,
                                |data| project_readiness_pass_to_settle(data),
                                |data| project_readiness_proceed_to_send(data),
                            )
                        },
                    )
                },
            )
        },
    )
}

fn project_readiness_defer_idle_only(
    (intent, _status, _attempt_result): ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Break(
        V3HooksIntentDeliveryPlan::DeferIdleOnly {
            outcome: DispatchOutcome::Deferred {
                target: intent.target,
                reason: "target working or input-active with idle_only mode".to_string(),
            },
        },
    ))
}

fn project_readiness_fail_unknown(
    (intent, _status, _attempt_result): ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::FailSession(
        AppServerError::UnknownSession(intent.target.session_id),
    )))
}

fn project_readiness_fail_disconnected(
    (intent, _status, _attempt_result): ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::FailSession(
        AppServerError::Disconnected(intent.target.session_id),
    )))
}

fn project_readiness_pass_to_settle(
    (intent, _status, attempt_result): ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let attempt_result =
        attempt_result.ok_or_else(|| "V3_HOOKS_READINESS_ATTEMPT_RESULT_MISSING".to_string())?;
    Ok(ControlFlow::Continue(
        V3HooksIntentDeliveryState::SettleTransport {
            intent_id: intent.intent_id,
            attempt_result,
        },
    ))
}

fn project_readiness_proceed_to_send(
    (_intent, _status, _attempt_result): ReadinessData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::ProceedToSend))
}

// @table:decisions object=HooksReadinessProjection module=hooks
const HOOKS_READINESS_PROJECTORS: &[(V3HooksReadinessOutcome, HooksReadinessProjectorKind)] = &[
    (
        V3HooksReadinessOutcome::DeferIdleOnly,
        HooksReadinessProjectorKind::DeferIdleOnly,
    ),
    (
        V3HooksReadinessOutcome::FailUnknownSession,
        HooksReadinessProjectorKind::FailUnknownSession,
    ),
    (
        V3HooksReadinessOutcome::FailDisconnected,
        HooksReadinessProjectorKind::FailDisconnected,
    ),
    (
        V3HooksReadinessOutcome::PassToSettle,
        HooksReadinessProjectorKind::PassToSettle,
    ),
    (
        V3HooksReadinessOutcome::ProceedToSend,
        HooksReadinessProjectorKind::ProceedToSend,
    ),
];

fn chip_hooks_gate_session_readiness(
    policy: &V3HooksIntentDeliveryColdPolicy,
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let V3HooksIntentDeliveryState::ReadinessGate {
        intent,
        status,
        attempt_result,
    } = state
    else {
        return Ok(ControlFlow::Continue(state));
    };
    let working_or_stopping = logic::or(
        cmp::eq(status.state, SessionState::Working),
        cmp::eq(status.state, SessionState::Stopping),
    );
    let defer_idle_only = logic::or(
        status.input_active,
        logic::and(
            working_or_stopping,
            cmp::eq(intent.send_mode, SendMode::IdleOnly),
        ),
    );
    let flags = [
        defer_idle_only,
        cmp::eq(status.state, SessionState::Unknown),
        cmp::eq(status.state, SessionState::Disconnected),
        attempt_result.is_some(),
    ];
    let outcome = decide_one(
        policy.readiness_rules,
        |(defer, unknown, disconnected, has_attempt, _)| {
            flag_pattern_matches(&[*defer, *unknown, *disconnected, *has_attempt], &flags)
        },
        |(_, _, _, _, outcome)| *outcome,
    )
    .map_err(|_| "hooks readiness gate table ambiguous or incomplete".to_string())?;
    let projector = decide_one(
        HOOKS_READINESS_PROJECTORS,
        |(tag, _)| cmp::eq(*tag, outcome),
        |(_, kind)| *kind,
    )
    .map_err(|_| "hooks readiness projector table ambiguous".to_string())?;
    project_hooks_readiness(projector, (intent, status, attempt_result))
}

type SettleData = (String, Result<SendAttemptEvidence, AppServerError>);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HooksSettleProjectorKind {
    CommitSent,
    CommitUnknownDelivery,
    FailSession,
}

fn project_hooks_settle(
    kind: HooksSettleProjectorKind,
    data: SettleData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux2_lazy(
        cmp::eq(kind, HooksSettleProjectorKind::CommitSent),
        data,
        |data| project_settle_commit_sent(data),
        |data| {
            mux::mux2_lazy(
                cmp::eq(kind, HooksSettleProjectorKind::CommitUnknownDelivery),
                data,
                |data| project_settle_commit_unknown(data),
                |data| project_settle_fail_session(data),
            )
        },
    )
}

fn project_settle_commit_sent(
    (_intent_id, attempt_result): SettleData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux_result_lazy(
        attempt_result,
        |attempt| {
            let outcome = DispatchOutcome::Sent(attempt.delivery.clone());
            Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::CommitSent {
                attempt,
                outcome,
            }))
        },
        |_| Err("V3_HOOKS_SETTLE_EXPECTED_OK_ATTEMPT".to_string()),
    )
}

fn project_settle_commit_unknown(
    (intent_id, attempt_result): SettleData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux_result_lazy(
        attempt_result,
        |_| Err("V3_HOOKS_SETTLE_EXPECTED_ERROR_ATTEMPT".to_string()),
        |error| {
            let outcome = DispatchOutcome::UnknownDelivery {
                intent_id,
                reason: error.to_string(),
            };
            Ok(ControlFlow::Break(
                V3HooksIntentDeliveryPlan::CommitUnknownDelivery { outcome },
            ))
        },
    )
}

fn project_settle_fail_session(
    (_intent_id, attempt_result): SettleData,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    mux::mux_result_lazy(
        attempt_result,
        |_| Err("V3_HOOKS_SETTLE_EXPECTED_ERROR_ATTEMPT".to_string()),
        |error| {
            Ok(ControlFlow::Break(V3HooksIntentDeliveryPlan::FailSession(
                error,
            )))
        },
    )
}

// @table:decisions object=HooksSettleProjection module=hooks
const HOOKS_SETTLE_PROJECTORS: &[(V3HooksSettleOutcome, HooksSettleProjectorKind)] = &[
    (
        V3HooksSettleOutcome::CommitSent,
        HooksSettleProjectorKind::CommitSent,
    ),
    (
        V3HooksSettleOutcome::CommitUnknownDelivery,
        HooksSettleProjectorKind::CommitUnknownDelivery,
    ),
    (
        V3HooksSettleOutcome::FailSession,
        HooksSettleProjectorKind::FailSession,
    ),
];

fn flag_pattern_matches(pattern: &[Option<bool>], facts: &[bool]) -> bool {
    cmp::eq(pattern.len(), facts.len())
        && pattern
            .iter()
            .zip(facts.iter())
            .all(|(cell, fact)| lut::cell_eq(*cell, *fact))
}

fn chip_hooks_settle_send_attempt(
    policy: &V3HooksIntentDeliveryColdPolicy,
    state: V3HooksIntentDeliveryState,
) -> Result<ControlFlow<V3HooksIntentDeliveryPlan, V3HooksIntentDeliveryState>, String> {
    let V3HooksIntentDeliveryState::SettleTransport {
        intent_id,
        attempt_result,
    } = state
    else {
        return Err("V3_HOOKS_DELIVERY_INVALID_SETTLE_STEP".into());
    };
    let timeout_discriminant =
        std::mem::discriminant(&AppServerError::TransportTimeout(String::new()));
    let is_transport_timeout = attempt_result
        .as_ref()
        .err()
        .is_some_and(|error| cmp::eq(std::mem::discriminant(error), timeout_discriminant));
    let flags = [attempt_result.is_ok(), is_transport_timeout];
    let outcome = decide_one(
        policy.settle_rules,
        |(ok, timeout, _)| flag_pattern_matches(&[*ok, *timeout], &flags),
        |(_, _, outcome)| *outcome,
    )
    .map_err(|_| "hooks settle transport table ambiguous or incomplete".to_string())?;
    let projector = decide_one(
        HOOKS_SETTLE_PROJECTORS,
        |(tag, _)| cmp::eq(*tag, outcome),
        |(_, kind)| *kind,
    )
    .map_err(|_| "hooks settle projector table ambiguous".to_string())?;
    project_hooks_settle(projector, (intent_id, attempt_result))
}

#[compile_chips]
#[rustfmt::skip]
pub fn v3_hooks_intent_delivery_chain() -> StaticChain<V3HooksIntentDeliveryColdPolicy, V3HooksIntentDeliveryState, V3HooksIntentDeliveryPlan, 3> {
    StaticChain::bind_chips(
        "routecodex.v3.hooks.intent_delivery",
        "hooks-intent-delivery-input",
        "hooks-intent-delivery-plan",
        [
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "hooks-intent-delivery-input",
                "hooks-intent-admitted",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
            Chip::new(
                "gate_target_session_readiness",
                "hooks-intent-admitted",
                "hooks-session-ready",
                Effect::Pure,
                chip_hooks_gate_session_readiness,
            ),
            Chip::new(
                "settle_send_attempt_outcome",
                "hooks-session-ready",
                "hooks-intent-delivery-plan",
                Effect::Pure,
                chip_hooks_settle_send_attempt,
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Namespace, SessionTarget};

    fn target() -> SessionTarget {
        SessionTarget {
            namespace: Namespace::CodexTui,
            appserver_id: "tui-appserver".to_string(),
            scope_id: "local:a".to_string(),
            session_id: "a".to_string(),
            thread_id: "a".to_string(),
        }
    }

    fn intent(intent_id: &str) -> MessageIntent {
        MessageIntent {
            intent_id: intent_id.to_string(),
            source: target(),
            target: target(),
            body: "wake".to_string(),
            send_mode: SendMode::IdleOnly,
        }
    }

    fn status(state: SessionState, input_active: bool) -> SessionStatus {
        SessionStatus {
            state,
            input_active,
        }
    }

    fn run_chain(state: V3HooksIntentDeliveryState) -> V3HooksIntentDeliveryPlan {
        v3_hooks_intent_delivery_chain()
            .run(&V3HooksIntentDeliveryColdPolicy::default(), state)
            .unwrap()
    }

    #[test]
    fn dedup_stage_admits_conflicts_and_replays() {
        assert!(matches!(
            run_chain(V3HooksIntentDeliveryState::DedupCheck {
                intent: intent("forward-idle"),
                existing: None,
            }),
            V3HooksIntentDeliveryPlan::AdmitPending
        ));
        let conflicting = PersistedIntentRecord {
            intent: intent("other-intent"),
            phase: crate::PersistedIntentPhase::Pending,
            baseline: None,
            evidence: Vec::new(),
            outcome: None,
            error: None,
        };
        assert_eq!(
            run_chain(V3HooksIntentDeliveryState::DedupCheck {
                intent: intent("forward-idle"),
                existing: Some(conflicting),
            }),
            V3HooksIntentDeliveryPlan::RejectConflict("forward-idle".to_string())
        );
        let sent_attempt = send_attempt();
        let completed = PersistedIntentRecord {
            intent: intent("forward-idle"),
            phase: crate::PersistedIntentPhase::Sent,
            baseline: None,
            evidence: Vec::new(),
            outcome: Some(DispatchOutcome::Sent(sent_attempt.delivery.clone())),
            error: None,
        };
        assert_eq!(
            run_chain(V3HooksIntentDeliveryState::DedupCheck {
                intent: intent("forward-idle"),
                existing: Some(completed),
            }),
            V3HooksIntentDeliveryPlan::ReplayOutcome(DispatchOutcome::Sent(
                sent_attempt.delivery.clone()
            ))
        );
    }

    fn send_attempt() -> SendAttemptEvidence {
        SendAttemptEvidence {
            baseline: None,
            delivery: crate::DeliveryEvidenceRecord {
                intent_id: "forward-idle".to_string(),
                message_id: "message:forward-idle".to_string(),
                state: crate::DeliveryState::Accepted,
                cursor: None,
                read_item_id: None,
                start_error: None,
            },
            start_error: None,
        }
    }

    #[test]
    fn readiness_gate_defers_and_proceeds_from_table() {
        assert_eq!(
            run_chain(V3HooksIntentDeliveryState::ReadinessGate {
                intent: intent("forward-idle"),
                status: status(SessionState::Working, false),
                attempt_result: None,
            }),
            V3HooksIntentDeliveryPlan::DeferIdleOnly {
                outcome: DispatchOutcome::Deferred {
                    target: target(),
                    reason: "target working or input-active with idle_only mode".to_string(),
                },
            }
        );
        assert_eq!(
            run_chain(V3HooksIntentDeliveryState::ReadinessGate {
                intent: intent("forward-idle"),
                status: status(SessionState::Idle, false),
                attempt_result: None,
            }),
            V3HooksIntentDeliveryPlan::ProceedToSend
        );
    }

    #[test]
    fn settle_stage_classifies_transport_results() {
        let attempt = send_attempt();
        let plan = run_chain(V3HooksIntentDeliveryState::SettleTransport {
            intent_id: "forward-idle".to_string(),
            attempt_result: Ok(attempt.clone()),
        });
        assert!(matches!(plan, V3HooksIntentDeliveryPlan::CommitSent { .. }));
        let unknown = run_chain(V3HooksIntentDeliveryState::SettleTransport {
            intent_id: "forward-idle".to_string(),
            attempt_result: Err(AppServerError::TransportTimeout("timeout".to_string())),
        });
        assert!(matches!(
            unknown,
            V3HooksIntentDeliveryPlan::CommitUnknownDelivery { .. }
        ));
        let failed = run_chain(V3HooksIntentDeliveryState::SettleTransport {
            intent_id: "forward-idle".to_string(),
            attempt_result: Err(AppServerError::Transport("boom".to_string())),
        });
        assert_eq!(
            failed,
            V3HooksIntentDeliveryPlan::FailSession(AppServerError::Transport("boom".to_string()))
        );
    }
}
