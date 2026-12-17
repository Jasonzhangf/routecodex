//! AppSDK Gateway Chip Candidate: `routecodex.v3.health.record_and_schedule_probe`.
//!
//! Replaces `COOLDOWN_FSM` and `probe_backoff.rs` with an `Effect::Pure`
//! 3-chip `CompositeChip` driven strictly by read-only `&V3HealthColdTable`
//! (`appsdk-table-engine`) and `<= 128` byte stack-only `Copy` hot ports.
//! Zero global policy singletons, locks, clocks, or IO inside pure chips.

use super::manual::V3_COOLDOWN_MANUAL_MAX_MS;
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::{
    decide_one, ordered, DecisionError, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// --- Manual & Probe Cooldown Lifecycle (Table-Driven) ------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3CooldownEntryKind {
    Session,
    AuthKey,
    Probe,
}

impl V3CooldownEntryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "session" => Some(Self::Session),
            "auth_key" => Some(Self::AuthKey),
            "probe" => Some(Self::Probe),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::AuthKey => "auth_key",
            Self::Probe => "probe",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3CooldownLifecycleState {
    Routable,
    SessionCooldown,
    AuthKeyCooldown,
    Blocked,
    Waiting,
    Probing,
}

impl V3CooldownLifecycleState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Routable => "routable",
            Self::SessionCooldown => "session_cooldown",
            Self::AuthKeyCooldown => "auth_key_cooldown",
            Self::Blocked => "blocked",
            Self::Waiting => "waiting",
            Self::Probing => "probing",
        }
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CooldownTransitionPlan {
    AddCooldown {
        kind: V3CooldownEntryKind,
        duration_ms: u64,
        next_state: V3CooldownLifecycleState,
    },
    ReleaseCooldown {
        kind: V3CooldownEntryKind,
        next_state: V3CooldownLifecycleState,
    },
    ScheduleNextTrial {
        next_state: V3CooldownLifecycleState,
    },
    RunPaidDiagnostic {
        preserve_state: V3CooldownLifecycleState,
    },
}

pub fn derive_probe_cooldown_state(
    active_probe: bool,
    blocked: bool,
    has_schedule_or_deadline: bool,
) -> V3CooldownLifecycleState {
    if active_probe {
        V3CooldownLifecycleState::Probing
    } else if blocked {
        V3CooldownLifecycleState::Blocked
    } else if has_schedule_or_deadline {
        V3CooldownLifecycleState::Waiting
    } else {
        V3CooldownLifecycleState::Routable
    }
}

