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
    RateLimit,
    PolicyRule(&'a str),
    Http403,
    ImmediateAuth,
    GenericRecoverable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3HealthFailureRule<'a> {
    pub(crate) failure_threshold: u32,
    pub(crate) cooldown_duration_ms: u64,
    pub(crate) score_delta_milli: i32,
    pub(crate) streak_mode: V3HealthFailureStreakMode<'a>,
    pub(crate) updates_history: bool,
}

#[derive(Clone, Copy)]
enum HealthParameters {
    Matched,
    Neutral,
    Http403(V3HealthFailureStreakMode<'static>),
    ImmediateAuth,
    RateLimit,
    Recoverable(V3HealthFailureStreakMode<'static>),
}

type HealthParametersRow = (
    Option<super::V3ProviderRecoveryKind>,
    Option<super::V3ProviderHealthScope>,
    Option<u16>,
    bool,
    HealthParameters,
);

const GLOBAL_SCOPE: Option<super::V3ProviderHealthScope> =
    Some(super::V3ProviderHealthScope::GlobalProviderKey);
const COUNTED_RECOVERY: Option<super::V3ProviderRecoveryKind> =
    Some(super::V3ProviderRecoveryKind::RecoverableCounted);

// @table:decisions object=ProviderFailure module=provider-health
const HEALTH_PARAMETERS_RULES: &[HealthParametersRow] = &[
    (None, GLOBAL_SCOPE, None, true, HealthParameters::Matched),
    (
        Some(super::V3ProviderRecoveryKind::NotProviderHealth),
        None,
        None,
        true,
        HealthParameters::Matched,
    ),
    (
        Some(super::V3ProviderRecoveryKind::NotProviderHealth),
        None,
        None,
        false,
        HealthParameters::Neutral,
    ),
    (
        Some(super::V3ProviderRecoveryKind::HealthNeutralTransient),
        None,
        None,
        false,
        HealthParameters::Neutral,
    ),
    (
        Some(super::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown),
        None,
        None,
        false,
        HealthParameters::ImmediateAuth,
    ),
    (
        COUNTED_RECOVERY,
        None,
        Some(429),
        false,
        HealthParameters::RateLimit,
    ),
    (
        COUNTED_RECOVERY,
        GLOBAL_SCOPE,
        Some(403),
        false,
        HealthParameters::Http403(V3HealthFailureStreakMode::Http403),
    ),
    (
        COUNTED_RECOVERY,
        None,
        Some(403),
        false,
        HealthParameters::Http403(V3HealthFailureStreakMode::None),
    ),
    (
        COUNTED_RECOVERY,
        GLOBAL_SCOPE,
        None,
        false,
        HealthParameters::Recoverable(V3HealthFailureStreakMode::GenericRecoverable),
    ),
    (
        COUNTED_RECOVERY,
        None,
        None,
        false,
        HealthParameters::Recoverable(V3HealthFailureStreakMode::None),
    ),
];

/// Explicit directives precede classification, and status-specific rows
/// precede the generic recoverable action. None in an input column means any.
fn health_parameters_from_rules(
    rules: &[HealthParametersRow],
    recovery: super::V3ProviderRecoveryKind,
    scope: super::V3ProviderHealthScope,
    status: Option<u16>,
    has_policy: bool,
) -> HealthParameters {
    routecodex_v3_config::table_fsm::ordered(rules, |(kind, target, http, needs_policy, _)| {
        kind.is_none_or(|k| k == recovery)
            && target.is_none_or(|s| s == scope)
            && http.is_none_or(|code| Some(code) == status)
            && (!needs_policy || has_policy)
    })
    .expect("provider health table must cover each recovery kind")
    .4
}

pub(crate) fn resolve_provider_failure_health_rule<'a>(
    recovery: super::V3ProviderRecoveryKind,
    scope: super::V3ProviderHealthScope,
    http_status: Option<u16>,
    matched_policy: Option<super::V3ProviderMatchedPolicyRule<'a>>,
    default_cooldown_ms: u64,
) -> V3HealthFailureRule<'a> {
    resolve_provider_failure_health_rule_from_rules(
        HEALTH_PARAMETERS_RULES,
        recovery,
        scope,
        http_status,
        matched_policy,
        default_cooldown_ms,
    )
}

