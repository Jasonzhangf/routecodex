//! Pure zero-IO FSM operator for Virtual Router pool resolution and target hit
//! lifecycle (`Ingress -> Classified -> PoolResolved -> TargetHit`).
//!
//! Single source of truth for:
//! - Virtual Router lifecycle state (`V3VirtualRouterState`)
//! - Pool resolution path table (`V3VirtualRouterPoolPath`)
//! - Operation enablement (`enabled_virtual_router_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_virtual_router_transition`)
//! - Deterministic state folding (`apply_virtual_router_transition`)
//! - Single-call priority table resolution (`resolve_virtual_router_pool_path`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3VirtualRouterState {
    #[default]
    Ingress,
    Classified,
    PoolResolved {
        path: V3VirtualRouterPoolPath,
    },
    TargetHit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3VirtualRouterPoolPath {
    RoutePolicyPool,
    CompactionPool,
    DirectModelPool,
    ClassifiedPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3VirtualRouterOp {
    Classify,
    SelectRoutePolicyPool,
    SelectCompactionPool,
    SelectDirectModelPool,
    SelectClassifiedPool,
    HitTarget,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3VirtualRouterEnabledOp {
    pub op: V3VirtualRouterOp,
    pub enabled: bool,
    pub reason: Option<String>,
}

impl V3VirtualRouterEnabledOp {
    pub fn allow(op: V3VirtualRouterOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3VirtualRouterOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3VirtualRouterOpContext {
    pub is_compaction: bool,
    pub has_image: bool,
    pub has_unprojected_history_images: bool,
    pub has_route_policy_pool: bool,
    pub has_direct_model_match: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3VirtualRouterTransitionPlan {
    MarkClassified,
    ResolvePool { path: V3VirtualRouterPoolPath },
    CommitTargetHit,
}

pub fn enabled_virtual_router_operations(
    state: V3VirtualRouterState,
    ctx: &V3VirtualRouterOpContext,
) -> Vec<V3VirtualRouterEnabledOp> {
    let classify = if matches!(state, V3VirtualRouterState::Ingress) {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::Classify)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::Classify,
            "request is already classified",
        )
    };

    let in_classified = matches!(state, V3VirtualRouterState::Classified);
    let route_policy_eligible = in_classified
        && !ctx.is_compaction
        && !ctx.has_image
        && !ctx.has_unprojected_history_images
        && ctx.has_route_policy_pool;

    let select_route_policy = if route_policy_eligible {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::SelectRoutePolicyPool)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::SelectRoutePolicyPool,
            "route policy pool requires Classified state, no compaction/images, and a bound policy pool",
        )
    };

    let select_compaction = if in_classified && ctx.is_compaction {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::SelectCompactionPool)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::SelectCompactionPool,
            "compaction pool requires Classified state and compaction classification",
        )
    };

    let select_direct_model = if in_classified
        && !route_policy_eligible
        && !ctx.is_compaction
        && ctx.has_direct_model_match
    {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::SelectDirectModelPool)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::SelectDirectModelPool,
            "direct model pool requires Classified state with a resolved direct provider.model",
        )
    };

    let select_classified = if in_classified
        && !route_policy_eligible
        && !ctx.is_compaction
        && !ctx.has_direct_model_match
    {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::SelectClassifiedPool)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::SelectClassifiedPool,
            "classified pool requires Classified state without higher-priority pool override",
        )
    };

    let hit_target = if matches!(state, V3VirtualRouterState::PoolResolved { .. }) {
        V3VirtualRouterEnabledOp::allow(V3VirtualRouterOp::HitTarget)
    } else {
        V3VirtualRouterEnabledOp::deny(
            V3VirtualRouterOp::HitTarget,
            "target hit requires PoolResolved state",
        )
    };

    vec![
        classify,
        select_route_policy,
        select_compaction,
        select_direct_model,
        select_classified,
        hit_target,
    ]
}

