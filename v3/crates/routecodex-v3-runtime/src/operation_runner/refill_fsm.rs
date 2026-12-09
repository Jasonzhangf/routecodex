//! Pure zero-IO FSM operator for Bounded Refill Chain execution across
//! Direct, Responses Relay, and Shared Relay (`OpenAI Chat`, `Anthropic`, `Gemini`).
//!
//! Single source of truth for:
//! - Refill chain state (`V3RefillChainState`)
//! - Allowed refill operations (`enabled_refill_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_refill_transition`)
//! - Deterministic state folding (`apply_refill_transition`)
//! - Unified per-round refill directive (`evaluate_refill_round`).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RefillChainState {
    #[default]
    InitialRound,
    RefillRound {
        used: u32,
    },
    Delivered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RefillOp {
    RequestContinuation,
    DeliverFinal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3RefillEnabledOp {
    pub op: V3RefillOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3RefillEnabledOp {
    pub fn allow(op: V3RefillOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3RefillOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RefillOpContext {
    pub has_tool_calls: bool,
    pub has_source_summary: bool,
    pub response_completed: bool,
    pub deliver_immediately: bool,
    pub refill_used: u32,
    pub max_consecutive_refills: u32,
    pub has_finalized_response: bool,
    pub deadline_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RefillTransitionPlan {
    ContinueRefill { next_used: u32 },
    DeliverFinal,
}

pub fn enabled_refill_operations(
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Vec<V3RefillEnabledOp> {
    if matches!(state, V3RefillChainState::Delivered) {
        return vec![
            V3RefillEnabledOp::deny(
                V3RefillOp::RequestContinuation,
                "refill chain is already delivered",
            ),
            V3RefillEnabledOp::deny(
                V3RefillOp::DeliverFinal,
                "refill chain is already delivered",
            ),
        ];
    }

    let request_continuation = if ctx.deliver_immediately {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "current round requires immediate delivery",
        )
    } else if !ctx.response_completed {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "refill requires a completed provider response",
        )
    } else if ctx.has_tool_calls {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "response contains governed tool calls",
        )
    } else if ctx.has_source_summary {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "response contains source-explicit summary",
        )
    } else if ctx.refill_used >= ctx.max_consecutive_refills {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "bounded consecutive refill budget exhausted",
        )
    } else if !ctx.has_finalized_response {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "continuation requires a finalized response snapshot",
        )
    } else if !ctx.deadline_active {
        V3RefillEnabledOp::deny(
            V3RefillOp::RequestContinuation,
            "request residence deadline expired",
        )
    } else {
        V3RefillEnabledOp::allow(V3RefillOp::RequestContinuation)
    };

    vec![
        request_continuation,
        V3RefillEnabledOp::allow(V3RefillOp::DeliverFinal),
    ]
}

pub fn evaluate_refill_transition(
    state: V3RefillChainState,
    op: V3RefillOp,
    ctx: &V3RefillOpContext,
) -> Result<V3RefillTransitionPlan, String> {
    let ops = enabled_refill_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    Ok(match op {
        V3RefillOp::RequestContinuation => V3RefillTransitionPlan::ContinueRefill {
            next_used: ctx.refill_used.saturating_add(1),
        },
        V3RefillOp::DeliverFinal => V3RefillTransitionPlan::DeliverFinal,
    })
}

pub fn apply_refill_transition(
    _state: V3RefillChainState,
    plan: &V3RefillTransitionPlan,
) -> V3RefillChainState {
    match *plan {
        V3RefillTransitionPlan::ContinueRefill { next_used } => {
            V3RefillChainState::RefillRound { used: next_used }
        }
        V3RefillTransitionPlan::DeliverFinal => V3RefillChainState::Delivered,
    }
}

/// Evaluate one completed round and return either `ContinueRefill` or `DeliverFinal`.
pub fn evaluate_refill_round(
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> V3RefillTransitionPlan {
    evaluate_refill_transition(state, V3RefillOp::RequestContinuation, ctx)
        .unwrap_or(V3RefillTransitionPlan::DeliverFinal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_ctx() -> V3RefillOpContext {
        V3RefillOpContext {
            has_tool_calls: false,
            has_source_summary: false,
            response_completed: true,
            deliver_immediately: false,
            refill_used: 0,
            max_consecutive_refills: 2,
            has_finalized_response: true,
            deadline_active: true,
        }
    }

    #[test]
    fn refill_chain_advances_until_budget_or_stop_condition() {
        let mut state = V3RefillChainState::InitialRound;
        let plan1 = evaluate_refill_round(state, &base_ctx());
        assert_eq!(plan1, V3RefillTransitionPlan::ContinueRefill { next_used: 1 });
        state = apply_refill_transition(state, &plan1);
        assert_eq!(state, V3RefillChainState::RefillRound { used: 1 });

        let ctx_exhausted = V3RefillOpContext {
            refill_used: 2,
            ..base_ctx()
        };
        let plan2 = evaluate_refill_round(state, &ctx_exhausted);
        assert_eq!(plan2, V3RefillTransitionPlan::DeliverFinal);
        state = apply_refill_transition(state, &plan2);
        assert_eq!(state, V3RefillChainState::Delivered);
    }

    #[test]
    fn refill_stops_on_tool_call_source_summary_or_expired_deadline() {
        for ctx in [
            V3RefillOpContext {
                has_tool_calls: true,
                ..base_ctx()
            },
            V3RefillOpContext {
                has_source_summary: true,
                ..base_ctx()
            },
            V3RefillOpContext {
                deadline_active: false,
                ..base_ctx()
            },
            V3RefillOpContext {
                deliver_immediately: true,
                ..base_ctx()
            },
        ] {
            assert_eq!(
                evaluate_refill_round(V3RefillChainState::InitialRound, &ctx),
                V3RefillTransitionPlan::DeliverFinal
            );
        }
    }
}
