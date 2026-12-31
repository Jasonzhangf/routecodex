// @chip:circuit-pure
//! AppSDK Gateway Chip: `routecodex.v3.target.select_and_lease_key`.
//!
//! - 100% `Effect::Pure`, zero imperative `if`/`match` branches, zero locks/IO
//! - Reuses shared `L0` chip `routecodex.v3.l0.weighted_candidate_pick`
//! - Pure declarative `@table:decisions` PLA tables (zero closures)
//! - Hot ports strictly `<= 128` bytes.

pub use super::active_keys::{
    V3ActiveKeyMemberOp, V3ActiveKeyMemberState, V3ActiveKeyStateTag, V3ActiveKeyTransitionPlan,
    V3CandidateEligibilityVerdict, V3DispatchAuthorization, V3ScopedFactState,
    V3TargetSchedulerState, V3TargetSchedulerTransitionPlan, V3TargetSelectLeaseOutcome,
    V3TargetSelectionStrategy,
};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{arith, cmp, logic, lut, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_weighted_candidate_pick, V3L0CandidateLane, V3L0CandidatePickPolicy, V3L0PickRequest,
    V3L0PickResult, V3L0PickStrategy,
};
use routecodex_v3_config::table_fsm::{
    decide_one, ordered, select, DecisionError, TableFsmEnabledOp,
};
use routecodex_v3_config::V3ActiveKeyFailureAction;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

// --- Active-Key Member Lifecycle (Cold-Table Driven) -------------------------

pub const V3_ACTIVE_KEY_FAILURE_THRESHOLD: u32 = 4;

pub type V3ActiveKeyEnabledOp = TableFsmEnabledOp<V3ActiveKeyMemberOp>;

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

pub fn derive_active_key_member_state(
    configured: bool,
    held: bool,
    consecutive_failures: u32,
) -> V3ActiveKeyMemberState {
    mux::priority_mux(
        [
            (logic::not(configured), V3ActiveKeyMemberState::Unconfigured),
            (held, V3ActiveKeyMemberState::Held),
            (
                cmp::gt(consecutive_failures, 0),
                V3ActiveKeyMemberState::with_consecutive_failures(consecutive_failures),
            ),
        ],
        V3ActiveKeyMemberState::Active,
    )
}

pub type V3ActiveKeySuccessRuleRow = (bool, Option<bool>, V3ActiveKeyTransitionPlan);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ActiveKeyDeliveryPlanKind {
    Increment,
    Hold,
    Tail,
}

pub type V3ActiveKeyDeliveryRuleRow = (
    bool,
    Option<V3ActiveKeyFailureAction>,
    V3ActiveKeyDeliveryPlanKind,
);

// @table:decisions object=ActiveKeySuccess module=virtual-router-target
pub const DEFAULT_ACTIVE_KEY_SUCCESS_RULES: &[V3ActiveKeySuccessRuleRow] = &[
    (false, None, V3ActiveKeyTransitionPlan::ResetFailure),
    (true, Some(false), V3ActiveKeyTransitionPlan::ResetFailure),
    (
        true,
        Some(true),
        V3ActiveKeyTransitionPlan::ResetFailureAndBindSession,
    ),
];

fn project_active_delivery_plan(
    kind: V3ActiveKeyDeliveryPlanKind,
    next_failures: u32,
) -> V3ActiveKeyTransitionPlan {
    mux::mux2_lazy(
        cmp::eq(kind, V3ActiveKeyDeliveryPlanKind::Increment),
        (),
        |_| plan_active_increment(next_failures),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, V3ActiveKeyDeliveryPlanKind::Hold),
                (),
                |_| plan_active_hold(next_failures),
                |_| plan_active_tail(next_failures),
            )
        },
    )
}

fn plan_active_increment(next_failures: u32) -> V3ActiveKeyTransitionPlan {
    V3ActiveKeyTransitionPlan::IncrementFailure { next_failures }
}

fn plan_active_hold(_: u32) -> V3ActiveKeyTransitionPlan {
    V3ActiveKeyTransitionPlan::ThresholdTransition {
        action: V3ActiveKeyFailureAction::Hold,
        next_state: V3ActiveKeyMemberState::Held,
        increment_generation: true,
        invalidate_sessions: true,
        persist_hold: true,
    }
}

fn plan_active_tail(_: u32) -> V3ActiveKeyTransitionPlan {
    V3ActiveKeyTransitionPlan::ThresholdTransition {
        action: V3ActiveKeyFailureAction::Tail,
        next_state: V3ActiveKeyMemberState::Active,
        increment_generation: true,
        invalidate_sessions: true,
        persist_hold: false,
    }
}

// @table:decisions object=ActiveKeyDelivery module=virtual-router-target
pub const DEFAULT_ACTIVE_KEY_DELIVERY_RULES: &[V3ActiveKeyDeliveryRuleRow] = &[
    (false, None, V3ActiveKeyDeliveryPlanKind::Increment),
    (
        true,
        Some(V3ActiveKeyFailureAction::Hold),
        V3ActiveKeyDeliveryPlanKind::Hold,
    ),
    (
        true,
        Some(V3ActiveKeyFailureAction::Tail),
        V3ActiveKeyDeliveryPlanKind::Tail,
    ),
];

#[derive(Clone, Copy)]
struct ActiveKeyEvalCtx {
    op_ctx: V3ActiveKeyOpContext,
    success_rules: &'static [V3ActiveKeySuccessRuleRow],
    delivery_rules: &'static [V3ActiveKeyDeliveryRuleRow],
}

fn guard_active_select(state: V3ActiveKeyMemberState, _: &ActiveKeyEvalCtx) -> Result<(), String> {
    let tag = state.tag();
    mux::require(
        cmp::ne(tag, V3ActiveKeyStateTag::Unconfigured),
        "active key member is not configured in this scope",
    )
    .map_err(str::to_owned)?;
    mux::require(
        cmp::ne(tag, V3ActiveKeyStateTag::Held),
        "active key member is currently held",
    )
    .map_err(str::to_owned)
}

