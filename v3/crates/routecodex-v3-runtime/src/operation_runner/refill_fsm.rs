//! Pure zero-IO FSM operator for Bounded Refill Chain execution,
//! driven by `table_fsm::TableFsmSpec`.

use super::table_fsm::{eval_deny_guards, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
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

pub type V3RefillEnabledOp = TableFsmEnabledOp<V3RefillOp>;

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

const REFILL_CONTINUATION_DENY_GUARDS: &[(fn(&V3RefillOpContext) -> bool, &'static str)] = &[
    (
        |c| c.deliver_immediately,
        "current round requires immediate delivery",
    ),
    (
        |c| !c.response_completed,
        "refill requires a completed provider response",
    ),
    (
        |c| c.has_tool_calls,
        "response contains governed tool calls",
    ),
    (
        |c| c.has_source_summary,
        "response contains source-explicit summary",
    ),
    (
        |c| c.refill_used >= c.max_consecutive_refills,
        "bounded consecutive refill budget exhausted",
    ),
    (
        |c| !c.has_finalized_response,
        "continuation requires a finalized response snapshot",
    ),
    (|c| !c.deadline_active, "request residence deadline expired"),
];

const REFILL_FSM: TableFsmSpec<
    V3RefillChainState,
    V3RefillOp,
    V3RefillOpContext,
    V3RefillTransitionPlan,
> = TableFsmSpec {
    is_terminal: |s| matches!(s, V3RefillChainState::Delivered),
    terminal_reason: "refill chain is already delivered",
    rules: &[
        TableFsmOpRule {
            op: V3RefillOp::RequestContinuation,
            guard: |_, c| eval_deny_guards(c, REFILL_CONTINUATION_DENY_GUARDS),
            plan: |_, c| V3RefillTransitionPlan::ContinueRefill {
                next_used: c.refill_used.saturating_add(1),
            },
        },
        TableFsmOpRule {
            op: V3RefillOp::DeliverFinal,
            guard: |_, _| Ok(()),
            plan: |_, _| V3RefillTransitionPlan::DeliverFinal,
        },
    ],
    apply: |_, plan| match *plan {
        V3RefillTransitionPlan::ContinueRefill { next_used } => {
            V3RefillChainState::RefillRound { used: next_used }
        }
        V3RefillTransitionPlan::DeliverFinal => V3RefillChainState::Delivered,
    },
};

pub fn enabled_refill_operations(
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Vec<V3RefillEnabledOp> {
    REFILL_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_refill_transition(
    state: V3RefillChainState,
    op: V3RefillOp,
    ctx: &V3RefillOpContext,
) -> Result<V3RefillTransitionPlan, String> {
    REFILL_FSM.evaluate(state, op, ctx)
}

pub fn apply_refill_transition(
    state: V3RefillChainState,
    plan: &V3RefillTransitionPlan,
) -> V3RefillChainState {
    REFILL_FSM.apply(state, plan)
}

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
        assert_eq!(
            plan1,
            V3RefillTransitionPlan::ContinueRefill { next_used: 1 }
        );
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
