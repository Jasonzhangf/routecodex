//! Pure zero-IO FSM operator for Target Bucket Scheduling,
//! driven by `routecodex_v3_config::table_fsm::TableFsmSpec`.

use routecodex_v3_config::table_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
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

pub struct CandidateEligibilityRule {
    #[allow(dead_code)]
    pub id: &'static str,
    pub matches: fn(&V3CandidateLiveFacts) -> bool,
    pub verdict: V3CandidateEligibilityVerdict,
}

// @table:decisions object=TargetCandidate module=virtual-router-target
pub const CANDIDATE_ELIGIBILITY_RULES: &[CandidateEligibilityRule] = &[
    CandidateEligibilityRule {
        id: "provider_or_interface_disabled",
        matches: |f| !f.provider_enabled || !f.interface_enabled,
        verdict: V3CandidateEligibilityVerdict::ProviderDisabled,
    },
    CandidateEligibilityRule {
        id: "protocol_capability_incompatible",
        matches: |f| !f.supports_request_protocol_constraint,
        verdict: V3CandidateEligibilityVerdict::ProtocolCapabilityIncompatible,
    },
    CandidateEligibilityRule {
        id: "request_provider_excluded",
        matches: |f| f.request_provider_exclusion.is_blocked(),
        verdict: V3CandidateEligibilityVerdict::ProviderExcludedForRequest,
    },
    CandidateEligibilityRule {
        id: "undispatched_identity_or_episode_excluded",
        matches: |f| f.undispatched_identity_or_episode.is_blocked(),
        verdict: V3CandidateEligibilityVerdict::ExcludedAttemptOrKey,
    },
    CandidateEligibilityRule {
        id: "session_blocked_until_compact",
        matches: |f| f.session_compact_gate.is_blocked(),
        verdict: V3CandidateEligibilityVerdict::SessionBlockedUntilCompact,
    },
    CandidateEligibilityRule {
        id: "estimated_turn_limit_exceeded",
        matches: |f| !f.within_estimated_turn_limit,
        verdict: V3CandidateEligibilityVerdict::TurnLimitExceeded,
    },
    CandidateEligibilityRule {
        id: "account_rotation_not_current",
        matches: |f| !f.account_rotation_current,
        verdict: V3CandidateEligibilityVerdict::AccountRotationNotCurrent,
    },
    CandidateEligibilityRule {
        id: "active_pool_unselectable",
        matches: |f| !f.active_pool_selectable,
        verdict: V3CandidateEligibilityVerdict::ActivePoolUnselectable,
    },
    CandidateEligibilityRule {
        id: "availability_window_inactive",
        matches: |f| !f.within_availability_window,
        verdict: V3CandidateEligibilityVerdict::AvailabilityInactive,
    },
    CandidateEligibilityRule {
        id: "concurrency_saturated",
        matches: |f| f.max_in_flight > 0 && f.in_flight >= f.max_in_flight as usize,
        verdict: V3CandidateEligibilityVerdict::ConcurrencySaturated,
    },
    CandidateEligibilityRule {
        id: "health_blocked",
        matches: |f| !f.health_available,
        verdict: V3CandidateEligibilityVerdict::HealthBlocked,
    },
];

pub fn resolve_candidate_eligibility(
    facts: &V3CandidateLiveFacts,
) -> V3CandidateEligibilityVerdict {
    CANDIDATE_ELIGIBILITY_RULES
        .iter()
        .find(|rule| (rule.matches)(facts))
        .map_or(V3CandidateEligibilityVerdict::Eligible, |rule| rule.verdict)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CooldownRevivalDecision {
    AdmittedNormal,
    AdmittedCooldownRevival { cooldown_until_ms: u64 },
    Rejected(V3CandidateEligibilityVerdict),
}

pub fn resolve_cooldown_revival_decision(
    base_verdict: V3CandidateEligibilityVerdict,
    health_block_kind: V3HealthBlockKind,
    allow_auto_cooldown_revival: bool,
) -> V3CooldownRevivalDecision {
    match (base_verdict, health_block_kind, allow_auto_cooldown_revival) {
        (V3CandidateEligibilityVerdict::Eligible, _, _) => {
            V3CooldownRevivalDecision::AdmittedNormal
        }
        (
            V3CandidateEligibilityVerdict::HealthBlocked,
            V3HealthBlockKind::RevivableAutoCooldown { until_ms },
            true,
        ) => V3CooldownRevivalDecision::AdmittedCooldownRevival {
            cooldown_until_ms: until_ms,
        },
        (verdict, _, _) => V3CooldownRevivalDecision::Rejected(verdict),
    }
}

pub fn resolve_bucket_selection_action(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    for rule in TARGET_SCHEDULER_FSM.rules {
        if let Ok(plan) = TARGET_SCHEDULER_FSM.evaluate(state, rule.op, ctx) {
            return plan;
        }
    }
    V3TargetSchedulerTransitionPlan::ExhaustTarget
}

#[cfg(test)]
mod tests {
    use super::*;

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