const COOLDOWN_OPERATOR_TABLE: TableFsmSpec<
    V3CooldownLifecycleState,
    V3CooldownOp,
    V3CooldownOpContext,
    V3CooldownTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3CooldownOp::Add,
            guard: |_, c| match (c.kind, c.duration_ms) {
                (Some(V3CooldownEntryKind::Session), _) => {
                    Err("manual cooldown only supports auth_key or probe".into())
                }
                (None, _) => Err("manual cooldown kind must be auth_key or probe".into()),
                (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), None) => {
                    Err("manual cooldown requires duration_ms".into())
                }
                (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), Some(ms))
                    if ms == 0 || ms > V3_COOLDOWN_MANUAL_MAX_MS =>
                {
                    Err(format!(
                        "duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"
                    ))
                }
                (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), Some(_)) => {
                    Ok(())
                }
            },
            plan: |_, c| {
                let kind = c.kind.expect("guarded");
                let next_state = match kind {
                    V3CooldownEntryKind::AuthKey => V3CooldownLifecycleState::AuthKeyCooldown,
                    V3CooldownEntryKind::Probe => V3CooldownLifecycleState::Blocked,
                    V3CooldownEntryKind::Session => unreachable!("guarded"),
                };
                V3CooldownTransitionPlan::AddCooldown {
                    kind,
                    duration_ms: c.duration_ms.expect("guarded"),
                    next_state,
                }
            },
        },
        TableFsmOpRule {
            op: V3CooldownOp::Release,
            guard: |s, c| match (s, c.kind) {
                (V3CooldownLifecycleState::Routable, _) => Err("entry is not in cooldown".into()),
                (_, None) => Err("invalid cooldown entry kind".into()),
                (_, Some(_)) => Ok(()),
            },
            plan: |_, c| V3CooldownTransitionPlan::ReleaseCooldown {
                kind: c.kind.expect("guarded"),
                next_state: V3CooldownLifecycleState::Routable,
            },
        },
        TableFsmOpRule {
            op: V3CooldownOp::EnableNextTrial,
            guard: |s, c| match (s, c.kind) {
                (V3CooldownLifecycleState::SessionCooldown, _)
                | (_, Some(V3CooldownEntryKind::Session)) => {
                    Err("Recovery trials apply to provider cooldowns".into())
                }
                (V3CooldownLifecycleState::Routable, _) => {
                    Err("entry is not in provider cooldown".into())
                }
                _ => Ok(()),
            },
            plan: |s, _| V3CooldownTransitionPlan::ScheduleNextTrial {
                next_state: match s {
                    V3CooldownLifecycleState::Probing => V3CooldownLifecycleState::Probing,
                    _ => V3CooldownLifecycleState::Waiting,
                },
            },
        },
        TableFsmOpRule {
            op: V3CooldownOp::PaidDiagnostic,
            guard: |s, c| {
                if matches!(s, V3CooldownLifecycleState::SessionCooldown)
                    || matches!(c.kind, Some(V3CooldownEntryKind::Session))
                    || !c.has_auth_alias
                    || !c.has_model_id
                {
                    Err("Diagnostics require a provider, interface, key and model".into())
                } else {
                    Ok(())
                }
            },
            plan: |s, _| V3CooldownTransitionPlan::RunPaidDiagnostic { preserve_state: s },
        },
    ],
    apply: |_, plan| match *plan {
        V3CooldownTransitionPlan::AddCooldown { next_state, .. }
        | V3CooldownTransitionPlan::ReleaseCooldown { next_state, .. }
        | V3CooldownTransitionPlan::ScheduleNextTrial { next_state }
        | V3CooldownTransitionPlan::RunPaidDiagnostic {
            preserve_state: next_state,
        } => next_state,
    },
};

