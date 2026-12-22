// @chip:circuit-pure
//! AppSDK Gateway Chip: `routecodex.v3.health.record_and_schedule_probe`.
//!
//! - 100% `Effect::Pure`, zero imperative `if`/`match` branches, zero locks/IO
//! - Reuses shared `L0` chip `routecodex.v3.l0.match_ordered_rule`
//! - Cold table `&V3HealthColdTable` adjudicated by `appsdk-table-engine`
//! - Hot ports strictly `<= 128` bytes (`Copy`, zero heap).

pub use super::health_plan::{
    V3EpisodeStreakBinding, V3HealthStreakCounter, V3HealthStreakTag, V3StreakMutationKind,
    V3StreakMutationPlan,
};
pub use super::health_types::{
    V3CooldownEntryKind, V3CooldownLifecycleState, V3CooldownTierSlot, V3CooldownTransitionPlan,
    V3EpisodePlan, V3FailureActionHotFields, V3HealthHotEvent, V3HealthParameterClass,
    V3HealthParameterClassTag, V3HealthStreakKind, V3MatchedPolicyHot, V3ProviderCorrelationAction,
    V3ProviderCorrelationActionKind,
};
use super::manual::V3_COOLDOWN_MANUAL_MAX_MS;
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{arith, cmp, logic, lut, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_match_ordered_rule, V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use routecodex_v3_config::table_fsm::{decide_one, ordered, DecisionError, TableFsmEnabledOp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// --- Manual & Probe Cooldown Lifecycle (Table-Driven) ------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3CooldownOp {
    Add,
    Release,
    EnableNextTrial,
    PaidDiagnostic,
}

pub type V3CooldownEnabledOp = TableFsmEnabledOp<V3CooldownOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3CooldownOpContext {
    pub kind: Option<V3CooldownEntryKind>,
    pub has_auth_alias: bool,
    pub has_model_id: bool,
    pub duration_ms: Option<u64>,
}

pub fn derive_probe_cooldown_state(
    active_probe: bool,
    blocked: bool,
    has_schedule_or_deadline: bool,
) -> V3CooldownLifecycleState {
    mux::priority_mux(
        [
            (active_probe, V3CooldownLifecycleState::Probing),
            (blocked, V3CooldownLifecycleState::Blocked),
            (has_schedule_or_deadline, V3CooldownLifecycleState::Waiting),
        ],
        V3CooldownLifecycleState::Routable,
    )
}

fn guard_cooldown_add(_: V3CooldownLifecycleState, c: &V3CooldownOpContext) -> Result<(), String> {
    mux::require(
        cmp::ne(c.kind, Some(V3CooldownEntryKind::Session)),
        "manual cooldown only supports auth_key or probe",
    )
    .map_err(str::to_owned)?;
    let _kind = mux::require_some(c.kind, "manual cooldown kind must be auth_key or probe")
        .map_err(str::to_owned)?;
    let ms = mux::require_some(c.duration_ms, "manual cooldown requires duration_ms")
        .map_err(str::to_owned)?;
    mux::select_result(
        cmp::in_range_incl(ms, 1, V3_COOLDOWN_MANUAL_MAX_MS),
        (),
        format!("duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"),
    )
}

fn plan_cooldown_add(
    _: V3CooldownLifecycleState,
    c: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    let kind = c.kind.expect("guarded");
    let next_state = mux::mux2(
        cmp::eq(kind, V3CooldownEntryKind::AuthKey),
        V3CooldownLifecycleState::AuthKeyCooldown,
        V3CooldownLifecycleState::Blocked,
    );
    V3CooldownTransitionPlan::AddCooldown {
        kind,
        duration_ms: c.duration_ms.expect("guarded"),
        next_state,
    }
}

fn guard_cooldown_release(
    s: V3CooldownLifecycleState,
    c: &V3CooldownOpContext,
) -> Result<(), String> {
    mux::require(
        cmp::ne(s, V3CooldownLifecycleState::Routable),
        "entry is not in cooldown",
    )
    .map_err(str::to_owned)?;
    mux::require(cmp::is_some(&c.kind), "invalid cooldown entry kind").map_err(str::to_owned)
}

fn plan_cooldown_release(
    _: V3CooldownLifecycleState,
    c: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    V3CooldownTransitionPlan::ReleaseCooldown {
        kind: c.kind.expect("guarded"),
        next_state: V3CooldownLifecycleState::Routable,
    }
}

fn guard_cooldown_enable_trial(
    s: V3CooldownLifecycleState,
    c: &V3CooldownOpContext,
) -> Result<(), String> {
    let is_session = logic::or(
        cmp::eq(s, V3CooldownLifecycleState::SessionCooldown),
        cmp::eq(c.kind, Some(V3CooldownEntryKind::Session)),
    );
    mux::require(
        logic::not(is_session),
        "Recovery trials apply to provider cooldowns",
    )
    .map_err(str::to_owned)?;
    mux::require(
        cmp::ne(s, V3CooldownLifecycleState::Routable),
        "entry is not in provider cooldown",
    )
    .map_err(str::to_owned)
}

fn plan_cooldown_enable_trial(
    s: V3CooldownLifecycleState,
    _: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    let next_state = mux::mux2(
        cmp::eq(s, V3CooldownLifecycleState::Probing),
        V3CooldownLifecycleState::Probing,
        V3CooldownLifecycleState::Waiting,
    );
    V3CooldownTransitionPlan::ScheduleNextTrial { next_state }
}

fn guard_cooldown_paid_diag(
    s: V3CooldownLifecycleState,
    c: &V3CooldownOpContext,
) -> Result<(), String> {
    let valid = logic::and4(
        cmp::ne(s, V3CooldownLifecycleState::SessionCooldown),
        cmp::ne(c.kind, Some(V3CooldownEntryKind::Session)),
        c.has_auth_alias,
        c.has_model_id,
    );
    mux::require(
        valid,
        "Diagnostics require a provider, interface, key and model",
    )
    .map_err(str::to_owned)
}

fn plan_cooldown_paid_diag(
    state: V3CooldownLifecycleState,
    _: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    V3CooldownTransitionPlan::RunPaidDiagnostic {
        preserve_state: state,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CooldownGuardKind {
    Add,
    Release,
    EnableTrial,
    PaidDiagnostic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CooldownPlanKind {
    Add,
    Release,
    EnableTrial,
    PaidDiagnostic,
}

fn resolve_cooldown_guard(
    kind: CooldownGuardKind,
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Result<(), String> {
    mux::mux2_lazy(
        cmp::eq(kind, CooldownGuardKind::Add),
        (),
        |_| guard_cooldown_add(state, ctx),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, CooldownGuardKind::Release),
                (),
                |_| guard_cooldown_release(state, ctx),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, CooldownGuardKind::EnableTrial),
                        (),
                        |_| guard_cooldown_enable_trial(state, ctx),
                        |_| guard_cooldown_paid_diag(state, ctx),
                    )
                },
            )
        },
    )
}

fn resolve_cooldown_plan(
    kind: CooldownPlanKind,
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> V3CooldownTransitionPlan {
    mux::mux2_lazy(
        cmp::eq(kind, CooldownPlanKind::Add),
        (),
        |_| plan_cooldown_add(state, ctx),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, CooldownPlanKind::Release),
                (),
                |_| plan_cooldown_release(state, ctx),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, CooldownPlanKind::EnableTrial),
                        (),
                        |_| plan_cooldown_enable_trial(state, ctx),
                        |_| plan_cooldown_paid_diag(state, ctx),
                    )
                },
            )
        },
    )
}

#[derive(Debug, Clone, Copy)]
struct CooldownTransitionRow {
    from: V3CooldownLifecycleState,
    op: V3CooldownOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: V3CooldownLifecycleState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
    guard_fn: CooldownGuardKind,
    plan_fn: CooldownPlanKind,
}

const COOLDOWN_OPERATIONS: [V3CooldownOp; 4] = [
    V3CooldownOp::Add,
    V3CooldownOp::Release,
    V3CooldownOp::EnableNextTrial,
    V3CooldownOp::PaidDiagnostic,
];

