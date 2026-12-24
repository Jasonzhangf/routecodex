// @chip:circuit-pure
//! Pure zero-IO policy operator for Bounded Refill Chain execution,
//! driven by declared `@table:transitions`, Ontology write-time budget cardinality,
//! shared `L0` boolean PLA chip `routecodex.v3.l0.decide_flag_pla`, and AppSDK
//! combinational operators (`cmp`, `logic`, `mux`).

pub use super::lifecycle::{V3RefillChainState, V3RefillTransitionPlan};
use super::table_fsm::l0_chips::{l0_decide_flag_pla, V3L0FlagPlaPolicy, V3L0FlagPlaRow};
use super::table_fsm::{decide_one, eval_deny_guards, select, DenyGuard, TableFsmEnabledOp};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    pub has_client_tools: bool,
    pub has_complete_nonempty_answer: bool,
    pub refill_used: u32,
    pub max_consecutive_refills: u32,
    pub has_finalized_response: bool,
    pub deadline_active: bool,
}

type RefillDenyGuard = DenyGuard<V3RefillOpContext>;

fn deny_refill_immediate_delivery(ctx: &V3RefillOpContext) -> bool {
    ctx.deliver_immediately
}

fn deny_refill_incomplete_response(ctx: &V3RefillOpContext) -> bool {
    logic::not(ctx.response_completed)
}

fn deny_refill_governed_tool_calls(ctx: &V3RefillOpContext) -> bool {
    ctx.has_tool_calls
}

fn deny_refill_source_summary(ctx: &V3RefillOpContext) -> bool {
    ctx.has_source_summary
}

fn deny_refill_budget_exhausted(ctx: &V3RefillOpContext) -> bool {
    cmp::ge(ctx.refill_used, ctx.max_consecutive_refills)
}

fn deny_refill_missing_finalized_snapshot(ctx: &V3RefillOpContext) -> bool {
    logic::not(ctx.has_finalized_response)
}

fn deny_refill_expired_deadline(ctx: &V3RefillOpContext) -> bool {
    logic::not(ctx.deadline_active)
}

fn deny_refill_toolless_complete_nonempty_answer(ctx: &V3RefillOpContext) -> bool {
    logic::and(
        logic::not(ctx.has_client_tools),
        ctx.has_complete_nonempty_answer,
    )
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
    (
        deny_refill_toolless_complete_nonempty_answer,
        "client provided no tools and response already contains a complete nonempty answer",
    ),
];

fn is_refill_terminal(state: V3RefillChainState) -> bool {
    cmp::eq(state, V3RefillChainState::Delivered)
}

fn guard_request_continuation(
    _state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, REFILL_CONTINUATION_DENY_GUARDS)
}