pub fn enabled_cooldown_operations(
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Vec<V3CooldownEnabledOp> {
    COOLDOWN_OPERATOR_TABLE.enabled_operations(state, ctx)
}

pub fn evaluate_cooldown_transition(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<V3CooldownTransitionPlan, String> {
    COOLDOWN_OPERATOR_TABLE.evaluate(state, op, ctx)
}

pub fn apply_cooldown_transition(
    state: V3CooldownLifecycleState,
    plan: &V3CooldownTransitionPlan,
) -> V3CooldownLifecycleState {
    COOLDOWN_OPERATOR_TABLE.apply(state, plan)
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthStreakKind {
    None,
    RateLimit,
    PolicySlot(u16),
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthParameterClass {
    MatchedPolicy,
    Neutral,
    Http403(V3HealthStreakKind),
    ImmediateAuth,
    RateLimit,
    Recoverable(V3HealthStreakKind),
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3EpisodePlan {
    Observe,
    Start { business_trial: bool },
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CooldownTierSlot {
    DeclaredDefault,
    Stage1TimerOnly,
    Stage2BusinessTrial,
}

pub type V3CooldownTierRuleRow = (bool, Option<bool>, u8, V3CooldownTierSlot);

// @table:decisions object=CooldownTier module=provider-health
#[rustfmt::skip]
pub const DEFAULT_COOLDOWN_TIER_RULES: &[V3CooldownTierRuleRow] = &[
    (false, None,        0, V3CooldownTierSlot::DeclaredDefault),
    (true,  Some(false), 1, V3CooldownTierSlot::Stage1TimerOnly),
    (true,  Some(true),  2, V3CooldownTierSlot::Stage2BusinessTrial),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderCorrelationActionKind {
    ResetAndTrackFirst,
    Observe,
    EnterStage1,
    EscalateOrRenewStage2,
    ClearOnDifferentError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderCorrelationAction {
    ResetAndTrackFirst,
    Observe,
    EnterStage1 { duration_ms: u64 },
    EscalateOrRenewStage2 { duration_ms: u64 },
    ClearOnDifferentError,
}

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
        ordered(self.failure_ladder_ms, |(minimum, _)| step >= *minimum)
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
        let rate_step = if observed_attempts < self.min_attempts_for_rate_step {
            0
        } else {
            let failure_rate_milli = u64::from(observed_failures)
                .saturating_mul(1_000)
                .checked_div(u64::from(observed_attempts))
                .unwrap_or(0)
                .min(1_000);
            ordered(self.failure_rate_steps, |(minimum, _)| {
                failure_rate_milli >= *minimum
            })
            .expect("failure rate cold table must include zero")
            .1
        };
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3MatchedPolicyHot {
    pub policy_slot: u16,
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthHotEvent {
    FailureAction {
        recovery: super::V3ProviderRecoveryKind,
        scope: super::V3ProviderHealthScope,
        http_status: Option<u16>,
        matched_policy: Option<V3MatchedPolicyHot>,
        default_cooldown_ms: u64,
        rate_limit_triggered: Option<bool>,
    },
    ProbeFailureComplete {
        advisory_probe: bool,
        long_probe_backoff: bool,
    },
}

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
    pub hot: V3HealthRecordHotInput,
}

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
}

const _: () = assert!(std::mem::size_of::<V3HealthRecordHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthRuleResolvedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthFoldedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3HealthScheduleDecision>() <= 128);

fn decide_cooldown_tier_with_cold(
    cold: &V3HealthColdTable,
    is_tiered: bool,
    current_stage: u8,
    default_duration_ms: u64,
) -> Result<(u8, u64), DecisionError> {
    let stage_ge_1 = current_stage >= 1;
    let (next_stage, slot) = decide_one(
        cold.cooldown_tier_rules,
        |(tiered, stage, _, _)| {
            *tiered == is_tiered && stage.is_none_or(|required| required == stage_ge_1)
        },
        |row| (row.2, row.3),
    )?;
    let duration_ms = match slot {
        V3CooldownTierSlot::DeclaredDefault => (current_stage, default_duration_ms),
        V3CooldownTierSlot::Stage1TimerOnly => (next_stage, cold.tiered_stage1_cooldown_ms),
        V3CooldownTierSlot::Stage2BusinessTrial => (next_stage, cold.tiered_stage2_cooldown_ms),
    };
    Ok(duration_ms)
}

pub fn decide_provider_correlation_action(
    cold: &V3HealthColdTable,
    current_stage: u8,
    same_signature: bool,
    distinct_failed_keys_after_add: u32,
) -> Result<V3ProviderCorrelationAction, DecisionError> {
    let stage_ge_1 = current_stage >= 1;
    let threshold_reached =
        distinct_failed_keys_after_add >= cold.provider_correlation_key_threshold.max(1);
    let kind = decide_one(
        cold.provider_correlation_rules,
        |(stage, same, reached, _)| {
            *stage == stage_ge_1
                && *same == same_signature
                && reached.is_none_or(|required| required == threshold_reached)
        },
        |row| row.3,
    )?;
    Ok(match kind {
        V3ProviderCorrelationActionKind::ResetAndTrackFirst => {
            V3ProviderCorrelationAction::ResetAndTrackFirst
        }
        V3ProviderCorrelationActionKind::Observe => V3ProviderCorrelationAction::Observe,
        V3ProviderCorrelationActionKind::EnterStage1 => V3ProviderCorrelationAction::EnterStage1 {
            duration_ms: cold.provider_correlation_stage1_cooldown_ms,
        },
        V3ProviderCorrelationActionKind::EscalateOrRenewStage2 => {
            V3ProviderCorrelationAction::EscalateOrRenewStage2 {
                duration_ms: cold.provider_correlation_stage2_cooldown_ms,
            }
        }
        V3ProviderCorrelationActionKind::ClearOnDifferentError => {
            V3ProviderCorrelationAction::ClearOnDifferentError
        }
    })
}

fn chip_resolve_health_rule(
    cold: &V3HealthColdTable,
    hot: V3HealthRecordHotInput,
) -> Result<V3HealthRuleResolvedPort, String> {
    match hot.event {
        V3HealthHotEvent::ProbeFailureComplete { advisory_probe, .. } => {
            Ok(V3HealthRuleResolvedPort {
                failure_threshold: 0,
                cooldown_duration_ms: 0,
                score_delta_milli: 0,
                streak_kind: V3HealthStreakKind::None,
                tier_next_stage: hot.cooldown_stage,
                updates_history: false,
                is_probe_completion: true,
                advisory_probe,
                hot,
            })
        }
        V3HealthHotEvent::FailureAction {
            recovery,
            scope,
            http_status,
            matched_policy,
            default_cooldown_ms,
            ..
        } => {
            let class = ordered(
                cold.parameter_rules,
                |(kind, target, http, needs_policy, _)| {
                    kind.is_none_or(|k| k == recovery)
                        && target.is_none_or(|s| s == scope)
                        && http.is_none_or(|code| Some(code) == http_status)
                        && (!needs_policy || matched_policy.is_some())
                },
            )
            .ok_or_else(|| "health parameter cold table missing terminal row".to_string())?
            .4;

            let (failure_threshold, base_cooldown_ms, score_delta_milli, streak_kind, updates) =
                match class {
                    V3HealthParameterClass::MatchedPolicy => {
                        let m = matched_policy
                            .ok_or_else(|| "matched policy required by rule".to_string())?;
                        (
                            m.failure_threshold,
                            m.cooldown_ms.max(1),
                            cold.recoverable_score_delta_milli,
                            V3HealthStreakKind::PolicySlot(m.policy_slot),
                            true,
                        )
                    }
                    V3HealthParameterClass::Neutral => {
                        (0, default_cooldown_ms, 0, V3HealthStreakKind::None, false)
                    }
                    V3HealthParameterClass::ImmediateAuth => (
                        cold.auth_quota_streak_threshold,
                        cold.auth_quota_cooldown_ms,
                        cold.auth_quota_score_delta_milli,
                        V3HealthStreakKind::ImmediateAuth,
                        true,
                    ),
                    V3HealthParameterClass::Http403(sk) => (
                        cold.http_403_streak_threshold,
                        cold.auth_quota_cooldown_ms,
                        cold.recoverable_score_delta_milli,
                        sk,
                        true,
                    ),
                    V3HealthParameterClass::RateLimit => (
                        cold.recoverable_streak_threshold,
                        cold.recoverable_cooldown_ms,
                        cold.recoverable_score_delta_milli
                            .min(cold.rate_limit_429_score_delta_milli),
                        V3HealthStreakKind::RateLimit,
                        true,
                    ),
                    V3HealthParameterClass::Recoverable(sk) => (
                        cold.recoverable_streak_threshold,
                        cold.recoverable_cooldown_ms,
                        cold.recoverable_score_delta_milli,
                        sk,
                        true,
                    ),
                };

            let is_tiered = matches!(
                class,
                V3HealthParameterClass::ImmediateAuth
                    | V3HealthParameterClass::Http403(_)
                    | V3HealthParameterClass::Recoverable(_)
            ) && streak_kind != V3HealthStreakKind::None;
            let (tier_next_stage, cooldown_duration_ms) = decide_cooldown_tier_with_cold(
                cold,
                is_tiered,
                hot.cooldown_stage,
                base_cooldown_ms,
            )
            .map_err(|_| "cooldown tier cold table ambiguous or incomplete".to_string())?;

            Ok(V3HealthRuleResolvedPort {
                failure_threshold,
                cooldown_duration_ms,
                score_delta_milli,
                streak_kind,
                tier_next_stage,
                updates_history: updates,
                is_probe_completion: false,
                advisory_probe: false,
                hot,
            })
        }
    }
}

fn chip_fold_streak_and_cooldown_ladder(
    _cold: &V3HealthColdTable,
    resolved: V3HealthRuleResolvedPort,
) -> Result<V3HealthFoldedPort, String> {
    if resolved.is_probe_completion {
        let next_probe_failures = if resolved.advisory_probe {
            resolved.hot.probe_failure_count
        } else {
            resolved.hot.probe_failure_count.saturating_add(1)
        };
        return Ok(V3HealthFoldedPort {
            cooldown_duration_ms: 0,
            now_ms: resolved.hot.now_ms,
            existing_not_before_ms: resolved.hot.existing_not_before_ms,
            max_probe_interval_ms: resolved.hot.max_probe_interval_ms,
            failure_threshold: 0,
            score_delta_milli: 0,
            next_active_streak: resolved.hot.current_streak_for_mode,
            streak_kind: V3HealthStreakKind::None,
            scope: None,
            rate_limit_triggered: None,
            current_cooldown_stage: resolved.hot.cooldown_stage,
            tier_next_stage: resolved.tier_next_stage,
            next_probe_failure_count: next_probe_failures,
            updates_history: false,
            is_probe_completion: true,
            probe_cooldown_active: resolved.hot.probe_cooldown_active,
        });
    }

    let (scope, rate_limit_triggered) = match resolved.hot.event {
        V3HealthHotEvent::FailureAction {
            scope,
            rate_limit_triggered,
            ..
        } => (Some(scope), rate_limit_triggered),
        V3HealthHotEvent::ProbeFailureComplete { .. } => (None, None),
    };
    let next_active_streak = match resolved.streak_kind {
        V3HealthStreakKind::PolicySlot(_)
        | V3HealthStreakKind::Http403
        | V3HealthStreakKind::ImmediateAuth
        | V3HealthStreakKind::GenericRecoverable => {
            resolved.hot.current_streak_for_mode.saturating_add(1)
        }
        V3HealthStreakKind::RateLimit | V3HealthStreakKind::None => 0,
    };

    Ok(V3HealthFoldedPort {
        cooldown_duration_ms: resolved.cooldown_duration_ms,
        now_ms: resolved.hot.now_ms,
        existing_not_before_ms: resolved.hot.existing_not_before_ms,
        max_probe_interval_ms: resolved.hot.max_probe_interval_ms,
        failure_threshold: resolved.failure_threshold,
        score_delta_milli: resolved.score_delta_milli,
        next_active_streak,
        streak_kind: resolved.streak_kind,
        scope,
        rate_limit_triggered,
        current_cooldown_stage: resolved.hot.cooldown_stage,
        tier_next_stage: resolved.tier_next_stage,
        next_probe_failure_count: resolved.hot.probe_failure_count,
        updates_history: resolved.updates_history,
        is_probe_completion: false,
        probe_cooldown_active: resolved.hot.probe_cooldown_active,
    })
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
            *global == (scope == GlobalProviderKey)
                && existing.is_none_or(|v| v == active)
                && rate.is_none_or(|v| v == rate_limit)
                && threshold.is_none_or(|v| v == (streak >= failure_threshold))
                && long.is_none_or(|v| v == (cooldown_duration_ms >= cold.recoverable_cooldown_ms))
        },
        |row| row.5,
    )
}

fn chip_schedule_episode_and_probe(
    cold: &V3HealthColdTable,
    folded: V3HealthFoldedPort,
) -> Result<V3HealthScheduleDecision, String> {
    if folded.is_probe_completion {
        let ladder_interval = cold.probe_backoff_ms(folded.next_probe_failure_count);
        let probe_interval_ms = folded
            .max_probe_interval_ms
            .map(|cap| ladder_interval.min(cap))
            .unwrap_or(ladder_interval);
        return Ok(V3HealthScheduleDecision {
            updates_history: false,
            failure_threshold: 0,
            cooldown_duration_ms: 0,
            score_delta_milli: 0,
            streak_kind: V3HealthStreakKind::None,
            next_active_streak: folded.next_active_streak,
            episode_plan: V3EpisodePlan::Observe,
            blocked_until_ms: folded.existing_not_before_ms,
            probe_interval_ms,
            next_probe_at_ms: Some(folded.now_ms.saturating_add(probe_interval_ms)),
            next_probe_failure_count: folded.next_probe_failure_count,
            next_cooldown_stage: folded.current_cooldown_stage,
        });
    }

    if !folded.updates_history {
        return Ok(V3HealthScheduleDecision {
            updates_history: false,
            failure_threshold: folded.failure_threshold,
            cooldown_duration_ms: folded.cooldown_duration_ms,
            score_delta_milli: folded.score_delta_milli,
            streak_kind: folded.streak_kind,
            next_active_streak: 0,
            episode_plan: V3EpisodePlan::Observe,
            blocked_until_ms: None,
            probe_interval_ms: cold.default_probe_interval_ms,
            next_probe_at_ms: None,
            next_probe_failure_count: folded.next_probe_failure_count,
            next_cooldown_stage: folded.current_cooldown_stage,
        });
    }

    let scope = folded
        .scope
        .ok_or_else(|| "missing health scope in folded port".to_string())?;

    let episode_plan = decide_episode_plan_with_cold(
        cold,
        scope,
        folded.probe_cooldown_active,
        folded.rate_limit_triggered,
        folded.next_active_streak,
        folded.failure_threshold,
        folded.cooldown_duration_ms,
    )
    .map_err(|_| "episode plan cold table ambiguous or incomplete".to_string())?;

    let (blocked_until_ms, probe_interval_ms, next_probe_at_ms) = match episode_plan {
        V3EpisodePlan::Observe => (None, cold.default_probe_interval_ms, None),
        V3EpisodePlan::Start { .. } => {
            let interval = folded
                .max_probe_interval_ms
                .map(|cap| cold.default_probe_interval_ms.min(cap))
                .unwrap_or(cold.default_probe_interval_ms)
                .min(folded.cooldown_duration_ms);
            let blocked_until = folded
                .existing_not_before_ms
                .unwrap_or(0)
                .max(folded.now_ms.saturating_add(folded.cooldown_duration_ms));
            (
                Some(blocked_until),
                interval,
                Some(folded.now_ms.saturating_add(interval)),
            )
        }
    };

    let next_cooldown_stage = match episode_plan {
        V3EpisodePlan::Start { .. } => folded.tier_next_stage,
        V3EpisodePlan::Observe => folded.current_cooldown_stage,
    };

    Ok(V3HealthScheduleDecision {
        updates_history: true,
        failure_threshold: folded.failure_threshold,
        cooldown_duration_ms: folded.cooldown_duration_ms,
        score_delta_milli: folded.score_delta_milli,
        streak_kind: folded.streak_kind,
        next_active_streak: folded.next_active_streak,
        episode_plan,
        blocked_until_ms,
        probe_interval_ms,
        next_probe_at_ms,
        next_probe_failure_count: folded.next_probe_failure_count,
        next_cooldown_stage,
    })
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
                "resolve_health_rule",
                "health-hot-observation",
                "health-rule-resolved",
                Effect::Pure,
                chip_resolve_health_rule,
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
        assert!(std::mem::size_of::<V3HealthRuleResolvedPort>() <= 128);
        assert!(std::mem::size_of::<V3HealthFoldedPort>() <= 128);
        assert!(std::mem::size_of::<V3HealthScheduleDecision>() <= 128);
        eprintln!(
            "[wave5-evidence] health.record_and_schedule_probe size_of(bytes): HotInput={} RulePort={} FoldedPort={} Decision={}",
            std::mem::size_of::<V3HealthRecordHotInput>(),
            std::mem::size_of::<V3HealthRuleResolvedPort>(),
            std::mem::size_of::<V3HealthFoldedPort>(),
            std::mem::size_of::<V3HealthScheduleDecision>(),
        );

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