fn resolve_provider_failure_health_rule_from_rules<'a>(
    rules: &[HealthParametersRow],
    recovery: super::V3ProviderRecoveryKind,
    scope: super::V3ProviderHealthScope,
    http_status: Option<u16>,
    matched_policy: Option<super::V3ProviderMatchedPolicyRule<'a>>,
    default_cooldown_ms: u64,
) -> V3HealthFailureRule<'a> {
    let policy = routecodex_v3_config::internal::v3_internal_health_policy();
    match health_parameters_from_rules(
        rules,
        recovery,
        scope,
        http_status,
        matched_policy.is_some(),
    ) {
        HealthParameters::Matched => {
            let rule = matched_policy.expect("matched health directive must be present");
            V3HealthFailureRule {
                failure_threshold: rule.failure_threshold,
                cooldown_duration_ms: rule.cooldown_ms.max(1),
                score_delta_milli: policy.recoverable_score_delta_milli,
                streak_mode: V3HealthFailureStreakMode::PolicyRule(rule.policy_id),
                updates_history: true,
            }
        }
        HealthParameters::Neutral => V3HealthFailureRule {
            failure_threshold: 0,
            cooldown_duration_ms: default_cooldown_ms,
            score_delta_milli: 0,
            streak_mode: V3HealthFailureStreakMode::None,
            updates_history: false,
        },
        HealthParameters::ImmediateAuth => V3HealthFailureRule {
            failure_threshold: policy.auth_quota_streak_threshold,
            cooldown_duration_ms: policy.auth_quota_cooldown_ms,
            score_delta_milli: policy.auth_quota_score_delta_milli,
            streak_mode: V3HealthFailureStreakMode::ImmediateAuth,
            updates_history: true,
        },
        HealthParameters::Http403(streak_mode) => V3HealthFailureRule {
            failure_threshold: policy.http_403_streak_threshold,
            cooldown_duration_ms: policy.auth_quota_cooldown_ms,
            score_delta_milli: policy.recoverable_score_delta_milli,
            streak_mode,
            updates_history: true,
        },
        HealthParameters::RateLimit => V3HealthFailureRule {
            failure_threshold: policy.recoverable_streak_threshold,
            cooldown_duration_ms: policy.recoverable_cooldown_ms,
            score_delta_milli: policy
                .recoverable_score_delta_milli
                .min(policy.rate_limit_429_score_delta_milli),
            streak_mode: V3HealthFailureStreakMode::RateLimit,
            updates_history: true,
        },
        HealthParameters::Recoverable(streak_mode) => V3HealthFailureRule {
            failure_threshold: policy.recoverable_streak_threshold,
            cooldown_duration_ms: policy.recoverable_cooldown_ms,
            score_delta_milli: policy.recoverable_score_delta_milli,
            streak_mode,
            updates_history: true,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EpisodePlan {
    Observe,
    Start { business_trial: bool },
}

type EpisodePlanRow = (
    bool,
    Option<bool>,
    Option<Option<bool>>,
    Option<bool>,
    Option<bool>,
    EpisodePlan,
);

// @table:decisions object=ProviderEpisodeStart module=provider-health
#[rustfmt::skip]
const EPISODE_PLAN_RULES: &[EpisodePlanRow] = &[
    (false, None,        None,              None,        None,        EpisodePlan::Observe),
    (true,  Some(true),  None,              None,        None,        EpisodePlan::Observe),
    (true,  Some(false), Some(Some(false)), None,        None,        EpisodePlan::Observe),
    (true,  Some(false), Some(Some(true)),  None,        None,        EpisodePlan::Start { business_trial: true }),
    (true,  Some(false), Some(None),        Some(false), None,        EpisodePlan::Observe),
    (true,  Some(false), Some(None),        Some(true),  Some(false), EpisodePlan::Start { business_trial: false }),
    (true,  Some(false), Some(None),        Some(true),  Some(true),  EpisodePlan::Start { business_trial: true }),
];

/// A rate-limit observation has its own clock and count. Only the absence
/// of that observation makes the ordinary or policy streak authoritative.
pub(super) fn episode_plan(
    scope: super::V3ProviderHealthScope,
    active: bool,
    rate_limit: Option<bool>,
    streak: u32,
    rule: &V3HealthFailureRule<'_>,
) -> EpisodePlan {
    episode_plan_from_rules(EPISODE_PLAN_RULES, scope, active, rate_limit, streak, rule)
        .expect("each provider observation has exactly one episode plan")
}

fn episode_plan_from_rules(
    rules: &[EpisodePlanRow],
    scope: super::V3ProviderHealthScope,
    active: bool,
    rate_limit: Option<bool>,
    streak: u32,
    rule: &V3HealthFailureRule<'_>,
) -> Result<EpisodePlan, routecodex_v3_config::table_fsm::DecisionError> {
    use super::V3ProviderHealthScope::GlobalProviderKey;
    routecodex_v3_config::table_fsm::decide_one(
        rules,
        |(global, existing, rate, threshold, long, _)| {
            *global == (scope == GlobalProviderKey)
                && existing.is_none_or(|v| v == active)
                && rate.is_none_or(|v| v == rate_limit)
                && threshold.is_none_or(|v| v == (streak >= rule.failure_threshold))
                && long.is_none_or(|v| {
                    v == (rule.cooldown_duration_ms
                        >= routecodex_v3_config::internal::v3_internal_health_policy()
                            .recoverable_cooldown_ms)
                })
        },
        |row| row.5,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_policy_precedence_preserves_scope_and_override() {
        use super::super::V3ProviderHealthScope::{
            GlobalProviderKey as Global, SessionProviderKey as Session,
        };
        use super::super::V3ProviderRecoveryKind::{
            HealthNeutralTransient, NotProviderHealth, RecoverableCounted,
        };
        use V3HealthFailureStreakMode as Mode;
        let matched = Some(super::super::V3ProviderMatchedPolicyRule {
            policy_id: "matched",
            failure_threshold: 7,
            cooldown_ms: 123,
        });
        for (kind, scope, status, policy, expected) in [
            (
                NotProviderHealth,
                Session,
                403,
                matched,
                Mode::PolicyRule("matched"),
            ),
            (HealthNeutralTransient, Session, 429, matched, Mode::None),
            (
                RecoverableCounted,
                Global,
                429,
                matched,
                Mode::PolicyRule("matched"),
            ),
            (RecoverableCounted, Session, 429, matched, Mode::RateLimit),
            (RecoverableCounted, Session, 403, None, Mode::None),
            (RecoverableCounted, Global, 403, None, Mode::Http403),
            (
                RecoverableCounted,
                Global,
                500,
                None,
                Mode::GenericRecoverable,
            ),
        ] {
            let rule =
                resolve_provider_failure_health_rule(kind, scope, Some(status), policy, 1_000);
            assert_eq!(rule.streak_mode, expected, "{kind:?} {scope:?} {status}");
        }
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
        let irrecoverable = matches!(status, 401 | 402);
        let mut action = if irrecoverable {
            routecodex_v3_error::V3ProviderFailureAction {
                class_code: code.to_string(),
                failure_fingerprint: None,
                recovery: routecodex_v3_error::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
                scope: routecodex_v3_error::V3ProviderHealthScope::GlobalProviderKey,
            }
        } else {
            routecodex_v3_error::V3ProviderFailureAction::recoverable(code)
        };
        action.failure_fingerprint =
            routecodex_v3_error::build_v3_provider_global_error_fingerprint(status).unwrap();
        action
    }

    use crate::health::V3ProviderAvailabilityReader;
    #[test]
    fn sustained_429_uses_business_trial_and_never_pollutes_5xx_streak() {
        let store = crate::V3ProviderHealthStore::default();
        let base_ms = 1_700_000_000_000u64;
        // Ten 429s beyond the short window do not cool. The eleventh does.
        for idx in 0..11u64 {
            let now = base_ms + idx * 15_000;
            let action = test_action(429, "rate_limit_error");
            let observed = store
                .record_provider_failure_action_for_interface(
                    "p1", "resp", "k1", "m1", &action, now,
                )
                .unwrap();
            assert_eq!(observed.cooldown, idx == 10);
        }
        let end_ms = base_ms + 10 * 15_000;
        let blocked =
            store.availability_for_interface("p1", "resp", Some("k1"), Some("m1"), end_ms + 1_000);
        assert!(!blocked.available);
        assert!(
            !store
                .availability_for_interface(
                    "p1",
                    "resp",
                    Some("k1"),
                    Some("m1"),
                    end_ms + 3_599_999
                )
                .available
        );
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p1",
                    "resp",
                    Some("k1"),
                    Some("m1"),
                    end_ms + 3_600_000
                )
                .unwrap(),
            crate::V3ProviderBusinessRecoveryAcquisition::Acquired(_)
        ));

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
    fn account_auth_and_403_wait_for_five_consecutive_failures_and_interrupt_on_other_errors() {
        let base_ms = 1_700_000_000_000u64;
        for (status, code, threshold) in [
            (401, "provider_http_401", 5),
            (402, "provider_http_402", 5),
            (403, "provider_http_403", 5),
            (403, "permission_error", 5),
        ] {
            let store = crate::V3ProviderHealthStore::default();
            for count in 1..=threshold {
                let now = base_ms + count;
                let projection = store
                    .record_provider_failure_action_for_interface(
                        "p3",
                        "resp",
                        "k1",
                        "m1",
                        &test_action(status, code),
                        now,
                    )
                    .unwrap();
                assert_eq!(projection.failure_streak, count as u32);
                assert_eq!(
                    projection.cooldown_until_ms,
                    (count == threshold).then_some(now + 3_600_000)
                );
            }
        }

        // 4x HTTP 500 + 1x HTTP 401 must stay at streak=1 without 1h cooldown.
        let interrupted_by_500 = crate::V3ProviderHealthStore::default();
        for offset in 1..=4u64 {
            let p = interrupted_by_500
                .record_provider_failure_action_for_interface(
                    "p3",
                    "resp",
                    "k1",
                    "m1",
                    &test_action(500, "provider_http_500"),
                    base_ms + offset,
                )
                .unwrap();
            assert_eq!(p.cooldown_until_ms, None);
        }
        let after_500 = interrupted_by_500
            .record_provider_failure_action_for_interface(
                "p3",
                "resp",
                "k1",
                "m1",
                &test_action(401, "provider_http_401"),
                base_ms + 5,
            )
            .unwrap();
        assert_eq!(after_500.failure_streak, 1);
        assert_eq!(after_500.cooldown_until_ms, None);

        // 4x HTTP 401 + 1x business success + 1x HTTP 401 must reset and not cool down.
        let interrupted_by_success = crate::V3ProviderHealthStore::default();
        for offset in 1..=4u64 {
            let p = interrupted_by_success
                .record_provider_failure_action_for_interface(
                    "p3",
                    "resp",
                    "k1",
                    "m1",
                    &test_action(401, "provider_http_401"),
                    base_ms + offset,
                )
                .unwrap();
            assert_eq!(p.cooldown_until_ms, None);
        }
        interrupted_by_success
            .record_provider_key_success_for_interface("p3", "resp", "k1", "m1", base_ms + 5)
            .unwrap();
        let after_success = interrupted_by_success
            .record_provider_failure_action_for_interface(
                "p3",
                "resp",
                "k1",
                "m1",
                &test_action(401, "provider_http_401"),
                base_ms + 6,
            )
            .unwrap();
        assert_eq!(after_success.failure_streak, 1);
        assert_eq!(after_success.cooldown_until_ms, None);
    }

    #[test]
    fn table_mutation_drives_cooldown_fsm_failure_rule_and_episode_plan_and_conflicts_reject() {
        use super::super::V3ProviderHealthScope::GlobalProviderKey;
        use super::super::V3ProviderRecoveryKind::RecoverableCounted;
        use routecodex_v3_config::table_fsm::DecisionError;

        // 1. Mutate ProviderFailure table row: 429 switches from RateLimit (10, -30) -> ImmediateAuth (1, -20).
        let base_rule = resolve_provider_failure_health_rule_from_rules(
            HEALTH_PARAMETERS_RULES,
            RecoverableCounted,
            GlobalProviderKey,
            Some(429),
            None,
            3_600_000,
        );
        assert_eq!(base_rule.streak_mode, V3HealthFailureStreakMode::RateLimit);
        assert_eq!(base_rule.failure_threshold, 10);
        assert_eq!(base_rule.score_delta_milli, -30);

        let mut mutated_health_rules = HEALTH_PARAMETERS_RULES.to_vec();
        mutated_health_rules[5].4 = HealthParameters::ImmediateAuth;
        let mutated_rule = resolve_provider_failure_health_rule_from_rules(
            &mutated_health_rules,
            RecoverableCounted,
            GlobalProviderKey,
            Some(429),
            None,
            3_600_000,
        );
        assert_eq!(
            mutated_rule.streak_mode,
            V3HealthFailureStreakMode::ImmediateAuth
        );
        assert_eq!(mutated_rule.failure_threshold, 5);
        assert_eq!(mutated_rule.score_delta_milli, -20);

        // 2. Mutate ProviderEpisodeStart table row and verify ambiguous conflict rejection.
        let rule = V3HealthFailureRule {
            failure_threshold: 10,
            cooldown_duration_ms: 3_600_000,
            score_delta_milli: -30,
            streak_mode: V3HealthFailureStreakMode::RateLimit,
            updates_history: true,
        };
        assert_eq!(
            episode_plan_from_rules(
                EPISODE_PLAN_RULES,
                GlobalProviderKey,
                false,
                Some(true),
                11,
                &rule
            ),
            Ok(EpisodePlan::Start {
                business_trial: true
            })
        );
        let mut mutated_episode_rules = EPISODE_PLAN_RULES.to_vec();
        mutated_episode_rules[3].5 = EpisodePlan::Observe;
        assert_eq!(
            episode_plan_from_rules(
                &mutated_episode_rules,
                GlobalProviderKey,
                false,
                Some(true),
                11,
                &rule
            ),
            Ok(EpisodePlan::Observe)
        );
        let mut ambiguous_episode_rules = EPISODE_PLAN_RULES.to_vec();
        ambiguous_episode_rules.push(EPISODE_PLAN_RULES[3]);
        assert_eq!(
            episode_plan_from_rules(
                &ambiguous_episode_rules,
                GlobalProviderKey,
                false,
                Some(true),
                11,
                &rule
            ),
            Err(DecisionError::Ambiguous)
        );

        // 3. Mutate COOLDOWN_FSM TableFsmSpec and verify duplicate-op conflict rejection.
        const MUTATED_RULES: &[TableFsmOpRule<
            V3CooldownLifecycleState,
            V3CooldownOp,
            V3CooldownOpContext,
            V3CooldownTransitionPlan,
        >] = &[TableFsmOpRule {
            op: V3CooldownOp::Add,
            guard: |_, _| Ok(()),
            plan: |_, c| V3CooldownTransitionPlan::AddCooldown {
                kind: c.kind.unwrap_or(V3CooldownEntryKind::Probe),
                duration_ms: c.duration_ms.unwrap_or(0),
                next_state: V3CooldownLifecycleState::Waiting,
            },
        }];
        let mutated_spec = TableFsmSpec {
            is_terminal: |_| false,
            terminal_reason: "",
            rules: MUTATED_RULES,
            apply: COOLDOWN_FSM.apply,
        };
        let valid_ctx = V3CooldownOpContext {
            kind: Some(V3CooldownEntryKind::Probe),
            has_auth_alias: true,
            has_model_id: true,
            duration_ms: Some(60_000),
        };
        let mutated_plan = mutated_spec
            .evaluate(
                V3CooldownLifecycleState::Routable,
                V3CooldownOp::Add,
                &valid_ctx,
            )
            .unwrap();
        assert_eq!(
            mutated_spec.apply(V3CooldownLifecycleState::Routable, &mutated_plan),
            V3CooldownLifecycleState::Waiting
        );
        const DUPLICATE_RULES: &[TableFsmOpRule<
            V3CooldownLifecycleState,
            V3CooldownOp,
            V3CooldownOpContext,
            V3CooldownTransitionPlan,
        >] = &[
            TableFsmOpRule {
                op: V3CooldownOp::Add,
                guard: |_, _| Ok(()),
                plan: |_, _| V3CooldownTransitionPlan::ScheduleNextTrial {
                    next_state: V3CooldownLifecycleState::Waiting,
                },
            },
            TableFsmOpRule {
                op: V3CooldownOp::Add,
                guard: |_, _| Ok(()),
                plan: |_, _| V3CooldownTransitionPlan::ScheduleNextTrial {
                    next_state: V3CooldownLifecycleState::Blocked,
                },
            },
        ];
        let ambiguous_spec = TableFsmSpec {
            is_terminal: |_| false,
            terminal_reason: "",
            rules: DUPLICATE_RULES,
            apply: COOLDOWN_FSM.apply,
        };
        assert_eq!(
            ambiguous_spec.evaluate(
                V3CooldownLifecycleState::Routable,
                V3CooldownOp::Add,
                &valid_ctx
            ),
            Err("TABLE_RULE_AMBIGUOUS".to_string())
        );
    }
}
