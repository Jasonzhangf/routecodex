//! Pure zero-IO FSM operator for Virtual Router pool resolution and target hit
//! lifecycle (`Ingress -> Classified -> PoolResolved -> TargetHit`),
//! driven by `routecodex_v3_config::table_fsm::TableFsmSpec`.

use routecodex_v3_config::table_fsm::{
    decide_one, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};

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
pub(crate) enum ClassifiedTier {
    FirstNonDefault { signal: Option<&'static str> },
    Default,
}

/// A missing first match omits that tier. The declared successors still run.
pub(crate) fn classified_tiers(ctx: &V3VirtualRouterOpContext) -> &'static [ClassifiedTier] {
    use ClassifiedTier::{Default, FirstNonDefault};
    const IMAGE: &[ClassifiedTier] = &[
        FirstNonDefault {
            signal: Some("multimodal"),
        },
        Default,
    ];
    // @table:decisions object=ClassifiedTiers module=virtual-router
    // (current image, unprojected history image) -> ordered tier operators.
    const RULES: &[(bool, bool, &[ClassifiedTier])] = &[
        (false, false, &[FirstNonDefault { signal: None }, Default]),
        (false, true, &[Default]),
        (true, false, IMAGE),
        (true, true, IMAGE),
    ];
    decide_one(
        RULES,
        |(current, history, _)| {
            (*current, *history) == (ctx.has_image, ctx.has_unprojected_history_images)
        },
        |(_, _, tiers)| *tiers,
    )
    .expect("every image fact pair has one classified tier plan")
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

pub type V3VirtualRouterEnabledOp = TableFsmEnabledOp<V3VirtualRouterOp>;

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

fn route_policy_eligible(state: V3VirtualRouterState, ctx: &V3VirtualRouterOpContext) -> bool {
    matches!(state, V3VirtualRouterState::Classified)
        && !ctx.is_compaction
        && !ctx.has_image
        && !ctx.has_unprojected_history_images
        && ctx.has_route_policy_pool
}

const VIRTUAL_ROUTER_FSM: TableFsmSpec<
    V3VirtualRouterState,
    V3VirtualRouterOp,
    V3VirtualRouterOpContext,
    V3VirtualRouterTransitionPlan,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3VirtualRouterOp::Classify,
            guard: |s, _| {
                if matches!(s, V3VirtualRouterState::Ingress) {
                    Ok(())
                } else {
                    Err("request is already classified".into())
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::MarkClassified,
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectRoutePolicyPool,
            guard: |s, c| {
                if route_policy_eligible(s, c) {
                    Ok(())
                } else {
                    Err("route policy pool requires Classified state, no compaction/images, and a bound policy pool".into())
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::RoutePolicyPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectCompactionPool,
            guard: |s, c| {
                if matches!(s, V3VirtualRouterState::Classified) && c.is_compaction {
                    Ok(())
                } else {
                    Err(
                        "compaction pool requires Classified state and compaction classification"
                            .into(),
                    )
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::CompactionPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectDirectModelPool,
            guard: |s, c| {
                if matches!(s, V3VirtualRouterState::Classified)
                    && !route_policy_eligible(s, c)
                    && !c.is_compaction
                    && c.has_direct_model_match
                {
                    Ok(())
                } else {
                    Err("direct model pool requires Classified state with a resolved direct provider.model".into())
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::DirectModelPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectClassifiedPool,
            guard: |s, c| {
                if matches!(s, V3VirtualRouterState::Classified)
                    && !route_policy_eligible(s, c)
                    && !c.is_compaction
                    && !c.has_direct_model_match
                {
                    Ok(())
                } else {
                    Err("classified pool requires Classified state without higher-priority pool override".into())
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::ClassifiedPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::HitTarget,
            guard: |s, _| {
                if matches!(s, V3VirtualRouterState::PoolResolved { .. }) {
                    Ok(())
                } else {
                    Err("target hit requires PoolResolved state".into())
                }
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::CommitTargetHit,
        },
    ],
    apply: |_, plan| match *plan {
        V3VirtualRouterTransitionPlan::MarkClassified => V3VirtualRouterState::Classified,
        V3VirtualRouterTransitionPlan::ResolvePool { path } => {
            V3VirtualRouterState::PoolResolved { path }
        }
        V3VirtualRouterTransitionPlan::CommitTargetHit => V3VirtualRouterState::TargetHit,
    },
};

pub fn enabled_virtual_router_operations(
    state: V3VirtualRouterState,
    ctx: &V3VirtualRouterOpContext,
) -> Vec<V3VirtualRouterEnabledOp> {
    VIRTUAL_ROUTER_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_virtual_router_transition(
    state: V3VirtualRouterState,
    op: V3VirtualRouterOp,
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterTransitionPlan, String> {
    VIRTUAL_ROUTER_FSM.evaluate(state, op, ctx)
}

pub fn apply_virtual_router_transition(
    state: V3VirtualRouterState,
    plan: &V3VirtualRouterTransitionPlan,
) -> V3VirtualRouterState {
    VIRTUAL_ROUTER_FSM.apply(state, plan)
}

pub fn resolve_virtual_router_pool_path(ctx: &V3VirtualRouterOpContext) -> V3VirtualRouterPoolPath {
    let Some(V3VirtualRouterTransitionPlan::ResolvePool { path }) =
        VIRTUAL_ROUTER_FSM.first_enabled_plan(V3VirtualRouterState::Classified, ctx)
    else {
        unreachable!("the classified router state always resolves a pool")
    };
    path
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
        assert_eq!(
            resolve_virtual_router_pool_path(&V3VirtualRouterOpContext {
                has_route_policy_pool: true,
                has_image: true,
                ..V3VirtualRouterOpContext::default()
            }),
            V3VirtualRouterPoolPath::ClassifiedPool
        );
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
