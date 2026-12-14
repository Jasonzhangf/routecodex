//! Pure zero-IO FSM operator for Target Bucket Scheduling,
//! driven by `routecodex_v3_config::table_fsm::TableFsmSpec`.

use routecodex_v3_config::table_fsm::{
    decide_one, ordered, DecisionError, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};
use serde::{Deserialize, Serialize};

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

fn require_bucket(ctx: &V3TargetSchedulerOpContext) -> Result<(), String> {
    if ctx.has_bucket {
        Ok(())
    } else {
        Err("no eligible bucket remaining".into())
    }
}

fn affinity_eligible(ctx: &V3TargetSchedulerOpContext) -> bool {
    !ctx.is_active_pool && ctx.has_session_id && ctx.route_affinity_enabled
}

const TARGET_SCHEDULER_FSM: TableFsmSpec<
    V3TargetSchedulerState,
    V3TargetSchedulerOp,
    V3TargetSchedulerOpContext,
    V3TargetSchedulerTransitionPlan,
> = TableFsmSpec {
    is_terminal: |s| !matches!(s, V3TargetSchedulerState::ScanningBuckets),
    terminal_reason: "scheduler already reached terminal state",
    rules: &[
        TableFsmOpRule {
            op: V3TargetSchedulerOp::SelectActiveKey,
            guard: |_, c| {
                require_bucket(c)?;
                if c.is_active_pool && c.active_selection_available {
                    Ok(())
                } else {
                    Err("active key selection requires an active pool with an available key".into())
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::ActiveKeyQueue,
            },
        },
        TableFsmOpRule {
            op: V3TargetSchedulerOp::DropUnavailableActiveBucket,
            guard: |_, c| {
                require_bucket(c)?;
                if c.is_active_pool && !c.active_selection_available {
                    Ok(())
                } else {
                    Err("bucket drop only applies when an active pool has no available key".into())
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::DropBucketAndContinue,
        },
        TableFsmOpRule {
            op: V3TargetSchedulerOp::SelectRouteAffinitySticky,
            guard: |_, c| {
                require_bucket(c)?;
                if affinity_eligible(c) && c.sticky_affinity_hit {
                    Ok(())
                } else {
                    Err("sticky route affinity requires non-active pool, session_id, affinity enabled, and hit".into())
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinitySticky,
            },
        },
        TableFsmOpRule {
            op: V3TargetSchedulerOp::SelectRouteAffinityHrw,
            guard: |_, c| {
                require_bucket(c)?;
                if affinity_eligible(c) && !c.sticky_affinity_hit {
                    Ok(())
                } else {
                    Err("HRW route affinity requires non-active pool, session_id, affinity enabled, and no sticky hit".into())
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinityHrw,
            },
        },
        TableFsmOpRule {
            op: V3TargetSchedulerOp::SelectDeterministicWeighted,
            guard: |_, c| {
                require_bucket(c)?;
                if !c.is_active_pool && !affinity_eligible(c) {
                    Ok(())
                } else {
                    Err(
                        "weighted sampling applies to non-active pools without route affinity"
                            .into(),
                    )
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::DeterministicWeightedSample,
            },
        },
        TableFsmOpRule {
            op: V3TargetSchedulerOp::ExhaustTarget,
            guard: |_, c| {
                if !c.has_bucket {
                    Ok(())
                } else {
                    Err("eligible buckets still remain".into())
                }
            },
            plan: |_, _| V3TargetSchedulerTransitionPlan::ExhaustTarget,
        },
    ],
    apply: |_, plan| match *plan {
        V3TargetSchedulerTransitionPlan::SelectCandidate { strategy } => {
            V3TargetSchedulerState::Selected { strategy }
        }
        V3TargetSchedulerTransitionPlan::DropBucketAndContinue => {
            V3TargetSchedulerState::ScanningBuckets
        }
        V3TargetSchedulerTransitionPlan::ExhaustTarget => V3TargetSchedulerState::TargetExhausted,
    },
};

pub fn enabled_target_scheduler_operations(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> Vec<V3TargetSchedulerEnabledOp> {
    TARGET_SCHEDULER_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_target_scheduler_transition(
    state: V3TargetSchedulerState,
    op: V3TargetSchedulerOp,
    ctx: &V3TargetSchedulerOpContext,
) -> Result<V3TargetSchedulerTransitionPlan, String> {
    TARGET_SCHEDULER_FSM.evaluate(state, op, ctx)
}

pub fn apply_target_scheduler_transition(
    state: V3TargetSchedulerState,
    plan: &V3TargetSchedulerTransitionPlan,
) -> V3TargetSchedulerState {
    TARGET_SCHEDULER_FSM.apply(state, plan)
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

pub(super) fn resolve_health_block(
    available: bool,
    manual: bool,
    scopes: &[String],
    deadline: Option<u64>,
) -> V3HealthBlockKind {
    const AUTOMATIC: &[&str] = &[
        "provider_key_health_cooldown",
        "provider_cooldown_probe_pending",
    ];
    type Rule = (
        bool,
        (Option<bool>, Option<bool>),
        fn(u64) -> V3HealthBlockKind,
    );
    const HARD: fn(u64) -> V3HealthBlockKind = |_| V3HealthBlockKind::HardBlocked;
    const CLEAR: fn(u64) -> V3HealthBlockKind = |_| V3HealthBlockKind::None;
    const AUTOMATIC_COOLDOWN: fn(u64) -> V3HealthBlockKind =
        |until_ms| V3HealthBlockKind::RevivableAutoCooldown { until_ms };
    // @table:decisions object=HealthBlock module=virtual-router-target
    const RULES: &[Rule] = &[
        (true, (None, None), HARD),
        (false, (Some(true), None), CLEAR),
        (false, (Some(false), Some(true)), AUTOMATIC_COOLDOWN),
        (false, (Some(false), Some(false)), HARD),
    ];
    let automatic = !scopes.is_empty()
        && scopes
            .iter()
            .all(|scope| ordered(AUTOMATIC, |name| *name == scope).is_some());
    decide_one(
        RULES,
        |(held, (ready, auto_only), _)| {
            *held == manual
                && ready.is_none_or(|r| r == available)
                && auto_only.is_none_or(|a| a == automatic)
        },
        |row| (row.2)(deadline.unwrap_or(0)),
    )
    .expect("one health block classification")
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
    pub attempt_count: u8,
    pub within_estimated_turn_limit: bool,
    pub account_rotation_current: bool,
    pub active_pool_selectable: bool,
    pub within_availability_window: bool,
    pub in_flight: usize,
    pub max_in_flight: u32,
    pub health_available: bool,
    pub health_block_kind: V3HealthBlockKind,
}

impl Default for V3CandidateLiveFacts {
    fn default() -> Self {
        Self {
            provider_enabled: true,
            interface_enabled: true,
            supports_request_protocol_constraint: true,
            request_provider_exclusion: V3ScopedFactState::NotApplicable,
            undispatched_identity_or_episode: V3ScopedFactState::NotApplicable,
            session_compact_gate: V3ScopedFactState::NotApplicable,
            attempt_count: 0,
            within_estimated_turn_limit: true,
            account_rotation_current: true,
            active_pool_selectable: true,
            within_availability_window: true,
            in_flight: 0,
            max_in_flight: 0,
            health_available: true,
            health_block_kind: V3HealthBlockKind::None,
        }
    }
}

type CandidateEligibilityRule = (
    &'static str,
    fn(&V3CandidateLiveFacts) -> bool,
    V3CandidateEligibilityVerdict,
);

use V3CandidateEligibilityVerdict as Verdict;
// @table:decisions object=TargetCandidate module=virtual-router-target
const CANDIDATE_ELIGIBILITY_RULES: &[CandidateEligibilityRule] = &[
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
        "candidate_attempt_count_excluded",
        |f| f.attempt_count >= super::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST,
        Verdict::ExcludedAttemptOrKey,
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

pub fn resolve_candidate_eligibility(
    facts: &V3CandidateLiveFacts,
) -> V3CandidateEligibilityVerdict {
    ordered(CANDIDATE_ELIGIBILITY_RULES, |(_, matches, _)| {
        matches(facts)
    })
    .expect("candidate eligibility requires a terminal row")
    .2
}

#[derive(Clone, Copy)]
pub(super) struct RevivalPermission {
    pub allow: bool,
    pub mark_revival: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3DispatchAuthorization {
    Reject,
    Dispatch,
    AcquireTrial,
}

/// Current health is the refreshed eligible projection. It is absent for
/// a rejected occurrence and false only for an admitted automatic cooldown.
pub fn authorize_dispatch(
    selected_via_revival: bool,
    current_health: Option<bool>,
    normal_alternative: bool,
) -> V3DispatchAuthorization {
    use V3DispatchAuthorization::{AcquireTrial, Dispatch, Reject};
    // A missing occurrence has lost eligibility. Some(false) means that it
    // survived the eligibility rules only by automatic cooldown revival.
    type Facts = (bool, Option<bool>, bool);
    type Rule = (fn(Facts) -> bool, V3DispatchAuthorization);
    // @table:decisions object=TargetDispatch module=virtual-router-target
    const RULES: &[Rule] = &[
        (|(_, health, _)| health.is_none(), Reject),
        (|facts| matches!(facts, (true, Some(_), true)), Reject),
        (|facts| matches!(facts, (false, Some(false), _)), Reject),
        (
            |facts| matches!(facts, (true, Some(false), false)),
            Dispatch,
        ),
        (
            |facts| matches!(facts, (false, Some(true), _) | (true, Some(true), false)),
            AcquireTrial,
        ),
    ];
    decide_one(
        RULES,
        |(matches, _)| matches((selected_via_revival, current_health, normal_alternative)),
        |row| row.1,
    )
    .expect("one dispatch authorization per observed occurrence")
}

pub(super) fn revival_permission(
    admitted_count: usize,
    has_normal: bool,
    manual_entry: bool,
) -> RevivalPermission {
    // Single admitted identity, normal alternative, manual entry, permission.
    const UNMARKED: RevivalPermission = RevivalPermission {
        allow: true,
        mark_revival: false,
    };
    const SKIP: RevivalPermission = RevivalPermission {
        allow: false,
        mark_revival: false,
    };
    const REVIVE: RevivalPermission = RevivalPermission {
        allow: true,
        mark_revival: true,
    };
    type Rule = (bool, (Option<bool>, Option<bool>), RevivalPermission);
    // @table:decisions object=CooldownSelection module=virtual-router-target
    const RULES: &[Rule] = &[
        (true, (None, None), UNMARKED),
        (false, (Some(true), None), SKIP),
        (false, (Some(false), Some(true)), UNMARKED),
        (false, (Some(false), Some(false)), REVIVE),
    ];
    decide_one(
        RULES,
        |(single, (normal, manual), _)| {
            *single == (admitted_count == 1)
                && normal.is_none_or(|value| value == has_normal)
                && manual.is_none_or(|value| value == manual_entry)
        },
        |row| row.2,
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

#[derive(Clone, Copy)]
struct RevivalRule {
    matches: fn(RevivalFacts) -> bool,
    plan: fn(RevivalFacts) -> V3CooldownRevivalDecision,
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

const fn revival_rule(
    matches: fn(RevivalFacts) -> bool,
    plan: fn(RevivalFacts) -> V3CooldownRevivalDecision,
) -> RevivalRule {
    RevivalRule { matches, plan }
}

use V3CandidateEligibilityVerdict::{Eligible, HealthBlocked};
use V3HealthBlockKind::{HardBlocked, None as NoBlock, RevivableAutoCooldown};
// @table:decisions object=CooldownRevival module=virtual-router-target
const REVIVAL_RULES: &[RevivalRule] = &[
    revival_rule(
        |facts| facts.0 == Eligible,
        |_| V3CooldownRevivalDecision::AdmittedNormal,
    ),
    revival_rule(
        |facts| matches!(facts, (HealthBlocked, RevivableAutoCooldown { .. }, true)),
        admit_revival,
    ),
    revival_rule(
        |facts| matches!(facts, (HealthBlocked, RevivableAutoCooldown { .. }, false)),
        reject_revival,
    ),
    revival_rule(
        |facts| matches!(facts, (HealthBlocked, HardBlocked | NoBlock, _)),
        reject_revival,
    ),
    revival_rule(
        |facts| !matches!(facts.0, Eligible | HealthBlocked),
        reject_revival,
    ),
];

fn decide_revival(
    rules: &[RevivalRule],
    facts: RevivalFacts,
) -> Result<V3CooldownRevivalDecision, DecisionError> {
    decide_one(rules, |row| (row.matches)(facts), |row| (row.plan)(facts))
}

pub fn resolve_cooldown_revival_decision(
    base_verdict: V3CandidateEligibilityVerdict,
    health_block_kind: V3HealthBlockKind,
    allow_auto_cooldown_revival: bool,
) -> V3CooldownRevivalDecision {
    decide_revival(
        REVIVAL_RULES,
        (base_verdict, health_block_kind, allow_auto_cooldown_revival),
    )
    .expect("each candidate must match exactly one static cooldown revival rule")
}

pub fn resolve_bucket_selection_action(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    let spec = &TARGET_SCHEDULER_FSM;
    decide_one(
        spec.rules,
        |row| !(spec.is_terminal)(state) && (row.guard)(state, ctx).is_ok(),
        |row| (row.plan)(state, ctx),
    )
    .expect("bucket selection requires exactly one enabled transition")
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
    fn active_pool_never_falls_through_to_affinity_or_weighted_sample() {
        let unavailable_active = V3TargetSchedulerOpContext {
            has_bucket: true,
            is_active_pool: true,
            active_selection_available: false,
            has_session_id: true,
            route_affinity_enabled: true,
            sticky_affinity_hit: true,
        };
        assert_eq!(
            resolve_bucket_selection_action(
                V3TargetSchedulerState::ScanningBuckets,
                &unavailable_active
            ),
            V3TargetSchedulerTransitionPlan::DropBucketAndContinue
        );
        let available_active = V3TargetSchedulerOpContext {
            active_selection_available: true,
            ..unavailable_active
        };
        assert_eq!(
            resolve_bucket_selection_action(
                V3TargetSchedulerState::ScanningBuckets,
                &available_active
            ),
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::ActiveKeyQueue
            }
        );
    }

    #[test]
    fn non_active_pool_selects_sticky_then_hrw_then_weighted_sample() {
        let sticky_ctx = V3TargetSchedulerOpContext {
            has_bucket: true,
            is_active_pool: false,
            active_selection_available: false,
            has_session_id: true,
            route_affinity_enabled: true,
            sticky_affinity_hit: true,
        };
        assert_eq!(
            resolve_bucket_selection_action(V3TargetSchedulerState::ScanningBuckets, &sticky_ctx),
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinitySticky
            }
        );
        let hrw_ctx = V3TargetSchedulerOpContext {
            sticky_affinity_hit: false,
            ..sticky_ctx
        };
        assert_eq!(
            resolve_bucket_selection_action(V3TargetSchedulerState::ScanningBuckets, &hrw_ctx),
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinityHrw
            }
        );
        let weighted_ctx = V3TargetSchedulerOpContext {
            route_affinity_enabled: false,
            ..hrw_ctx
        };
        assert_eq!(
            resolve_bucket_selection_action(V3TargetSchedulerState::ScanningBuckets, &weighted_ctx),
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::DeterministicWeightedSample
            }
        );
    }

    #[test]
    fn revival_permission_row_controls_admission_and_contract_errors_are_distinct() {
        let facts = (
            V3CandidateEligibilityVerdict::HealthBlocked,
            V3HealthBlockKind::RevivableAutoCooldown { until_ms: 123 },
            true,
        );
        let mut rules = REVIVAL_RULES.to_vec();
        let index =
            routecodex_v3_config::table_fsm::position(&rules, |row| (row.matches)(facts)).unwrap();
        rules[index].plan = reject_revival;
        assert_eq!(
            decide_revival(&rules, facts),
            Ok(V3CooldownRevivalDecision::Rejected(facts.0))
        );
        rules.push(REVIVAL_RULES[index]);
        assert_eq!(decide_revival(&rules, facts), Err(DecisionError::Ambiguous));
        rules.pop();
        rules.remove(index);
        assert_eq!(decide_revival(&rules, facts), Err(DecisionError::NoMatch));
    }

    #[test]
    fn request_exclusion_wins_over_concurrency_and_revival() {
        let facts = V3CandidateLiveFacts {
            request_provider_exclusion: V3ScopedFactState::Blocked,
            max_in_flight: 1,
            in_flight: 1,
            health_available: false,
            health_block_kind: V3HealthBlockKind::RevivableAutoCooldown { until_ms: 39 },
            ..Default::default()
        };
        let verdict = resolve_candidate_eligibility(&facts);
        assert_eq!(
            verdict,
            V3CandidateEligibilityVerdict::ProviderExcludedForRequest
        );
        assert_eq!(
            resolve_cooldown_revival_decision(verdict, facts.health_block_kind, true),
            V3CooldownRevivalDecision::Rejected(verdict)
        );
    }

    #[test]
    fn candidate_eligibility_table_switches_on_concurrency_saturation_before_health() {
        let base = V3CandidateLiveFacts {
            in_flight: 2,
            max_in_flight: 3,
            ..V3CandidateLiveFacts::default()
        };
        assert_eq!(
            resolve_candidate_eligibility(&base),
            V3CandidateEligibilityVerdict::Eligible
        );
        assert_eq!(
            resolve_candidate_eligibility(&V3CandidateLiveFacts {
                in_flight: 3,
                ..base
            }),
            V3CandidateEligibilityVerdict::ConcurrencySaturated
        );
        assert_eq!(
            resolve_candidate_eligibility(&V3CandidateLiveFacts {
                request_provider_exclusion: V3ScopedFactState::Unknown,
                ..base
            }),
            V3CandidateEligibilityVerdict::ProviderExcludedForRequest
        );
        assert_eq!(
            resolve_cooldown_revival_decision(
                V3CandidateEligibilityVerdict::ActivePoolUnselectable,
                V3HealthBlockKind::RevivableAutoCooldown { until_ms: 123 },
                true
            ),
            V3CooldownRevivalDecision::Rejected(
                V3CandidateEligibilityVerdict::ActivePoolUnselectable
            )
        );
    }
}
