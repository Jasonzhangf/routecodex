//! Pure zero-IO FSM operator for Active-Key queue members.
//!
//! Single source of truth for member lifecycle state, operation enablement
//! (`enabled_active_key_operations`), transition evaluation
//! (`evaluate_active_key_transition`), and deterministic state folding
//! (`apply_active_key_transition`).

use routecodex_v3_config::V3ActiveKeyFailureAction;
use serde::{Deserialize, Serialize};

pub const V3_ACTIVE_KEY_FAILURE_THRESHOLD: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ActiveKeyEnabledOp {
    pub op: V3ActiveKeyMemberOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3ActiveKeyEnabledOp {
    pub fn allow(op: V3ActiveKeyMemberOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3ActiveKeyMemberOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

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
}

impl Default for V3ActiveKeyOpContext {
    fn default() -> Self {
        Self {
            episode_dispatch_active: false,
            stale: false,
            on_failure: V3ActiveKeyFailureAction::Hold,
            failure_threshold: V3_ACTIVE_KEY_FAILURE_THRESHOLD,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyTransitionPlan {
    Select,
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

pub fn enabled_active_key_operations(
    state: V3ActiveKeyMemberState,
    ctx: &V3ActiveKeyOpContext,
) -> Vec<V3ActiveKeyEnabledOp> {
    let select = match state {
        V3ActiveKeyMemberState::Active | V3ActiveKeyMemberState::Degraded { .. } => {
            V3ActiveKeyEnabledOp::allow(V3ActiveKeyMemberOp::Select)
        }
        V3ActiveKeyMemberState::Held => V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::Select,
            "active key member is currently held",
        ),
        V3ActiveKeyMemberState::Unconfigured => V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::Select,
            "active key member is not configured in this scope",
        ),
    };

    let record_success = if matches!(state, V3ActiveKeyMemberState::Unconfigured) {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordSuccess,
            "active key member is not configured in this scope",
        )
    } else if matches!(state, V3ActiveKeyMemberState::Held) {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordSuccess,
            "held member cannot accept a stale business success",
        )
    } else if ctx.stale {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordSuccess,
            "selection generation is stale",
        )
    } else if !ctx.episode_dispatch_active {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordSuccess,
            "episode has no active uncompleted dispatch",
        )
    } else {
        V3ActiveKeyEnabledOp::allow(V3ActiveKeyMemberOp::RecordSuccess)
    };

    let record_delivery_failure = if matches!(state, V3ActiveKeyMemberState::Unconfigured) {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            "active key member is not configured in this scope",
        )
    } else if ctx.stale {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            "selection generation is stale",
        )
    } else if !ctx.episode_dispatch_active {
        V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            "episode has no active uncompleted dispatch",
        )
    } else {
        V3ActiveKeyEnabledOp::allow(V3ActiveKeyMemberOp::RecordDeliveryFailure)
    };

    let release = match state {
        V3ActiveKeyMemberState::Held => V3ActiveKeyEnabledOp::allow(V3ActiveKeyMemberOp::Release),
        V3ActiveKeyMemberState::Active | V3ActiveKeyMemberState::Degraded { .. } => {
            V3ActiveKeyEnabledOp::deny(
                V3ActiveKeyMemberOp::Release,
                "active key member is not currently held",
            )
        }
        V3ActiveKeyMemberState::Unconfigured => V3ActiveKeyEnabledOp::deny(
            V3ActiveKeyMemberOp::Release,
            "active key member is not configured in this scope",
        ),
    };

    vec![select, record_success, record_delivery_failure, release]
}

pub fn evaluate_active_key_transition(
    state: V3ActiveKeyMemberState,
    op: V3ActiveKeyMemberOp,
    ctx: &V3ActiveKeyOpContext,
) -> Result<V3ActiveKeyTransitionPlan, String> {
    let ops = enabled_active_key_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3ActiveKeyMemberOp::Select => V3ActiveKeyTransitionPlan::Select,
        V3ActiveKeyMemberOp::RecordSuccess => V3ActiveKeyTransitionPlan::ResetFailureAndBindSession,
        V3ActiveKeyMemberOp::RecordDeliveryFailure => {
            let threshold = ctx.failure_threshold.max(1);
            let next_failures = state.consecutive_failures().saturating_add(1);
            if next_failures < threshold {
                V3ActiveKeyTransitionPlan::IncrementFailure { next_failures }
            } else {
                let (next_state, persist_hold) = match ctx.on_failure {
                    V3ActiveKeyFailureAction::Hold => (V3ActiveKeyMemberState::Held, true),
                    V3ActiveKeyFailureAction::Tail => (V3ActiveKeyMemberState::Active, false),
                };
                V3ActiveKeyTransitionPlan::ThresholdTransition {
                    action: ctx.on_failure,
                    next_state,
                    increment_generation: true,
                    invalidate_sessions: true,
                    persist_hold,
                }
            }
        }
        V3ActiveKeyMemberOp::Release => V3ActiveKeyTransitionPlan::ReleaseToTail {
            increment_generation: true,
            reset_failures: true,
        },
    })
}

pub fn apply_active_key_transition(
    state: V3ActiveKeyMemberState,
    plan: &V3ActiveKeyTransitionPlan,
) -> V3ActiveKeyMemberState {
    match *plan {
        V3ActiveKeyTransitionPlan::Select => state,
        V3ActiveKeyTransitionPlan::ResetFailureAndBindSession => V3ActiveKeyMemberState::Active,
        V3ActiveKeyTransitionPlan::IncrementFailure { next_failures } => {
            V3ActiveKeyMemberState::Degraded {
                consecutive_failures: next_failures,
            }
        }
        V3ActiveKeyTransitionPlan::ThresholdTransition { next_state, .. } => next_state,
        V3ActiveKeyTransitionPlan::ReleaseToTail { .. } => V3ActiveKeyMemberState::Active,
    }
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
        let fourth = evaluate_active_key_transition(
            state,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &ctx,
        )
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
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::RecordSuccess, &ctx).is_err()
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
        let plan = evaluate_active_key_transition(
            state,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &ctx,
        )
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

        let stale_ctx = V3ActiveKeyOpContext {
            stale: true,
            ..ctx
        };
        let active = derive_active_key_member_state(true, false, 1);
        assert!(
            evaluate_active_key_transition(active, V3ActiveKeyMemberOp::RecordSuccess, &stale_ctx)
                .is_err()
        );
        assert!(evaluate_active_key_transition(
            active,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &stale_ctx
        )
        .is_err());
    }
}