fn guard_deliver_final(_state: V3RefillChainState, _ctx: &V3RefillOpContext) -> Result<(), String> {
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillTableState {
    InitialRound,
    RefillRound,
    Delivered,
}

fn refill_state_is_initial(state: V3RefillChainState) -> bool {
    cmp::eq(state, V3RefillChainState::InitialRound)
}

fn refill_state_is_refill_round(state: V3RefillChainState) -> bool {
    logic::and(
        cmp::ne(state, V3RefillChainState::InitialRound),
        cmp::ne(state, V3RefillChainState::Delivered),
    )
}

fn refill_state_is_delivered(state: V3RefillChainState) -> bool {
    cmp::eq(state, V3RefillChainState::Delivered)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillStateProbe {
    Initial,
    RefillRound,
    Delivered,
}

type RefillStateRow = (RefillStateProbe, RefillTableState);

const REFILL_STATE_ROWS: &[RefillStateRow] = &[
    (RefillStateProbe::Initial, RefillTableState::InitialRound),
    (RefillStateProbe::RefillRound, RefillTableState::RefillRound),
    (RefillStateProbe::Delivered, RefillTableState::Delivered),
];

fn refill_state_probe(kind: RefillStateProbe, state: V3RefillChainState) -> bool {
    let initial = refill_state_is_initial(state);
    let delivered = refill_state_is_delivered(state);
    mux::mux2(
        cmp::eq(kind, RefillStateProbe::Initial),
        initial,
        mux::mux2(
            cmp::eq(kind, RefillStateProbe::RefillRound),
            refill_state_is_refill_round(state),
            delivered,
        ),
    )
}

fn refill_to_table_state(state: V3RefillChainState) -> RefillTableState {
    select(REFILL_STATE_ROWS, |row| refill_state_probe(row.0, state))
        .map_or(RefillTableState::InitialRound, |row| row.1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillGuardKind {
    RequestContinuation,
    DeliverFinal,
}

fn refill_guard(
    kind: RefillGuardKind,
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Result<(), String> {
    mux::mux2_lazy(
        cmp::eq(kind, RefillGuardKind::RequestContinuation),
        (),
        |_| guard_request_continuation(state, ctx),
        |_| guard_deliver_final(state, ctx),
    )
}

#[derive(Debug, Clone, Copy)]
struct RefillTransition {
    from: RefillTableState,
    op: V3RefillOp,
    guard: RefillGuardKind,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    to: RefillTableState,
    emit: &'static str,
}

// @table:transitions object=RefillChain module=runtime initial=InitialRound terminal=Delivered
const REFILL_TRANSITIONS: &[RefillTransition] = &[
    RefillTransition {
        from: RefillTableState::InitialRound,
        op: V3RefillOp::RequestContinuation,
        guard: RefillGuardKind::RequestContinuation,
        to: RefillTableState::RefillRound,
        emit: "refill.continue",
    },
    RefillTransition {
        from: RefillTableState::InitialRound,
        op: V3RefillOp::DeliverFinal,
        guard: RefillGuardKind::DeliverFinal,
        to: RefillTableState::Delivered,
        emit: "refill.deliver_final",
    },
    RefillTransition {
        from: RefillTableState::RefillRound,
        op: V3RefillOp::RequestContinuation,
        guard: RefillGuardKind::RequestContinuation,
        to: RefillTableState::RefillRound,
        emit: "refill.continue",
    },
    RefillTransition {
        from: RefillTableState::RefillRound,
        op: V3RefillOp::DeliverFinal,
        guard: RefillGuardKind::DeliverFinal,
        to: RefillTableState::Delivered,
        emit: "refill.deliver_final",
    },
];

const REFILL_OPS: &[V3RefillOp] = &[V3RefillOp::RequestContinuation, V3RefillOp::DeliverFinal];

fn plan_refill_continuation(ctx: &V3RefillOpContext) -> V3RefillTransitionPlan {
    V3RefillTransitionPlan::ContinueRefill {
        next_used: ctx.refill_used.saturating_add(1),
    }
}

fn plan_refill_delivery(_ctx: &V3RefillOpContext) -> V3RefillTransitionPlan {
    V3RefillTransitionPlan::DeliverFinal
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillPlanKind {
    ContinueRefill,
    DeliverFinal,
}

fn project_refill_plan(kind: RefillPlanKind, ctx: &V3RefillOpContext) -> V3RefillTransitionPlan {
    mux::mux2(
        cmp::eq(kind, RefillPlanKind::ContinueRefill),
        plan_refill_continuation(ctx),
        plan_refill_delivery(ctx),
    )
}

type RefillPlanRow = (&'static str, RefillPlanKind);

const REFILL_PLAN_ROWS: &[RefillPlanRow] = &[
    ("refill.continue", RefillPlanKind::ContinueRefill),
    ("refill.deliver_final", RefillPlanKind::DeliverFinal),
];

fn refill_deny_reason(
    state: V3RefillChainState,
    op: V3RefillOp,
    ctx: &V3RefillOpContext,
) -> String {
    let table_state = refill_to_table_state(state);
    let guard_error = select(REFILL_TRANSITIONS, |row| {
        row.from == table_state && row.op == op
    })
    .and_then(|row| refill_guard(row.guard, state, ctx).err());
    guard_error.unwrap_or_else(|| {
        mux::mux2(
            is_refill_terminal(state),
            "refill chain is already delivered",
            "refill transition is not allowed in the current state",
        )
        .to_string()
    })
}

// @table:decisions object=RefillContinuationPla module=runtime
#[rustfmt::skip]
const REFILL_CONTINUATION_PLA_ROWS: &[V3L0FlagPlaRow<bool>] = &[
    (&[Some(true),  None,        None,        None,        None,        None,        None,        None,        None       ], false),
    (&[Some(false), Some(true),  None,        None,        None,        None,        None,        None,        None       ], false),
    (&[Some(false), Some(false), Some(true),  None,        None,        None,        None,        None,        None       ], false),
    (&[Some(false), Some(false), Some(false), Some(true),  None,        None,        None,        None,        None       ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(true),  None,        None,        None,        None       ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(false), Some(true),  None,        None,        None       ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(true),  None,        None       ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(true),  None       ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(true) ], false),
    (&[Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false), Some(false)], true),
];

pub(crate) struct RefillPolicyColdTable {
    pla_rows: &'static [V3L0FlagPlaRow<bool>],
}

const DEFAULT_REFILL_POLICY_COLD_TABLE: RefillPolicyColdTable = RefillPolicyColdTable {
    pla_rows: REFILL_CONTINUATION_PLA_ROWS,
};

#[derive(Debug, Clone, Copy)]
pub(crate) struct RefillRoundInputPort {
    round_state: V3RefillChainState,
    ctx: V3RefillOpContext,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct BudgetVerifiedRefillRoundPort {
    round_state: V3RefillChainState,
    ctx: V3RefillOpContext,
}

const _: () = assert!(std::mem::size_of::<RefillRoundInputPort>() <= 128);
const _: () = assert!(std::mem::size_of::<BudgetVerifiedRefillRoundPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RefillTransitionPlan>() <= 128);

impl V3L0FlagPlaPolicy<BudgetVerifiedRefillRoundPort, V3RefillTransitionPlan>
    for RefillPolicyColdTable
{
    type Decision = bool;
    type Flags = [bool; 9];

    fn pla_rows(&self) -> &'static [V3L0FlagPlaRow<Self::Decision>] {
        self.pla_rows
    }

    fn extract_flags(&self, input: &BudgetVerifiedRefillRoundPort) -> Self::Flags {
        [
            is_refill_terminal(input.round_state),
            deny_refill_immediate_delivery(&input.ctx),
            deny_refill_incomplete_response(&input.ctx),
            deny_refill_governed_tool_calls(&input.ctx),
            deny_refill_source_summary(&input.ctx),
            deny_refill_budget_exhausted(&input.ctx),
            deny_refill_missing_finalized_snapshot(&input.ctx),
            deny_refill_expired_deadline(&input.ctx),
            deny_refill_toolless_complete_nonempty_answer(&input.ctx),
        ]
    }

    fn project_pla_output(
        &self,
        input: BudgetVerifiedRefillRoundPort,
        should_continue: Self::Decision,
    ) -> Result<V3RefillTransitionPlan, String> {
        Ok(mux::mux2(
            should_continue,
            V3RefillTransitionPlan::ContinueRefill {
                next_used: input.ctx.refill_used.saturating_add(1),
            },
            V3RefillTransitionPlan::DeliverFinal,
        ))
    }

    fn pla_error(&self) -> &'static str {
        "refill continuation PLA table incomplete or ambiguous"
    }
}

fn chip_check_refill_budget_cardinality(
    _cold: &RefillPolicyColdTable,
    input: RefillRoundInputPort,
) -> Result<BudgetVerifiedRefillRoundPort, String> {
    let active_budgets = usize::from(cmp::gt(input.ctx.max_consecutive_refills, 0));
    routecodex_v3_config::ontology::check_request_refill_budget_count(active_budgets)
        .map_err(str::to_owned)?;
    Ok(BudgetVerifiedRefillRoundPort {
        round_state: input.round_state,
        ctx: input.ctx,
    })
}

#[compile_chips(typed)]
fn refill_continuation_policy_circuit(
) -> impl CompositeChip<RefillPolicyColdTable, RefillRoundInputPort, V3RefillTransitionPlan> {
    StaticChain::bind_chips(
        "v3.operation_runner.policy.refill_continuation",
        "refill-round-context",
        "refill-transition-plan",
        [
            Chip::new(
                "check_refill_budget_cardinality",
                "refill-round-context",
                "refill-budget-verified",
                Effect::Read,
                chip_check_refill_budget_cardinality,
            ),
            Chip::new(
                "routecodex.v3.l0.decide_flag_pla",
                "refill-budget-verified",
                "refill-transition-plan",
                Effect::Pure,
                l0_decide_flag_pla,
            ),
        ],
    )
}

pub(crate) fn refill_continuation_policy_chain_descriptor() -> Value {
    describe_chip_inspection(&refill_continuation_policy_circuit().inspect())
}

pub fn enabled_refill_operations(
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> Vec<V3RefillEnabledOp> {
    let table_state = refill_to_table_state(state);
    REFILL_OPS
        .iter()
        .map(|&op| {
            let allowed = select(REFILL_TRANSITIONS, |row| {
                row.from == table_state
                    && row.op == op
                    && refill_guard(row.guard, state, ctx).is_ok()
            })
            .is_some();
            V3RefillEnabledOp {
                op,
                enabled: allowed,
                reason: (!allowed).then(|| refill_deny_reason(state, op, ctx)),
            }
        })
        .collect()
}

pub fn evaluate_refill_transition(
    state: V3RefillChainState,
    op: V3RefillOp,
    ctx: &V3RefillOpContext,
) -> Result<V3RefillTransitionPlan, String> {
    let table_state = refill_to_table_state(state);
    let row = decide_one(
        REFILL_TRANSITIONS,
        |row| {
            row.from == table_state && row.op == op && refill_guard(row.guard, state, ctx).is_ok()
        },
        |row| *row,
    )
    .map_err(|_| refill_deny_reason(state, op, ctx))?;
    select(REFILL_PLAN_ROWS, |candidate| candidate.0 == row.emit)
        .map(|candidate| project_refill_plan(candidate.1, ctx))
        .ok_or_else(|| "refill transition has no plan projection".to_string())
}

pub fn apply_refill_transition(
    _state: V3RefillChainState,
    plan: &V3RefillTransitionPlan,
) -> V3RefillChainState {
    (*plan).into_chain_state()
}

pub fn evaluate_refill_round(
    state: V3RefillChainState,
    ctx: &V3RefillOpContext,
) -> V3RefillTransitionPlan {
    refill_continuation_policy_circuit()
        .run(
            &DEFAULT_REFILL_POLICY_COLD_TABLE,
            RefillRoundInputPort {
                round_state: state,
                ctx: *ctx,
            },
        )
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
            has_client_tools: true,
            has_complete_nonempty_answer: false,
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

        let descriptor = refill_continuation_policy_chain_descriptor();
        assert_eq!(descriptor["execution"].as_array().unwrap().len(), 2);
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
            V3RefillOpContext {
                has_client_tools: false,
                has_complete_nonempty_answer: true,
                ..base_ctx()
            },
        ] {
            assert_eq!(
                evaluate_refill_round(V3RefillChainState::InitialRound, &ctx),
                V3RefillTransitionPlan::DeliverFinal
            );
        }
        assert_eq!(
            evaluate_refill_round(
                V3RefillChainState::InitialRound,
                &V3RefillOpContext {
                    has_client_tools: true,
                    has_complete_nonempty_answer: true,
                    ..base_ctx()
                },
            ),
            V3RefillTransitionPlan::ContinueRefill { next_used: 1 }
        );
    }

    #[test]
    fn refill_transition_table_drives_transition_and_enabled_operations() {
        let ctx = base_ctx();
        assert_eq!(
            evaluate_refill_transition(
                V3RefillChainState::InitialRound,
                V3RefillOp::RequestContinuation,
                &ctx,
            )
            .unwrap(),
            V3RefillTransitionPlan::ContinueRefill { next_used: 1 }
        );
        assert_eq!(
            evaluate_refill_transition(
                V3RefillChainState::Delivered,
                V3RefillOp::RequestContinuation,
                &ctx,
            )
            .unwrap_err(),
            "refill chain is already delivered"
        );
        let refused_ctx = V3RefillOpContext {
            has_tool_calls: true,
            ..base_ctx()
        };
        assert_eq!(
            evaluate_refill_transition(
                V3RefillChainState::InitialRound,
                V3RefillOp::RequestContinuation,
                &refused_ctx,
            )
            .unwrap_err(),
            "response contains governed tool calls"
        );
        let delivered_ops = enabled_refill_operations(V3RefillChainState::Delivered, &ctx);
        assert!(delivered_ops.iter().all(|op| !op.enabled));

        let toolless_answered_ctx = V3RefillOpContext {
            has_client_tools: false,
            has_complete_nonempty_answer: true,
            ..base_ctx()
        };
        assert_eq!(
            evaluate_refill_transition(
                V3RefillChainState::InitialRound,
                V3RefillOp::RequestContinuation,
                &toolless_answered_ctx,
            )
            .unwrap_err(),
            "client provided no tools and response already contains a complete nonempty answer"
        );
    }
}
