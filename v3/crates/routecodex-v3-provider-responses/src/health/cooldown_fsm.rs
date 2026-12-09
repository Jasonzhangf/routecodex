//! Pure zero-IO FSM operator for Provider Cooldown pool entries.
//!
//! Single source of truth for explicit cooldown lifecycle state
//! (`V3CooldownLifecycleState`), operation enablement
//! (`enabled_cooldown_operations`), transition evaluation
//! (`evaluate_cooldown_transition`), and deterministic state folding
//! (`apply_cooldown_transition`).

use super::manual::V3_COOLDOWN_MANUAL_MAX_MS;
use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3CooldownEnabledOp {
    pub op: V3CooldownOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3CooldownEnabledOp {
    pub fn allow(op: V3CooldownOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3CooldownOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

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

pub fn enabled_cooldown_operations(
    state: V3CooldownLifecycleState,
    ctx: &V3CooldownOpContext,
) -> Vec<V3CooldownEnabledOp> {
    let add = match (ctx.kind, ctx.duration_ms) {
        (Some(V3CooldownEntryKind::Session), _) => V3CooldownEnabledOp::deny(
            V3CooldownOp::Add,
            "manual cooldown only supports auth_key or probe",
        ),
        (None, _) => V3CooldownEnabledOp::deny(
            V3CooldownOp::Add,
            "manual cooldown kind must be auth_key or probe",
        ),
        (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), Some(ms))
            if ms == 0 || ms > V3_COOLDOWN_MANUAL_MAX_MS =>
        {
            V3CooldownEnabledOp::deny(
                V3CooldownOp::Add,
                format!("duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"),
            )
        }
        (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), _) => {
            V3CooldownEnabledOp::allow(V3CooldownOp::Add)
        }
    };

    let release = match (state, ctx.kind) {
        (V3CooldownLifecycleState::Routable, _) => {
            V3CooldownEnabledOp::deny(V3CooldownOp::Release, "entry is not in cooldown")
        }
        (_, None) => {
            V3CooldownEnabledOp::deny(V3CooldownOp::Release, "invalid cooldown entry kind")
        }
        (_, Some(_)) => V3CooldownEnabledOp::allow(V3CooldownOp::Release),
    };

    let enable_next_trial = match (state, ctx.kind) {
        (V3CooldownLifecycleState::SessionCooldown, _)
        | (_, Some(V3CooldownEntryKind::Session)) => V3CooldownEnabledOp::deny(
            V3CooldownOp::EnableNextTrial,
            "Recovery trials apply to provider cooldowns",
        ),
        (V3CooldownLifecycleState::Routable, _) => V3CooldownEnabledOp::deny(
            V3CooldownOp::EnableNextTrial,
            "entry is not in provider cooldown",
        ),
        _ => V3CooldownEnabledOp::allow(V3CooldownOp::EnableNextTrial),
    };

    let paid_diagnostic = if matches!(state, V3CooldownLifecycleState::SessionCooldown)
        || matches!(ctx.kind, Some(V3CooldownEntryKind::Session))
        || !ctx.has_auth_alias
        || !ctx.has_model_id
    {
        V3CooldownEnabledOp::deny(
            V3CooldownOp::PaidDiagnostic,
            "Diagnostics require a provider, interface, key and model",
        )
    } else {
        V3CooldownEnabledOp::allow(V3CooldownOp::PaidDiagnostic)
    };

    vec![add, release, enable_next_trial, paid_diagnostic]
}

pub fn evaluate_cooldown_transition(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<V3CooldownTransitionPlan, String> {
    let ops = enabled_cooldown_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3CooldownOp::Add => {
            let kind = ctx
                .kind
                .ok_or_else(|| "manual cooldown kind must be auth_key or probe".to_string())?;
            let duration_ms = ctx
                .duration_ms
                .ok_or_else(|| "manual cooldown requires duration_ms".to_string())?;
            let next_state = match kind {
                V3CooldownEntryKind::AuthKey => V3CooldownLifecycleState::AuthKeyCooldown,
                V3CooldownEntryKind::Probe => V3CooldownLifecycleState::Blocked,
                V3CooldownEntryKind::Session => {
                    return Err("manual cooldown only supports auth_key or probe".to_string())
                }
            };
            V3CooldownTransitionPlan::AddCooldown {
                kind,
                duration_ms,
                next_state,
            }
        }
        V3CooldownOp::Release => {
            let kind = ctx
                .kind
                .ok_or_else(|| "invalid cooldown entry kind".to_string())?;
            V3CooldownTransitionPlan::ReleaseCooldown {
                kind,
                next_state: V3CooldownLifecycleState::Routable,
            }
        }
        V3CooldownOp::EnableNextTrial => {
            let next_state = match state {
                V3CooldownLifecycleState::Probing => V3CooldownLifecycleState::Probing,
                _ => V3CooldownLifecycleState::Waiting,
            };
            V3CooldownTransitionPlan::ScheduleNextTrial { next_state }
        }
        V3CooldownOp::PaidDiagnostic => V3CooldownTransitionPlan::RunPaidDiagnostic {
            preserve_state: state,
        },
    })
}

