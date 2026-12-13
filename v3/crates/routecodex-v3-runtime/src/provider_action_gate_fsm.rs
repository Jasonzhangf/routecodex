//! Pure zero-IO FSM operator for `V3ProviderActionGate` lane transitions.
//!
//! Single source of truth for lane escalation (`Isolated -> Medium -> Sustained`),
//! operation enablement (`enabled_provider_action_gate_operations`), transition
//! evaluation (`evaluate_provider_action_gate_transition`), and deterministic
//! state folding (`apply_provider_action_gate_transition`).

use crate::provider_action_gate::V3ProviderActionGateMode;
use routecodex_v3_config::table_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderActionGateOp {
    RecordFailure,
    RecordSuccess,
    CommitTerminal,
    AbandonAdmission,
}

pub type V3ProviderActionGateEnabledOp = TableFsmEnabledOp<V3ProviderActionGateOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderActionGateLaneState {
    Idle,
    Active {
        generation: u64,
        mode: V3ProviderActionGateMode,
        consecutive_failures: u64,
        has_admitted_generation: bool,
        has_waiters: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderActionGateOpContext {
    pub is_http_429: bool,
    pub configured_minimum_delay_ms: u64,
    pub isolated_delay_ms: u64,
    pub medium_delay_ms: u64,
    pub sustained_delay_ms: u64,
    pub expected_generation: Option<u64>,
    pub require_admission: bool,
}

impl Default for V3ProviderActionGateOpContext {
    fn default() -> Self {
        Self {
            is_http_429: false,
            configured_minimum_delay_ms: 0,
            isolated_delay_ms: 2_000,
            medium_delay_ms: 4_000,
            sustained_delay_ms: 8_000,
            expected_generation: None,
            require_admission: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderActionGateTransitionPlan {
    EnterOrEscalateFailure {
        next_generation: u64,
        next_mode: V3ProviderActionGateMode,
        next_consecutive_failures: u64,
        minimum_delay_ms: u64,
        clear_admitted_generation: bool,
    },
    RetainSuccessForWaiters {
        next_generation: u64,
        next_mode: V3ProviderActionGateMode,
        delay_ms: u64,
    },
    ClearLaneOnSuccess,
    CommitTerminal {
        next_generation: u64,
        next_mode: V3ProviderActionGateMode,
        delay_ms: u64,
        preserve_exact_key_permit: bool,
    },
    AbandonAdmission {
        next_generation: u64,
        next_mode: V3ProviderActionGateMode,
        delay_ms: u64,
    },
}

pub fn gate_mode_for_consecutive_failures(consecutive_failures: u64) -> V3ProviderActionGateMode {
    match consecutive_failures {
        0 | 1 => V3ProviderActionGateMode::Isolated,
        2 => V3ProviderActionGateMode::Medium,
        _ => V3ProviderActionGateMode::Sustained,
    }
}

pub fn gate_delay_for_mode(
    mode: V3ProviderActionGateMode,
    ctx: &V3ProviderActionGateOpContext,
) -> u64 {
    match mode {
        V3ProviderActionGateMode::Isolated => ctx.isolated_delay_ms,
        V3ProviderActionGateMode::Medium => ctx.medium_delay_ms,
        V3ProviderActionGateMode::Sustained => ctx.sustained_delay_ms,
    }
}

const PROVIDER_ACTION_GATE_FSM: TableFsmSpec<
    V3ProviderActionGateLaneState,
    V3ProviderActionGateOp,
    V3ProviderActionGateOpContext,
    V3ProviderActionGateTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3ProviderActionGateOp::RecordFailure,
            guard: |_, _| Ok(()),
            plan: |s, c| match s {
                V3ProviderActionGateLaneState::Idle => {
                    let next_mode = V3ProviderActionGateMode::Isolated;
                    V3ProviderActionGateTransitionPlan::EnterOrEscalateFailure {
                        next_generation: 1,
                        next_mode,
                        next_consecutive_failures: 1,
                        minimum_delay_ms: gate_delay_for_mode(next_mode, c)
                            .max(c.configured_minimum_delay_ms),
                        clear_admitted_generation: true,
                    }
                }
                V3ProviderActionGateLaneState::Active {
                    generation,
                    consecutive_failures,
                    has_admitted_generation,
                    ..
                } => {
                    let active_admission_owned = has_admitted_generation && !c.is_http_429;
                    let next_generation = if active_admission_owned {
                        generation
                    } else {
                        generation.saturating_add(1)
                    };
                    let next_consecutive_failures = consecutive_failures.saturating_add(1);
                    let next_mode = gate_mode_for_consecutive_failures(next_consecutive_failures);
                    V3ProviderActionGateTransitionPlan::EnterOrEscalateFailure {
                        next_generation,
                        next_mode,
                        next_consecutive_failures,
                        minimum_delay_ms: gate_delay_for_mode(next_mode, c)
                            .max(c.configured_minimum_delay_ms),
                        clear_admitted_generation: !active_admission_owned,
                    }
                }
            },
        },
        TableFsmOpRule {
            op: V3ProviderActionGateOp::RecordSuccess,
            guard: |s, _| match s {
                V3ProviderActionGateLaneState::Idle => {
                    Err("provider action gate lane is idle".into())
                }
                V3ProviderActionGateLaneState::Active { .. } => Ok(()),
            },
            plan: |s, c| match s {
                V3ProviderActionGateLaneState::Active {
                    generation,
                    has_waiters,
                    ..
                } if !c.is_http_429 && has_waiters => {
                    V3ProviderActionGateTransitionPlan::RetainSuccessForWaiters {
                        next_generation: generation.saturating_add(1),
                        next_mode: V3ProviderActionGateMode::Sustained,
                        delay_ms: c.sustained_delay_ms,
                    }
                }
                _ => V3ProviderActionGateTransitionPlan::ClearLaneOnSuccess,
            },
        },
        TableFsmOpRule {
            op: V3ProviderActionGateOp::CommitTerminal,
            guard: |s, c| match s {
                V3ProviderActionGateLaneState::Idle => {
                    Err("provider action gate lane is idle".into())
                }
                V3ProviderActionGateLaneState::Active {
                    generation,
                    has_admitted_generation,
                    ..
                } => {
                    if c.expected_generation
                        .is_some_and(|expected| expected != generation)
                    {
                        Err("provider action terminal generation changed before commit".into())
                    } else if c.require_admission && !has_admitted_generation {
                        Err(
                            "provider action terminal commit requires an active admission permit"
                                .into(),
                        )
                    } else {
                        Ok(())
                    }
                }
            },
            plan: |s, c| match s {
                V3ProviderActionGateLaneState::Active {
                    generation,
                    has_admitted_generation,
                    ..
                } => V3ProviderActionGateTransitionPlan::CommitTerminal {
                    next_generation: generation.saturating_add(1),
                    next_mode: V3ProviderActionGateMode::Sustained,
                    delay_ms: c.sustained_delay_ms,
                    preserve_exact_key_permit: !c.require_admission && has_admitted_generation,
                },
                V3ProviderActionGateLaneState::Idle => unreachable!("guarded"),
            },
        },
        TableFsmOpRule {
            op: V3ProviderActionGateOp::AbandonAdmission,
            guard: |s, _| match s {
                V3ProviderActionGateLaneState::Idle => {
                    Err("provider action gate lane is idle".into())
                }
                V3ProviderActionGateLaneState::Active { .. } => Ok(()),
            },
            plan: |s, c| match s {
                V3ProviderActionGateLaneState::Active { generation, .. } => {
                    V3ProviderActionGateTransitionPlan::AbandonAdmission {
                        next_generation: generation.saturating_add(1),
                        next_mode: V3ProviderActionGateMode::Sustained,
                        delay_ms: c.sustained_delay_ms,
                    }
                }
                V3ProviderActionGateLaneState::Idle => unreachable!("guarded"),
            },
        },
    ],
    apply: |state, plan| {
        let (prev_waiters, prev_admitted, prev_failures) = match state {
            V3ProviderActionGateLaneState::Idle => (false, false, 0),
            V3ProviderActionGateLaneState::Active {
                has_waiters,
                has_admitted_generation,
                consecutive_failures,
                ..
            } => (has_waiters, has_admitted_generation, consecutive_failures),
        };
        match *plan {
            V3ProviderActionGateTransitionPlan::EnterOrEscalateFailure {
                next_generation,
                next_mode,
                next_consecutive_failures,
                clear_admitted_generation,
                ..
            } => V3ProviderActionGateLaneState::Active {
                generation: next_generation,
                mode: next_mode,
                consecutive_failures: next_consecutive_failures,
                has_admitted_generation: if clear_admitted_generation {
                    false
                } else {
                    prev_admitted
                },
                has_waiters: prev_waiters,
            },
            V3ProviderActionGateTransitionPlan::RetainSuccessForWaiters {
                next_generation,
                next_mode,
                ..
            } => V3ProviderActionGateLaneState::Active {
                generation: next_generation,
                mode: next_mode,
                consecutive_failures: 0,
                has_admitted_generation: false,
                has_waiters: prev_waiters,
            },
            V3ProviderActionGateTransitionPlan::ClearLaneOnSuccess => {
                V3ProviderActionGateLaneState::Idle
            }
            V3ProviderActionGateTransitionPlan::CommitTerminal {
                next_generation,
                next_mode,
                preserve_exact_key_permit,
                ..
            } => V3ProviderActionGateLaneState::Active {
                generation: next_generation,
                mode: next_mode,
                consecutive_failures: prev_failures,
                has_admitted_generation: preserve_exact_key_permit && prev_admitted,
                has_waiters: prev_waiters,
            },
            V3ProviderActionGateTransitionPlan::AbandonAdmission {
                next_generation,
                next_mode,
                ..
            } => V3ProviderActionGateLaneState::Active {
                generation: next_generation,
                mode: next_mode,
                consecutive_failures: prev_failures,
                has_admitted_generation: false,
                has_waiters: prev_waiters,
            },
        }
    },
};

pub fn enabled_provider_action_gate_operations(
    state: V3ProviderActionGateLaneState,
    ctx: &V3ProviderActionGateOpContext,
) -> Vec<V3ProviderActionGateEnabledOp> {
    PROVIDER_ACTION_GATE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_provider_action_gate_transition(
    state: V3ProviderActionGateLaneState,
    op: V3ProviderActionGateOp,
    ctx: &V3ProviderActionGateOpContext,
) -> Result<V3ProviderActionGateTransitionPlan, String> {
    PROVIDER_ACTION_GATE_FSM.evaluate(state, op, ctx)
}

pub fn apply_provider_action_gate_transition(
    state: V3ProviderActionGateLaneState,
    plan: &V3ProviderActionGateTransitionPlan,
) -> V3ProviderActionGateLaneState {
    PROVIDER_ACTION_GATE_FSM.apply(state, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_escalates_isolated_medium_sustained_and_success_clears_when_no_waiters() {
        let ctx = V3ProviderActionGateOpContext::default();
        let mut state = V3ProviderActionGateLaneState::Idle;
        assert!(evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::RecordSuccess,
            &ctx,
        )
        .is_err());

        let p1 = evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::RecordFailure,
            &ctx,
        )
        .unwrap();
        state = apply_provider_action_gate_transition(state, &p1);
        assert!(matches!(
            state,
            V3ProviderActionGateLaneState::Active {
                generation: 1,
                mode: V3ProviderActionGateMode::Isolated,
                consecutive_failures: 1,
                ..
            }
        ));

        let p2 = evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::RecordFailure,
            &ctx,
        )
        .unwrap();
        state = apply_provider_action_gate_transition(state, &p2);
        assert!(matches!(
            state,
            V3ProviderActionGateLaneState::Active {
                generation: 2,
                mode: V3ProviderActionGateMode::Medium,
                consecutive_failures: 2,
                ..
            }
        ));

        let p3 = evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::RecordFailure,
            &ctx,
        )
        .unwrap();
        state = apply_provider_action_gate_transition(state, &p3);
        assert!(matches!(
            state,
            V3ProviderActionGateLaneState::Active {
                generation: 3,
                mode: V3ProviderActionGateMode::Sustained,
                consecutive_failures: 3,
                ..
            }
        ));

        let ok = evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::RecordSuccess,
            &ctx,
        )
        .unwrap();
        assert_eq!(ok, V3ProviderActionGateTransitionPlan::ClearLaneOnSuccess);
        assert_eq!(
            apply_provider_action_gate_transition(state, &ok),
            V3ProviderActionGateLaneState::Idle
        );
    }

    #[test]
    fn commit_terminal_rejects_mismatched_generation_or_missing_admission() {
        let state = V3ProviderActionGateLaneState::Active {
            generation: 2,
            mode: V3ProviderActionGateMode::Medium,
            consecutive_failures: 2,
            has_admitted_generation: false,
            has_waiters: true,
        };
        let wrong_gen = V3ProviderActionGateOpContext {
            expected_generation: Some(1),
            require_admission: false,
            ..V3ProviderActionGateOpContext::default()
        };
        assert!(evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::CommitTerminal,
            &wrong_gen,
        )
        .is_err());

        let missing_permit = V3ProviderActionGateOpContext {
            expected_generation: Some(2),
            require_admission: true,
            ..V3ProviderActionGateOpContext::default()
        };
        assert!(evaluate_provider_action_gate_transition(
            state,
            V3ProviderActionGateOp::CommitTerminal,
            &missing_permit,
        )
        .is_err());
    }
}
