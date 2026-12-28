//! Cooldown-pool operator DTOs. The provider health state itself lives in
//! `health::single_state`; these types only describe manual admin operations.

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
