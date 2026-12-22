//! AppSDK Gateway Chip Candidate: `routecodex.v3.target.select_and_lease_key`.
//!
//! Replaces `TARGET_SCHEDULER_FSM` and `ACTIVE_KEY_FSM` with an `Effect::Pure`
//! 3-chip `CompositeChip` driven strictly by read-only `&V3TargetSelectColdTable`
//! (`appsdk-table-engine`) and `<= 128` byte zero-copy hot ports.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::{
    decide_one, ordered, DecisionError, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};
use routecodex_v3_config::V3ActiveKeyFailureAction;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

// --- Active-Key Member Lifecycle (Cold-Table Driven) -------------------------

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

pub type V3ActiveKeySuccessRuleRow = (bool, Option<bool>, V3ActiveKeyTransitionPlan);
pub type V3ActiveKeyDeliveryRuleRow = (
    bool,
    Option<V3ActiveKeyFailureAction>,
    fn(u32) -> V3ActiveKeyTransitionPlan,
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
    (false, None, plan_active_increment),
    (true, Some(V3ActiveKeyFailureAction::Hold), plan_active_hold),
    (true, Some(V3ActiveKeyFailureAction::Tail), plan_active_tail),
];

#[derive(Clone, Copy)]
struct ActiveKeyEvalCtx {
    op_ctx: V3ActiveKeyOpContext,
    success_rules: &'static [V3ActiveKeySuccessRuleRow],
    delivery_rules: &'static [V3ActiveKeyDeliveryRuleRow],
}