pub fn apply_cooldown_transition(
    _state: V3CooldownLifecycleState,
    plan: &V3CooldownTransitionPlan,
) -> V3CooldownLifecycleState {
    match *plan {
        V3CooldownTransitionPlan::AddCooldown { next_state, .. }
        | V3CooldownTransitionPlan::ReleaseCooldown { next_state, .. }
        | V3CooldownTransitionPlan::ScheduleNextTrial { next_state }
        | V3CooldownTransitionPlan::RunPaidDiagnostic {
            preserve_state: next_state,
        } => next_state,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3HealthFailureStreakMode<'a> {
    None,
    PolicyRule(&'a str),
    Http403Isolated,
    GenericNon403,
    FingerprintReset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3HealthFailureRule<'a> {
    pub(crate) is_http_403: bool,
    pub(crate) is_http_429: bool,
    pub(crate) failure_threshold: u32,
    pub(crate) cooldown_duration_ms: u64,
    pub(crate) score_delta_milli: i32,
    pub(crate) streak_mode: V3HealthFailureStreakMode<'a>,
    pub(crate) updates_history: bool,
}

/// Pure multi-level lookup table for provider failure health rules:
/// Level 1: recovery kind × scope
/// Level 2: matched policy rule vs HTTP status class (429 / 403 / generic)
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_provider_failure_health_rule<'a>(
    recovery: super::V3ProviderRecoveryKind,
    scope: super::V3ProviderHealthScope,
    http_status: Option<u16>,
    action_failure_threshold: u32,
    action_score_delta_milli: i32,
    matched_policy: Option<super::V3ProviderMatchedPolicyRule<'a>>,
    default_recoverable_threshold: u32,
    default_cooldown_ms: u64,
) -> V3HealthFailureRule<'a> {
    let policy = routecodex_v3_error::CompiledHealthAndQueuePolicy::default();
    let global_recoverable = recovery == super::V3ProviderRecoveryKind::RecoverableCounted
        && scope == super::V3ProviderHealthScope::GlobalProviderKey;
    let active_policy_rule = matched_policy.filter(|_| global_recoverable);
    match (recovery, active_policy_rule, http_status) {
        (
            super::V3ProviderRecoveryKind::NotProviderHealth
            | super::V3ProviderRecoveryKind::HealthNeutralTransient,
            _,
            _,
        ) => V3HealthFailureRule {
            is_http_403: false,
            is_http_429: false,
            failure_threshold: 0,
            cooldown_duration_ms: default_cooldown_ms,
            score_delta_milli: 0,
            streak_mode: V3HealthFailureStreakMode::None,
            updates_history: false,
        },
        (super::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown, _, status) => {
            V3HealthFailureRule {
                is_http_403: status == Some(403),
                is_http_429: false,
                failure_threshold: action_failure_threshold.max(1),
                cooldown_duration_ms: default_cooldown_ms,
                score_delta_milli: action_score_delta_milli,
                streak_mode: V3HealthFailureStreakMode::FingerprintReset,
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, Some(rule), _) => {
            V3HealthFailureRule {
                is_http_403: false,
                is_http_429: false,
                failure_threshold: rule.failure_threshold,
                cooldown_duration_ms: rule.cooldown_ms.max(1),
                score_delta_milli: action_score_delta_milli,
                streak_mode: V3HealthFailureStreakMode::PolicyRule(rule.policy_id),
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, Some(429)) => {
            V3HealthFailureRule {
                is_http_403: false,
                is_http_429: true,
                failure_threshold: default_recoverable_threshold,
                cooldown_duration_ms: policy.rate_limit_cooldown_cap_ms,
                score_delta_milli: action_score_delta_milli
                    .min(policy.rate_limit_429_score_delta_milli),
                streak_mode: if global_recoverable {
                    V3HealthFailureStreakMode::GenericNon403
                } else {
                    V3HealthFailureStreakMode::None
                },
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, Some(403)) => {
            V3HealthFailureRule {
                is_http_403: true,
                is_http_429: false,
                failure_threshold: u32::from(policy.auth_quota_401_402_403_streak_threshold),
                cooldown_duration_ms: default_cooldown_ms,
                score_delta_milli: action_score_delta_milli,
                streak_mode: if global_recoverable {
                    V3HealthFailureStreakMode::Http403Isolated
                } else {
                    V3HealthFailureStreakMode::None
                },
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, _) => V3HealthFailureRule {
            is_http_403: false,
            is_http_429: false,
            failure_threshold: default_recoverable_threshold,
            cooldown_duration_ms: default_cooldown_ms,
            score_delta_milli: action_score_delta_milli,
            streak_mode: if global_recoverable {
                V3HealthFailureStreakMode::GenericNon403
            } else {
                V3HealthFailureStreakMode::None
            },
            updates_history: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_cooldown_denies_trial_and_paid_diagnostic_but_allows_release() {
        let ctx = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Session),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: None,
        };
        let state = V3CooldownLifecycleState::SessionCooldown;
        assert!(
            evaluate_cooldown_transition(state, V3CooldownOp::EnableNextTrial, &ctx).is_err()
        );
        assert!(
            evaluate_cooldown_transition(state, V3CooldownOp::PaidDiagnostic, &ctx).is_err()
        );
        let release = evaluate_cooldown_transition(state, V3CooldownOp::Release, &ctx)
            .expect("session cooldown must allow release");
        assert_eq!(
            apply_cooldown_transition(state, &release),
            V3CooldownLifecycleState::Routable
        );
    }

    #[test]
    fn probe_cooldown_requires_auth_and_model_for_paid_diagnostic() {
        let state = derive_probe_cooldown_state(false, true, true);
        assert_eq!(state, V3CooldownLifecycleState::Blocked);

        let missing_model = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Probe),
            has_auth_alias: true,
            has_model_id: false,
            duration_ms: None,
        };
        assert!(
            evaluate_cooldown_transition(state, V3CooldownOp::EnableNextTrial, &missing_model)
                .is_ok()
        );
        assert!(
            evaluate_cooldown_transition(state, V3CooldownOp::PaidDiagnostic, &missing_model)
                .is_err()
        );

        let complete = V3CooldownOpContext {
            has_model_id: true,
            ..missing_model
        };
        let diag = evaluate_cooldown_transition(state, V3CooldownOp::PaidDiagnostic, &complete)
            .expect("complete identity must allow paid diagnostic");
        assert_eq!(
            apply_cooldown_transition(state, &diag),
            V3CooldownLifecycleState::Blocked
        );
    }

    #[test]
    fn manual_add_rejects_session_and_out_of_bounds_duration() {
        let bad_kind = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Session),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: Some(60_000),
        };
        assert!(evaluate_cooldown_transition(
            V3CooldownLifecycleState::Routable,
            V3CooldownOp::Add,
            &bad_kind
        )
        .is_err());

        let zero_duration = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Probe),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: Some(0),
        };
        assert!(evaluate_cooldown_transition(
            V3CooldownLifecycleState::Routable,
            V3CooldownOp::Add,
            &zero_duration
        )
        .is_err());

        let valid = V3CooldownOpContext {
            duration_ms: Some(60_000),
            ..zero_duration
        };
        let plan = evaluate_cooldown_transition(
            V3CooldownLifecycleState::Routable,
            V3CooldownOp::Add,
            &valid,
        )
        .expect("valid probe cooldown add must pass");
        assert_eq!(
            apply_cooldown_transition(V3CooldownLifecycleState::Routable, &plan),
            V3CooldownLifecycleState::Blocked
        );
    }
}