// @table:transitions object=CooldownLifecycle module=provider-health initial=Routable,SessionCooldown
const COOLDOWN_TRANSITIONS: &[CooldownTransitionRow] = &[
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Routable,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Routable,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::SessionCooldown,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::SessionCooldown,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::AuthKeyCooldown,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::AuthKeyCooldown,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Blocked,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Blocked,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Waiting,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Waiting,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Probing,
        op: V3CooldownOp::Add,
        guard: "auth_key_kind",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Probing,
        op: V3CooldownOp::Add,
        guard: "probe_kind",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.added",
        guard_fn: CooldownGuardKind::Add,
        plan_fn: CooldownPlanKind::Add,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::SessionCooldown,
        op: V3CooldownOp::Release,
        guard: "non_routable",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.released",
        guard_fn: CooldownGuardKind::Release,
        plan_fn: CooldownPlanKind::Release,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::AuthKeyCooldown,
        op: V3CooldownOp::Release,
        guard: "non_routable",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.released",
        guard_fn: CooldownGuardKind::Release,
        plan_fn: CooldownPlanKind::Release,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Blocked,
        op: V3CooldownOp::Release,
        guard: "non_routable",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.released",
        guard_fn: CooldownGuardKind::Release,
        plan_fn: CooldownPlanKind::Release,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Waiting,
        op: V3CooldownOp::Release,
        guard: "non_routable",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.released",
        guard_fn: CooldownGuardKind::Release,
        plan_fn: CooldownPlanKind::Release,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Probing,
        op: V3CooldownOp::Release,
        guard: "non_routable",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.released",
        guard_fn: CooldownGuardKind::Release,
        plan_fn: CooldownPlanKind::Release,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::AuthKeyCooldown,
        op: V3CooldownOp::EnableNextTrial,
        guard: "provider_cooldown",
        to: V3CooldownLifecycleState::Waiting,
        emit: "cooldown.next_trial",
        guard_fn: CooldownGuardKind::EnableTrial,
        plan_fn: CooldownPlanKind::EnableTrial,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Blocked,
        op: V3CooldownOp::EnableNextTrial,
        guard: "provider_cooldown",
        to: V3CooldownLifecycleState::Waiting,
        emit: "cooldown.next_trial",
        guard_fn: CooldownGuardKind::EnableTrial,
        plan_fn: CooldownPlanKind::EnableTrial,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Waiting,
        op: V3CooldownOp::EnableNextTrial,
        guard: "provider_cooldown",
        to: V3CooldownLifecycleState::Waiting,
        emit: "cooldown.next_trial",
        guard_fn: CooldownGuardKind::EnableTrial,
        plan_fn: CooldownPlanKind::EnableTrial,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Probing,
        op: V3CooldownOp::EnableNextTrial,
        guard: "probing_preserve",
        to: V3CooldownLifecycleState::Probing,
        emit: "cooldown.next_trial",
        guard_fn: CooldownGuardKind::EnableTrial,
        plan_fn: CooldownPlanKind::EnableTrial,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Routable,
        op: V3CooldownOp::PaidDiagnostic,
        guard: "provider_key_and_model",
        to: V3CooldownLifecycleState::Routable,
        emit: "cooldown.paid_diagnostic",
        guard_fn: CooldownGuardKind::PaidDiagnostic,
        plan_fn: CooldownPlanKind::PaidDiagnostic,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::AuthKeyCooldown,
        op: V3CooldownOp::PaidDiagnostic,
        guard: "provider_key_and_model",
        to: V3CooldownLifecycleState::AuthKeyCooldown,
        emit: "cooldown.paid_diagnostic",
        guard_fn: CooldownGuardKind::PaidDiagnostic,
        plan_fn: CooldownPlanKind::PaidDiagnostic,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Blocked,
        op: V3CooldownOp::PaidDiagnostic,
        guard: "provider_key_and_model",
        to: V3CooldownLifecycleState::Blocked,
        emit: "cooldown.paid_diagnostic",
        guard_fn: CooldownGuardKind::PaidDiagnostic,
        plan_fn: CooldownPlanKind::PaidDiagnostic,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Waiting,
        op: V3CooldownOp::PaidDiagnostic,
        guard: "provider_key_and_model",
        to: V3CooldownLifecycleState::Waiting,
        emit: "cooldown.paid_diagnostic",
        guard_fn: CooldownGuardKind::PaidDiagnostic,
        plan_fn: CooldownPlanKind::PaidDiagnostic,
    },
    CooldownTransitionRow {
        from: V3CooldownLifecycleState::Probing,
        op: V3CooldownOp::PaidDiagnostic,
        guard: "provider_key_and_model",
        to: V3CooldownLifecycleState::Probing,
        emit: "cooldown.paid_diagnostic",
        guard_fn: CooldownGuardKind::PaidDiagnostic,
        plan_fn: CooldownPlanKind::PaidDiagnostic,
    },
];

