//! Pure zero-IO FSM operator for Active-Key queue members.
//!
//! Single source of truth for member lifecycle state, operation enablement
//! (`enabled_active_key_operations`), transition evaluation
//! (`evaluate_active_key_transition`), and deterministic state folding
//! (`apply_active_key_transition`).

use routecodex_v3_config::table_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use routecodex_v3_config::V3ActiveKeyFailureAction;
use serde::{Deserialize, Serialize};

pub const V3_ACTIVE_KEY_FAILURE_THRESHOLD: u32 = 4;

pub type V3ActiveKeyEnabledOp = TableFsmEnabledOp<V3ActiveKeyMemberOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ActiveKeyMemberOp {
    Select,
    RecordSuccess,
    RecordDeliveryFailure,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum V3ActiveKeyMemberState {
    Unconfigured,
    Active,
    Degraded { consecutive_failures: u32 },
    Held,
}

impl V3ActiveKeyMemberState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unconfigured => "unconfigured",
            Self::Active => "active",
            Self::Degraded { .. } => "degraded",
            Self::Held => "held",
        }
    }

    pub fn consecutive_failures(self) -> u32 {
        match self {
            Self::Degraded {
                consecutive_failures,
            } => consecutive_failures,
            Self::Unconfigured | Self::Active | Self::Held => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ActiveKeyOpContext {
    pub episode_dispatch_active: bool,
    pub stale: bool,
    pub on_failure: V3ActiveKeyFailureAction,
    pub failure_threshold: u32,
    pub sticky: bool,
    pub binding_revision: Option<u64>,
    pub selection_revision: u64,
}

impl Default for V3ActiveKeyOpContext {
    fn default() -> Self {
        Self {
            episode_dispatch_active: false,
            stale: false,
            on_failure: V3ActiveKeyFailureAction::Hold,
            failure_threshold: V3_ACTIVE_KEY_FAILURE_THRESHOLD,
            sticky: false,
            binding_revision: None,
            selection_revision: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyTransitionPlan {
    Select,
    ResetFailure,
    ResetFailureAndBindSession,
    IncrementFailure {
        next_failures: u32,
    },
    ThresholdTransition {
        action: V3ActiveKeyFailureAction,
        next_state: V3ActiveKeyMemberState,
        increment_generation: bool,
        invalidate_sessions: bool,
        persist_hold: bool,
    },
    ReleaseToTail {
        increment_generation: bool,
        reset_failures: bool,
    },
}

pub fn derive_active_key_member_state(
    configured: bool,
    held: bool,
    consecutive_failures: u32,
) -> V3ActiveKeyMemberState {
    if !configured {
        V3ActiveKeyMemberState::Unconfigured
    } else if held {
        V3ActiveKeyMemberState::Held
    } else if consecutive_failures > 0 {
        V3ActiveKeyMemberState::Degraded {
            consecutive_failures,
        }
    } else {
        V3ActiveKeyMemberState::Active
    }
}

const ACTIVE_KEY_FSM: TableFsmSpec<
    V3ActiveKeyMemberState,
    V3ActiveKeyMemberOp,
    V3ActiveKeyOpContext,
    V3ActiveKeyTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3ActiveKeyMemberOp::Select,
            guard: |s, _| match s {
                V3ActiveKeyMemberState::Active | V3ActiveKeyMemberState::Degraded { .. } => Ok(()),
                V3ActiveKeyMemberState::Held => Err("active key member is currently held".into()),
                V3ActiveKeyMemberState::Unconfigured => {
                    Err("active key member is not configured in this scope".into())
                }
            },
            plan: |_, _| V3ActiveKeyTransitionPlan::Select,
        },
        TableFsmOpRule {
            op: V3ActiveKeyMemberOp::RecordSuccess,
            guard: |s, c| {
                if matches!(s, V3ActiveKeyMemberState::Unconfigured) {
                    Err("active key member is not configured in this scope".into())
                } else if matches!(s, V3ActiveKeyMemberState::Held) {
                    Err("held member cannot accept a stale business success".into())
                } else if c.stale {
                    Err("selection generation is stale".into())
                } else if !c.episode_dispatch_active {
                    Err("episode has no active uncompleted dispatch".into())
                } else {
                    Ok(())
                }
            },
            plan: |_, c| {
                use V3ActiveKeyTransitionPlan::{ResetFailure, ResetFailureAndBindSession};
                // @table:decisions object=ActiveKeySuccess module=virtual-router-target
                const BINDING: &[(bool, Option<bool>, V3ActiveKeyTransitionPlan)] = &[
                    (false, None, ResetFailure),
                    (true, Some(false), ResetFailure),
                    (true, Some(true), ResetFailureAndBindSession),
                ];
                let current = c
                    .binding_revision
                    .is_some_and(|r| r <= c.selection_revision);
                routecodex_v3_config::table_fsm::decide_one(
                    BINDING,
                    |(sticky, fresh, _)| {
                        *sticky == c.sticky && fresh.is_none_or(|value| value == current)
                    },
                    |(_, _, plan)| *plan,
                )
                .expect("one active key success plan")
            },
        },
        TableFsmOpRule {
            op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
            guard: |s, c| {
                if matches!(s, V3ActiveKeyMemberState::Unconfigured) {
                    Err("active key member is not configured in this scope".into())
                } else if c.stale {
                    Err("selection generation is stale".into())
                } else if !c.episode_dispatch_active {
                    Err("episode has no active uncompleted dispatch".into())
                } else {
                    Ok(())
                }
            },
            plan: |s, c| {
                use V3ActiveKeyFailureAction::{Hold, Tail};
                use V3ActiveKeyTransitionPlan::{IncrementFailure, ThresholdTransition};
                type Rule = (
                    bool,
                    Option<V3ActiveKeyFailureAction>,
                    fn(u32) -> V3ActiveKeyTransitionPlan,
                );
                const INCREMENT: fn(u32) -> V3ActiveKeyTransitionPlan =
                    |next_failures| IncrementFailure { next_failures };
                const HOLD: fn(u32) -> V3ActiveKeyTransitionPlan = |_| ThresholdTransition {
                    action: Hold,
                    next_state: V3ActiveKeyMemberState::Held,
                    increment_generation: true,
                    invalidate_sessions: true,
                    persist_hold: true,
                };
                const MOVE_TO_TAIL: fn(u32) -> V3ActiveKeyTransitionPlan =
                    |_| ThresholdTransition {
                        action: Tail,
                        next_state: V3ActiveKeyMemberState::Active,
                        increment_generation: true,
                        invalidate_sessions: true,
                        persist_hold: false,
                    };
                // @table:decisions object=ActiveKeyDelivery module=virtual-router-target
                const RULES: &[Rule] = &[
                    (false, None, INCREMENT),
                    (true, Some(Hold), HOLD),
                    (true, Some(Tail), MOVE_TO_TAIL),
                ];
                let next_failures = s.consecutive_failures().saturating_add(1);
                routecodex_v3_config::table_fsm::decide_one(
                    RULES,
                    |(reached, action, _)| {
                        *reached == (next_failures >= c.failure_threshold.max(1))
                            && action.is_none_or(|a| a == c.on_failure)
                    },
                    |row| (row.2)(next_failures),
                )
                .expect("one active key delivery plan")
            },
        },
        TableFsmOpRule {
            op: V3ActiveKeyMemberOp::Release,
            guard: |s, _| match s {
                V3ActiveKeyMemberState::Held => Ok(()),
                V3ActiveKeyMemberState::Active | V3ActiveKeyMemberState::Degraded { .. } => {
                    Err("active key member is not currently held".into())
                }
                V3ActiveKeyMemberState::Unconfigured => {
                    Err("active key member is not configured in this scope".into())
                }
            },
            plan: |_, _| V3ActiveKeyTransitionPlan::ReleaseToTail {
                increment_generation: true,
                reset_failures: true,
            },
        },
    ],
    apply: |state, plan| match *plan {
        V3ActiveKeyTransitionPlan::Select => state,
        V3ActiveKeyTransitionPlan::ResetFailure
        | V3ActiveKeyTransitionPlan::ResetFailureAndBindSession => V3ActiveKeyMemberState::Active,
        V3ActiveKeyTransitionPlan::IncrementFailure { next_failures } => {
            V3ActiveKeyMemberState::Degraded {
                consecutive_failures: next_failures,
            }
        }
        V3ActiveKeyTransitionPlan::ThresholdTransition { next_state, .. } => next_state,
        V3ActiveKeyTransitionPlan::ReleaseToTail { .. } => V3ActiveKeyMemberState::Active,
    },
};

pub fn enabled_active_key_operations(
    state: V3ActiveKeyMemberState,
    ctx: &V3ActiveKeyOpContext,
) -> Vec<V3ActiveKeyEnabledOp> {
    ACTIVE_KEY_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_active_key_transition(
    state: V3ActiveKeyMemberState,
    op: V3ActiveKeyMemberOp,
    ctx: &V3ActiveKeyOpContext,
) -> Result<V3ActiveKeyTransitionPlan, String> {
    ACTIVE_KEY_FSM.evaluate(state, op, ctx)
}

pub fn apply_active_key_transition(
    state: V3ActiveKeyMemberState,
    plan: &V3ActiveKeyTransitionPlan,
) -> V3ActiveKeyMemberState {
    ACTIVE_KEY_FSM.apply(state, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dispatch_ctx(on_failure: V3ActiveKeyFailureAction) -> V3ActiveKeyOpContext {
        V3ActiveKeyOpContext {
            episode_dispatch_active: true,
            stale: false,
            on_failure,
            failure_threshold: V3_ACTIVE_KEY_FAILURE_THRESHOLD,
            ..V3ActiveKeyOpContext::default()
        }
    }

    #[test]
    fn active_member_forbids_release_and_allows_select() {
        let state = derive_active_key_member_state(true, false, 0);
        let ctx = V3ActiveKeyOpContext::default();
        let ops = enabled_active_key_operations(state, &ctx);
        assert!(
            ops.iter()
                .find(|item| item.op == V3ActiveKeyMemberOp::Select)
                .unwrap()
                .enabled
        );
        assert!(
            !ops.iter()
                .find(|item| item.op == V3ActiveKeyMemberOp::Release)
                .unwrap()
                .enabled
        );
        assert!(evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Release, &ctx).is_err());
    }

    #[test]
    fn four_delivery_failures_hold_and_then_release_restores_active() {
        let mut state = derive_active_key_member_state(true, false, 0);
        let ctx = dispatch_ctx(V3ActiveKeyFailureAction::Hold);
        for expected in 1..4 {
            let plan = evaluate_active_key_transition(
                state,
                V3ActiveKeyMemberOp::RecordDeliveryFailure,
                &ctx,
            )
            .expect("failure before threshold must be allowed");
            assert_eq!(
                plan,
                V3ActiveKeyTransitionPlan::IncrementFailure {
                    next_failures: expected
                }
            );
            state = apply_active_key_transition(state, &plan);
        }
        let fourth =
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordDeliveryFailure, &ctx)
                .expect("fourth failure must transition to held");
        assert_eq!(
            fourth,
            V3ActiveKeyTransitionPlan::ThresholdTransition {
                action: V3ActiveKeyFailureAction::Hold,
                next_state: V3ActiveKeyMemberState::Held,
                increment_generation: true,
                invalidate_sessions: true,
                persist_hold: true,
            }
        );
        state = apply_active_key_transition(state, &fourth);
        assert_eq!(state, V3ActiveKeyMemberState::Held);

        // Held member cannot be selected or accept stale success, but can be released.
        assert!(evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Select, &ctx).is_err());
        assert!(
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordSuccess, &ctx)
                .is_err()
        );
        let release = evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Release, &ctx)
            .expect("held member must allow release");
        assert_eq!(
            apply_active_key_transition(state, &release),
            V3ActiveKeyMemberState::Active
        );
    }

    #[test]
    fn tail_action_resets_to_active_without_hold_persistence() {
        let state = derive_active_key_member_state(true, false, 3);
        let ctx = dispatch_ctx(V3ActiveKeyFailureAction::Tail);
        let plan =
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordDeliveryFailure, &ctx)
                .expect("fourth failure under tail action must succeed");
        assert_eq!(
            plan,
            V3ActiveKeyTransitionPlan::ThresholdTransition {
                action: V3ActiveKeyFailureAction::Tail,
                next_state: V3ActiveKeyMemberState::Active,
                increment_generation: true,
                invalidate_sessions: true,
                persist_hold: false,
            }
        );
        assert_eq!(
            apply_active_key_transition(state, &plan),
            V3ActiveKeyMemberState::Active
        );
    }

    #[test]
    fn stale_or_unconfigured_refuses_all_mutating_transitions() {
        let unconfigured = derive_active_key_member_state(false, false, 0);
        let ctx = dispatch_ctx(V3ActiveKeyFailureAction::Hold);
        for op in [
            V3ActiveKeyMemberOp::Select,
            V3ActiveKeyMemberOp::RecordSuccess,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            V3ActiveKeyMemberOp::Release,
        ] {
            assert!(evaluate_active_key_transition(unconfigured, op, &ctx).is_err());
        }

        let stale_ctx = V3ActiveKeyOpContext { stale: true, ..ctx };
        let active = derive_active_key_member_state(true, false, 1);
        assert!(evaluate_active_key_transition(
            active,
            V3ActiveKeyMemberOp::RecordSuccess,
            &stale_ctx
        )
        .is_err());
        assert!(evaluate_active_key_transition(
            active,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &stale_ctx
        )
        .is_err());
    }
}