const ACTIVE_KEY_MEMBER_TABLE: TableFsmSpec<
    V3ActiveKeyMemberState,
    V3ActiveKeyMemberOp,
    ActiveKeyEvalCtx,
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
            guard: |s, eval| {
                let c = &eval.op_ctx;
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
            plan: |_, eval| {
                let c = &eval.op_ctx;
                let current = c
                    .binding_revision
                    .is_some_and(|r| r <= c.selection_revision);
                decide_one(
                    eval.success_rules,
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
            guard: |s, eval| {
                let c = &eval.op_ctx;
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
            plan: |s, eval| {
                let c = &eval.op_ctx;
                let next_failures = s.consecutive_failures().saturating_add(1);
                decide_one(
                    eval.delivery_rules,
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
    ACTIVE_KEY_MEMBER_TABLE.enabled_operations(state, &eval)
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
    ACTIVE_KEY_MEMBER_TABLE.evaluate(state, op, &eval)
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
    ACTIVE_KEY_MEMBER_TABLE.apply(state, plan)
}

// --- Target Bucket Strategy, Eligibility, Cooldown Revival & Dispatch --------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3TargetSchedulerState {
    #[default]
    ScanningBuckets,
    Selected {
        strategy: V3TargetSelectionStrategy,
    },
    TargetExhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3TargetSelectionStrategy {
    ActiveKeyQueue,
    RouteAffinitySticky,
    RouteAffinityHrw,
    DeterministicWeightedSample,
}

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
pub enum V3TargetSchedulerTransitionPlan {
    SelectCandidate { strategy: V3TargetSelectionStrategy },
    DropBucketAndContinue,
    ExhaustTarget,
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
    let affinity_ok = !ctx.is_active_pool && ctx.has_session_id && ctx.route_affinity_enabled;
    row.has_bucket == ctx.has_bucket
        && row.is_active_pool.is_none_or(|v| v == ctx.is_active_pool)
        && row
            .active_available
            .is_none_or(|v| v == ctx.active_selection_available)
        && row.affinity_eligible.is_none_or(|v| v == affinity_ok)
        && row.sticky_hit.is_none_or(|v| v == ctx.sticky_affinity_hit)
}

pub fn resolve_bucket_selection_action_with_rules(
    rules: &[V3BucketStrategyRuleRow],
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    let scanning = matches!(state, V3TargetSchedulerState::ScanningBuckets);
    decide_one(
        rules,
        |row| scanning && bucket_row_matches(row, ctx),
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
    if !matches!(state, V3TargetSchedulerState::ScanningBuckets) {
        return Err("scheduler already reached terminal state");
    }
    if bucket_row_matches(row, ctx) {
        Ok(row.plan)
    } else {
        Err(row.deny_reason)
    }
}

pub fn enabled_target_scheduler_operations_with_rules(
    rules: &[V3BucketStrategyRuleRow],
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> Vec<V3TargetSchedulerEnabledOp> {
    rules
        .iter()
        .map(|row| match evaluate_bucket_strategy_row(state, row, ctx) {
            Ok(_) => TableFsmEnabledOp {
                op: row.op,
                enabled: true,
                reason: None,
            },
            Err(reason) => TableFsmEnabledOp {
                op: row.op,
                enabled: false,
                reason: Some(reason.to_string()),
            },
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
    let row =
        ordered(rules, |r| r.op == op).ok_or_else(|| "unknown scheduler operation".to_string())?;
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
    match *plan {
        V3TargetSchedulerTransitionPlan::SelectCandidate { strategy } => {
            V3TargetSchedulerState::Selected { strategy }
        }
        V3TargetSchedulerTransitionPlan::DropBucketAndContinue => {
            V3TargetSchedulerState::ScanningBuckets
        }
        V3TargetSchedulerTransitionPlan::ExhaustTarget => V3TargetSchedulerState::TargetExhausted,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3ScopedFactState {
    #[default]
    NotApplicable,
    Allowed,
    Blocked,
    Unknown,
}

impl V3ScopedFactState {
    pub const fn is_blocked(self) -> bool {
        matches!(self, Self::Blocked | Self::Unknown)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3HealthBlockKind {
    #[default]
    None,
    RevivableAutoCooldown {
        until_ms: u64,
    },
    HardBlocked,
}

pub const DEFAULT_AUTOMATIC_COOLDOWN_SCOPES: &[&str] = &[
    "provider_key_health_cooldown",
    "provider_cooldown_probe_pending",
];

pub type V3HealthBlockRuleRow = (
    bool,
    (Option<bool>, Option<bool>),
    fn(u64) -> V3HealthBlockKind,
);

const HARD_HEALTH_BLOCK: fn(u64) -> V3HealthBlockKind = |_| V3HealthBlockKind::HardBlocked;
const CLEAR_HEALTH_BLOCK: fn(u64) -> V3HealthBlockKind = |_| V3HealthBlockKind::None;
const AUTO_HEALTH_BLOCK: fn(u64) -> V3HealthBlockKind =
    |until_ms| V3HealthBlockKind::RevivableAutoCooldown { until_ms };

// @table:decisions object=HealthBlock module=virtual-router-target
pub const DEFAULT_HEALTH_BLOCK_RULES: &[V3HealthBlockRuleRow] = &[
    (true, (None, None), HARD_HEALTH_BLOCK),
    (false, (Some(true), None), CLEAR_HEALTH_BLOCK),
    (false, (Some(false), Some(true)), AUTO_HEALTH_BLOCK),
    (false, (Some(false), Some(false)), HARD_HEALTH_BLOCK),
];

pub fn resolve_health_block_with_rules(
    automatic_cooldown_scopes: &[&str],
    health_block_rules: &[V3HealthBlockRuleRow],
    available: bool,
    manual: bool,
    scopes: &[String],
    deadline: Option<u64>,
) -> V3HealthBlockKind {
    let automatic = !scopes.is_empty()
        && scopes
            .iter()
            .all(|scope| ordered(automatic_cooldown_scopes, |name| *name == scope).is_some());
    decide_one(
        health_block_rules,
        |(held, (ready, auto_only), _)| {
            *held == manual
                && ready.is_none_or(|r| r == available)
                && auto_only.is_none_or(|a| a == automatic)
        },
        |row| (row.2)(deadline.unwrap_or(0)),
    )
    .expect("one health block classification")
}

pub(super) fn resolve_health_block(
    available: bool,
    manual: bool,
    scopes: &[String],
    deadline: Option<u64>,
) -> V3HealthBlockKind {
    resolve_health_block_with_rules(
        DEFAULT_AUTOMATIC_COOLDOWN_SCOPES,
        DEFAULT_HEALTH_BLOCK_RULES,
        available,
        manual,
        scopes,
        deadline,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CandidateEligibilityVerdict {
    Eligible,
    ProviderDisabled,
    ProtocolCapabilityIncompatible,
    ProviderExcludedForRequest,
    ExcludedAttemptOrKey,
    SessionBlockedUntilCompact,
    TurnLimitExceeded,
    AccountRotationNotCurrent,
    ActivePoolUnselectable,
    AvailabilityInactive,
    ConcurrencySaturated,
    HealthBlocked,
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
    pub health_block_kind: V3HealthBlockKind,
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
            health_block_kind: V3HealthBlockKind::None,
        }
    }
}

pub type V3CandidateEligibilityRuleRow = (
    &'static str,
    fn(&V3CandidateLiveFacts) -> bool,
    V3CandidateEligibilityVerdict,
);

use V3CandidateEligibilityVerdict as Verdict;

// @table:decisions object=TargetCandidate module=virtual-router-target
pub const DEFAULT_CANDIDATE_ELIGIBILITY_RULES: &[V3CandidateEligibilityRuleRow] = &[
    (
        "provider_or_interface_disabled",
        |f| !f.provider_enabled || !f.interface_enabled,
        Verdict::ProviderDisabled,
    ),
    (
        "protocol_capability_incompatible",
        |f| !f.supports_request_protocol_constraint,
        Verdict::ProtocolCapabilityIncompatible,
    ),
    (
        "request_provider_excluded",
        |f| f.request_provider_exclusion.is_blocked(),
        Verdict::ProviderExcludedForRequest,
    ),
    (
        "undispatched_identity_or_episode_excluded",
        |f| f.undispatched_identity_or_episode.is_blocked(),
        Verdict::ExcludedAttemptOrKey,
    ),
    (
        "session_blocked_until_compact",
        |f| f.session_compact_gate.is_blocked(),
        Verdict::SessionBlockedUntilCompact,
    ),
    (
        "estimated_turn_limit_exceeded",
        |f| !f.within_estimated_turn_limit,
        Verdict::TurnLimitExceeded,
    ),
    (
        "account_rotation_not_current",
        |f| !f.account_rotation_current,
        Verdict::AccountRotationNotCurrent,
    ),
    (
        "active_pool_unselectable",
        |f| !f.active_pool_selectable,
        Verdict::ActivePoolUnselectable,
    ),
    (
        "availability_window_inactive",
        |f| !f.within_availability_window,
        Verdict::AvailabilityInactive,
    ),
    (
        "hard_health_blocked",
        |f| {
            !f.health_available
                && !matches!(
                    f.health_block_kind,
                    V3HealthBlockKind::RevivableAutoCooldown { .. }
                )
        },
        Verdict::HealthBlocked,
    ),
    (
        "local_fifo_or_backoff_blocked",
        |f| f.local_fifo_or_backoff_blocked,
        Verdict::ConcurrencySaturated,
    ),
    (
        "concurrency_saturated",
        |f| f.max_in_flight > 0 && f.in_flight >= f.max_in_flight as usize,
        Verdict::ConcurrencySaturated,
    ),
    (
        "health_blocked",
        |f| !f.health_available,
        Verdict::HealthBlocked,
    ),
    ("eligible", |_| true, Verdict::Eligible),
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
    ordered(rules, |(_, matches, _)| matches(facts))
        .expect("candidate eligibility requires a terminal row")
        .2
}

pub fn resolve_candidate_eligibility(
    facts: &V3CandidateLiveFacts,
) -> V3CandidateEligibilityVerdict {
    resolve_candidate_eligibility_with_rules(DEFAULT_CANDIDATE_ELIGIBILITY_RULES, facts)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RevivalPermission {
    pub allow: bool,
    pub mark_revival: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3DispatchAuthorization {
    Reject,
    Dispatch,
    AcquireTrial,
}

type DispatchFacts = (bool, Option<bool>, bool);
pub type V3DispatchAuthRuleRow = (fn(DispatchFacts) -> bool, V3DispatchAuthorization);

// @table:decisions object=TargetDispatch module=virtual-router-target
pub const DEFAULT_DISPATCH_AUTH_RULES: &[V3DispatchAuthRuleRow] = &[
    (
        |(_, health, _)| health.is_none(),
        V3DispatchAuthorization::Reject,
    ),
    (
        |facts| matches!(facts, (true, Some(_), true)),
        V3DispatchAuthorization::Reject,
    ),
    (
        |facts| matches!(facts, (false, Some(false), _)),
        V3DispatchAuthorization::Reject,
    ),
    (
        |facts| matches!(facts, (true, Some(false), false)),
        V3DispatchAuthorization::Dispatch,
    ),
    (
        |facts| matches!(facts, (false, Some(true), _) | (true, Some(true), false)),
        V3DispatchAuthorization::AcquireTrial,
    ),
];

pub fn authorize_dispatch_with_rules(
    rules: &[V3DispatchAuthRuleRow],
    selected_via_revival: bool,
    current_health: Option<bool>,
    normal_alternative: bool,
) -> Result<V3DispatchAuthorization, DecisionError> {
    decide_one(
        rules,
        |(matches, _)| matches((selected_via_revival, current_health, normal_alternative)),
        |row| row.1,
    )
}

pub fn authorize_dispatch(
    selected_via_revival: bool,
    current_health: Option<bool>,
    normal_alternative: bool,
) -> V3DispatchAuthorization {
    authorize_dispatch_with_rules(
        DEFAULT_DISPATCH_AUTH_RULES,
        selected_via_revival,
        current_health,
        normal_alternative,
    )
    .expect("one dispatch authorization per observed occurrence")
}

pub type V3RevivalPermissionRuleRow = (bool, (Option<bool>, Option<bool>), V3RevivalPermission);

const REVIVAL_UNMARKED: V3RevivalPermission = V3RevivalPermission {
    allow: true,
    mark_revival: false,
};
const REVIVAL_SKIP: V3RevivalPermission = V3RevivalPermission {
    allow: false,
    mark_revival: false,
};
const REVIVAL_REVIVE: V3RevivalPermission = V3RevivalPermission {
    allow: true,
    mark_revival: true,
};

// @table:decisions object=CooldownSelection module=virtual-router-target
pub const DEFAULT_REVIVAL_PERMISSION_RULES: &[V3RevivalPermissionRuleRow] = &[
    (true, (None, None), REVIVAL_UNMARKED),
    (false, (Some(true), None), REVIVAL_SKIP),
    (false, (Some(false), Some(true)), REVIVAL_UNMARKED),
    (false, (Some(false), Some(false)), REVIVAL_REVIVE),
];

pub fn revival_permission_with_rules(
    rules: &[V3RevivalPermissionRuleRow],
    admitted_count: usize,
    has_normal: bool,
    manual_entry: bool,
) -> Result<V3RevivalPermission, DecisionError> {
    decide_one(
        rules,
        |(single, (normal, manual), _)| {
            *single == (admitted_count == 1)
                && normal.is_none_or(|value| value == has_normal)
                && manual.is_none_or(|value| value == manual_entry)
        },
        |row| row.2,
    )
}

pub(super) fn revival_permission(
    admitted_count: usize,
    has_normal: bool,
    manual_entry: bool,
) -> V3RevivalPermission {
    revival_permission_with_rules(
        DEFAULT_REVIVAL_PERMISSION_RULES,
        admitted_count,
        has_normal,
        manual_entry,
    )
    .expect("one cooldown selection permission")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CooldownRevivalDecision {
    AdmittedNormal,
    AdmittedCooldownRevival { cooldown_until_ms: u64 },
    Rejected(V3CandidateEligibilityVerdict),
}

type RevivalFacts = (V3CandidateEligibilityVerdict, V3HealthBlockKind, bool);

#[derive(Debug, Clone, Copy)]
pub struct V3RevivalDecisionRuleRow {
    pub matches: fn(RevivalFacts) -> bool,
    pub plan: fn(RevivalFacts) -> V3CooldownRevivalDecision,
}

fn reject_revival((verdict, _, _): RevivalFacts) -> V3CooldownRevivalDecision {
    V3CooldownRevivalDecision::Rejected(verdict)
}

fn admit_revival((_, kind, _): RevivalFacts) -> V3CooldownRevivalDecision {
    let V3HealthBlockKind::RevivableAutoCooldown { until_ms } = kind else {
        unreachable!("the revival rule requires an automatic cooldown")
    };
    V3CooldownRevivalDecision::AdmittedCooldownRevival {
        cooldown_until_ms: until_ms,
    }
}

// @table:decisions object=CooldownRevival module=virtual-router-target
pub const DEFAULT_REVIVAL_DECISION_RULES: &[V3RevivalDecisionRuleRow] = &[
    V3RevivalDecisionRuleRow {
        matches: |facts| facts.0 == Verdict::Eligible,
        plan: |_| V3CooldownRevivalDecision::AdmittedNormal,
    },
    V3RevivalDecisionRuleRow {
        matches: |facts| {
            matches!(
                facts,
                (
                    Verdict::HealthBlocked,
                    V3HealthBlockKind::RevivableAutoCooldown { .. },
                    true
                )
            )
        },
        plan: admit_revival,
    },
    V3RevivalDecisionRuleRow {
        matches: |facts| {
            matches!(
                facts,
                (
                    Verdict::HealthBlocked,
                    V3HealthBlockKind::RevivableAutoCooldown { .. },
                    false
                )
            )
        },
        plan: reject_revival,
    },
    V3RevivalDecisionRuleRow {
        matches: |facts| {
            matches!(
                facts,
                (
                    Verdict::HealthBlocked,
                    V3HealthBlockKind::HardBlocked | V3HealthBlockKind::None,
                    _
                )
            )
        },
        plan: reject_revival,
    },
    V3RevivalDecisionRuleRow {
        matches: |facts| !matches!(facts.0, Verdict::Eligible | Verdict::HealthBlocked),
        plan: reject_revival,
    },
];

pub fn decide_revival_with_rules(
    rules: &[V3RevivalDecisionRuleRow],
    facts: RevivalFacts,
) -> Result<V3CooldownRevivalDecision, DecisionError> {
    decide_one(rules, |row| (row.matches)(facts), |row| (row.plan)(facts))
}

pub fn resolve_cooldown_revival_decision(
    base_verdict: V3CandidateEligibilityVerdict,
    health_block_kind: V3HealthBlockKind,
    allow_auto_cooldown_revival: bool,
) -> V3CooldownRevivalDecision {
    decide_revival_with_rules(
        DEFAULT_REVIVAL_DECISION_RULES,
        (base_verdict, health_block_kind, allow_auto_cooldown_revival),
    )
    .expect("each candidate must match exactly one static cooldown revival rule")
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
    pub automatic_cooldown_scopes: &'static [&'static str],
    pub health_block_rules: &'static [V3HealthBlockRuleRow],
    pub eligibility_rules: &'static [V3CandidateEligibilityRuleRow],
    pub revival_permission_rules: &'static [V3RevivalPermissionRuleRow],
    pub revival_decision_rules: &'static [V3RevivalDecisionRuleRow],
    pub bucket_strategy_rules: &'static [V3BucketStrategyRuleRow],
    pub dispatch_auth_rules: &'static [V3DispatchAuthRuleRow],
    pub candidates: Arc<[V3ColdTargetCandidateRow]>,
}

impl Default for V3TargetSelectColdTable {
    fn default() -> Self {
        Self {
            active_key_success_rules: DEFAULT_ACTIVE_KEY_SUCCESS_RULES,
            active_key_delivery_rules: DEFAULT_ACTIVE_KEY_DELIVERY_RULES,
            automatic_cooldown_scopes: DEFAULT_AUTOMATIC_COOLDOWN_SCOPES,
            health_block_rules: DEFAULT_HEALTH_BLOCK_RULES,
            eligibility_rules: DEFAULT_CANDIDATE_ELIGIBILITY_RULES,
            revival_permission_rules: DEFAULT_REVIVAL_PERMISSION_RULES,
            revival_decision_rules: DEFAULT_REVIVAL_DECISION_RULES,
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
    pub manual_entry: bool,
    pub admitted_pool_count: u16,
    pub has_normal_in_pool: bool,
    pub deterministic_sample: u64,
    pub now_ms: u64,
}

#[derive(Debug, Clone)]
pub struct V3BucketAdjudicatedPort {
    pub bucket_snapshots: Arc<[V3CandidateHotSnapshot]>,
    pub admitted_mask: u64,
    pub revival_mask: u64,
    pub admitted_count: u16,
    pub has_normal_alternative: bool,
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
    pub via_revival: bool,
    pub current_health_ok: Option<bool>,
    pub has_normal_alternative: bool,
    pub is_active_pool: bool,
    pub active_member_state: V3ActiveKeyMemberState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3TargetSelectLeaseOutcome {
    SelectedAndLeased {
        strategy: V3TargetSelectionStrategy,
        chosen_slot: u16,
        candidate_idx: u16,
        selected_via_revival: bool,
        dispatch_authorization: V3DispatchAuthorization,
    },
    DropActiveBucket,
    Exhausted,
}

const _: () = assert!(std::mem::size_of::<V3TargetSelectHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3BucketAdjudicatedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3CandidateSelectedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3TargetSelectLeaseOutcome>() <= 128);

fn fnv1a_pair(seed: u64, identity_hash: u64) -> u64 {
    let mut h = 0xcbf29ce484222325u64 ^ seed;
    for b in identity_hash.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn chip_adjudicate_bucket_eligibility(
    cold: &V3TargetSelectColdTable,
    hot: V3TargetSelectHotInput,
) -> Result<V3BucketAdjudicatedPort, String> {
    let permission = revival_permission_with_rules(
        cold.revival_permission_rules,
        usize::from(hot.admitted_pool_count),
        hot.has_normal_in_pool,
        hot.manual_entry,
    )
    .map_err(|_| "revival permission table ambiguous or incomplete".to_string())?;

    let mut admitted_mask = 0u64;
    let mut revival_mask = 0u64;
    let mut admitted_count = 0u16;
    let mut has_normal_alternative = hot.has_normal_in_pool;

    for (slot, snap) in hot.bucket_snapshots.iter().enumerate().take(64) {
        let mut facts = snap.live_facts;
        if let Some(cold_cand) = cold.candidates.get(snap.candidate_idx as usize) {
            if facts.max_in_flight == 0 && cold_cand.max_in_flight > 0 {
                facts.max_in_flight = cold_cand.max_in_flight;
            }
        }
        let base_verdict = resolve_candidate_eligibility_with_rules(cold.eligibility_rules, &facts);
        let revival = decide_revival_with_rules(
            cold.revival_decision_rules,
            (base_verdict, facts.health_block_kind, permission.allow),
        )
        .map_err(|_| "revival decision table ambiguous or incomplete".to_string())?;
        match revival {
            V3CooldownRevivalDecision::AdmittedNormal => {
                admitted_mask |= 1u64 << slot;
                admitted_count = admitted_count.saturating_add(1);
                has_normal_alternative = true;
            }
            V3CooldownRevivalDecision::AdmittedCooldownRevival { cooldown_until_ms } => {
                if hot.now_ms >= cooldown_until_ms || permission.allow {
                    admitted_mask |= 1u64 << slot;
                    admitted_count = admitted_count.saturating_add(1);
                    if permission.mark_revival {
                        revival_mask |= 1u64 << slot;
                    }
                }
            }
            V3CooldownRevivalDecision::Rejected(_) => {}
        }
    }

    Ok(V3BucketAdjudicatedPort {
        bucket_snapshots: hot.bucket_snapshots,
        admitted_mask,
        revival_mask,
        admitted_count,
        has_normal_alternative,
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
        ((admitted_mask & (1u64 << slot)) != 0 && s.candidate_idx == target).then_some(slot)
    })
}

fn chip_select_bucket_strategy_and_candidate(
    cold: &V3TargetSelectColdTable,
    port: V3BucketAdjudicatedPort,
) -> Result<V3CandidateSelectedPort, String> {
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
        has_bucket: port.admitted_count > 0,
        is_active_pool: port.is_active_pool,
        active_selection_available: active_slot.is_some(),
        has_session_id: port.session_affinity_hash.is_some(),
        route_affinity_enabled: port.route_affinity_enabled,
        sticky_affinity_hit: sticky_slot.is_some(),
    };
    let plan = resolve_bucket_selection_action_with_rules(
        cold.bucket_strategy_rules,
        V3TargetSchedulerState::ScanningBuckets,
        &ctx,
    );

    let V3TargetSchedulerTransitionPlan::SelectCandidate { strategy } = plan else {
        return Ok(V3CandidateSelectedPort {
            plan,
            chosen_slot: None,
            candidate_idx: None,
            via_revival: false,
            current_health_ok: None,
            has_normal_alternative: port.has_normal_alternative,
            is_active_pool: port.is_active_pool,
            active_member_state: V3ActiveKeyMemberState::Unconfigured,
        });
    };

    let chosen_slot = match strategy {
        V3TargetSelectionStrategy::ActiveKeyQueue => {
            active_slot.ok_or_else(|| "active key slot missing".to_string())?
        }
        V3TargetSelectionStrategy::RouteAffinitySticky => {
            sticky_slot.ok_or_else(|| "sticky affinity slot missing".to_string())?
        }
        V3TargetSelectionStrategy::RouteAffinityHrw => {
            let session_hash = port
                .session_affinity_hash
                .ok_or_else(|| "HRW requires session affinity hash".to_string())?;
            let mut best_slot = 0usize;
            let mut best_score = 0u128;
            let mut found = false;
            for (slot, snap) in port.bucket_snapshots.iter().enumerate().take(64) {
                if (port.admitted_mask & (1u64 << slot)) == 0 {
                    continue;
                }
                let cold_row = cold.candidates.get(snap.candidate_idx as usize);
                let id_hash = cold_row.map_or(snap.candidate_idx as u64, |r| r.identity_hash);
                let weight = if snap.effective_weight_milli > 0 {
                    snap.effective_weight_milli
                } else {
                    cold_row.map_or(1_000, |r| r.base_weight_milli.max(1))
                };
                let score = (fnv1a_pair(session_hash, id_hash) as u128)
                    .saturating_mul(u128::from(weight.max(1)));
                if !found || score > best_score {
                    found = true;
                    best_score = score;
                    best_slot = slot;
                }
            }
            best_slot
        }
        V3TargetSelectionStrategy::DeterministicWeightedSample => {
            let mut total_weight = 0u64;
            for (slot, snap) in port.bucket_snapshots.iter().enumerate().take(64) {
                if (port.admitted_mask & (1u64 << slot)) == 0 {
                    continue;
                }
                let cold_w = cold
                    .candidates
                    .get(snap.candidate_idx as usize)
                    .map_or(1_000, |r| r.base_weight_milli.max(1));
                let w = if snap.effective_weight_milli > 0 {
                    snap.effective_weight_milli
                } else {
                    cold_w
                };
                total_weight = total_weight.saturating_add(w);
            }
            let mut point = port.deterministic_sample % total_weight.max(1);
            let mut selected = 0usize;
            for (slot, snap) in port.bucket_snapshots.iter().enumerate().take(64) {
                if (port.admitted_mask & (1u64 << slot)) == 0 {
                    continue;
                }
                let cold_w = cold
                    .candidates
                    .get(snap.candidate_idx as usize)
                    .map_or(1_000, |r| r.base_weight_milli.max(1));
                let w = if snap.effective_weight_milli > 0 {
                    snap.effective_weight_milli
                } else {
                    cold_w
                };
                selected = slot;
                if point < w {
                    break;
                }
                point = point.saturating_sub(w);
            }
            selected
        }
    };

    let chosen = &port.bucket_snapshots[chosen_slot];
    let via_revival = (port.revival_mask & (1u64 << chosen_slot)) != 0;
    Ok(V3CandidateSelectedPort {
        plan,
        chosen_slot: Some(chosen_slot as u16),
        candidate_idx: Some(chosen.candidate_idx),
        via_revival,
        current_health_ok: Some(chosen.live_facts.health_available),
        has_normal_alternative: port.has_normal_alternative && !via_revival,
        is_active_pool: port.is_active_pool,
        active_member_state: chosen.active_member_state,
    })
}

fn chip_lease_key_and_authorize_dispatch(
    cold: &V3TargetSelectColdTable,
    selected: V3CandidateSelectedPort,
) -> Result<V3TargetSelectLeaseOutcome, String> {
    match selected.plan {
        V3TargetSchedulerTransitionPlan::DropBucketAndContinue => {
            Ok(V3TargetSelectLeaseOutcome::DropActiveBucket)
        }
        V3TargetSchedulerTransitionPlan::ExhaustTarget => Ok(V3TargetSelectLeaseOutcome::Exhausted),
        V3TargetSchedulerTransitionPlan::SelectCandidate { strategy } => {
            if selected.is_active_pool {
                evaluate_active_key_transition_with_rules(
                    cold.active_key_success_rules,
                    cold.active_key_delivery_rules,
                    selected.active_member_state,
                    V3ActiveKeyMemberOp::Select,
                    &V3ActiveKeyOpContext::default(),
                )?;
            }
            let dispatch_authorization = authorize_dispatch_with_rules(
                cold.dispatch_auth_rules,
                selected.via_revival,
                selected.current_health_ok,
                selected.has_normal_alternative,
            )
            .map_err(|_| "dispatch authorization table ambiguous".to_string())?;
            Ok(V3TargetSelectLeaseOutcome::SelectedAndLeased {
                strategy,
                chosen_slot: selected.chosen_slot.unwrap_or(0),
                candidate_idx: selected.candidate_idx.unwrap_or(0),
                selected_via_revival: selected.via_revival,
                dispatch_authorization,
            })
        }
    }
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
                "select_bucket_strategy_and_candidate",
                "bucket-adjudicated",
                "candidate-selected",
                Effect::Pure,
                chip_select_bucket_strategy_and_candidate,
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
        eprintln!(
            "[wave5-evidence] target.select_and_lease_key size_of(bytes): LiveFacts={} HotInput={} BucketPort={} SelectedPort={} Outcome={}",
            std::mem::size_of::<V3CandidateLiveFacts>(),
            std::mem::size_of::<V3TargetSelectHotInput>(),
            std::mem::size_of::<V3BucketAdjudicatedPort>(),
            std::mem::size_of::<V3CandidateSelectedPort>(),
            std::mem::size_of::<V3TargetSelectLeaseOutcome>(),
        );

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
            manual_entry: false,
            admitted_pool_count: 2,
            has_normal_in_pool: true,
            deterministic_sample: 5_000,
            now_ms: 1_000,
        };

        let circuit = v3_target_select_and_lease_key_circuit();
        let out_a = circuit.run(&cold_first_heavy, hot.clone()).unwrap();
        let out_b = circuit.run(&cold_second_heavy, hot).unwrap();
        assert!(matches!(
            out_a,
            V3TargetSelectLeaseOutcome::SelectedAndLeased {
                candidate_idx: 0,
                ..
            }
        ));
        assert!(matches!(
            out_b,
            V3TargetSelectLeaseOutcome::SelectedAndLeased {
                candidate_idx: 1,
                ..
            }
        ));
    }

    #[test]
    fn active_key_and_scheduler_transitions_honor_swapped_cold_rules_and_agree_on_deny_reasons() {
        static ALWAYS_TAIL_DELIVERY: &[V3ActiveKeyDeliveryRuleRow] = &[
            (false, None, plan_active_increment),
            (true, None, plan_active_tail),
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
}