pub fn enabled_cooldown_operations(
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Vec<V3CooldownEnabledOp> {
    COOLDOWN_OPERATIONS
        .iter()
        .map(|op| {
            let guard = ordered(COOLDOWN_TRANSITIONS, |row| row.op == *op)
                .ok_or_else(|| "cooldown operation is not declared".to_string())
                .and_then(|row| resolve_cooldown_guard(row.guard_fn, state, ctx));
            V3CooldownEnabledOp {
                op: *op,
                enabled: guard.is_ok(),
                reason: guard.err(),
            }
        })
        .collect()
}

pub fn evaluate_cooldown_transition(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<V3CooldownTransitionPlan, String> {
    let rule = ordered(COOLDOWN_TRANSITIONS, |row| row.op == op)
        .ok_or_else(|| format!("cooldown operation {op:?} is not declared"))?;
    resolve_cooldown_guard(rule.guard_fn, state, ctx)?;
    let plan = resolve_cooldown_plan(rule.plan_fn, state, ctx);
    let next_state = plan.target_state();
    decide_one(
        COOLDOWN_TRANSITIONS,
        |row| row.from == state && row.op == op && row.to == next_state,
        |row| *row,
    )
    .map_err(|_| format!("cooldown transition {op:?} is not declared"))?;
    Ok(plan)
}

pub fn apply_cooldown_transition(
    _state: V3CooldownLifecycleState,
    plan: &V3CooldownTransitionPlan,
) -> V3CooldownLifecycleState {
    plan.target_state()
}

// --- Cold Policy Tables & Ladder Tables --------------------------------------

pub const MAX_PROBE_INTERVAL_MS: u64 = 1_800_000;

pub const DEFAULT_FAILURE_LADDER_MS: &[(usize, u64)] = &[
    (6, 1_800_000),
    (5, 900_000),
    (4, 120_000),
    (3, 60_000),
    (2, 30_000),
    (1, 10_000),
    (0, 5_000),
];

pub const DEFAULT_FAILURE_RATE_STEPS: &[(u64, usize)] =
    &[(1_000, 5), (950, 4), (850, 3), (700, 2), (500, 1), (0, 0)];

pub type V3HealthParameterRuleRow = (
    Option<super::V3ProviderRecoveryKind>,
    Option<super::V3ProviderHealthScope>,
    Option<u16>,
    bool,
    V3HealthParameterClass,
);

const GLOBAL_SCOPE: Option<super::V3ProviderHealthScope> =
    Some(super::V3ProviderHealthScope::GlobalProviderKey);
const COUNTED_RECOVERY: Option<super::V3ProviderRecoveryKind> =
    Some(super::V3ProviderRecoveryKind::RecoverableCounted);

// @table:decisions object=ProviderFailure module=provider-health
pub const DEFAULT_HEALTH_PARAMETER_RULES: &[V3HealthParameterRuleRow] = &[
    (
        None,
        GLOBAL_SCOPE,
        None,
        true,
        V3HealthParameterClass::MatchedPolicy,
    ),
    (
        Some(super::V3ProviderRecoveryKind::NotProviderHealth),
        None,
        None,
        true,
        V3HealthParameterClass::MatchedPolicy,
    ),
    (
        Some(super::V3ProviderRecoveryKind::NotProviderHealth),
        None,
        None,
        false,
        V3HealthParameterClass::Neutral,
    ),
    (
        Some(super::V3ProviderRecoveryKind::HealthNeutralTransient),
        None,
        None,
        false,
        V3HealthParameterClass::Neutral,
    ),
    (
        Some(super::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown),
        None,
        None,
        false,
        V3HealthParameterClass::ImmediateAuth,
    ),
    (
        COUNTED_RECOVERY,
        None,
        Some(429),
        false,
        V3HealthParameterClass::RateLimit,
    ),
    (
        COUNTED_RECOVERY,
        GLOBAL_SCOPE,
        Some(403),
        false,
        V3HealthParameterClass::Http403(V3HealthStreakKind::Http403),
    ),
    (
        COUNTED_RECOVERY,
        None,
        Some(403),
        false,
        V3HealthParameterClass::Http403(V3HealthStreakKind::None),
    ),
    (
        COUNTED_RECOVERY,
        GLOBAL_SCOPE,
        None,
        false,
        V3HealthParameterClass::Recoverable(V3HealthStreakKind::GenericRecoverable),
    ),
    (
        COUNTED_RECOVERY,
        None,
        None,
        false,
        V3HealthParameterClass::Recoverable(V3HealthStreakKind::None),
    ),
];

pub type V3EpisodePlanRuleRow = (
    bool,
    Option<bool>,
    Option<Option<bool>>,
    Option<bool>,
    Option<bool>,
    V3EpisodePlan,
);

// @table:decisions object=ProviderEpisodeStart module=provider-health
#[rustfmt::skip]
pub const DEFAULT_EPISODE_PLAN_RULES: &[V3EpisodePlanRuleRow] = &[
    (false, None,        None,              None,        None,        V3EpisodePlan::Observe),
    (true,  Some(true),  None,              None,        None,        V3EpisodePlan::Observe),
    (true,  Some(false), Some(Some(false)), None,        None,        V3EpisodePlan::Observe),
    (true,  Some(false), Some(Some(true)),  None,        None,        V3EpisodePlan::Start { business_trial: true }),
    (true,  Some(false), Some(None),        Some(false), None,        V3EpisodePlan::Observe),
    (true,  Some(false), Some(None),        Some(true),  Some(false), V3EpisodePlan::Start { business_trial: false }),
    (true,  Some(false), Some(None),        Some(true),  Some(true),  V3EpisodePlan::Start { business_trial: true }),
];

pub type V3CooldownTierRuleRow = (bool, Option<bool>, u8, V3CooldownTierSlot);

// @table:decisions object=CooldownTier module=provider-health
#[rustfmt::skip]
pub const DEFAULT_COOLDOWN_TIER_RULES: &[V3CooldownTierRuleRow] = &[
    (false, None,        0, V3CooldownTierSlot::DeclaredDefault),
    (true,  Some(false), 1, V3CooldownTierSlot::Stage1TimerOnly),
    (true,  Some(true),  2, V3CooldownTierSlot::Stage2BusinessTrial),
];

pub type V3ProviderCorrelationRuleRow = (bool, bool, Option<bool>, V3ProviderCorrelationActionKind);

// @table:decisions object=ProviderCorrelation module=provider-health
#[rustfmt::skip]
pub const DEFAULT_PROVIDER_CORRELATION_RULES: &[V3ProviderCorrelationRuleRow] = &[
    (false, false, None,        V3ProviderCorrelationActionKind::ResetAndTrackFirst),
    (false, true,  Some(false), V3ProviderCorrelationActionKind::Observe),
    (false, true,  Some(true),  V3ProviderCorrelationActionKind::EnterStage1),
    (true,  false, None,        V3ProviderCorrelationActionKind::ClearOnDifferentError),
    (true,  true,  None,        V3ProviderCorrelationActionKind::EscalateOrRenewStage2),
];

#[derive(Debug, Clone, Copy)]
pub struct V3HealthColdTable {
    pub recoverable_streak_threshold: u32,
    pub recoverable_cooldown_ms: u64,
    pub tiered_stage1_cooldown_ms: u64,
    pub tiered_stage2_cooldown_ms: u64,
    pub provider_correlation_key_threshold: u32,
    pub provider_correlation_stage1_cooldown_ms: u64,
    pub provider_correlation_stage2_cooldown_ms: u64,
    pub recoverable_score_delta_milli: i32,
    pub rate_limit_429_score_delta_milli: i32,
    pub http_403_streak_threshold: u32,
    pub auth_quota_streak_threshold: u32,
    pub auth_quota_cooldown_ms: u64,
    pub auth_quota_score_delta_milli: i32,
    pub default_probe_interval_ms: u64,
    pub min_attempts_for_rate_step: u32,
    pub failure_ladder_ms: &'static [(usize, u64)],
    pub failure_rate_steps: &'static [(u64, usize)],
    pub parameter_rules: &'static [V3HealthParameterRuleRow],
    pub episode_plan_rules: &'static [V3EpisodePlanRuleRow],
    pub cooldown_tier_rules: &'static [V3CooldownTierRuleRow],
    pub provider_correlation_rules: &'static [V3ProviderCorrelationRuleRow],
}

impl Default for V3HealthColdTable {
    fn default() -> Self {
        Self {
            recoverable_streak_threshold: 3,
            recoverable_cooldown_ms: 3_600_000,
            tiered_stage1_cooldown_ms: 1_800_000,
            tiered_stage2_cooldown_ms: 3_600_000,
            provider_correlation_key_threshold: 11,
            provider_correlation_stage1_cooldown_ms: 1_800_000,
            provider_correlation_stage2_cooldown_ms: 3_600_000,
            recoverable_score_delta_milli: -150,
            rate_limit_429_score_delta_milli: -50,
            http_403_streak_threshold: 2,
            auth_quota_streak_threshold: 1,
            auth_quota_cooldown_ms: 3_600_000,
            auth_quota_score_delta_milli: -500,
            default_probe_interval_ms: 5_000,
            min_attempts_for_rate_step: 3,
            failure_ladder_ms: DEFAULT_FAILURE_LADDER_MS,
            failure_rate_steps: DEFAULT_FAILURE_RATE_STEPS,
            parameter_rules: DEFAULT_HEALTH_PARAMETER_RULES,
            episode_plan_rules: DEFAULT_EPISODE_PLAN_RULES,
            cooldown_tier_rules: DEFAULT_COOLDOWN_TIER_RULES,
            provider_correlation_rules: DEFAULT_PROVIDER_CORRELATION_RULES,
        }
    }
}

impl V3HealthColdTable {
    pub fn from_internal_policy(
        policy: &routecodex_v3_config::internal::V3InternalHealthPolicy,
        default_probe_interval_ms: u64,
    ) -> Self {
        Self {
            recoverable_streak_threshold: policy.recoverable_streak_threshold,
            recoverable_cooldown_ms: policy.recoverable_cooldown_ms,
            tiered_stage1_cooldown_ms: policy.tiered_stage1_cooldown_ms,
            tiered_stage2_cooldown_ms: policy.tiered_stage2_cooldown_ms,
            provider_correlation_key_threshold: policy.provider_correlation_key_threshold,
            provider_correlation_stage1_cooldown_ms: policy.provider_correlation_stage1_cooldown_ms,
            provider_correlation_stage2_cooldown_ms: policy.provider_correlation_stage2_cooldown_ms,
            recoverable_score_delta_milli: policy.recoverable_score_delta_milli,
            rate_limit_429_score_delta_milli: policy.rate_limit_429_score_delta_milli,
            http_403_streak_threshold: policy.http_403_streak_threshold,
            auth_quota_streak_threshold: policy.auth_quota_streak_threshold,
            auth_quota_cooldown_ms: policy.auth_quota_cooldown_ms,
            auth_quota_score_delta_milli: policy.auth_quota_score_delta_milli,
            default_probe_interval_ms,
            min_attempts_for_rate_step: 3,
            failure_ladder_ms: DEFAULT_FAILURE_LADDER_MS,
            failure_rate_steps: DEFAULT_FAILURE_RATE_STEPS,
            parameter_rules: DEFAULT_HEALTH_PARAMETER_RULES,
            episode_plan_rules: DEFAULT_EPISODE_PLAN_RULES,
            cooldown_tier_rules: DEFAULT_COOLDOWN_TIER_RULES,
            provider_correlation_rules: DEFAULT_PROVIDER_CORRELATION_RULES,
        }
    }

    pub fn ladder_delay_ms(&self, step: usize) -> u64 {
        ordered(self.failure_ladder_ms, |(minimum, _)| {
            cmp::ge(step, *minimum)
        })
        .expect("failure ladder cold table must include step zero")
        .1
    }

    pub fn probe_backoff_ms(&self, failure_count: u8) -> u64 {
        self.ladder_delay_ms(usize::from(failure_count))
    }

    pub fn failure_cooldown_ms(
        &self,
        failure_streak: u32,
        observed_attempts: u32,
        observed_failures: u32,
    ) -> u64 {
        let streak_step = failure_streak.saturating_sub(1) as usize;
        let rate_step = mux::mux2_lazy(
            cmp::lt(observed_attempts, self.min_attempts_for_rate_step),
            (
                self.failure_rate_steps,
                observed_attempts,
                observed_failures,
            ),
            |_| 0,
            |(steps, attempts, failures)| {
                let failure_rate_milli = arith::clamp_u64(
                    arith::safe_ratio_u64(u64::from(failures), u64::from(attempts), 1_000),
                    0,
                    1_000,
                );
                ordered(steps, |(minimum, _)| cmp::ge(failure_rate_milli, *minimum))
                    .expect("failure rate cold table must include zero")
                    .1
            },
        );
        self.ladder_delay_ms(streak_step.max(rate_step))
    }
}

pub(crate) fn provider_failure_cooldown_with_cold(
    cold: &V3HealthColdTable,
    failure_streak: u32,
    observed_attempts: u32,
    observed_failures: u32,
) -> u64 {
    cold.failure_cooldown_ms(failure_streak, observed_attempts, observed_failures)
}

// --- Pure Absorption-Ready `health.record_and_schedule_probe` CompositeChip --

/// Hot input port for `health.record_and_schedule_probe` (`<= 128` bytes, `Copy`, zero heap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3HealthRecordHotInput {
    pub event: V3HealthHotEvent,
    pub current_streak_for_mode: u32,
    pub observed_attempts: u32,
    pub observed_failures: u32,
    pub probe_failure_count: u8,
    pub probe_cooldown_active: bool,
    pub existing_not_before_ms: Option<u64>,
    pub max_probe_interval_ms: Option<u64>,
    pub now_ms: u64,
    pub cooldown_stage: u8,
    /// Prior snapshot of the counted streaks, captured before adjudication so
    /// the pure fold selects the active counter without a host-side kind match.
    pub prior_policy_streak: u32,
    pub prior_http_403_streak: u32,
    pub prior_auth_quota_streak: u32,
    pub prior_failure_streak: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3HealthRuleResolvedPort {
    pub failure_threshold: u32,
    pub cooldown_duration_ms: u64,
    pub score_delta_milli: i32,
    pub streak_kind: V3HealthStreakKind,
    pub tier_next_stage: u8,
    pub updates_history: bool,
    pub is_probe_completion: bool,
    pub advisory_probe: bool,
}

pub type V3HealthMatchedRulePort =
    V3L0MatchedRulePort<V3HealthRecordHotInput, V3HealthParameterRuleRow>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3HealthFoldedPort {
    pub cooldown_duration_ms: u64,
    pub now_ms: u64,
    pub existing_not_before_ms: Option<u64>,
    pub max_probe_interval_ms: Option<u64>,
    pub failure_threshold: u32,
    pub score_delta_milli: i32,
    pub next_active_streak: u32,
    pub streak_kind: V3HealthStreakKind,
    pub scope: Option<super::V3ProviderHealthScope>,
    pub rate_limit_triggered: Option<bool>,
    pub current_cooldown_stage: u8,
    pub tier_next_stage: u8,
    pub next_probe_failure_count: u8,
    pub updates_history: bool,
    pub is_probe_completion: bool,
    pub probe_cooldown_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3HealthScheduleDecision {
    pub updates_history: bool,
    pub failure_threshold: u32,
    pub cooldown_duration_ms: u64,
    pub score_delta_milli: i32,
    pub streak_kind: V3HealthStreakKind,
    pub next_active_streak: u32,
    pub episode_plan: V3EpisodePlan,
    pub blocked_until_ms: Option<u64>,
    pub probe_interval_ms: u64,
    pub next_probe_at_ms: Option<u64>,
    pub next_probe_failure_count: u8,
    pub next_cooldown_stage: u8,
    /// Complete typed streak mutation plan adjudicated by the pure circuit.
    pub streak_mutation: V3StreakMutationPlan,
    /// Episode streak binding for the counted failure kinds, when the shared
    /// episode must record the same counted streak next value.
    pub episode_binding: Option<V3EpisodeStreakBinding>,
    /// The resolved kind advanced the matched policy slot.
    pub policy_slot_kind: bool,
    /// The resolved kind is the HTTP 429 rate-limit streak.
    pub rate_limit_kind: bool,
    /// The resolved kind belongs to the provider-correlation counted set.
    pub correlation_eligible: bool,
}

const _: () = assert!(std::mem::size_of::<V3HealthRecordHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthRuleResolvedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthMatchedRulePort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthFoldedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthScheduleDecision>() <= 128);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CooldownTierDurationSource {
    DefaultDuration,
    Stage1,
    Stage2,
}

type CooldownTierProjectionRow = (V3CooldownTierSlot, bool, CooldownTierDurationSource);

// @table:decisions object=CooldownTierProjection module=provider-health
const COOLDOWN_TIER_PROJECTION_TABLE: &[CooldownTierProjectionRow] = &[
    (
        V3CooldownTierSlot::DeclaredDefault,
        false,
        CooldownTierDurationSource::DefaultDuration,
    ),
    (
        V3CooldownTierSlot::Stage1TimerOnly,
        true,
        CooldownTierDurationSource::Stage1,
    ),
    (
        V3CooldownTierSlot::Stage2BusinessTrial,
        true,
        CooldownTierDurationSource::Stage2,
    ),
];

fn decide_cooldown_tier_with_cold(
    cold: &V3HealthColdTable,
    is_tiered: bool,
    current_stage: u8,
    default_duration_ms: u64,
) -> Result<(u8, u64), DecisionError> {
    let stage_ge_1 = cmp::ge(current_stage, 1);
    let (next_stage, slot) = decide_one(
        cold.cooldown_tier_rules,
        |(tiered, stage, _, _)| {
            logic::and(
                cmp::eq(*tiered, is_tiered),
                lut::cell_eq(*stage, stage_ge_1),
            )
        },
        |row| (row.2, row.3),
    )?;
    let (use_next_stage, duration_source) = decide_one(
        COOLDOWN_TIER_PROJECTION_TABLE,
        |(candidate, _, _)| cmp::eq(*candidate, slot),
        |(_, use_next_stage, duration_source)| (*use_next_stage, *duration_source),
    )?;
    let resolved_stage = mux::mux2(use_next_stage, next_stage, current_stage);
    let is_stage1 = cmp::eq(duration_source, CooldownTierDurationSource::Stage1);
    let is_stage2 = cmp::eq(duration_source, CooldownTierDurationSource::Stage2);
    let resolved_duration = mux::mux2(
        is_stage1,
        cold.tiered_stage1_cooldown_ms,
        mux::mux2(
            is_stage2,
            cold.tiered_stage2_cooldown_ms,
            default_duration_ms,
        ),
    );
    Ok((resolved_stage, resolved_duration))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderCorrelationProjection {
    ResetAndTrackFirst,
    Observe,
    EnterStage1,
    EscalateOrRenewStage2,
    ClearOnDifferentError,
}

type ProviderCorrelationProjectionRow = (
    V3ProviderCorrelationActionKind,
    ProviderCorrelationProjection,
);

// @table:decisions object=ProviderCorrelationProjection module=provider-health
const PROVIDER_CORRELATION_PROJECTION_TABLE: &[ProviderCorrelationProjectionRow] = &[
    (
        V3ProviderCorrelationActionKind::ResetAndTrackFirst,
        ProviderCorrelationProjection::ResetAndTrackFirst,
    ),
    (
        V3ProviderCorrelationActionKind::Observe,
        ProviderCorrelationProjection::Observe,
    ),
    (
        V3ProviderCorrelationActionKind::EnterStage1,
        ProviderCorrelationProjection::EnterStage1,
    ),
    (
        V3ProviderCorrelationActionKind::EscalateOrRenewStage2,
        ProviderCorrelationProjection::EscalateOrRenewStage2,
    ),
    (
        V3ProviderCorrelationActionKind::ClearOnDifferentError,
        ProviderCorrelationProjection::ClearOnDifferentError,
    ),
];

pub fn decide_provider_correlation_action(
    cold: &V3HealthColdTable,
    current_stage: u8,
    same_signature: bool,
    distinct_failed_keys_after_add: u32,
) -> Result<V3ProviderCorrelationAction, DecisionError> {
    let stage_ge_1 = cmp::ge(current_stage, 1);
    let threshold_reached = cmp::ge(
        distinct_failed_keys_after_add,
        arith::max_u32(cold.provider_correlation_key_threshold, 1),
    );
    let kind = decide_one(
        cold.provider_correlation_rules,
        |(stage, same, reached, _)| {
            logic::and3(
                cmp::eq(*stage, stage_ge_1),
                cmp::eq(*same, same_signature),
                lut::cell_eq(*reached, threshold_reached),
            )
        },
        |row| row.3,
    )?;
    let projection = decide_one(
        PROVIDER_CORRELATION_PROJECTION_TABLE,
        |(candidate, _)| cmp::eq(*candidate, kind),
        |(_, projection)| *projection,
    )?;
    let is_stage1 = cmp::eq(projection, ProviderCorrelationProjection::EnterStage1);
    let is_stage2 = cmp::eq(
        projection,
        ProviderCorrelationProjection::EscalateOrRenewStage2,
    );
    let is_reset = cmp::eq(
        projection,
        ProviderCorrelationProjection::ResetAndTrackFirst,
    );
    let is_observe = cmp::eq(projection, ProviderCorrelationProjection::Observe);
    Ok(mux::mux2(
        is_stage1,
        V3ProviderCorrelationAction::EnterStage1 {
            duration_ms: cold.provider_correlation_stage1_cooldown_ms,
        },
        mux::mux2(
            is_stage2,
            V3ProviderCorrelationAction::EscalateOrRenewStage2 {
                duration_ms: cold.provider_correlation_stage2_cooldown_ms,
            },
            mux::mux2(
                is_reset,
                V3ProviderCorrelationAction::ResetAndTrackFirst,
                mux::mux2(
                    is_observe,
                    V3ProviderCorrelationAction::Observe,
                    V3ProviderCorrelationAction::ClearOnDifferentError,
                ),
            ),
        ),
    ))
}

impl V3L0OrderedRulePolicy<V3HealthRecordHotInput, V3HealthParameterRuleRow> for V3HealthColdTable {
    fn ordered_rules(&self) -> &'static [V3HealthParameterRuleRow] {
        self.parameter_rules
    }

    fn rule_accepts(&self, rule: &V3HealthParameterRuleRow, hot: &V3HealthRecordHotInput) -> bool {
        mux::mux_opt_lazy(
            hot.event.as_failure_action(),
            |fa| {
                let (kind, target, http, needs_policy, _) = *rule;
                let status_ok = http.is_none_or(|code| cmp::eq(Some(code), fa.http_status));
                logic::and4(
                    lut::cell_eq(kind, fa.recovery),
                    lut::cell_eq(target, fa.scope),
                    status_ok,
                    logic::implies(needs_policy, cmp::is_some(&fa.matched_policy)),
                )
            },
            || true,
        )
    }

    fn no_match_error(&self) -> &'static str {
        "health parameter cold table missing terminal row"
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthParameterProjectorKind {
    MatchedPolicy,
    Neutral,
    ImmediateAuth,
    Http403,
    RateLimit,
    Recoverable,
}

fn project_health_parameter_values(
    kind: HealthParameterProjectorKind,
    cold: &V3HealthColdTable,
    class: V3HealthParameterClass,
    fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    mux::mux2_lazy(
        cmp::eq(kind, HealthParameterProjectorKind::MatchedPolicy),
        (),
        |_| project_matched_policy_params(cold, class, fa),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, HealthParameterProjectorKind::Neutral),
                (),
                |_| project_neutral_params(cold, class, fa),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, HealthParameterProjectorKind::ImmediateAuth),
                        (),
                        |_| project_immediate_auth_params(cold, class, fa),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(kind, HealthParameterProjectorKind::Http403),
                                (),
                                |_| project_http_403_params(cold, class, fa),
                                |_| {
                                    mux::mux2_lazy(
                                        cmp::eq(kind, HealthParameterProjectorKind::RateLimit),
                                        (),
                                        |_| project_rate_limit_params(cold, class, fa),
                                        |_| project_recoverable_params(cold, class, fa),
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

fn project_matched_policy_params(
    cold: &V3HealthColdTable,
    _class: V3HealthParameterClass,
    fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    let m = mux::require_some(fa.matched_policy, "matched policy required by rule")
        .map_err(str::to_owned)?;
    Ok((
        m.failure_threshold,
        arith::max_u64(m.cooldown_ms, 1),
        cold.recoverable_score_delta_milli,
        V3HealthStreakKind::PolicySlot(m.policy_slot),
        true,
    ))
}

fn project_neutral_params(
    _cold: &V3HealthColdTable,
    _class: V3HealthParameterClass,
    fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    Ok((
        0,
        fa.default_cooldown_ms,
        0,
        V3HealthStreakKind::None,
        false,
    ))
}

fn project_immediate_auth_params(
    cold: &V3HealthColdTable,
    _class: V3HealthParameterClass,
    _fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    Ok((
        cold.auth_quota_streak_threshold,
        cold.auth_quota_cooldown_ms,
        cold.auth_quota_score_delta_milli,
        V3HealthStreakKind::ImmediateAuth,
        true,
    ))
}

fn project_http_403_params(
    cold: &V3HealthColdTable,
    class: V3HealthParameterClass,
    _fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    Ok((
        cold.http_403_streak_threshold,
        cold.auth_quota_cooldown_ms,
        cold.recoverable_score_delta_milli,
        class.embedded_streak_kind(),
        true,
    ))
}

fn project_rate_limit_params(
    cold: &V3HealthColdTable,
    _class: V3HealthParameterClass,
    _fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    Ok((
        cold.recoverable_streak_threshold,
        cold.recoverable_cooldown_ms,
        cold.recoverable_score_delta_milli
            .min(cold.rate_limit_429_score_delta_milli),
        V3HealthStreakKind::RateLimit,
        true,
    ))
}

fn project_recoverable_params(
    cold: &V3HealthColdTable,
    class: V3HealthParameterClass,
    _fa: &V3FailureActionHotFields,
) -> Result<(u32, u64, i32, V3HealthStreakKind, bool), String> {
    Ok((
        cold.recoverable_streak_threshold,
        cold.recoverable_cooldown_ms,
        cold.recoverable_score_delta_milli,
        class.embedded_streak_kind(),
        true,
    ))
}

// @table:decisions object=ProviderFailureProjection module=provider-health
const HEALTH_PARAMETER_PROJECTOR_TABLE: &[(
    V3HealthParameterClassTag,
    HealthParameterProjectorKind,
)] = &[
    (
        V3HealthParameterClassTag::MatchedPolicy,
        HealthParameterProjectorKind::MatchedPolicy,
    ),
    (
        V3HealthParameterClassTag::Neutral,
        HealthParameterProjectorKind::Neutral,
    ),
    (
        V3HealthParameterClassTag::ImmediateAuth,
        HealthParameterProjectorKind::ImmediateAuth,
    ),
    (
        V3HealthParameterClassTag::Http403,
        HealthParameterProjectorKind::Http403,
    ),
    (
        V3HealthParameterClassTag::RateLimit,
        HealthParameterProjectorKind::RateLimit,
    ),
    (
        V3HealthParameterClassTag::Recoverable,
        HealthParameterProjectorKind::Recoverable,
    ),
];

// @table:decisions object=ProviderStreakPriorCounter module=provider-health
const PRIOR_COUNTER_TABLE: &[(V3HealthStreakTag, V3HealthStreakCounter)] = &[
    (
        V3HealthStreakTag::PolicySlot,
        V3HealthStreakCounter::PolicySlot,
    ),
    (V3HealthStreakTag::Http403, V3HealthStreakCounter::Http403),
    (
        V3HealthStreakTag::ImmediateAuth,
        V3HealthStreakCounter::ImmediateAuth,
    ),
    (
        V3HealthStreakTag::GenericRecoverable,
        V3HealthStreakCounter::GenericRecoverable,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PriorStreakField {
    PolicySlot,
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

type PriorAccessorRow = (V3HealthStreakCounter, PriorStreakField);

// @table:decisions object=ProviderStreakPriorAccessor module=provider-health
const PRIOR_ACCESSOR_TABLE: &[PriorAccessorRow] = &[
    (
        V3HealthStreakCounter::PolicySlot,
        PriorStreakField::PolicySlot,
    ),
    (V3HealthStreakCounter::Http403, PriorStreakField::Http403),
    (
        V3HealthStreakCounter::ImmediateAuth,
        PriorStreakField::ImmediateAuth,
    ),
    (
        V3HealthStreakCounter::GenericRecoverable,
        PriorStreakField::GenericRecoverable,
    ),
];

/// Select the prior active streak from the host snapshot by the adjudicated
/// kind; non-incrementing kinds read zero.
fn prior_streak_snapshot(kind: V3HealthStreakKind, hot: &V3HealthRecordHotInput) -> u32 {
    let counter = decide_one(
        PRIOR_COUNTER_TABLE,
        |(candidate, _)| cmp::eq(*candidate, kind.tag()),
        |(_, counter)| *counter,
    );
    let field = counter.map_or(None, |candidate| {
        decide_one(
            PRIOR_ACCESSOR_TABLE,
            |(entry, _)| cmp::eq(*entry, candidate),
            |(_, field)| *field,
        )
        .ok()
    });
    field.map_or(0, |field| {
        let is_policy = cmp::eq(field, PriorStreakField::PolicySlot);
        let is_http403 = cmp::eq(field, PriorStreakField::Http403);
        let is_auth = cmp::eq(field, PriorStreakField::ImmediateAuth);
        mux::mux2(
            is_policy,
            hot.prior_policy_streak,
            mux::mux2(
                is_http403,
                hot.prior_http_403_streak,
                mux::mux2(
                    is_auth,
                    hot.prior_auth_quota_streak,
                    hot.prior_failure_streak,
                ),
            ),
        )
    })
}

// Row: streak tag, mutation kind, counted counter, policy-slot kind,
// rate-limit kind, correlation eligible.
type StreakPlanRow = (
    V3HealthStreakTag,
    V3StreakMutationKind,
    Option<V3HealthStreakCounter>,
    bool,
    bool,
    bool,
);

// @table:decisions object=ProviderStreakMutation module=provider-health
const STREAK_PLAN_TABLE: &[StreakPlanRow] = &[
    (
        V3HealthStreakTag::None,
        V3StreakMutationKind::Leave,
        None,
        false,
        false,
        false,
    ),
    (
        V3HealthStreakTag::RateLimit,
        V3StreakMutationKind::RateLimit,
        None,
        false,
        true,
        false,
    ),
    (
        V3HealthStreakTag::PolicySlot,
        V3StreakMutationKind::PolicySlot,
        None,
        true,
        false,
        false,
    ),
    (
        V3HealthStreakTag::Http403,
        V3StreakMutationKind::Counted,
        Some(V3HealthStreakCounter::Http403),
        false,
        false,
        true,
    ),
    (
        V3HealthStreakTag::ImmediateAuth,
        V3StreakMutationKind::Counted,
        Some(V3HealthStreakCounter::ImmediateAuth),
        false,
        false,
        true,
    ),
    (
        V3HealthStreakTag::GenericRecoverable,
        V3StreakMutationKind::Counted,
        Some(V3HealthStreakCounter::GenericRecoverable),
        false,
        false,
        true,
    ),
];

/// Adjudicate the complete typed streak plan from the resolved kind and next
/// active streak. The host applies the returned plan without a second kind match.
fn plan_streak_output(
    kind: V3HealthStreakKind,
    next_active_streak: u32,
) -> (
    V3StreakMutationPlan,
    Option<V3EpisodeStreakBinding>,
    bool,
    bool,
    bool,
) {
    let (mutation_kind, counted_counter, policy_slot_kind, rate_limit_kind, correlation_eligible) =
        decide_one(
            STREAK_PLAN_TABLE,
            |(candidate, _, _, _, _, _)| cmp::eq(*candidate, kind.tag()),
            |(_, mutation, counter, policy, rate, correlation)| {
                (*mutation, *counter, *policy, *rate, *correlation)
            },
        )
        .expect("streak plan cold table covers every streak tag");
    let streak_mutation =
        V3StreakMutationPlan::from_parts(mutation_kind, counted_counter, next_active_streak);
    let episode_binding = counted_counter.map(|counter| V3EpisodeStreakBinding {
        counter,
        next: next_active_streak,
    });
    (
        streak_mutation,
        episode_binding,
        policy_slot_kind,
        rate_limit_kind,
        correlation_eligible,
    )
}

fn chip_fold_streak_and_cooldown_ladder(
    cold: &V3HealthColdTable,
    V3L0MatchedRulePort { hot, rule }: V3HealthMatchedRulePort,
) -> Result<V3HealthFoldedPort, String> {
    mux::mux_opt_lazy(
        hot.event.as_probe_completion(),
        |(advisory_probe, _)| {
            let next_probe_failures =
                arith::streak_step(hot.probe_failure_count, logic::not(advisory_probe), false);
            Ok(V3HealthFoldedPort {
                cooldown_duration_ms: 0,
                now_ms: hot.now_ms,
                existing_not_before_ms: hot.existing_not_before_ms,
                max_probe_interval_ms: hot.max_probe_interval_ms,
                failure_threshold: 0,
                score_delta_milli: 0,
                next_active_streak: hot.current_streak_for_mode,
                streak_kind: V3HealthStreakKind::None,
                scope: None,
                rate_limit_triggered: None,
                current_cooldown_stage: hot.cooldown_stage,
                tier_next_stage: hot.cooldown_stage,
                next_probe_failure_count: next_probe_failures,
                updates_history: false,
                is_probe_completion: true,
                probe_cooldown_active: hot.probe_cooldown_active,
            })
        },
        || {
            let fa = mux::require_some(
                hot.event.as_failure_action(),
                "expected failure action event",
            )
            .map_err(str::to_owned)?;
            let class = rule.4;
            let projector = decide_one(
                HEALTH_PARAMETER_PROJECTOR_TABLE,
                |(tag, _)| cmp::eq(*tag, class.tag()),
                |(_, kind)| *kind,
            )
            .map_err(|_| "health parameter projector table incomplete".to_string())?;
            let (failure_threshold, base_cooldown_ms, score_delta_milli, streak_kind, updates) =
                project_health_parameter_values(projector, cold, class, &fa)?;
            let is_tiered = logic::and(
                class.is_tiered_class(),
                cmp::ne(streak_kind, V3HealthStreakKind::None),
            );
            let (tier_next_stage, cooldown_duration_ms) = decide_cooldown_tier_with_cold(
                cold,
                is_tiered,
                hot.cooldown_stage,
                base_cooldown_ms,
            )
            .map_err(|_| "cooldown tier cold table ambiguous or incomplete".to_string())?;
            let prior_streak = prior_streak_snapshot(streak_kind, &hot);
            let next_active_streak = mux::mux2(
                streak_kind.increments_active_streak(),
                prior_streak.saturating_add(1),
                0,
            );
            Ok(V3HealthFoldedPort {
                cooldown_duration_ms,
                now_ms: hot.now_ms,
                existing_not_before_ms: hot.existing_not_before_ms,
                max_probe_interval_ms: hot.max_probe_interval_ms,
                failure_threshold,
                score_delta_milli,
                next_active_streak,
                streak_kind,
                scope: Some(fa.scope),
                rate_limit_triggered: fa.rate_limit_triggered,
                current_cooldown_stage: hot.cooldown_stage,
                tier_next_stage,
                next_probe_failure_count: hot.probe_failure_count,
                updates_history: updates,
                is_probe_completion: false,
                probe_cooldown_active: hot.probe_cooldown_active,
            })
        },
    )
}

fn decide_episode_plan_with_cold(
    cold: &V3HealthColdTable,
    scope: super::V3ProviderHealthScope,
    active: bool,
    rate_limit: Option<bool>,
    streak: u32,
    failure_threshold: u32,
    cooldown_duration_ms: u64,
) -> Result<V3EpisodePlan, DecisionError> {
    use super::V3ProviderHealthScope::GlobalProviderKey;
    decide_one(
        cold.episode_plan_rules,
        |(global, existing, rate, threshold, long, _)| {
            logic::all(&[
                cmp::eq(*global, cmp::eq(scope, GlobalProviderKey)),
                lut::cell_eq(*existing, active),
                lut::cell_eq(*rate, rate_limit),
                lut::cell_eq(*threshold, cmp::ge(streak, failure_threshold)),
                lut::cell_eq(
                    *long,
                    cmp::ge(cooldown_duration_ms, cold.recoverable_cooldown_ms),
                ),
            ])
        },
        |row| row.5,
    )
}

fn chip_schedule_episode_and_probe(
    cold: &V3HealthColdTable,
    folded: V3HealthFoldedPort,
) -> Result<V3HealthScheduleDecision, String> {
    mux::mux2_lazy(
        folded.is_probe_completion,
        (cold, folded),
        |(cold_table, f)| {
            let ladder_interval = cold_table.probe_backoff_ms(f.next_probe_failure_count);
            let probe_interval_ms = f
                .max_probe_interval_ms
                .map_or(ladder_interval, |cap| arith::min_u64(ladder_interval, cap));
            Ok(V3HealthScheduleDecision {
                updates_history: false,
                failure_threshold: 0,
                cooldown_duration_ms: 0,
                score_delta_milli: 0,
                streak_kind: V3HealthStreakKind::None,
                next_active_streak: f.next_active_streak,
                episode_plan: V3EpisodePlan::Observe,
                blocked_until_ms: f.existing_not_before_ms,
                probe_interval_ms,
                next_probe_at_ms: Some(f.now_ms.saturating_add(probe_interval_ms)),
                next_probe_failure_count: f.next_probe_failure_count,
                next_cooldown_stage: f.current_cooldown_stage,
                streak_mutation: V3StreakMutationPlan::Leave,
                episode_binding: None,
                policy_slot_kind: false,
                rate_limit_kind: false,
                correlation_eligible: false,
            })
        },
        |(cold_table, f)| {
            mux::mux2_lazy(
                logic::not(f.updates_history),
                (cold_table, f),
                |(ct, port)| {
                    Ok(V3HealthScheduleDecision {
                        updates_history: false,
                        failure_threshold: port.failure_threshold,
                        cooldown_duration_ms: port.cooldown_duration_ms,
                        score_delta_milli: port.score_delta_milli,
                        streak_kind: port.streak_kind,
                        next_active_streak: 0,
                        episode_plan: V3EpisodePlan::Observe,
                        blocked_until_ms: None,
                        probe_interval_ms: ct.default_probe_interval_ms,
                        next_probe_at_ms: None,
                        next_probe_failure_count: port.next_probe_failure_count,
                        next_cooldown_stage: port.current_cooldown_stage,
                        streak_mutation: V3StreakMutationPlan::Leave,
                        episode_binding: None,
                        policy_slot_kind: false,
                        rate_limit_kind: false,
                        correlation_eligible: false,
                    })
                },
                |(ct, port)| {
                    let scope =
                        mux::require_some(port.scope, "missing health scope in folded port")
                            .map_err(str::to_owned)?;
                    let episode_plan = decide_episode_plan_with_cold(
                        ct,
                        scope,
                        port.probe_cooldown_active,
                        port.rate_limit_triggered,
                        port.next_active_streak,
                        port.failure_threshold,
                        port.cooldown_duration_ms,
                    )
                    .map_err(|_| "episode plan cold table ambiguous or incomplete".to_string())?;
                    let starts = episode_plan.is_start();
                    let capped_default = port
                        .max_probe_interval_ms
                        .map_or(ct.default_probe_interval_ms, |cap| {
                            arith::min_u64(ct.default_probe_interval_ms, cap)
                        });
                    let start_interval = arith::min_u64(capped_default, port.cooldown_duration_ms);
                    let probe_interval_ms =
                        mux::mux2(starts, start_interval, ct.default_probe_interval_ms);
                    let candidate_until = arith::max_u64(
                        mux::mux_opt(port.existing_not_before_ms, 0),
                        port.now_ms.saturating_add(port.cooldown_duration_ms),
                    );
                    let blocked_until_ms = mux::gate_opt(starts, candidate_until);
                    let next_probe_at_ms =
                        mux::gate_opt(starts, port.now_ms.saturating_add(start_interval));
                    let next_cooldown_stage =
                        mux::mux2(starts, port.tier_next_stage, port.current_cooldown_stage);
                    let (
                        streak_mutation,
                        episode_binding,
                        policy_slot_kind,
                        rate_limit_kind,
                        correlation_eligible,
                    ) = plan_streak_output(port.streak_kind, port.next_active_streak);

                    Ok(V3HealthScheduleDecision {
                        updates_history: true,
                        failure_threshold: port.failure_threshold,
                        cooldown_duration_ms: port.cooldown_duration_ms,
                        score_delta_milli: port.score_delta_milli,
                        streak_kind: port.streak_kind,
                        next_active_streak: port.next_active_streak,
                        episode_plan,
                        blocked_until_ms,
                        probe_interval_ms,
                        next_probe_at_ms,
                        next_probe_failure_count: port.next_probe_failure_count,
                        next_cooldown_stage,
                        streak_mutation,
                        episode_binding,
                        policy_slot_kind,
                        rate_limit_kind,
                        correlation_eligible,
                    })
                },
            )
        },
    )
}

#[compile_chips(typed)]
pub fn v3_health_record_and_schedule_probe_circuit(
) -> impl CompositeChip<V3HealthColdTable, V3HealthRecordHotInput, V3HealthScheduleDecision> {
    StaticChain::bind_chips(
        "routecodex.v3.health.record_and_schedule_probe",
        "health-hot-observation",
        "health-schedule-decision",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "health-hot-observation",
                "health-rule-resolved",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "fold_streak_and_cooldown_ladder",
                "health-rule-resolved",
                "health-streak-folded",
                Effect::Pure,
                chip_fold_streak_and_cooldown_ladder,
            ),
            Chip::new(
                "schedule_episode_and_probe",
                "health-streak-folded",
                "health-schedule-decision",
                Effect::Pure,
                chip_schedule_episode_and_probe,
            ),
        ],
    )
}

pub fn v3_health_record_and_schedule_probe_chain_descriptor() -> Value {
    describe_chip_inspection(&v3_health_record_and_schedule_probe_circuit().inspect())
}

/// Pure classification stage: resolve the ordered rule and fold the streak and
/// cooldown ladder. The host shell observes episode state, then calls
/// [`schedule_episode_and_probe`] for the complete typed plan; the full chain is
/// adjudicated once, with no second host-side kind match.
pub fn classify_failure_action(
    cold: &V3HealthColdTable,
    hot: V3HealthRecordHotInput,
) -> Result<V3HealthFoldedPort, String> {
    let matched = l0_match_ordered_rule(cold, hot)?;
    chip_fold_streak_and_cooldown_ladder(cold, matched)
}

/// Pure schedule stage: produce the complete typed decision plan from the folded
/// facts without re-deriving the streak kind or episode binding.
pub fn schedule_episode_and_probe(
    cold: &V3HealthColdTable,
    folded: V3HealthFoldedPort,
) -> Result<V3HealthScheduleDecision, String> {
    chip_schedule_episode_and_probe(cold, folded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cold_table() -> V3HealthColdTable {
        V3HealthColdTable {
            recoverable_streak_threshold: 3,
            recoverable_cooldown_ms: 3_600_000,
            tiered_stage1_cooldown_ms: 1_800_000,
            tiered_stage2_cooldown_ms: 3_600_000,
            provider_correlation_key_threshold: 11,
            provider_correlation_stage1_cooldown_ms: 1_800_000,
            provider_correlation_stage2_cooldown_ms: 3_600_000,
            recoverable_score_delta_milli: -150,
            rate_limit_429_score_delta_milli: -50,
            http_403_streak_threshold: 2,
            auth_quota_streak_threshold: 1,
            auth_quota_cooldown_ms: 3_600_000,
            auth_quota_score_delta_milli: -500,
            default_probe_interval_ms: 5_000,
            min_attempts_for_rate_step: 3,
            failure_ladder_ms: DEFAULT_FAILURE_LADDER_MS,
            failure_rate_steps: DEFAULT_FAILURE_RATE_STEPS,
            parameter_rules: DEFAULT_HEALTH_PARAMETER_RULES,
            episode_plan_rules: DEFAULT_EPISODE_PLAN_RULES,
            cooldown_tier_rules: DEFAULT_COOLDOWN_TIER_RULES,
            provider_correlation_rules: DEFAULT_PROVIDER_CORRELATION_RULES,
        }
    }

    #[test]
    fn health_ports_fit_128b_and_cold_table_swap_flips_threshold_and_probe_ladder() {
        assert!(std::mem::size_of::<V3HealthRecordHotInput>() <= 128);
        assert!(std::mem::size_of::<V3HealthMatchedRulePort>() <= 128);
        assert!(std::mem::size_of::<V3HealthFoldedPort>() <= 128);
        assert!(std::mem::size_of::<V3HealthScheduleDecision>() <= 128);

        let cold_default = sample_cold_table();
        static CUSTOM_LADDER: &[(usize, u64)] = &[(2, 42_000), (1, 21_000), (0, 7_000)];
        let cold_swapped = V3HealthColdTable {
            recoverable_streak_threshold: 1,
            default_probe_interval_ms: 7_000,
            failure_ladder_ms: CUSTOM_LADDER,
            ..cold_default
        };

        let hot_failure = V3HealthRecordHotInput {
            event: V3HealthHotEvent::FailureAction {
                recovery: super::super::V3ProviderRecoveryKind::RecoverableCounted,
                scope: super::super::V3ProviderHealthScope::GlobalProviderKey,
                http_status: Some(500),
                matched_policy: None,
                default_cooldown_ms: 5_000,
                rate_limit_triggered: None,
            },
            current_streak_for_mode: 0,
            observed_attempts: 0,
            observed_failures: 0,
            probe_failure_count: 0,
            probe_cooldown_active: false,
            existing_not_before_ms: None,
            max_probe_interval_ms: None,
            now_ms: 10_000,
            cooldown_stage: 0,
            prior_policy_streak: 0,
            prior_http_403_streak: 0,
            prior_auth_quota_streak: 0,
            prior_failure_streak: 0,
        };

        let circuit = v3_health_record_and_schedule_probe_circuit();
        let d1 = circuit.run(&cold_default, hot_failure).unwrap();
        let d2 = circuit.run(&cold_swapped, hot_failure).unwrap();
        assert_eq!(d1.episode_plan, V3EpisodePlan::Observe);
        assert_eq!(
            d2.episode_plan,
            V3EpisodePlan::Start {
                business_trial: false
            }
        );
        assert_eq!(d2.cooldown_duration_ms, 1_800_000);
        assert_eq!(d2.next_cooldown_stage, 1);
        assert_eq!(d2.next_probe_at_ms, Some(17_000));

        let d2_stage2 = circuit
            .run(
                &cold_swapped,
                V3HealthRecordHotInput {
                    cooldown_stage: 1,
                    ..hot_failure
                },
            )
            .unwrap();
        assert_eq!(
            d2_stage2.episode_plan,
            V3EpisodePlan::Start {
                business_trial: true
            }
        );
        assert_eq!(d2_stage2.cooldown_duration_ms, 3_600_000);
        assert_eq!(d2_stage2.next_cooldown_stage, 2);

        let hot_probe_fail = V3HealthRecordHotInput {
            event: V3HealthHotEvent::ProbeFailureComplete {
                advisory_probe: false,
                long_probe_backoff: false,
            },
            probe_failure_count: 1,
            ..hot_failure
        };
        let p1 = circuit.run(&cold_default, hot_probe_fail).unwrap();
        let p2 = circuit.run(&cold_swapped, hot_probe_fail).unwrap();
        assert_eq!(p1.probe_interval_ms, 30_000);
        assert_eq!(p2.probe_interval_ms, 42_000);
    }

    #[test]
    fn provider_correlation_table_covers_stage_and_signature_transitions() {
        let cold = sample_cold_table();
        assert_eq!(
            decide_provider_correlation_action(&cold, 0, false, 1).unwrap(),
            V3ProviderCorrelationAction::ResetAndTrackFirst
        );
        assert_eq!(
            decide_provider_correlation_action(&cold, 0, true, 10).unwrap(),
            V3ProviderCorrelationAction::Observe
        );
        assert_eq!(
            decide_provider_correlation_action(&cold, 0, true, 11).unwrap(),
            V3ProviderCorrelationAction::EnterStage1 {
                duration_ms: 1_800_000
            }
        );
        assert_eq!(
            decide_provider_correlation_action(&cold, 1, false, 1).unwrap(),
            V3ProviderCorrelationAction::ClearOnDifferentError
        );
        assert_eq!(
            decide_provider_correlation_action(&cold, 1, true, 4).unwrap(),
            V3ProviderCorrelationAction::EscalateOrRenewStage2 {
                duration_ms: 3_600_000
            }
        );
    }

    #[test]
    fn session_cooldown_denies_trial_and_paid_diagnostic_but_allows_release() {
        let ctx = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Session),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: None,
        };
        let state = V3CooldownLifecycleState::SessionCooldown;
        assert!(evaluate_cooldown_transition(state, V3CooldownOp::EnableNextTrial, &ctx).is_err());
        assert!(evaluate_cooldown_transition(state, V3CooldownOp::PaidDiagnostic, &ctx).is_err());
        let release = evaluate_cooldown_transition(state, V3CooldownOp::Release, &ctx).unwrap();
        assert_eq!(
            apply_cooldown_transition(state, &release),
            V3CooldownLifecycleState::Routable
        );

        let missing_duration_ctx = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Probe),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: None,
        };
        let add_err = evaluate_cooldown_transition(
            V3CooldownLifecycleState::Routable,
            V3CooldownOp::Add,
            &missing_duration_ctx,
        )
        .expect_err("Add without duration_ms must be denied by COOLDOWN_OPERATOR_TABLE guard");
        assert_eq!(add_err, "manual cooldown requires duration_ms");
        let enabled_ops =
            enabled_cooldown_operations(V3CooldownLifecycleState::Routable, &missing_duration_ctx);
        let add_entry = enabled_ops
            .iter()
            .find(|item| item.op == V3CooldownOp::Add)
            .expect("Add op listed");
        assert!(!add_entry.enabled);
        assert_eq!(
            add_entry.reason.as_deref(),
            Some("manual cooldown requires duration_ms")
        );
    }
}
