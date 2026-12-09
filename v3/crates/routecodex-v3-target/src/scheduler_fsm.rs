//! Pure zero-IO FSM operator for Target Bucket Scheduling
//! (`ActiveKeyQueue` vs `RouteAffinitySticky` vs `RouteAffinityHrw` vs `DeterministicWeightedSample`).
//!
//! Single source of truth for:
//! - Bucket scheduler state (`V3TargetSchedulerState`)
//! - Selection strategy table (`V3TargetSelectionStrategy`)
//! - Operation enablement (`enabled_target_scheduler_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_target_scheduler_transition`)
//! - Deterministic state folding (`apply_target_scheduler_transition`)
//! - Single-call bucket action resolution (`resolve_bucket_selection_action`).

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3TargetSchedulerEnabledOp {
    pub op: V3TargetSchedulerOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3TargetSchedulerEnabledOp {
    pub fn allow(op: V3TargetSchedulerOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3TargetSchedulerOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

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
    SelectCandidate {
        strategy: V3TargetSelectionStrategy,
    },
    DropBucketAndContinue,
    ExhaustTarget,
}

pub fn enabled_target_scheduler_operations(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> Vec<V3TargetSchedulerEnabledOp> {
    if !matches!(state, V3TargetSchedulerState::ScanningBuckets) {
        return vec![
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectActiveKey,
                "scheduler already reached terminal state",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::DropUnavailableActiveBucket,
                "scheduler already reached terminal state",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectRouteAffinitySticky,
                "scheduler already reached terminal state",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectRouteAffinityHrw,
                "scheduler already reached terminal state",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectDeterministicWeighted,
                "scheduler already reached terminal state",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::ExhaustTarget,
                "scheduler already reached terminal state",
            ),
        ];
    }

    if !ctx.has_bucket {
        return vec![
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectActiveKey,
                "no eligible bucket remaining",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::DropUnavailableActiveBucket,
                "no eligible bucket remaining",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectRouteAffinitySticky,
                "no eligible bucket remaining",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectRouteAffinityHrw,
                "no eligible bucket remaining",
            ),
            V3TargetSchedulerEnabledOp::deny(
                V3TargetSchedulerOp::SelectDeterministicWeighted,
                "no eligible bucket remaining",
            ),
            V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::ExhaustTarget),
        ];
    }

    let select_active = if ctx.is_active_pool && ctx.active_selection_available {
        V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::SelectActiveKey)
    } else {
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::SelectActiveKey,
            "active key selection requires an active pool with an available key",
        )
    };

    let drop_active = if ctx.is_active_pool && !ctx.active_selection_available {
        V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::DropUnavailableActiveBucket)
    } else {
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::DropUnavailableActiveBucket,
            "bucket drop only applies when an active pool has no available key",
        )
    };

    let affinity_eligible =
        !ctx.is_active_pool && ctx.has_session_id && ctx.route_affinity_enabled;

    let select_sticky = if affinity_eligible && ctx.sticky_affinity_hit {
        V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::SelectRouteAffinitySticky)
    } else {
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::SelectRouteAffinitySticky,
            "sticky route affinity requires non-active pool, session_id, affinity enabled, and hit",
        )
    };

    let select_hrw = if affinity_eligible && !ctx.sticky_affinity_hit {
        V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::SelectRouteAffinityHrw)
    } else {
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::SelectRouteAffinityHrw,
            "HRW route affinity requires non-active pool, session_id, affinity enabled, and no sticky hit",
        )
    };

    let select_weighted = if !ctx.is_active_pool && !affinity_eligible {
        V3TargetSchedulerEnabledOp::allow(V3TargetSchedulerOp::SelectDeterministicWeighted)
    } else {
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::SelectDeterministicWeighted,
            "weighted sampling applies to non-active pools without route affinity",
        )
    };

    vec![
        select_active,
        drop_active,
        select_sticky,
        select_hrw,
        select_weighted,
        V3TargetSchedulerEnabledOp::deny(
            V3TargetSchedulerOp::ExhaustTarget,
            "eligible buckets still remain",
        ),
    ]
}

pub fn evaluate_target_scheduler_transition(
    state: V3TargetSchedulerState,
    op: V3TargetSchedulerOp,
    ctx: &V3TargetSchedulerOpContext,
) -> Result<V3TargetSchedulerTransitionPlan, String> {
    let ops = enabled_target_scheduler_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    Ok(match op {
        V3TargetSchedulerOp::SelectActiveKey => V3TargetSchedulerTransitionPlan::SelectCandidate {
            strategy: V3TargetSelectionStrategy::ActiveKeyQueue,
        },
        V3TargetSchedulerOp::DropUnavailableActiveBucket => {
            V3TargetSchedulerTransitionPlan::DropBucketAndContinue
        }
        V3TargetSchedulerOp::SelectRouteAffinitySticky => {
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinitySticky,
            }
        }
        V3TargetSchedulerOp::SelectRouteAffinityHrw => {
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::RouteAffinityHrw,
            }
        }
        V3TargetSchedulerOp::SelectDeterministicWeighted => {
            V3TargetSchedulerTransitionPlan::SelectCandidate {
                strategy: V3TargetSelectionStrategy::DeterministicWeightedSample,
            }
        }
        V3TargetSchedulerOp::ExhaustTarget => V3TargetSchedulerTransitionPlan::ExhaustTarget,
    })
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

/// Priority-table lookup resolving the sole enabled scheduling action for the
/// current bucket.
pub fn resolve_bucket_selection_action(
    state: V3TargetSchedulerState,
    ctx: &V3TargetSchedulerOpContext,
) -> V3TargetSchedulerTransitionPlan {
    const TABLE: [V3TargetSchedulerOp; 6] = [
        V3TargetSchedulerOp::SelectActiveKey,
        V3TargetSchedulerOp::DropUnavailableActiveBucket,
        V3TargetSchedulerOp::SelectRouteAffinitySticky,
        V3TargetSchedulerOp::SelectRouteAffinityHrw,
        V3TargetSchedulerOp::SelectDeterministicWeighted,
        V3TargetSchedulerOp::ExhaustTarget,
    ];
    for op in TABLE {
        if let Ok(plan) = evaluate_target_scheduler_transition(state, op, ctx) {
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
}
