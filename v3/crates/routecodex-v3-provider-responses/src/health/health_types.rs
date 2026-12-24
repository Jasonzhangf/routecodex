//! Payload-carrying DTOs and pure field projections for `routecodex.v3.health.record_and_schedule_probe`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3CooldownEntryKind {
    Session,
    AuthKey,
    Probe,
}

// @table:decisions object=CooldownEntryKindName module=provider-health
const COOLDOWN_ENTRY_KIND_NAMES: &[(V3CooldownEntryKind, &str)] = &[
    (V3CooldownEntryKind::Session, "session"),
    (V3CooldownEntryKind::AuthKey, "auth_key"),
    (V3CooldownEntryKind::Probe, "probe"),
];

impl V3CooldownEntryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        routecodex_v3_config::table_fsm::select(COOLDOWN_ENTRY_KIND_NAMES, |row| row.1 == raw)
            .map(|row| row.0)
    }

    pub fn as_str(self) -> &'static str {
        routecodex_v3_config::table_fsm::select(COOLDOWN_ENTRY_KIND_NAMES, |row| row.0 == self)
            .map(|row| row.1)
            .expect("cooldown entry kind name table must cover every kind")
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

// @table:decisions object=CooldownLifecycleStateName module=provider-health
const COOLDOWN_LIFECYCLE_STATE_NAMES: &[(V3CooldownLifecycleState, &str)] = &[
    (V3CooldownLifecycleState::Routable, "routable"),
    (
        V3CooldownLifecycleState::SessionCooldown,
        "session_cooldown",
    ),
    (
        V3CooldownLifecycleState::AuthKeyCooldown,
        "auth_key_cooldown",
    ),
    (V3CooldownLifecycleState::Blocked, "blocked"),
    (V3CooldownLifecycleState::Waiting, "waiting"),
    (V3CooldownLifecycleState::Probing, "probing"),
];

impl V3CooldownLifecycleState {
    pub fn as_str(self) -> &'static str {
        routecodex_v3_config::table_fsm::select(COOLDOWN_LIFECYCLE_STATE_NAMES, |row| row.0 == self)
            .map(|row| row.1)
            .expect("cooldown lifecycle state name table must cover every state")
    }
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

impl V3CooldownTransitionPlan {
    pub const fn target_state(self) -> V3CooldownLifecycleState {
        match self {
            Self::AddCooldown { next_state, .. }
            | Self::ReleaseCooldown { next_state, .. }
            | Self::ScheduleNextTrial { next_state }
            | Self::RunPaidDiagnostic {
                preserve_state: next_state,
            } => next_state,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthStreakKind {
    None,
    RateLimit,
    PolicySlot(u16),
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

impl V3HealthStreakKind {
    pub const fn increments_active_streak(self) -> bool {
        matches!(
            self,
            Self::PolicySlot(_) | Self::Http403 | Self::ImmediateAuth | Self::GenericRecoverable
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HealthParameterClassTag {
    MatchedPolicy,
    Neutral,
    ImmediateAuth,
    Http403,
    RateLimit,
    Recoverable,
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

impl V3HealthParameterClass {
    pub const fn tag(self) -> V3HealthParameterClassTag {
        match self {
            Self::MatchedPolicy => V3HealthParameterClassTag::MatchedPolicy,
            Self::Neutral => V3HealthParameterClassTag::Neutral,
            Self::ImmediateAuth => V3HealthParameterClassTag::ImmediateAuth,
            Self::Http403(_) => V3HealthParameterClassTag::Http403,
            Self::RateLimit => V3HealthParameterClassTag::RateLimit,
            Self::Recoverable(_) => V3HealthParameterClassTag::Recoverable,
        }
    }

    pub const fn embedded_streak_kind(self) -> V3HealthStreakKind {
        match self {
            Self::Http403(sk) | Self::Recoverable(sk) => sk,
            Self::ImmediateAuth => V3HealthStreakKind::ImmediateAuth,
            Self::RateLimit => V3HealthStreakKind::RateLimit,
            Self::MatchedPolicy | Self::Neutral => V3HealthStreakKind::None,
        }
    }

    pub const fn is_tiered_class(self) -> bool {
        matches!(
            self,
            Self::ImmediateAuth | Self::Http403(_) | Self::Recoverable(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3EpisodePlan {
    Observe,
    Start { business_trial: bool },
}

impl V3EpisodePlan {
    pub const fn is_start(self) -> bool {
        matches!(self, Self::Start { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CooldownTierSlot {
    DeclaredDefault,
    Stage1TimerOnly,
    Stage2BusinessTrial,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3MatchedPolicyHot {
    pub policy_slot: u16,
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3FailureActionHotFields {
    pub recovery: super::V3ProviderRecoveryKind,
    pub scope: super::V3ProviderHealthScope,
    pub http_status: Option<u16>,
    pub matched_policy: Option<V3MatchedPolicyHot>,
    pub default_cooldown_ms: u64,
    pub rate_limit_triggered: Option<bool>,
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

impl V3HealthHotEvent {
    pub const fn as_probe_completion(self) -> Option<(bool, bool)> {
        match self {
            Self::ProbeFailureComplete {
                advisory_probe,
                long_probe_backoff,
            } => Some((advisory_probe, long_probe_backoff)),
            Self::FailureAction { .. } => None,
        }
    }

    pub const fn as_failure_action(self) -> Option<V3FailureActionHotFields> {
        match self {
            Self::FailureAction {
                recovery,
                scope,
                http_status,
                matched_policy,
                default_cooldown_ms,
                rate_limit_triggered,
            } => Some(V3FailureActionHotFields {
                recovery,
                scope,
                http_status,
                matched_policy,
                default_cooldown_ms,
                rate_limit_triggered,
            }),
            Self::ProbeFailureComplete { .. } => None,
        }
    }
}
