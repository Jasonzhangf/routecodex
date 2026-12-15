//! Pure zero-IO policy operator for Bounded Refill Chain execution,
//! driven by `table_fsm::TableFsmSpec`, Ontology write-time budget cardinality,
//! and a native `pipeline_runtime::ontology::bind_chips` chain.

use super::table_fsm::{
    eval_deny_guards, DenyGuard, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};
use super::OperationRunnerError;
use pipeline_runtime::ontology::{bind_chips, Chip, CompiledChain, Effect};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ops::ControlFlow::{self, Break, Continue};
use std::sync::OnceLock;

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

type RefillDenyGuard = DenyGuard<V3RefillOpContext>;

fn deny_refill_immediate_delivery(ctx: &V3RefillOpContext) -> bool {
    ctx.deliver_immediately
}

fn deny_refill_incomplete_response(ctx: &V3RefillOpContext) -> bool {
    !ctx.response_completed
}

fn deny_refill_governed_tool_calls(ctx: &V3RefillOpContext) -> bool {
    ctx.has_tool_calls
}

fn deny_refill_source_summary(ctx: &V3RefillOpContext) -> bool {
    ctx.has_source_summary
}

fn deny_refill_budget_exhausted(ctx: &V3RefillOpContext) -> bool {
    ctx.refill_used >= ctx.max_consecutive_refills
}

fn deny_refill_missing_finalized_snapshot(ctx: &V3RefillOpContext) -> bool {
    !ctx.has_finalized_response
}

fn deny_refill_expired_deadline(ctx: &V3RefillOpContext) -> bool {
    !ctx.deadline_active
}

const REFILL_CONTINUATION_DENY_GUARDS: &[RefillDenyGuard] = &[
    (
        deny_refill_immediate_delivery,
        "current round requires immediate delivery",
    ),
    (
        deny_refill_incomplete_response,
        "refill requires a completed provider response",
    ),
    (
        deny_refill_governed_tool_calls,
        "response contains governed tool calls",
    ),
    (
        deny_refill_source_summary,
        "response contains source-explicit summary",
    ),
    (
        deny_refill_budget_exhausted,
        "bounded consecutive refill budget exhausted",
    ),
    (
        deny_refill_missing_finalized_snapshot,
        "continuation requires a finalized response snapshot",
    ),
    (
        deny_refill_expired_deadline,
        "request residence deadline expired",
    ),
];

fn is_refill_terminal(state: V3RefillChainState) -> bool {
    matches!(state, V3RefillChainState::Delivered)
}

fn guard_request_continuation(
    _state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, REFILL_CONTINUATION_DENY_GUARDS)
}

fn plan_request_continuation(
    _state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> V3RefillTransitionPlan {
    V3RefillTransitionPlan::ContinueRefill {
        next_used: ctx.refill_used.saturating_add(1),
    }
}

fn guard_deliver_final(_state: V3RefillChainState, _ctx: &V3RefillOpContext) -> Result<(), String> {
    Ok(())
}

fn plan_deliver_final(
    _state: V3RefillChainState,
    _ctx: &V3RefillOpContext,
) -> V3RefillTransitionPlan {
    V3RefillTransitionPlan::DeliverFinal
}

fn fold_refill_plan(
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

const REFILL_FSM: TableFsmSpec<
    V3RefillChainState,
    V3RefillOp,
    V3RefillOpContext,
    V3RefillTransitionPlan,
> = TableFsmSpec {
    is_terminal: is_refill_terminal,
    terminal_reason: "refill chain is already delivered",
    rules: &[
        TableFsmOpRule {
            op: V3RefillOp::RequestContinuation,
            guard: guard_request_continuation,
            plan: plan_request_continuation,
        },
        TableFsmOpRule {
            op: V3RefillOp::DeliverFinal,
            guard: guard_deliver_final,
            plan: plan_deliver_final,
        },
    ],
    apply: fold_refill_plan,
};

enum RefillPolicyChipState {
    Round(V3RefillChainState),
    BudgetVerified(V3RefillChainState),
}

type RefillPolicyChain =
    CompiledChain<V3RefillOpContext, RefillPolicyChipState, V3RefillTransitionPlan, 2>;

fn chip_check_refill_budget_cardinality(
    ctx: &V3RefillOpContext,
    state: RefillPolicyChipState,
) -> Result<ControlFlow<V3RefillTransitionPlan, RefillPolicyChipState>, String> {
    let RefillPolicyChipState::Round(round_state) = state else {
        return Err("REFILL_POLICY_INVALID_STEP_ORDER".into());
    };
    let active_budgets = usize::from(ctx.max_consecutive_refills > 0);
    routecodex_v3_config::ontology::check_request_refill_budget_count(active_budgets)
        .map_err(str::to_owned)?;
    Ok(Continue(RefillPolicyChipState::BudgetVerified(round_state)))
}

fn chip_evaluate_refill_table_transition(
    ctx: &V3RefillOpContext,
    state: RefillPolicyChipState,
) -> Result<ControlFlow<V3RefillTransitionPlan, RefillPolicyChipState>, String> {
    let RefillPolicyChipState::BudgetVerified(round_state) = state else {
        return Err("REFILL_POLICY_INVALID_STEP_ORDER".into());
    };
    let plan = evaluate_refill_transition(round_state, V3RefillOp::RequestContinuation, ctx)
        .unwrap_or(V3RefillTransitionPlan::DeliverFinal);
    Ok(Break(plan))
}

fn v3_refill_continuation_policy_chain() -> Result<&'static RefillPolicyChain, String> {
    static CHAIN: OnceLock<Result<RefillPolicyChain, String>> = OnceLock::new();
    CHAIN
        .get_or_init(|| {
            bind_chips(
                "v3.operation_runner.policy.refill_continuation",
                "refill-round-context",
                "refill-transition-plan",
                [
                    Chip::new(
                        "check_refill_budget_cardinality",
                        "refill-round-context",
                        "refill-budget-verified",
                        Effect::Pure,
                        chip_check_refill_budget_cardinality,
                    ),
                    Chip::new(
                        "evaluate_refill_table_transition",
                        "refill-budget-verified",
                        "refill-transition-plan",
                        Effect::Pure,
                        chip_evaluate_refill_table_transition,
                    ),
                ],
            )
            .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn refill_continuation_policy_chain_descriptor() -> Result<Value, OperationRunnerError> {
    let chain = v3_refill_continuation_policy_chain().map_err(OperationRunnerError::new)?;
    let graph = chain.graph();
    let waves = pipeline_runtime::graph_topology(graph)
        .map(|plan| plan.waves)
        .unwrap_or_default();
    Ok(json!({
        "id": graph.id,
        "version": graph.version,
        "waves": waves,
        "chips": graph.nodes.iter().map(|node| json!({
            "id": node.id,
            "inputs": node.inputs,
            "output": node.output.id,
            "effect": format!("{:?}", chain.effect(&node.id).unwrap_or(Effect::Pure)),
        })).collect::<Vec<_>>(),
    }))
}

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
    v3_refill_continuation_policy_chain()
        .and_then(|chain| chain.run(ctx, RefillPolicyChipState::Round(state)))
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

        let descriptor = refill_continuation_policy_chain_descriptor().unwrap();
        assert_eq!(
            descriptor["id"],
            "v3.operation_runner.policy.refill_continuation"
        );
        assert_eq!(descriptor["chips"].as_array().unwrap().len(), 2);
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
