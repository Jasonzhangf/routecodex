//! Pure zero-IO FSM operator for Provider Cooldown pool entries.
//!
//! Single source of truth for explicit cooldown lifecycle state
//! (`V3CooldownLifecycleState`), operation enablement
//! (`enabled_cooldown_operations`), transition evaluation
//! (`evaluate_cooldown_transition`), and deterministic state folding
//! (`apply_cooldown_transition`).

use super::manual::V3_COOLDOWN_MANUAL_MAX_MS;
use routecodex_v3_config::table_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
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

const COOLDOWN_FSM: TableFsmSpec<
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
                (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), Some(ms))
                    if ms == 0 || ms > V3_COOLDOWN_MANUAL_MAX_MS =>
                {
                    Err(format!(
                        "duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"
                    ))
                }
                (Some(V3CooldownEntryKind::AuthKey | V3CooldownEntryKind::Probe), _) => Ok(()),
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
                    duration_ms: c.duration_ms.unwrap_or(0),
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
    COOLDOWN_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_cooldown_transition(
    state: V3CooldownLifecycleState,
    op: V3CooldownOp,
    ctx: &V3CooldownOpContext,
) -> Result<V3CooldownTransitionPlan, String> {
    let plan = COOLDOWN_FSM.evaluate(state, op, ctx)?;
    if matches!(op, V3CooldownOp::Add) && ctx.duration_ms.is_none() {
        return Err("manual cooldown requires duration_ms".to_string());
    }
    Ok(plan)
}