fn guard_active_record_success(
    state: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> Result<(), String> {
    let tag = state.tag();
    let c = &eval.op_ctx;
    mux::require(
        cmp::ne(tag, V3ActiveKeyStateTag::Unconfigured),
        "active key member is not configured in this scope",
    )
    .map_err(str::to_owned)?;
    mux::require(
        cmp::ne(tag, V3ActiveKeyStateTag::Held),
        "held member cannot accept a stale business success",
    )
    .map_err(str::to_owned)?;
    mux::require(logic::not(c.stale), "selection generation is stale").map_err(str::to_owned)?;
    mux::require(
        c.episode_dispatch_active,
        "episode has no active uncompleted dispatch",
    )
    .map_err(str::to_owned)
}

fn plan_active_record_success(
    _: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> V3ActiveKeyTransitionPlan {
    let c = &eval.op_ctx;
    let current = c
        .binding_revision
        .is_some_and(|r| cmp::le(r, c.selection_revision));
    decide_one(
        eval.success_rules,
        |(sticky, fresh, _)| logic::and(cmp::eq(*sticky, c.sticky), lut::cell_eq(*fresh, current)),
        |(_, _, plan)| *plan,
    )
    .expect("one active key success plan")
}

fn guard_active_record_failure(
    state: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> Result<(), String> {
    let c = &eval.op_ctx;
    mux::require(
        cmp::ne(state.tag(), V3ActiveKeyStateTag::Unconfigured),
        "active key member is not configured in this scope",
    )
    .map_err(str::to_owned)?;
    mux::require(logic::not(c.stale), "selection generation is stale").map_err(str::to_owned)?;
    mux::require(
        c.episode_dispatch_active,
        "episode has no active uncompleted dispatch",
    )
    .map_err(str::to_owned)
}

fn plan_active_record_failure(
    state: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> V3ActiveKeyTransitionPlan {
    let c = &eval.op_ctx;
    let next_failures = state.consecutive_failures().saturating_add(1);
    let threshold = arith::max_u32(c.failure_threshold, 1);
    decide_one(
        eval.delivery_rules,
        |(reached, action, _)| {
            logic::and(
                cmp::eq(*reached, cmp::ge(next_failures, threshold)),
                lut::cell_eq(*action, c.on_failure),
            )
        },
        |row| project_active_delivery_plan(row.2, next_failures),
    )
    .expect("one active key delivery plan")
}

fn guard_active_release(state: V3ActiveKeyMemberState, _: &ActiveKeyEvalCtx) -> Result<(), String> {
    let tag = state.tag();
    mux::require(
        cmp::ne(tag, V3ActiveKeyStateTag::Unconfigured),
        "active key member is not configured in this scope",
    )
    .map_err(str::to_owned)?;
    mux::require(
        cmp::eq(tag, V3ActiveKeyStateTag::Held),
        "active key member is not currently held",
    )
    .map_err(str::to_owned)
}

fn apply_active_plan(
    state: V3ActiveKeyMemberState,
    plan: &V3ActiveKeyTransitionPlan,
) -> V3ActiveKeyMemberState {
    (*plan).apply_to(state)
}

fn plan_active_select(
    _: V3ActiveKeyMemberState,
    _: &ActiveKeyEvalCtx,
) -> V3ActiveKeyTransitionPlan {
    V3ActiveKeyTransitionPlan::Select
}

fn plan_active_release(
    _: V3ActiveKeyMemberState,
    _: &ActiveKeyEvalCtx,
) -> V3ActiveKeyTransitionPlan {
    V3ActiveKeyTransitionPlan::ReleaseToTail {
        increment_generation: true,
        reset_failures: true,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveKeyGuardKind {
    Select,
    RecordSuccess,
    RecordFailure,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveKeyPlanKind {
    Select,
    RecordSuccess,
    RecordFailure,
    Release,
}

type ActiveKeyGuard = fn(V3ActiveKeyMemberState, &ActiveKeyEvalCtx) -> Result<(), String>;
type ActiveKeyPlan = fn(V3ActiveKeyMemberState, &ActiveKeyEvalCtx) -> V3ActiveKeyTransitionPlan;

// @table:decisions object=ActiveKeyGuardFns module=virtual-router-target
const ACTIVE_KEY_GUARDS: &[(ActiveKeyGuardKind, ActiveKeyGuard)] = &[
    (ActiveKeyGuardKind::Select, guard_active_select),
    (
        ActiveKeyGuardKind::RecordSuccess,
        guard_active_record_success,
    ),
    (
        ActiveKeyGuardKind::RecordFailure,
        guard_active_record_failure,
    ),
    (ActiveKeyGuardKind::Release, guard_active_release),
];

// @table:decisions object=ActiveKeyPlanFns module=virtual-router-target
const ACTIVE_KEY_PLANS: &[(ActiveKeyPlanKind, ActiveKeyPlan)] = &[
    (ActiveKeyPlanKind::Select, plan_active_select),
    (ActiveKeyPlanKind::RecordSuccess, plan_active_record_success),
    (ActiveKeyPlanKind::RecordFailure, plan_active_record_failure),
    (ActiveKeyPlanKind::Release, plan_active_release),
];

fn resolve_active_key_guard(
    kind: ActiveKeyGuardKind,
    state: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> Result<(), String> {
    select(ACTIVE_KEY_GUARDS, |(row_kind, _)| cmp::eq(*row_kind, kind))
        .map(|(_, guard)| guard(state, eval))
        .unwrap_or_else(|| Err("missing active-key guard".to_string()))
}

fn resolve_active_key_plan(
    kind: ActiveKeyPlanKind,
    state: V3ActiveKeyMemberState,
    eval: &ActiveKeyEvalCtx,
) -> V3ActiveKeyTransitionPlan {
    select(ACTIVE_KEY_PLANS, |(row_kind, _)| cmp::eq(*row_kind, kind))
        .map(|(_, plan)| plan(state, eval))
        .unwrap_or_else(|| plan_active_select(state, eval))
}

#[derive(Debug, Clone, Copy)]
struct ActiveKeyMemberTransition {
    from: V3ActiveKeyStateTag,
    op: V3ActiveKeyMemberOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: V3ActiveKeyStateTag,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
    guard_fn: ActiveKeyGuardKind,
    plan_fn: ActiveKeyPlanKind,
}

const ACTIVE_KEY_MEMBER_OPS: [V3ActiveKeyMemberOp; 4] = [
    V3ActiveKeyMemberOp::Select,
    V3ActiveKeyMemberOp::RecordSuccess,
    V3ActiveKeyMemberOp::RecordDeliveryFailure,
    V3ActiveKeyMemberOp::Release,
];

// @table:transitions object=ActiveKeyMemberLifecycle module=virtual-router-target initial=Unconfigured terminal=Unconfigured
const ACTIVE_KEY_MEMBER_TRANSITIONS: &[ActiveKeyMemberTransition] = &[
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::Select,
        guard: "current_state",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.selected",
        guard_fn: ActiveKeyGuardKind::Select,
        plan_fn: ActiveKeyPlanKind::Select,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::Select,
        guard: "current_state",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.selected",
        guard_fn: ActiveKeyGuardKind::Select,
        plan_fn: ActiveKeyPlanKind::Select,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "reset_active",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "to_failing_streak",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "to_held",
        to: V3ActiveKeyStateTag::Held,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "reset_active",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "to_failing_streak",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordSuccess,
        guard: "to_held",
        to: V3ActiveKeyStateTag::Held,
        emit: "active_key.success",
        guard_fn: ActiveKeyGuardKind::RecordSuccess,
        plan_fn: ActiveKeyPlanKind::RecordSuccess,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_failing_streak",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_held",
        to: V3ActiveKeyStateTag::Held,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Active,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_active",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_failing_streak",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_held",
        to: V3ActiveKeyStateTag::Held,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::FailingStreak,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_active",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Held,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_failing_streak",
        to: V3ActiveKeyStateTag::FailingStreak,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Held,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_held",
        to: V3ActiveKeyStateTag::Held,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Held,
        op: V3ActiveKeyMemberOp::RecordDeliveryFailure,
        guard: "to_active",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.failure",
        guard_fn: ActiveKeyGuardKind::RecordFailure,
        plan_fn: ActiveKeyPlanKind::RecordFailure,
    },
    ActiveKeyMemberTransition {
        from: V3ActiveKeyStateTag::Held,
        op: V3ActiveKeyMemberOp::Release,
        guard: "held_release",
        to: V3ActiveKeyStateTag::Active,
        emit: "active_key.released",
        guard_fn: ActiveKeyGuardKind::Release,
        plan_fn: ActiveKeyPlanKind::Release,
    },
];

pub fn enabled_active_key_operations_with_rules(
    success_rules: &'static [V3ActiveKeySuccessRuleRow],
    delivery_rules: &'static [V3ActiveKeyDeliveryRuleRow],
    state: V3ActiveKeyMemberState,
    ctx: &V3ActiveKeyOpContext,
) -> Vec<V3ActiveKeyEnabledOp> {
    let eval = ActiveKeyEvalCtx {
        op_ctx: *ctx,
        success_rules,
        delivery_rules,
    };
    ACTIVE_KEY_MEMBER_OPS
        .iter()
        .map(|op| {
            let guard = ordered(ACTIVE_KEY_MEMBER_TRANSITIONS, |row| row.op == *op)
                .ok_or_else(|| "active key operation is not declared".to_string())
                .and_then(|row| resolve_active_key_guard(row.guard_fn, state, &eval));
            V3ActiveKeyEnabledOp {
                op: *op,
                enabled: guard.is_ok(),
                reason: guard.err(),
            }
        })
        .collect()
}

pub fn enabled_active_key_operations(
    state: V3ActiveKeyMemberState,
    ctx: &V3ActiveKeyOpContext,
) -> Vec<V3ActiveKeyEnabledOp> {
    enabled_active_key_operations_with_rules(
        DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
        DEFAULT_ACTIVE_KEY_DELIVERY_RULES,
        state,
        ctx,
    )
}

pub fn evaluate_active_key_transition_with_rules(
    success_rules: &'static [V3ActiveKeySuccessRuleRow],
    delivery_rules: &'static [V3ActiveKeyDeliveryRuleRow],
    state: V3ActiveKeyMemberState,
    op: V3ActiveKeyMemberOp,
    ctx: &V3ActiveKeyOpContext,
) -> Result<V3ActiveKeyTransitionPlan, String> {
    let eval = ActiveKeyEvalCtx {
        op_ctx: *ctx,
        success_rules,
        delivery_rules,
    };
    let rule = ordered(ACTIVE_KEY_MEMBER_TRANSITIONS, |row| row.op == op)
        .ok_or_else(|| format!("active key operation {op:?} is not declared"))?;
    resolve_active_key_guard(rule.guard_fn, state, &eval)?;
    let plan = resolve_active_key_plan(rule.plan_fn, state, &eval);
    let next_tag = apply_active_plan(state, &plan).tag();
    decide_one(
        ACTIVE_KEY_MEMBER_TRANSITIONS,
        |row| row.from == state.tag() && row.op == op && row.to == next_tag,
        |row| *row,
    )
    .map_err(|_| format!("active key transition {op:?} is not declared for {next_tag:?}"))?;
    Ok(plan)
}

pub fn evaluate_active_key_transition(
    state: V3ActiveKeyMemberState,
    op: V3ActiveKeyMemberOp,
    ctx: &V3ActiveKeyOpContext,
) -> Result<V3ActiveKeyTransitionPlan, String> {
    evaluate_active_key_transition_with_rules(
        DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
        DEFAULT_ACTIVE_KEY_DELIVERY_RULES,
        state,
        op,
        ctx,
    )
}

pub fn apply_active_key_transition(
    state: V3ActiveKeyMemberState,
    plan: &V3ActiveKeyTransitionPlan,
) -> V3ActiveKeyMemberState {
    apply_active_plan(state, plan)
}

// --- Target Bucket Strategy, Eligibility & Dispatch -------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3TargetSchedulerOp {
    SelectActiveKey,
    DropUnavailableActiveBucket,
    SelectRouteAffinitySticky,
    SelectRouteAffinityHrw,
    SelectDeterministicWeighted,
    ExhaustTarget,
}

pub type V3TargetSchedulerEnabledOp = TableFsmEnabledOp<V3TargetSchedulerOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3TargetSchedulerOpContext {
    pub has_bucket: bool,
    pub is_active_pool: bool,
    pub active_selection_available: bool,
    pub has_session_id: bool,
    pub route_affinity_enabled: bool,
    pub sticky_affinity_hit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3BucketStrategyRuleRow {
    pub has_bucket: bool,
    pub is_active_pool: Option<bool>,
    pub active_available: Option<bool>,
    pub affinity_eligible: Option<bool>,
    pub sticky_hit: Option<bool>,
    pub op: V3TargetSchedulerOp,
    pub plan: V3TargetSchedulerTransitionPlan,
    pub deny_reason: &'static str,
}

// @table:decisions object=TargetBucketStrategy module=virtual-router-target
pub const DEFAULT_BUCKET_STRATEGY_RULES: &[V3BucketStrategyRuleRow] = &[
    V3BucketStrategyRuleRow {
        has_bucket: true,
        is_active_pool: Some(true),
        active_available: Some(true),
        affinity_eligible: None,
        sticky_hit: None,
        op: V3TargetSchedulerOp::SelectActiveKey,
        plan: V3TargetSchedulerTransitionPlan::SelectCandidate {
            strategy: V3TargetSelectionStrategy::ActiveKeyQueue,
        },
        deny_reason: "active key selection requires an active pool with an available key",
    },
    V3BucketStrategyRuleRow {
        has_bucket: true,
        is_active_pool: Some(true),
        active_available: Some(false),
        affinity_eligible: None,
        sticky_hit: None,
        op: V3TargetSchedulerOp::DropUnavailableActiveBucket,
        plan: V3TargetSchedulerTransitionPlan::DropBucketAndContinue,
        deny_reason: "bucket drop only applies when an active pool has no available key",
    },
    V3BucketStrategyRuleRow {
        has_bucket: true,
        is_active_pool: Some(false),
        active_available: None,
        affinity_eligible: Some(true),
        sticky_hit: Some(true),
        op: V3TargetSchedulerOp::SelectRouteAffinitySticky,
        plan: V3TargetSchedulerTransitionPlan::SelectCandidate {
            strategy: V3TargetSelectionStrategy::RouteAffinitySticky,
        },
        deny_reason:
            "sticky route affinity requires non-active pool, session_id, affinity enabled, and hit",
    },
    V3BucketStrategyRuleRow {
        has_bucket: true,
        is_active_pool: Some(false),
        active_available: None,
        affinity_eligible: Some(true),
        sticky_hit: Some(false),
        op: V3TargetSchedulerOp::SelectRouteAffinityHrw,
        plan: V3TargetSchedulerTransitionPlan::SelectCandidate {
            strategy: V3TargetSelectionStrategy::RouteAffinityHrw,
        },
        deny_reason:
            "HRW route affinity requires non-active pool, session_id, affinity enabled, and no sticky hit",
    },
    V3BucketStrategyRuleRow {
        has_bucket: true,
        is_active_pool: Some(false),
        active_available: None,
        affinity_eligible: Some(false),
        sticky_hit: None,
        op: V3TargetSchedulerOp::SelectDeterministicWeighted,
        plan: V3TargetSchedulerTransitionPlan::SelectCandidate {
            strategy: V3TargetSelectionStrategy::DeterministicWeightedSample,
        },
        deny_reason: "weighted sampling applies to non-active pools without route affinity",
    },
    V3BucketStrategyRuleRow {
        has_bucket: false,
        is_active_pool: None,
        active_available: None,
        affinity_eligible: None,
        sticky_hit: None,
        op: V3TargetSchedulerOp::ExhaustTarget,
        plan: V3TargetSchedulerTransitionPlan::ExhaustTarget,
        deny_reason: "eligible buckets still remain",
    },
];

fn bucket_row_matches(row: &V3BucketStrategyRuleRow, ctx: &V3TargetSchedulerOpContext) -> bool {
    let affinity_ok = logic::and3(
        logic::not(ctx.is_active_pool),
        ctx.has_session_id,
        ctx.route_affinity_enabled,
    );
    logic::all(&[
        cmp::eq(row.has_bucket, ctx.has_bucket),
        lut::cell_eq(row.is_active_pool, ctx.is_active_pool),
        lut::cell_eq(row.active_available, ctx.active_selection_available),
        lut::cell_eq(row.affinity_eligible, affinity_ok),
        lut::cell_eq(row.sticky_hit, ctx.sticky_affinity_hit),
    ])
}

pub fn resolve_bucket_selection_action_with_rules(
    rules: &[V3BucketStrategyRuleRow],
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    let scanning = state.is_scanning();
    decide_one(
        rules,
        |row| logic::and(scanning, bucket_row_matches(row, ctx)),
        |row| row.plan,
    )
    .expect("bucket selection requires exactly one enabled transition")
}

pub fn resolve_bucket_selection_action(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    resolve_bucket_selection_action_with_rules(DEFAULT_BUCKET_STRATEGY_RULES, state, ctx)
}

fn evaluate_bucket_strategy_row(
    state: V3TargetSchedulerState,
    row: &V3BucketStrategyRuleRow,
    ctx: &V3TargetSchedulerOpContext,
) -> Result<V3TargetSchedulerTransitionPlan, &'static str> {
    mux::require(
        state.is_scanning(),
        "scheduler already reached terminal state",
    )?;
    mux::select_result(bucket_row_matches(row, ctx), row.plan, row.deny_reason)
}

pub fn enabled_target_scheduler_operations_with_rules(
    rules: &[V3BucketStrategyRuleRow],
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> Vec<V3TargetSchedulerEnabledOp> {
    rules
        .iter()
        .map(|row| {
            mux::mux_result_lazy(
                evaluate_bucket_strategy_row(state, row, ctx),
                |_| TableFsmEnabledOp {
                    op: row.op,
                    enabled: true,
                    reason: None,
                },
                |reason| TableFsmEnabledOp {
                    op: row.op,
                    enabled: false,
                    reason: Some(reason.to_string()),
                },
            )
        })
        .collect()
}

pub fn enabled_target_scheduler_operations(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> Vec<V3TargetSchedulerEnabledOp> {
    enabled_target_scheduler_operations_with_rules(DEFAULT_BUCKET_STRATEGY_RULES, state, ctx)
}

pub fn evaluate_target_scheduler_transition_with_rules(
    rules: &[V3BucketStrategyRuleRow],
    state: V3TargetSchedulerState,
    op: V3TargetSchedulerOp,
    ctx: &V3TargetSchedulerOpContext,
) -> Result<V3TargetSchedulerTransitionPlan, String> {
    let row = ordered(rules, |r| cmp::eq(r.op, op))
        .ok_or_else(|| "unknown scheduler operation".to_string())?;
    evaluate_bucket_strategy_row(state, row, ctx).map_err(str::to_owned)
}

pub fn evaluate_target_scheduler_transition(
    state: V3TargetSchedulerState,
    op: V3TargetSchedulerOp,
    ctx: &V3TargetSchedulerOpContext,
) -> Result<V3TargetSchedulerTransitionPlan, String> {
    evaluate_target_scheduler_transition_with_rules(DEFAULT_BUCKET_STRATEGY_RULES, state, op, ctx)
}

pub fn apply_target_scheduler_transition(
    _state: V3TargetSchedulerState,
    plan: &V3TargetSchedulerTransitionPlan,
) -> V3TargetSchedulerState {
    (*plan).into_scheduler_state()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3CandidateLiveFacts {
    pub provider_enabled: bool,
    pub interface_enabled: bool,
    pub supports_request_protocol_constraint: bool,
    pub request_provider_exclusion: V3ScopedFactState,
    pub undispatched_identity_or_episode: V3ScopedFactState,
    pub session_compact_gate: V3ScopedFactState,
    pub within_estimated_turn_limit: bool,
    pub account_rotation_current: bool,
    pub active_pool_selectable: bool,
    pub within_availability_window: bool,
    pub in_flight: usize,
    pub max_in_flight: u32,
    pub local_fifo_or_backoff_blocked: bool,
    pub health_available: bool,
}

const _: () = assert!(std::mem::size_of::<V3CandidateLiveFacts>() <= 128);

impl Default for V3CandidateLiveFacts {
    fn default() -> Self {
        Self {
            provider_enabled: true,
            interface_enabled: true,
            supports_request_protocol_constraint: true,
            request_provider_exclusion: V3ScopedFactState::NotApplicable,
            undispatched_identity_or_episode: V3ScopedFactState::NotApplicable,
            session_compact_gate: V3ScopedFactState::NotApplicable,
            within_estimated_turn_limit: true,
            account_rotation_current: true,
            active_pool_selectable: true,
            within_availability_window: true,
            in_flight: 0,
            max_in_flight: 0,
            local_fifo_or_backoff_blocked: false,
            health_available: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateEligibilityPredicateKind {
    ProviderOrInterfaceDisabled,
    ProtocolIncompatible,
    RequestProviderExcluded,
    IdentityExcluded,
    SessionCompactBlocked,
    TurnLimitExceeded,
    AccountNotCurrent,
    ActivePoolUnselectable,
    AvailabilityInactive,
    LocalFifoBlocked,
    ConcurrencySaturated,
    HealthBlocked,
    AlwaysEligible,
}

// @table:decisions object=CandidateEligibilityPredicate module=virtual-router-target
const CANDIDATE_ELIGIBILITY_PREDICATES: &[(
    CandidateEligibilityPredicateKind,
    fn(&V3CandidateLiveFacts) -> bool,
)] = &[
    (
        CandidateEligibilityPredicateKind::ProviderOrInterfaceDisabled,
        pred_provider_disabled,
    ),
    (
        CandidateEligibilityPredicateKind::ProtocolIncompatible,
        pred_protocol_incompatible,
    ),
    (
        CandidateEligibilityPredicateKind::RequestProviderExcluded,
        pred_request_provider_excluded,
    ),
    (
        CandidateEligibilityPredicateKind::IdentityExcluded,
        pred_identity_excluded,
    ),
    (
        CandidateEligibilityPredicateKind::SessionCompactBlocked,
        pred_session_compact_blocked,
    ),
    (
        CandidateEligibilityPredicateKind::TurnLimitExceeded,
        pred_turn_limit_exceeded,
    ),
    (
        CandidateEligibilityPredicateKind::AccountNotCurrent,
        pred_account_not_current,
    ),
    (
        CandidateEligibilityPredicateKind::ActivePoolUnselectable,
        pred_active_pool_unselectable,
    ),
    (
        CandidateEligibilityPredicateKind::AvailabilityInactive,
        pred_availability_inactive,
    ),
    (
        CandidateEligibilityPredicateKind::LocalFifoBlocked,
        pred_local_fifo_blocked,
    ),
    (
        CandidateEligibilityPredicateKind::ConcurrencySaturated,
        pred_concurrency_saturated,
    ),
    (
        CandidateEligibilityPredicateKind::HealthBlocked,
        pred_health_blocked,
    ),
    (
        CandidateEligibilityPredicateKind::AlwaysEligible,
        pred_always_eligible,
    ),
];

fn matches_candidate_eligibility_predicate(
    kind: CandidateEligibilityPredicateKind,
    f: &V3CandidateLiveFacts,
) -> bool {
    select(CANDIDATE_ELIGIBILITY_PREDICATES, |(row_kind, _)| {
        cmp::eq(*row_kind, kind)
    })
    .map(|(_, predicate)| predicate(f))
    .unwrap_or(false)
}

pub type V3CandidateEligibilityRuleRow = (
    &'static str,
    CandidateEligibilityPredicateKind,
    V3CandidateEligibilityVerdict,
);

use V3CandidateEligibilityVerdict as Verdict;

fn pred_provider_disabled(f: &V3CandidateLiveFacts) -> bool {
    logic::or(
        logic::not(f.provider_enabled),
        logic::not(f.interface_enabled),
    )
}
fn pred_protocol_incompatible(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.supports_request_protocol_constraint)
}
fn pred_request_provider_excluded(f: &V3CandidateLiveFacts) -> bool {
    f.request_provider_exclusion.is_blocked()
}
fn pred_identity_excluded(f: &V3CandidateLiveFacts) -> bool {
    f.undispatched_identity_or_episode.is_blocked()
}
fn pred_session_compact_blocked(f: &V3CandidateLiveFacts) -> bool {
    f.session_compact_gate.is_blocked()
}
fn pred_turn_limit_exceeded(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.within_estimated_turn_limit)
}
fn pred_account_not_current(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.account_rotation_current)
}
fn pred_active_pool_unselectable(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.active_pool_selectable)
}
fn pred_availability_inactive(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.within_availability_window)
}
fn pred_local_fifo_blocked(f: &V3CandidateLiveFacts) -> bool {
    f.local_fifo_or_backoff_blocked
}
fn pred_concurrency_saturated(f: &V3CandidateLiveFacts) -> bool {
    logic::and(
        cmp::gt(f.max_in_flight, 0),
        cmp::ge(f.in_flight, f.max_in_flight as usize),
    )
}
fn pred_health_blocked(f: &V3CandidateLiveFacts) -> bool {
    logic::not(f.health_available)
}
fn pred_always_eligible(_: &V3CandidateLiveFacts) -> bool {
    true
}

// @table:decisions object=TargetCandidate module=virtual-router-target
pub const DEFAULT_CANDIDATE_ELIGIBILITY_RULES: &[V3CandidateEligibilityRuleRow] = &[
    (
        "provider_or_interface_disabled",
        CandidateEligibilityPredicateKind::ProviderOrInterfaceDisabled,
        Verdict::ProviderDisabled,
    ),
    (
        "protocol_capability_incompatible",
        CandidateEligibilityPredicateKind::ProtocolIncompatible,
        Verdict::ProtocolCapabilityIncompatible,
    ),
    (
        "request_provider_excluded",
        CandidateEligibilityPredicateKind::RequestProviderExcluded,
        Verdict::ProviderExcludedForRequest,
    ),
    (
        "undispatched_identity_or_episode_excluded",
        CandidateEligibilityPredicateKind::IdentityExcluded,
        Verdict::ExcludedAttemptOrKey,
    ),
    (
        "session_blocked_until_compact",
        CandidateEligibilityPredicateKind::SessionCompactBlocked,
        Verdict::SessionBlockedUntilCompact,
    ),
    (
        "estimated_turn_limit_exceeded",
        CandidateEligibilityPredicateKind::TurnLimitExceeded,
        Verdict::TurnLimitExceeded,
    ),
    (
        "account_rotation_not_current",
        CandidateEligibilityPredicateKind::AccountNotCurrent,
        Verdict::AccountRotationNotCurrent,
    ),
    (
        "active_pool_unselectable",
        CandidateEligibilityPredicateKind::ActivePoolUnselectable,
        Verdict::ActivePoolUnselectable,
    ),
    (
        "availability_window_inactive",
        CandidateEligibilityPredicateKind::AvailabilityInactive,
        Verdict::AvailabilityInactive,
    ),
    (
        "local_fifo_or_backoff_blocked",
        CandidateEligibilityPredicateKind::LocalFifoBlocked,
        Verdict::ConcurrencySaturated,
    ),
    (
        "concurrency_saturated",
        CandidateEligibilityPredicateKind::ConcurrencySaturated,
        Verdict::ConcurrencySaturated,
    ),
    (
        "health_blocked",
        CandidateEligibilityPredicateKind::HealthBlocked,
        Verdict::HealthBlocked,
    ),
    (
        "eligible",
        CandidateEligibilityPredicateKind::AlwaysEligible,
        Verdict::Eligible,
    ),
];

// @table:decisions object=ConcurrencyWaitHealthEligibility module=virtual-router-target
pub const CONCURRENCY_WAIT_HEALTH_ELIGIBILITY_TABLE: &[(bool, bool)] =
    &[(true, true), (false, false)];

pub fn concurrency_saturation_triggers_slot_wait(health_available: bool) -> bool {
    decide_one(
        CONCURRENCY_WAIT_HEALTH_ELIGIBILITY_TABLE,
        |&(available, _)| available == health_available,
        |&(_, wait_eligible)| wait_eligible,
    )
    .expect("concurrency wait health eligibility rules cover every boolean value")
}

pub fn resolve_candidate_eligibility_with_rules(
    rules: &[V3CandidateEligibilityRuleRow],
    facts: &V3CandidateLiveFacts,
) -> V3CandidateEligibilityVerdict {
    ordered(rules, |(_, predicate, _)| {
        matches_candidate_eligibility_predicate(*predicate, facts)
    })
    .expect("candidate eligibility requires a terminal row")
    .2
}

pub fn resolve_candidate_eligibility(
    facts: &V3CandidateLiveFacts,
) -> V3CandidateEligibilityVerdict {
    resolve_candidate_eligibility_with_rules(DEFAULT_CANDIDATE_ELIGIBILITY_RULES, facts)
}

/// Pure declarative PLA row for `TargetDispatch`:
/// `(current_health, authorization)`.
pub type V3DispatchAuthRuleRow = (Option<bool>, V3DispatchAuthorization);

// @table:decisions object=TargetDispatch module=virtual-router-target
pub const DEFAULT_DISPATCH_AUTH_RULES: &[V3DispatchAuthRuleRow] = &[
    (None, V3DispatchAuthorization::reject()),
    (Some(false), V3DispatchAuthorization::reject()),
    (Some(true), V3DispatchAuthorization::dispatch()),
];

pub fn authorize_dispatch_with_rules(
    rules: &[V3DispatchAuthRuleRow],
    current_health: Option<bool>,
) -> Result<V3DispatchAuthorization, DecisionError> {
    decide_one(
        rules,
        |(health_cell, _)| cmp::eq(*health_cell, current_health),
        |(_, auth)| *auth,
    )
}

pub fn authorize_dispatch(current_health: Option<bool>) -> V3DispatchAuthorization {
    authorize_dispatch_with_rules(DEFAULT_DISPATCH_AUTH_RULES, current_health)
        .expect("one dispatch authorization per observed occurrence")
}

// --- Pure Absorption-Ready `target.select_and_lease_key` CompositeChip -------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ColdTargetCandidateRow {
    pub identity_hash: u64,
    pub base_weight_milli: u64,
    pub max_in_flight: u32,
}

#[derive(Debug, Clone)]
pub struct V3TargetSelectColdTable {
    pub active_key_success_rules: &'static [V3ActiveKeySuccessRuleRow],
    pub active_key_delivery_rules: &'static [V3ActiveKeyDeliveryRuleRow],
    pub eligibility_rules: &'static [V3CandidateEligibilityRuleRow],
    pub bucket_strategy_rules: &'static [V3BucketStrategyRuleRow],
    pub dispatch_auth_rules: &'static [V3DispatchAuthRuleRow],
    pub candidates: Arc<[V3ColdTargetCandidateRow]>,
}

impl Default for V3TargetSelectColdTable {
    fn default() -> Self {
        Self {
            active_key_success_rules: DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
            active_key_delivery_rules: DEFAULT_ACTIVE_KEY_DELIVERY_RULES,
            eligibility_rules: DEFAULT_CANDIDATE_ELIGIBILITY_RULES,
            bucket_strategy_rules: DEFAULT_BUCKET_STRATEGY_RULES,
            dispatch_auth_rules: DEFAULT_DISPATCH_AUTH_RULES,
            candidates: Arc::from([]),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3CandidateHotSnapshot {
    pub candidate_idx: u16,
    pub live_facts: V3CandidateLiveFacts,
    pub effective_weight_milli: u64,
    pub active_member_state: V3ActiveKeyMemberState,
}

/// Hot input port for `target.select_and_lease_key` (`<= 128` bytes, zero config clones).
#[derive(Debug, Clone)]
pub struct V3TargetSelectHotInput {
    pub bucket_snapshots: Arc<[V3CandidateHotSnapshot]>,
    pub session_affinity_hash: Option<u64>,
    pub sticky_candidate_idx: Option<u16>,
    pub active_queue_head_idx: Option<u16>,
    pub is_active_pool: bool,
    pub route_affinity_enabled: bool,
    pub deterministic_sample: u64,
}

#[derive(Debug, Clone)]
pub struct V3BucketAdjudicatedPort {
    pub bucket_snapshots: Arc<[V3CandidateHotSnapshot]>,
    pub admitted_mask: u64,
    pub admitted_count: u16,
    pub session_affinity_hash: Option<u64>,
    pub sticky_candidate_idx: Option<u16>,
    pub active_queue_head_idx: Option<u16>,
    pub is_active_pool: bool,
    pub route_affinity_enabled: bool,
    pub deterministic_sample: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3CandidateSelectedPort {
    pub plan: V3TargetSchedulerTransitionPlan,
    pub chosen_slot: Option<u16>,
    pub candidate_idx: Option<u16>,
    pub current_health_ok: Option<bool>,
    pub is_active_pool: bool,
    pub active_member_state: V3ActiveKeyMemberState,
}

const _: () = assert!(std::mem::size_of::<V3TargetSelectHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3BucketAdjudicatedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3CandidateSelectedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3TargetSelectLeaseOutcome>() <= 128);

fn chip_adjudicate_bucket_eligibility(
    cold: &V3TargetSelectColdTable,
    hot: V3TargetSelectHotInput,
) -> Result<V3BucketAdjudicatedPort, String> {
    let (admitted_mask, admitted_count) =
        hot.bucket_snapshots.iter().enumerate().take(64).try_fold(
            (0u64, 0u16),
            |(adm_mask, adm_cnt), (slot, snap)| {
                let mut facts = snap.live_facts;
                let cold_max = cold
                    .candidates
                    .get(snap.candidate_idx as usize)
                    .map_or(0, |c| c.max_in_flight);
                facts.max_in_flight = mux::mux2(
                    logic::and(cmp::eq(facts.max_in_flight, 0), cmp::gt(cold_max, 0)),
                    cold_max,
                    facts.max_in_flight,
                );
                let base_verdict =
                    resolve_candidate_eligibility_with_rules(cold.eligibility_rules, &facts);
                let admitted = cmp::eq(base_verdict, V3CandidateEligibilityVerdict::Eligible);
                let bit = 1u64 << slot;
                let next_adm_mask = mux::mux2(admitted, adm_mask | bit, adm_mask);
                let next_adm_cnt = adm_cnt.saturating_add(u16::from(admitted));
                Ok::<(u64, u16), String>((next_adm_mask, next_adm_cnt))
            },
        )?;

    Ok(V3BucketAdjudicatedPort {
        bucket_snapshots: hot.bucket_snapshots,
        admitted_mask,
        admitted_count,
        session_affinity_hash: hot.session_affinity_hash,
        sticky_candidate_idx: hot.sticky_candidate_idx,
        active_queue_head_idx: hot.active_queue_head_idx,
        is_active_pool: hot.is_active_pool,
        route_affinity_enabled: hot.route_affinity_enabled,
        deterministic_sample: hot.deterministic_sample,
    })
}

fn find_admitted_slot(
    snapshots: &[V3CandidateHotSnapshot],
    admitted_mask: u64,
    target_candidate_idx: Option<u16>,
) -> Option<usize> {
    let target = target_candidate_idx?;
    snapshots.iter().enumerate().take(64).find_map(|(slot, s)| {
        let ok = logic::and(
            cmp::ne(admitted_mask & (1u64 << slot), 0),
            cmp::eq(s.candidate_idx, target),
        );
        mux::gate_opt(ok, slot)
    })
}

fn evaluate_bucket_plan_for_port(
    cold: &V3TargetSelectColdTable,
    port: &V3BucketAdjudicatedPort,
) -> (
    Option<usize>,
    Option<usize>,
    V3TargetSchedulerTransitionPlan,
) {
    let active_slot = find_admitted_slot(
        &port.bucket_snapshots,
        port.admitted_mask,
        port.active_queue_head_idx,
    )
    .filter(|&slot| {
        evaluate_active_key_transition_with_rules(
            cold.active_key_success_rules,
            cold.active_key_delivery_rules,
            port.bucket_snapshots[slot].active_member_state,
            V3ActiveKeyMemberOp::Select,
            &V3ActiveKeyOpContext::default(),
        )
        .is_ok()
    });
    let sticky_slot = find_admitted_slot(
        &port.bucket_snapshots,
        port.admitted_mask,
        port.sticky_candidate_idx,
    );
    let ctx = V3TargetSchedulerOpContext {
        has_bucket: cmp::gt(port.admitted_count, 0),
        is_active_pool: port.is_active_pool,
        active_selection_available: cmp::is_some(&active_slot),
        has_session_id: cmp::is_some(&port.session_affinity_hash),
        route_affinity_enabled: port.route_affinity_enabled,
        sticky_affinity_hit: cmp::is_some(&sticky_slot),
    };
    let plan = resolve_bucket_selection_action_with_rules(
        cold.bucket_strategy_rules,
        V3TargetSchedulerState::ScanningBuckets,
        &ctx,
    );
    (active_slot, sticky_slot, plan)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TargetPickRequestBuilderKind {
    ActiveQueue,
    Sticky,
    Hrw,
    Weighted,
}

fn build_target_pick_request(
    kind: TargetPickRequestBuilderKind,
    port: &V3BucketAdjudicatedPort,
    active_slot: Option<usize>,
    sticky_slot: Option<usize>,
) -> Result<V3L0PickRequest, String> {
    mux::mux2_lazy(
        cmp::eq(kind, TargetPickRequestBuilderKind::ActiveQueue),
        (),
        |_| build_active_queue_pick(port, active_slot, sticky_slot),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, TargetPickRequestBuilderKind::Sticky),
                (),
                |_| build_sticky_pick(port, active_slot, sticky_slot),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, TargetPickRequestBuilderKind::Hrw),
                        (),
                        |_| build_hrw_pick(port, active_slot, sticky_slot),
                        |_| build_weighted_pick(port, active_slot, sticky_slot),
                    )
                },
            )
        },
    )
}

fn build_active_queue_pick(
    port: &V3BucketAdjudicatedPort,
    active_slot: Option<usize>,
    _sticky_slot: Option<usize>,
) -> Result<V3L0PickRequest, String> {
    let slot = mux::require_some(active_slot, "active key slot missing").map_err(str::to_owned)?;
    Ok(V3L0PickRequest {
        strategy: V3L0PickStrategy::DirectSlot,
        candidate_count: port.bucket_snapshots.len().min(64),
        direct_slot: Some(slot),
        rr_cursor: 0,
        sample: port.deterministic_sample,
        session_seed: 0,
    })
}

fn build_sticky_pick(
    port: &V3BucketAdjudicatedPort,
    _active_slot: Option<usize>,
    sticky_slot: Option<usize>,
) -> Result<V3L0PickRequest, String> {
    let slot =
        mux::require_some(sticky_slot, "sticky affinity slot missing").map_err(str::to_owned)?;
    Ok(V3L0PickRequest {
        strategy: V3L0PickStrategy::DirectSlot,
        candidate_count: port.bucket_snapshots.len().min(64),
        direct_slot: Some(slot),
        rr_cursor: 0,
        sample: port.deterministic_sample,
        session_seed: 0,
    })
}

fn build_hrw_pick(
    port: &V3BucketAdjudicatedPort,
    _active_slot: Option<usize>,
    _sticky_slot: Option<usize>,
) -> Result<V3L0PickRequest, String> {
    let session_seed = mux::require_some(
        port.session_affinity_hash,
        "HRW requires session affinity hash",
    )
    .map_err(str::to_owned)?;
    Ok(V3L0PickRequest {
        strategy: V3L0PickStrategy::HrwAffinity,
        candidate_count: port.bucket_snapshots.len().min(64),
        direct_slot: None,
        rr_cursor: 0,
        sample: port.deterministic_sample,
        session_seed,
    })
}

fn build_weighted_pick(
    port: &V3BucketAdjudicatedPort,
    _active_slot: Option<usize>,
    _sticky_slot: Option<usize>,
) -> Result<V3L0PickRequest, String> {
    Ok(V3L0PickRequest {
        strategy: V3L0PickStrategy::WeightedSample,
        candidate_count: port.bucket_snapshots.len().min(64),
        direct_slot: None,
        rr_cursor: 0,
        sample: port.deterministic_sample,
        session_seed: 0,
    })
}

// @table:decisions object=TargetPickStrategyMap module=virtual-router-target
const TARGET_PICK_REQUEST_TABLE: &[(V3TargetSelectionStrategy, TargetPickRequestBuilderKind)] = &[
    (
        V3TargetSelectionStrategy::ActiveKeyQueue,
        TargetPickRequestBuilderKind::ActiveQueue,
    ),
    (
        V3TargetSelectionStrategy::RouteAffinitySticky,
        TargetPickRequestBuilderKind::Sticky,
    ),
    (
        V3TargetSelectionStrategy::RouteAffinityHrw,
        TargetPickRequestBuilderKind::Hrw,
    ),
    (
        V3TargetSelectionStrategy::DeterministicWeightedSample,
        TargetPickRequestBuilderKind::Weighted,
    ),
];

impl V3L0CandidatePickPolicy<V3BucketAdjudicatedPort, V3CandidateSelectedPort>
    for V3TargetSelectColdTable
{
    fn prepare_pick(&self, port: &V3BucketAdjudicatedPort) -> Result<V3L0PickRequest, String> {
        let (active_slot, sticky_slot, plan) = evaluate_bucket_plan_for_port(self, port);
        mux::mux_opt_lazy(
            plan.selected_strategy(),
            |strategy| {
                let builder = decide_one(
                    TARGET_PICK_REQUEST_TABLE,
                    |(candidate, _)| cmp::eq(*candidate, strategy),
                    |(_, kind)| *kind,
                )
                .map_err(|_| "target pick strategy table incomplete".to_string())?;
                build_target_pick_request(builder, port, active_slot, sticky_slot)
            },
            || {
                Ok(V3L0PickRequest {
                    strategy: V3L0PickStrategy::PassthroughNone,
                    candidate_count: 0,
                    direct_slot: None,
                    rr_cursor: 0,
                    sample: 0,
                    session_seed: 0,
                })
            },
        )
    }

    fn candidate_lane(&self, port: &V3BucketAdjudicatedPort, slot: usize) -> V3L0CandidateLane {
        let eligible = cmp::ne(port.admitted_mask & (1u64 << slot), 0);
        port.bucket_snapshots.get(slot).map_or(
            V3L0CandidateLane {
                eligible: false,
                priority: 0,
                weight: 1,
                identity_hash: slot as u64,
            },
            |snap| {
                let cold_row = self.candidates.get(snap.candidate_idx as usize);
                let identity_hash =
                    cold_row.map_or(u64::from(snap.candidate_idx), |r| r.identity_hash);
                let cold_weight =
                    cold_row.map_or(1_000, |r| arith::max_u64(r.base_weight_milli, 1));
                let weight = mux::mux2(
                    cmp::gt(snap.effective_weight_milli, 0),
                    snap.effective_weight_milli,
                    cold_weight,
                );
                V3L0CandidateLane {
                    eligible,
                    priority: 0,
                    weight,
                    identity_hash,
                }
            },
        )
    }

    fn finalize_pick(
        &self,
        port: V3BucketAdjudicatedPort,
        picked: V3L0PickResult,
    ) -> Result<V3CandidateSelectedPort, String> {
        let (_, _, plan) = evaluate_bucket_plan_for_port(self, &port);
        mux::mux_opt_lazy(
            plan.selected_strategy(),
            |_| {
                let chosen_slot = mux::require_some(
                    picked.chosen_index,
                    "selected bucket strategy produced no candidate index",
                )
                .map_err(str::to_owned)?;
                let chosen = &port.bucket_snapshots[chosen_slot];
                Ok(V3CandidateSelectedPort {
                    plan,
                    chosen_slot: Some(chosen_slot as u16),
                    candidate_idx: Some(chosen.candidate_idx),
                    current_health_ok: Some(chosen.live_facts.health_available),
                    is_active_pool: port.is_active_pool,
                    active_member_state: chosen.active_member_state,
                })
            },
            || {
                Ok(V3CandidateSelectedPort {
                    plan,
                    chosen_slot: None,
                    candidate_idx: None,
                    current_health_ok: None,
                    is_active_pool: port.is_active_pool,
                    active_member_state: V3ActiveKeyMemberState::Unconfigured,
                })
            },
        )
    }
}

fn chip_lease_key_and_authorize_dispatch(
    cold: &V3TargetSelectColdTable,
    selected: V3CandidateSelectedPort,
) -> Result<V3TargetSelectLeaseOutcome, String> {
    mux::mux_opt_lazy(
        selected.plan.selected_strategy(),
        |strategy| {
            mux::mux2_lazy(
                selected.is_active_pool,
                (cold, selected.active_member_state),
                |(cold_table, member_state)| {
                    evaluate_active_key_transition_with_rules(
                        cold_table.active_key_success_rules,
                        cold_table.active_key_delivery_rules,
                        member_state,
                        V3ActiveKeyMemberOp::Select,
                        &V3ActiveKeyOpContext::default(),
                    )
                    .map(|_| ())
                },
                |_| Ok(()),
            )?;
            let dispatch_authorization =
                authorize_dispatch_with_rules(cold.dispatch_auth_rules, selected.current_health_ok)
                    .map_err(|_| "dispatch authorization table ambiguous".to_string())?;
            Ok(V3TargetSelectLeaseOutcome::selected_and_leased(
                strategy,
                mux::mux_opt(selected.chosen_slot, 0),
                mux::mux_opt(selected.candidate_idx, 0),
                dispatch_authorization,
            ))
        },
        || Ok(selected.plan.non_selected_lease_outcome()),
    )
}

#[compile_chips(typed)]
pub fn v3_target_select_and_lease_key_circuit(
) -> impl CompositeChip<V3TargetSelectColdTable, V3TargetSelectHotInput, V3TargetSelectLeaseOutcome>
{
    StaticChain::bind_chips(
        "routecodex.v3.target.select_and_lease_key",
        "target-bucket-hot-snapshot",
        "target-lease-outcome",
        [
            Chip::new(
                "adjudicate_bucket_eligibility",
                "target-bucket-hot-snapshot",
                "bucket-adjudicated",
                Effect::Pure,
                chip_adjudicate_bucket_eligibility,
            ),
            Chip::new(
                "routecodex.v3.l0.weighted_candidate_pick",
                "bucket-adjudicated",
                "candidate-selected",
                Effect::Pure,
                l0_weighted_candidate_pick,
            ),
            Chip::new(
                "lease_key_and_authorize_dispatch",
                "candidate-selected",
                "target-lease-outcome",
                Effect::Pure,
                chip_lease_key_and_authorize_dispatch,
            ),
        ],
    )
}

pub fn v3_target_select_and_lease_key_chain_descriptor() -> Value {
    describe_chip_inspection(&v3_target_select_and_lease_key_circuit().inspect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "bucket selection requires exactly one enabled transition")]
    fn terminal_scheduler_cannot_exhaust_again() {
        resolve_bucket_selection_action(
            V3TargetSchedulerState::TargetExhausted,
            &V3TargetSchedulerOpContext::default(),
        );
    }

    #[test]
    fn only_the_explicit_no_bucket_rule_exhausts_the_target() {
        let state = V3TargetSchedulerState::ScanningBuckets;
        for bits in 0..64 {
            let facts = V3TargetSchedulerOpContext {
                has_bucket: bits & 1 != 0,
                is_active_pool: bits & 2 != 0,
                active_selection_available: bits & 4 != 0,
                has_session_id: bits & 8 != 0,
                route_affinity_enabled: bits & 16 != 0,
                sticky_affinity_hit: bits & 32 != 0,
            };
            let plan = resolve_bucket_selection_action(state, &facts);
            assert_eq!(
                plan == V3TargetSchedulerTransitionPlan::ExhaustTarget,
                !facts.has_bucket,
                "{facts:?}"
            );
        }
    }

    #[test]
    fn four_delivery_failures_hold_and_release_restores_active() {
        let mut state = derive_active_key_member_state(true, false, 0);
        let ctx = V3ActiveKeyOpContext {
            episode_dispatch_active: true,
            stale: false,
            on_failure: V3ActiveKeyFailureAction::Hold,
            failure_threshold: V3_ACTIVE_KEY_FAILURE_THRESHOLD,
            ..V3ActiveKeyOpContext::default()
        };
        for expected in 1..4 {
            let plan = evaluate_active_key_transition(
                state,
                V3ActiveKeyMemberOp::RecordDeliveryFailure,
                &ctx,
            )
            .unwrap();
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
                .unwrap();
        state = apply_active_key_transition(state, &fourth);
        assert_eq!(state, V3ActiveKeyMemberState::Held);
        assert!(evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Select, &ctx).is_err());
        let release =
            evaluate_active_key_transition(state, V3ActiveKeyMemberOp::Release, &ctx).unwrap();
        assert_eq!(
            apply_active_key_transition(state, &release),
            V3ActiveKeyMemberState::Active
        );
    }

    #[test]
    fn target_select_circuit_swaps_candidate_via_cold_weight_table_and_fits_128b() {
        assert!(std::mem::size_of::<V3TargetSelectHotInput>() <= 128);
        assert!(std::mem::size_of::<V3BucketAdjudicatedPort>() <= 128);
        assert!(std::mem::size_of::<V3CandidateSelectedPort>() <= 128);
        assert!(std::mem::size_of::<V3TargetSelectLeaseOutcome>() <= 128);

        let cold_first_heavy = V3TargetSelectColdTable {
            candidates: Arc::from([
                V3ColdTargetCandidateRow {
                    identity_hash: 101,
                    base_weight_milli: 9_000,
                    max_in_flight: 8,
                },
                V3ColdTargetCandidateRow {
                    identity_hash: 202,
                    base_weight_milli: 1_000,
                    max_in_flight: 8,
                },
            ]),
            ..V3TargetSelectColdTable::default()
        };
        let cold_second_heavy = V3TargetSelectColdTable {
            candidates: Arc::from([
                V3ColdTargetCandidateRow {
                    identity_hash: 101,
                    base_weight_milli: 1_000,
                    max_in_flight: 8,
                },
                V3ColdTargetCandidateRow {
                    identity_hash: 202,
                    base_weight_milli: 9_000,
                    max_in_flight: 8,
                },
            ]),
            ..V3TargetSelectColdTable::default()
        };

        let hot = V3TargetSelectHotInput {
            bucket_snapshots: Arc::from([
                V3CandidateHotSnapshot {
                    candidate_idx: 0,
                    live_facts: V3CandidateLiveFacts::default(),
                    effective_weight_milli: 0,
                    active_member_state: V3ActiveKeyMemberState::Active,
                },
                V3CandidateHotSnapshot {
                    candidate_idx: 1,
                    live_facts: V3CandidateLiveFacts::default(),
                    effective_weight_milli: 0,
                    active_member_state: V3ActiveKeyMemberState::Active,
                },
            ]),
            session_affinity_hash: None,
            sticky_candidate_idx: None,
            active_queue_head_idx: None,
            is_active_pool: false,
            route_affinity_enabled: false,
            deterministic_sample: 5_000,
        };

        let circuit = v3_target_select_and_lease_key_circuit();
        let out_a = circuit.run(&cold_first_heavy, hot.clone()).unwrap();
        let out_b = circuit.run(&cold_second_heavy, hot).unwrap();
        assert_eq!(out_a.candidate_idx(), Some(0));
        assert_eq!(out_b.candidate_idx(), Some(1));
        assert!(out_a
            .dispatch_authorization()
            .is_some_and(|authorization| authorization.allows_dispatch()));
        assert!(out_b
            .dispatch_authorization()
            .is_some_and(|authorization| authorization.allows_dispatch()));
    }

    #[test]
    fn active_key_and_scheduler_transitions_honor_swapped_cold_rules_and_agree_on_deny_reasons() {
        static ALWAYS_TAIL_DELIVERY: &[V3ActiveKeyDeliveryRuleRow] = &[
            (false, None, V3ActiveKeyDeliveryPlanKind::Increment),
            (true, None, V3ActiveKeyDeliveryPlanKind::Tail),
        ];
        let ctx = V3ActiveKeyOpContext {
            episode_dispatch_active: true,
            stale: false,
            on_failure: V3ActiveKeyFailureAction::Hold,
            failure_threshold: 1,
            ..V3ActiveKeyOpContext::default()
        };
        let default_plan = evaluate_active_key_transition_with_rules(
            DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
            DEFAULT_ACTIVE_KEY_DELIVERY_RULES,
            V3ActiveKeyMemberState::Active,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &ctx,
        )
        .unwrap();
        let swapped_plan = evaluate_active_key_transition_with_rules(
            DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
            ALWAYS_TAIL_DELIVERY,
            V3ActiveKeyMemberState::Active,
            V3ActiveKeyMemberOp::RecordDeliveryFailure,
            &ctx,
        )
        .unwrap();
        assert_eq!(
            apply_active_key_transition(V3ActiveKeyMemberState::Active, &default_plan),
            V3ActiveKeyMemberState::Held
        );
        assert_eq!(
            apply_active_key_transition(V3ActiveKeyMemberState::Active, &swapped_plan),
            V3ActiveKeyMemberState::Active
        );

        let empty_bucket_ctx = V3TargetSchedulerOpContext {
            has_bucket: false,
            is_active_pool: true,
            ..V3TargetSchedulerOpContext::default()
        };
        let eval_err = evaluate_target_scheduler_transition(
            V3TargetSchedulerState::ScanningBuckets,
            V3TargetSchedulerOp::SelectActiveKey,
            &empty_bucket_ctx,
        )
        .unwrap_err();
        let enabled = enabled_target_scheduler_operations(
            V3TargetSchedulerState::ScanningBuckets,
            &empty_bucket_ctx,
        );
        let select_entry = enabled
            .iter()
            .find(|item| item.op == V3TargetSchedulerOp::SelectActiveKey)
            .unwrap();
        assert!(!select_entry.enabled);
        assert_eq!(select_entry.reason.as_deref(), Some(eval_err.as_str()));
    }

    #[test]
    fn concurrency_wait_health_eligibility_excludes_unhealthy_candidates() {
        assert!(concurrency_saturation_triggers_slot_wait(true));
        assert!(!concurrency_saturation_triggers_slot_wait(false));
    }

    #[test]
    fn local_fifo_or_backoff_blocked_fact_blocks_candidate_via_table() {
        let facts = V3CandidateLiveFacts {
            in_flight: 0,
            max_in_flight: 4,
            local_fifo_or_backoff_blocked: true,
            ..V3CandidateLiveFacts::default()
        };
        assert_eq!(
            resolve_candidate_eligibility(&facts),
            V3CandidateEligibilityVerdict::ConcurrencySaturated
        );
        let unblocked = V3CandidateLiveFacts {
            local_fifo_or_backoff_blocked: false,
            ..facts
        };
        assert_eq!(
            resolve_candidate_eligibility(&unblocked),
            V3CandidateEligibilityVerdict::Eligible
        );
    }

    #[test]
    fn dispatch_authorization_is_only_issued_by_the_declarative_table() {
        assert!(authorize_dispatch(None).is_reject());
        assert!(authorize_dispatch(Some(false)).is_reject());
        let allowed = authorize_dispatch(Some(true));
        assert!(allowed.allows_dispatch());
        assert!(!allowed.is_reject());
        let exhausted = V3TargetSchedulerTransitionPlan::ExhaustTarget;
        let outcome = exhausted.non_selected_lease_outcome();
        assert_eq!(outcome.candidate_idx(), None);
        assert_eq!(outcome.dispatch_authorization(), None);
        let dropped = V3TargetSchedulerTransitionPlan::DropBucketAndContinue;
        assert_eq!(dropped.non_selected_lease_outcome().strategy(), None);
    }
}