pub fn evaluate_virtual_router_transition(
    state: V3VirtualRouterState,
    op: V3VirtualRouterOp,
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterTransitionPlan, String> {
    let ops = enabled_virtual_router_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    Ok(match op {
        V3VirtualRouterOp::Classify => V3VirtualRouterTransitionPlan::MarkClassified,
        V3VirtualRouterOp::SelectRoutePolicyPool => V3VirtualRouterTransitionPlan::ResolvePool {
            path: V3VirtualRouterPoolPath::RoutePolicyPool,
        },
        V3VirtualRouterOp::SelectCompactionPool => V3VirtualRouterTransitionPlan::ResolvePool {
            path: V3VirtualRouterPoolPath::CompactionPool,
        },
        V3VirtualRouterOp::SelectDirectModelPool => V3VirtualRouterTransitionPlan::ResolvePool {
            path: V3VirtualRouterPoolPath::DirectModelPool,
        },
        V3VirtualRouterOp::SelectClassifiedPool => V3VirtualRouterTransitionPlan::ResolvePool {
            path: V3VirtualRouterPoolPath::ClassifiedPool,
        },
        V3VirtualRouterOp::HitTarget => V3VirtualRouterTransitionPlan::CommitTargetHit,
    })
}

pub fn apply_virtual_router_transition(
    _state: V3VirtualRouterState,
    plan: &V3VirtualRouterTransitionPlan,
) -> V3VirtualRouterState {
    match *plan {
        V3VirtualRouterTransitionPlan::MarkClassified => V3VirtualRouterState::Classified,
        V3VirtualRouterTransitionPlan::ResolvePool { path } => {
            V3VirtualRouterState::PoolResolved { path }
        }
        V3VirtualRouterTransitionPlan::CommitTargetHit => V3VirtualRouterState::TargetHit,
    }
}

/// Priority-table lookup selecting the sole enabled pool resolution path from
/// `V3VirtualRouterState::Classified`.
pub fn resolve_virtual_router_pool_path(
    ctx: &V3VirtualRouterOpContext,
) -> V3VirtualRouterPoolPath {
    const TABLE: [(V3VirtualRouterOp, V3VirtualRouterPoolPath); 4] = [
        (
            V3VirtualRouterOp::SelectRoutePolicyPool,
            V3VirtualRouterPoolPath::RoutePolicyPool,
        ),
        (
            V3VirtualRouterOp::SelectCompactionPool,
            V3VirtualRouterPoolPath::CompactionPool,
        ),
        (
            V3VirtualRouterOp::SelectDirectModelPool,
            V3VirtualRouterPoolPath::DirectModelPool,
        ),
        (
            V3VirtualRouterOp::SelectClassifiedPool,
            V3VirtualRouterPoolPath::ClassifiedPool,
        ),
    ];
    for (op, path) in TABLE {
        if evaluate_virtual_router_transition(V3VirtualRouterState::Classified, op, ctx).is_ok() {
            return path;
        }
    }
    V3VirtualRouterPoolPath::ClassifiedPool
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_path_table_enforces_exact_precedence() {
        assert_eq!(
            resolve_virtual_router_pool_path(&V3VirtualRouterOpContext {
                has_route_policy_pool: true,
                has_direct_model_match: true,
                ..V3VirtualRouterOpContext::default()
            }),
            V3VirtualRouterPoolPath::RoutePolicyPool
        );
        // Images bypass route policy pool.
        assert_eq!(
            resolve_virtual_router_pool_path(&V3VirtualRouterOpContext {
                has_route_policy_pool: true,
                has_image: true,
                ..V3VirtualRouterOpContext::default()
            }),
            V3VirtualRouterPoolPath::ClassifiedPool
        );
        // Compaction beats route policy and direct model.
        assert_eq!(
            resolve_virtual_router_pool_path(&V3VirtualRouterOpContext {
                is_compaction: true,
                has_route_policy_pool: true,
                has_direct_model_match: true,
                ..V3VirtualRouterOpContext::default()
            }),
            V3VirtualRouterPoolPath::CompactionPool
        );
        assert_eq!(
            resolve_virtual_router_pool_path(&V3VirtualRouterOpContext {
                has_direct_model_match: true,
                ..V3VirtualRouterOpContext::default()
            }),
            V3VirtualRouterPoolPath::DirectModelPool
        );
    }
}