pub fn apply_cooldown_transition(
    state: V3CooldownLifecycleState,
    plan: &V3CooldownTransitionPlan,
) -> V3CooldownLifecycleState {
    COOLDOWN_FSM.apply(state, plan)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3HealthFailureStreakMode<'a> {
    None,
    PolicyRule(&'a str),
    AuthQuotaShared,
    GenericRecoverable,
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
/// Level 2: matched policy rule vs HTTP status class (429 / 401-403 / generic)
pub(crate) fn resolve_provider_failure_health_rule<'a>(
    recovery: super::V3ProviderRecoveryKind,
    scope: super::V3ProviderHealthScope,
    http_status: Option<u16>,
    action_score_delta_milli: i32,
    matched_policy: Option<super::V3ProviderMatchedPolicyRule<'a>>,
    default_cooldown_ms: u64,
) -> V3HealthFailureRule<'a> {
    let policy = routecodex_v3_config::internal::v3_internal_health_policy();
    let global_recoverable = recovery == super::V3ProviderRecoveryKind::RecoverableCounted
        && scope == super::V3ProviderHealthScope::GlobalProviderKey;
    let active_policy_rule = matched_policy.filter(|_| {
        scope == super::V3ProviderHealthScope::GlobalProviderKey
            || recovery == super::V3ProviderRecoveryKind::NotProviderHealth
    });
    match (recovery, active_policy_rule, http_status) {
        (_, Some(rule), _) => V3HealthFailureRule {
            is_http_403: false,
            is_http_429: false,
            failure_threshold: rule.failure_threshold,
            cooldown_duration_ms: rule.cooldown_ms.max(1),
            score_delta_milli: action_score_delta_milli,
            streak_mode: V3HealthFailureStreakMode::PolicyRule(rule.policy_id),
            updates_history: true,
        },
        (
            super::V3ProviderRecoveryKind::NotProviderHealth
            | super::V3ProviderRecoveryKind::HealthNeutralTransient,
            None,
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
                failure_threshold: policy.auth_quota_streak_threshold,
                cooldown_duration_ms: policy.auth_quota_cooldown_ms,
                score_delta_milli: action_score_delta_milli,
                streak_mode: V3HealthFailureStreakMode::AuthQuotaShared,
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, Some(429)) => {
            V3HealthFailureRule {
                is_http_403: false,
                is_http_429: true,
                failure_threshold: policy.recoverable_streak_threshold,
                cooldown_duration_ms: policy.rate_limit_cooldown_cap_ms,
                score_delta_milli: action_score_delta_milli
                    .min(policy.rate_limit_429_score_delta_milli),
                streak_mode: V3HealthFailureStreakMode::None,
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, Some(403)) => {
            V3HealthFailureRule {
                is_http_403: true,
                is_http_429: false,
                failure_threshold: policy.auth_quota_streak_threshold,
                cooldown_duration_ms: policy.auth_quota_cooldown_ms,
                score_delta_milli: action_score_delta_milli,
                streak_mode: if global_recoverable {
                    V3HealthFailureStreakMode::AuthQuotaShared
                } else {
                    V3HealthFailureStreakMode::None
                },
                updates_history: true,
            }
        }
        (super::V3ProviderRecoveryKind::RecoverableCounted, None, _) => V3HealthFailureRule {
            is_http_403: false,
            is_http_429: false,
            failure_threshold: policy.recoverable_streak_threshold,
            cooldown_duration_ms: policy.recoverable_cooldown_ms,
            score_delta_milli: action_score_delta_milli,
            streak_mode: if global_recoverable {
                V3HealthFailureStreakMode::GenericRecoverable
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
        assert!(evaluate_cooldown_transition(state, V3CooldownOp::EnableNextTrial, &ctx).is_err());
        assert!(evaluate_cooldown_transition(state, V3CooldownOp::PaidDiagnostic, &ctx).is_err());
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

    fn test_action(status: u16, code: &str) -> routecodex_v3_error::V3ProviderFailureAction {
        let irrecoverable = matches!(status, 401..=403);
        let mut action = if irrecoverable {
            routecodex_v3_error::V3ProviderFailureAction {
                class_code: code.to_string(),
                failure_fingerprint: None,
                recovery: routecodex_v3_error::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
                scope: routecodex_v3_error::V3ProviderHealthScope::GlobalProviderKey,
                score_delta_milli: -20,
                failure_threshold: 5,
                cooldown_ms: 3_600_000,
                long_probe_backoff: true,
                advisory_probe: false,
            }
        } else {
            let mut act = routecodex_v3_error::V3ProviderFailureAction::recoverable(code);
            act.failure_threshold = 10;
            act.cooldown_ms = 3_600_000;
            act
        };
        action.failure_fingerprint =
            routecodex_v3_error::build_v3_provider_global_error_fingerprint(status).unwrap();
        action
    }

    use crate::health::V3ProviderAvailabilityReader;
    #[test]
    fn b3_ordinary_429_caps_at_60s_timer_auto_recovers_and_never_pollutes_5xx_streak() {
        let store = crate::V3ProviderHealthStore::default();
        let base_ms = 1_700_000_000_000u64;
        // 11 ordinary 429s spanning > 120s trigger the 60s cap (never 1h, never probe_pending).
        for idx in 0..11u64 {
            let now = base_ms + idx * 15_000;
            let action = test_action(429, "rate_limit_error");
            let _ = store
                .record_provider_failure_action_for_interface(
                    "p1", "resp", "k1", "m1", &action, now,
                )
                .unwrap();
        }
        let end_ms = base_ms + 10 * 15_000;
        let blocked =
            store.availability_for_interface("p1", "resp", Some("k1"), Some("m1"), end_ms + 1_000);
        assert!(!blocked.available, "429 must be in <= 60s timer cooldown");
        assert!(
            !blocked
                .blocked_scopes
                .iter()
                .any(|s| s == "provider_cooldown_probe_pending"),
            "ordinary 429 must never enter probe_pending: {:?}",
            blocked.blocked_scopes
        );
        // After 60_001ms it auto-recovers without probing!
        let recovered =
            store.availability_for_interface("p1", "resp", Some("k1"), Some("m1"), end_ms + 60_001);
        assert!(
            recovered.available,
            "ordinary 429 must auto-recover after 60s"
        );

        // 9 ordinary 429s followed by 1 HTTP 500 must NOT trigger 1h 5xx cooldown.
        let store2 = crate::V3ProviderHealthStore::default();
        for idx in 0..9u64 {
            let action = test_action(429, "rate_limit_error");
            let _ = store2
                .record_provider_failure_action_for_interface(
                    "p2",
                    "resp",
                    "k1",
                    "m1",
                    &action,
                    base_ms + idx * 1_000,
                )
                .unwrap();
        }
        let action_500 = test_action(500, "internal_server_error");
        let _ = store2
            .record_provider_failure_action_for_interface(
                "p2",
                "resp",
                "k1",
                "m1",
                &action_500,
                base_ms + 10_000,
            )
            .unwrap();
        let still_ok = store2.availability_for_interface(
            "p2",
            "resp",
            Some("k1"),
            Some("m1"),
            base_ms + 10_001,
        );
        assert!(
            still_ok.available,
            "9x 429 + 1x 500 must not trigger 5xx 1h cooldown"
        );
    }

    #[test]
    fn b1_b2_mixed_401_402_403_share_five_streak_for_one_hour_cooldown() {
        let store = crate::V3ProviderHealthStore::default();
        let base_ms = 1_700_000_000_000u64;
        let sequence = [
            (401, "provider_http_401"),
            (403, "provider_http_403"),
            (402, "provider_http_402"),
            (403, "permission_error"),
        ];
        for (idx, (status, code)) in sequence.iter().enumerate() {
            let action = test_action(*status, code);
            let _ = store
                .record_provider_failure_action_for_interface(
                    "p3",
                    "resp",
                    "k1",
                    "m1",
                    &action,
                    base_ms + (idx as u64) * 1_000,
                )
                .unwrap();
            let avail = store.availability_for_interface(
                "p3",
                "resp",
                Some("k1"),
                Some("m1"),
                base_ms + (idx as u64) * 1_000 + 1,
            );
            assert!(avail.available, "first 4 auth/quota failures must not cool");
        }
        let fifth = test_action(401, "provider_http_401");
        let _ = store
            .record_provider_failure_action_for_interface(
                "p3",
                "resp",
                "k1",
                "m1",
                &fifth,
                base_ms + 5_000,
            )
            .unwrap();
        let cooled =
            store.availability_for_interface("p3", "resp", Some("k1"), Some("m1"), base_ms + 6_000);
        assert!(
            !cooled.available,
            "5th consecutive 401/402/403 must enter 1h cooldown"
        );
    }
}
