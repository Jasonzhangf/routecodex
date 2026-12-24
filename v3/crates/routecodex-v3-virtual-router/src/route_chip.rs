// @chip:circuit-pure
//! AppSDK Gateway Chip: `routecodex.v3.route.classify_and_hit`.
//!
//! - 100% `Effect::Pure`, zero imperative `if`/`match` branches, zero locks/IO
//! - Reuses shared `L0` chip `routecodex.v3.l0.weighted_candidate_pick`
//! - Cold table `&V3RouteClassifyAndHitColdTable` adjudicated by `appsdk-table-engine`
//! - Hot ports strictly `<= 128` bytes (`Copy`, zero config-tree clones, zero `serde_json::Value`).

pub use crate::route_types::{
    V3ClassifiedTierSpec, V3VirtualRouterPoolPath, V3VirtualRouterState,
    V3VirtualRouterTransitionPlan,
};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::l0_chips::{
    l0_weighted_candidate_pick, V3L0CandidateLane, V3L0CandidatePickPolicy, V3L0PickRequest,
    V3L0PickResult, V3L0PickStrategy,
};
use routecodex_v3_config::table_fsm::{
    decide_one, ordered, position, precedence, TableFsmEnabledOp,
};
use routecodex_v3_config::V3SelectionStrategy;
use routecodex_v3_route_classifier::{
    V3RouteClassifierColdTable, V3RouteTurnFactsHot, DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE,
};
use serde_json::Value;
use std::sync::Arc;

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
pub struct V3PoolPathDecisionRow {
    pub require_compaction: Option<bool>,
    pub require_no_images_for_policy: bool,
    pub require_route_policy_pool: Option<bool>,
    pub require_direct_model_match: Option<bool>,
    pub path: V3VirtualRouterPoolPath,
}

// @table:decisions object=VirtualRouterPoolPath module=virtual-router
pub const DEFAULT_POOL_PATH_RULES: &[V3PoolPathDecisionRow] = &[
    V3PoolPathDecisionRow {
        require_compaction: Some(false),
        require_no_images_for_policy: true,
        require_route_policy_pool: Some(true),
        require_direct_model_match: None,
        path: V3VirtualRouterPoolPath::RoutePolicyPool,
    },
    V3PoolPathDecisionRow {
        require_compaction: Some(true),
        require_no_images_for_policy: false,
        require_route_policy_pool: None,
        require_direct_model_match: None,
        path: V3VirtualRouterPoolPath::CompactionPool,
    },
    V3PoolPathDecisionRow {
        require_compaction: Some(false),
        require_no_images_for_policy: false,
        require_route_policy_pool: None,
        require_direct_model_match: Some(true),
        path: V3VirtualRouterPoolPath::DirectModelPool,
    },
    V3PoolPathDecisionRow {
        require_compaction: Some(false),
        require_no_images_for_policy: false,
        require_route_policy_pool: None,
        require_direct_model_match: Some(false),
        path: V3VirtualRouterPoolPath::ClassifiedPool,
    },
];

pub type V3ClassifiedTierRuleRow = (bool, bool, &'static [V3ClassifiedTierSpec]);

const IMAGE_TIERS: &[V3ClassifiedTierSpec] = &[
    V3ClassifiedTierSpec::FirstNonDefault {
        signal_slot: Some(1),
    },
    V3ClassifiedTierSpec::Default,
];
const ANY_NON_DEFAULT_THEN_DEFAULT: &[V3ClassifiedTierSpec] = &[
    V3ClassifiedTierSpec::FirstNonDefault { signal_slot: None },
    V3ClassifiedTierSpec::Default,
];
const ONLY_DEFAULT_TIER: &[V3ClassifiedTierSpec] = &[V3ClassifiedTierSpec::Default];

// @table:decisions object=ClassifiedTiers module=virtual-router
pub const DEFAULT_CLASSIFIED_TIER_RULES: &[V3ClassifiedTierRuleRow] = &[
    (false, false, ANY_NON_DEFAULT_THEN_DEFAULT),
    (false, true, ONLY_DEFAULT_TIER),
    (true, false, IMAGE_TIERS),
    (true, true, IMAGE_TIERS),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CompactionPoolChoice {
    UseCompactPool,
    FallbackDefaultPool,
}

// @table:decisions object=CompactionPoolFallback module=virtual-router
pub const DEFAULT_COMPACTION_POOL_FALLBACK_RULES: &[(bool, V3CompactionPoolChoice)] = &[
    (true, V3CompactionPoolChoice::UseCompactPool),
    (false, V3CompactionPoolChoice::FallbackDefaultPool),
];

pub fn resolve_compaction_pool_choice(has_non_empty_compact: bool) -> V3CompactionPoolChoice {
    decide_one(
        DEFAULT_COMPACTION_POOL_FALLBACK_RULES,
        |(has_compact, _)| cmp::eq(*has_compact, has_non_empty_compact),
        |(_, choice)| *choice,
    )
    .expect("compaction pool choice rules cover every boolean value")
}

// @table:decisions object=SimplifiedRoutePool module=virtual-router
pub const ROUTE_SIGNAL_SIMPLIFIED_POOL_RULES: &[(&str, &str)] = &[
    ("thinking", "main"),
    ("coding", "main"),
    ("tools", "sub"),
    ("search", "sub"),
    ("web_search", "sub"),
];

pub(crate) fn simplified_pool_for_signal(signal: &str) -> Option<&'static str> {
    routecodex_v3_config::table_fsm::select(ROUTE_SIGNAL_SIMPLIFIED_POOL_RULES, |(key, _)| {
        *key == signal
    })
    .map(|(_, pool)| *pool)
}

pub fn resolve_pool_path_with_rules(
    rules: &[V3PoolPathDecisionRow],
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterPoolPath, String> {
    let policy_eligible = logic::and4(
        logic::not(ctx.is_compaction),
        logic::not(ctx.has_image),
        logic::not(ctx.has_unprojected_history_images),
        ctx.has_route_policy_pool,
    );
    ordered(rules, |row| {
        let non_policy_match = logic::and4(
            logic::not(policy_eligible),
            lut::cell_eq(row.require_compaction, ctx.is_compaction),
            lut::cell_eq(row.require_route_policy_pool, ctx.has_route_policy_pool),
            lut::cell_eq(row.require_direct_model_match, ctx.has_direct_model_match),
        );
        mux::mux2(
            row.require_no_images_for_policy,
            policy_eligible,
            non_policy_match,
        )
    })
    .map(|row| row.path)
    .ok_or_else(|| "no matching pool path rule in cold table".to_string())
}

pub fn resolve_virtual_router_pool_path(ctx: &V3VirtualRouterOpContext) -> V3VirtualRouterPoolPath {
    resolve_pool_path_with_rules(DEFAULT_POOL_PATH_RULES, ctx)
        .expect("default pool path rules cover every context combination")
}

pub(crate) fn classified_tiers_with_rules<'a>(
    rules: &'a [(bool, bool, &'a [V3ClassifiedTierSpec])],
    ctx: &V3VirtualRouterOpContext,
) -> Result<&'a [V3ClassifiedTierSpec], String> {
    decide_one(
        rules,
        |(current, history, _)| {
            logic::and(
                cmp::eq(*current, ctx.has_image),
                cmp::eq(*history, ctx.has_unprojected_history_images),
            )
        },
        |(_, _, tiers)| *tiers,
    )
    .map_err(|_| "classified tier cold table missing or ambiguous".to_string())
}

pub(crate) fn classified_tiers(ctx: &V3VirtualRouterOpContext) -> &'static [V3ClassifiedTierSpec] {
    classified_tiers_with_rules(DEFAULT_CLASSIFIED_TIER_RULES, ctx)
        .expect("every image fact pair has one classified tier plan")
}

#[derive(Clone, Copy)]
struct RouterStageEvalCtx {
    op_ctx: V3VirtualRouterOpContext,
    pool_path_rules: &'static [V3PoolPathDecisionRow],
}

fn guard_router_pool_path(
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
    expected: V3VirtualRouterPoolPath,
    deny_reason: &'static str,
) -> Result<(), String> {
    mux::require(state.is_classified(), deny_reason).map_err(str::to_owned)?;
    let resolved = resolve_pool_path_with_rules(eval.pool_path_rules, &eval.op_ctx)?;
    mux::require(cmp::eq(resolved, expected), deny_reason).map_err(str::to_owned)
}

fn guard_classify(state: V3VirtualRouterState, _: &RouterStageEvalCtx) -> Result<(), String> {
    mux::require(state.is_ingress(), "request is already classified").map_err(str::to_owned)
}

fn guard_hit_target(state: V3VirtualRouterState, _: &RouterStageEvalCtx) -> Result<(), String> {
    mux::require(
        state.is_pool_resolved(),
        "target hit requires PoolResolved state",
    )
    .map_err(str::to_owned)
}

fn guard_select_route_policy_pool(
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> Result<(), String> {
    guard_router_pool_path(
        state,
        eval,
        V3VirtualRouterPoolPath::RoutePolicyPool,
        "route policy pool not selected by cold table",
    )
}

fn guard_select_compaction_pool(
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> Result<(), String> {
    guard_router_pool_path(
        state,
        eval,
        V3VirtualRouterPoolPath::CompactionPool,
        "compaction pool not selected by cold table",
    )
}

fn guard_select_direct_model_pool(
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> Result<(), String> {
    guard_router_pool_path(
        state,
        eval,
        V3VirtualRouterPoolPath::DirectModelPool,
        "direct model pool not selected by cold table",
    )
}

fn guard_select_classified_pool(
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> Result<(), String> {
    guard_router_pool_path(
        state,
        eval,
        V3VirtualRouterPoolPath::ClassifiedPool,
        "classified pool not selected by cold table",
    )
}

fn plan_router_classify(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::MarkClassified
}

fn plan_router_resolve_path_route_policy(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::ResolvePool {
        path: V3VirtualRouterPoolPath::RoutePolicyPool,
    }
}

fn plan_router_resolve_path_compaction(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::ResolvePool {
        path: V3VirtualRouterPoolPath::CompactionPool,
    }
}

fn plan_router_resolve_path_direct_model(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::ResolvePool {
        path: V3VirtualRouterPoolPath::DirectModelPool,
    }
}

fn plan_router_resolve_path_classified(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::ResolvePool {
        path: V3VirtualRouterPoolPath::ClassifiedPool,
    }
}

fn plan_router_hit_target(
    _: V3VirtualRouterState,
    _: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    V3VirtualRouterTransitionPlan::CommitTargetHit
}

#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouterTablePhase {
    RouterIngress,
    RouterClassified,
    RouterPoolRoutePolicy,
    RouterPoolCompaction,
    RouterPoolDirectModel,
    RouterPoolClassified,
    RouterTargetHit,
}

fn router_table_phase(state: V3VirtualRouterState) -> RouterTablePhase {
    let pool = state.pool_path();
    mux::priority_mux(
        [
            (state.is_ingress(), RouterTablePhase::RouterIngress),
            (state.is_classified(), RouterTablePhase::RouterClassified),
            (
                cmp::eq(pool, Some(V3VirtualRouterPoolPath::RoutePolicyPool)),
                RouterTablePhase::RouterPoolRoutePolicy,
            ),
            (
                cmp::eq(pool, Some(V3VirtualRouterPoolPath::CompactionPool)),
                RouterTablePhase::RouterPoolCompaction,
            ),
            (
                cmp::eq(pool, Some(V3VirtualRouterPoolPath::DirectModelPool)),
                RouterTablePhase::RouterPoolDirectModel,
            ),
            (
                cmp::eq(pool, Some(V3VirtualRouterPoolPath::ClassifiedPool)),
                RouterTablePhase::RouterPoolClassified,
            ),
        ],
        RouterTablePhase::RouterTargetHit,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouterGuardKind {
    Classify,
    SelectRoutePolicyPool,
    SelectCompactionPool,
    SelectDirectModelPool,
    SelectClassifiedPool,
    HitTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouterPlanKind {
    Classify,
    ResolvePathRoutePolicy,
    ResolvePathCompaction,
    ResolvePathDirectModel,
    ResolvePathClassified,
    HitTarget,
}

fn resolve_router_guard(
    kind: RouterGuardKind,
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> Result<(), String> {
    mux::mux2_lazy(
        cmp::eq(kind, RouterGuardKind::Classify),
        (),
        |_| guard_classify(state, eval),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, RouterGuardKind::SelectRoutePolicyPool),
                (),
                |_| guard_select_route_policy_pool(state, eval),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, RouterGuardKind::SelectCompactionPool),
                        (),
                        |_| guard_select_compaction_pool(state, eval),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(kind, RouterGuardKind::SelectDirectModelPool),
                                (),
                                |_| guard_select_direct_model_pool(state, eval),
                                |_| {
                                    mux::mux2_lazy(
                                        cmp::eq(kind, RouterGuardKind::SelectClassifiedPool),
                                        (),
                                        |_| guard_select_classified_pool(state, eval),
                                        |_| guard_hit_target(state, eval),
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

fn resolve_router_plan(
    kind: RouterPlanKind,
    state: V3VirtualRouterState,
    eval: &RouterStageEvalCtx,
) -> V3VirtualRouterTransitionPlan {
    mux::mux2_lazy(
        cmp::eq(kind, RouterPlanKind::Classify),
        (),
        |_| plan_router_classify(state, eval),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, RouterPlanKind::ResolvePathRoutePolicy),
                (),
                |_| plan_router_resolve_path_route_policy(state, eval),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, RouterPlanKind::ResolvePathCompaction),
                        (),
                        |_| plan_router_resolve_path_compaction(state, eval),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(kind, RouterPlanKind::ResolvePathDirectModel),
                                (),
                                |_| plan_router_resolve_path_direct_model(state, eval),
                                |_| {
                                    mux::mux2_lazy(
                                        cmp::eq(kind, RouterPlanKind::ResolvePathClassified),
                                        (),
                                        |_| plan_router_resolve_path_classified(state, eval),
                                        |_| plan_router_hit_target(state, eval),
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

#[derive(Debug, Clone, Copy)]
struct RouterStageRow {
    from: RouterTablePhase,
    op: V3VirtualRouterOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: RouterTablePhase,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
    guard_fn: RouterGuardKind,
    plan_fn: RouterPlanKind,
}

const ROUTER_OPERATIONS: [V3VirtualRouterOp; 6] = [
    V3VirtualRouterOp::Classify,
    V3VirtualRouterOp::SelectRoutePolicyPool,
    V3VirtualRouterOp::SelectCompactionPool,
    V3VirtualRouterOp::SelectDirectModelPool,
    V3VirtualRouterOp::SelectClassifiedPool,
    V3VirtualRouterOp::HitTarget,
];

// @table:transitions object=VirtualRouterStage module=virtual-router initial=RouterIngress terminal=RouterTargetHit
const ROUTER_STAGE_TRANSITIONS: &[RouterStageRow] = &[
    RouterStageRow {
        from: RouterTablePhase::RouterIngress,
        op: V3VirtualRouterOp::Classify,
        guard: "ingress",
        to: RouterTablePhase::RouterClassified,
        emit: "router.classified",
        guard_fn: RouterGuardKind::Classify,
        plan_fn: RouterPlanKind::Classify,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterClassified,
        op: V3VirtualRouterOp::SelectRoutePolicyPool,
        guard: "route_policy_pool",
        to: RouterTablePhase::RouterPoolRoutePolicy,
        emit: "router.pool_resolved",
        guard_fn: RouterGuardKind::SelectRoutePolicyPool,
        plan_fn: RouterPlanKind::ResolvePathRoutePolicy,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterClassified,
        op: V3VirtualRouterOp::SelectCompactionPool,
        guard: "compaction_pool",
        to: RouterTablePhase::RouterPoolCompaction,
        emit: "router.pool_resolved",
        guard_fn: RouterGuardKind::SelectCompactionPool,
        plan_fn: RouterPlanKind::ResolvePathCompaction,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterClassified,
        op: V3VirtualRouterOp::SelectDirectModelPool,
        guard: "direct_model_pool",
        to: RouterTablePhase::RouterPoolDirectModel,
        emit: "router.pool_resolved",
        guard_fn: RouterGuardKind::SelectDirectModelPool,
        plan_fn: RouterPlanKind::ResolvePathDirectModel,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterClassified,
        op: V3VirtualRouterOp::SelectClassifiedPool,
        guard: "classified_pool",
        to: RouterTablePhase::RouterPoolClassified,
        emit: "router.pool_resolved",
        guard_fn: RouterGuardKind::SelectClassifiedPool,
        plan_fn: RouterPlanKind::ResolvePathClassified,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterPoolRoutePolicy,
        op: V3VirtualRouterOp::HitTarget,
        guard: "pool_resolved",
        to: RouterTablePhase::RouterTargetHit,
        emit: "router.target_hit",
        guard_fn: RouterGuardKind::HitTarget,
        plan_fn: RouterPlanKind::HitTarget,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterPoolCompaction,
        op: V3VirtualRouterOp::HitTarget,
        guard: "pool_resolved",
        to: RouterTablePhase::RouterTargetHit,
        emit: "router.target_hit",
        guard_fn: RouterGuardKind::HitTarget,
        plan_fn: RouterPlanKind::HitTarget,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterPoolDirectModel,
        op: V3VirtualRouterOp::HitTarget,
        guard: "pool_resolved",
        to: RouterTablePhase::RouterTargetHit,
        emit: "router.target_hit",
        guard_fn: RouterGuardKind::HitTarget,
        plan_fn: RouterPlanKind::HitTarget,
    },
    RouterStageRow {
        from: RouterTablePhase::RouterPoolClassified,
        op: V3VirtualRouterOp::HitTarget,
        guard: "pool_resolved",
        to: RouterTablePhase::RouterTargetHit,
        emit: "router.target_hit",
        guard_fn: RouterGuardKind::HitTarget,
        plan_fn: RouterPlanKind::HitTarget,
    },
];

pub fn enabled_virtual_router_operations_with_rules(
    pool_path_rules: &'static [V3PoolPathDecisionRow],
    state: V3VirtualRouterState,
    ctx: &V3VirtualRouterOpContext,
) -> Vec<V3VirtualRouterEnabledOp> {
    let eval = RouterStageEvalCtx {
        op_ctx: *ctx,
        pool_path_rules,
    };
    ROUTER_OPERATIONS
        .iter()
        .map(|op| {
            let guard = ordered(ROUTER_STAGE_TRANSITIONS, |row| row.op == *op)
                .ok_or_else(|| "router operation is not declared".to_string())
                .and_then(|row| resolve_router_guard(row.guard_fn, state, &eval));
            V3VirtualRouterEnabledOp {
                op: *op,
                enabled: guard.is_ok(),
                reason: guard.err(),
            }
        })
        .collect()
}

pub fn enabled_virtual_router_operations(
    state: V3VirtualRouterState,
    ctx: &V3VirtualRouterOpContext,
) -> Vec<V3VirtualRouterEnabledOp> {
    enabled_virtual_router_operations_with_rules(DEFAULT_POOL_PATH_RULES, state, ctx)
}

pub fn evaluate_virtual_router_transition_with_rules(
    pool_path_rules: &'static [V3PoolPathDecisionRow],
    state: V3VirtualRouterState,
    op: V3VirtualRouterOp,
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterTransitionPlan, String> {
    let eval = RouterStageEvalCtx {
        op_ctx: *ctx,
        pool_path_rules,
    };
    let rule = ordered(ROUTER_STAGE_TRANSITIONS, |row| row.op == op)
        .ok_or_else(|| format!("router operation {op:?} is not declared"))?;
    resolve_router_guard(rule.guard_fn, state, &eval)?;
    let plan = resolve_router_plan(rule.plan_fn, state, &eval);
    let next_phase = router_table_phase(plan.into_router_state());
    decide_one(
        ROUTER_STAGE_TRANSITIONS,
        |row| row.from == router_table_phase(state) && row.op == op && row.to == next_phase,
        |row| *row,
    )
    .map_err(|_| format!("router transition {op:?} is not declared"))?;
    Ok(plan)
}

pub fn evaluate_virtual_router_transition(
    state: V3VirtualRouterState,
    op: V3VirtualRouterOp,
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterTransitionPlan, String> {
    evaluate_virtual_router_transition_with_rules(DEFAULT_POOL_PATH_RULES, state, op, ctx)
}

pub fn apply_virtual_router_transition(
    _state: V3VirtualRouterState,
    plan: &V3VirtualRouterTransitionPlan,
) -> V3VirtualRouterState {
    (*plan).into_router_state()
}

// --- Pure Absorption-Ready `route.classify_and_hit` CompositeChip ------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ColdPoolTargetRow {
    pub priority: i32,
    pub weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ColdPoolRow {
    pub pool_id: String,
    pub is_default: bool,
    pub has_match_rule: bool,
    pub precedence: i32,
    pub entry_protocol_slot: Option<u8>,
    pub required_capability_mask: u32,
    pub signal_slot_mask: u16,
    pub min_input_tokens: Option<u64>,
    pub max_input_tokens: Option<u64>,
    pub strategy: V3SelectionStrategy,
    pub targets: Vec<V3ColdPoolTargetRow>,
}

#[derive(Debug, Clone)]
pub struct V3RouteClassifyAndHitColdTable {
    pub classifier: V3RouteClassifierColdTable<'static>,
    pub pool_path_rules: &'static [V3PoolPathDecisionRow],
    pub classified_tier_rules: &'static [V3ClassifiedTierRuleRow],
    pub protocol_vocabulary: &'static [&'static str],
    pub capability_vocabulary: &'static [&'static str],
    pub pools: Arc<[V3ColdPoolRow]>,
    pub default_pool_idx: Option<u16>,
    pub compact_pool_idx: Option<u16>,
}

impl Default for V3RouteClassifyAndHitColdTable {
    fn default() -> Self {
        Self {
            classifier: DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE,
            pool_path_rules: DEFAULT_POOL_PATH_RULES,
            classified_tier_rules: DEFAULT_CLASSIFIED_TIER_RULES,
            protocol_vocabulary: &["responses", "anthropic", "gemini", "openai_chat"],
            capability_vocabulary: &[
                "compact",
                "multimodal",
                "longcontext",
                "coding",
                "thinking",
                "main",
                "search",
                "tools",
                "sub",
                "vision",
                "web_search",
            ],
            pools: Arc::from([]),
            default_pool_idx: None,
            compact_pool_idx: None,
        }
    }
}

/// Hot input port for `route.classify_and_hit` (`<= 128` bytes, `Copy`, zero heap).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct V3RouteHitHotInput {
    pub turn_facts: V3RouteTurnFactsHot,
    pub preclassified_signal_mask: Option<u16>,
    pub entry_protocol_slot: u8,
    pub request_capability_mask: u32,
    pub current_turn_input_tokens: u64,
    pub has_image_capability: bool,
    pub has_unprojected_history_images: bool,
    pub route_policy_pool_idx: Option<u16>,
    pub has_direct_model_match: bool,
    pub deterministic_sample: u64,
    pub rr_cursors: [u32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteClassifiedPort {
    pub primary_signal_slot: u8,
    pub candidate_slots: [u8; 8],
    pub candidate_len: u8,
    pub is_compaction: bool,
    pub hot: V3RouteHitHotInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteTiersResolvedPort {
    pub pool_path: V3VirtualRouterPoolPath,
    pub primary_signal_slot: u8,
    pub tier_pool_indices: [u16; 4],
    pub tier_len: u8,
    pub deterministic_sample: u64,
    pub rr_cursors: [u32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteHitDecision {
    pub pool_path: V3VirtualRouterPoolPath,
    pub primary_signal_slot: u8,
    pub tier_pool_indices: [u16; 4],
    pub tier_len: u8,
    pub primary_pool_idx: Option<u16>,
    pub primary_target_idx: u16,
    pub rr_next_cursors: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<V3RouteHitHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RouteClassifiedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RouteTiersResolvedPort>() <= 128);
const _: () = assert!(std::mem::size_of::<V3RouteHitDecision>() <= 128);

fn chip_classify_turn_signals(
    cold: &V3RouteClassifyAndHitColdTable,
    hot: V3RouteHitHotInput,
) -> Result<V3RouteClassifiedPort, String> {
    let default_slot = position(cold.classifier.priority_order, |r| {
        cmp::eq(*r, cold.classifier.default_route)
    })
    .unwrap_or(0) as u8;

    let (mut candidate_slots, raw_len) = mux::mux_opt_lazy(
        hot.preclassified_signal_mask,
        |mask| {
            (0..cold.classifier.priority_order.len().min(8)).fold(
                ([default_slot; 8], 0usize),
                |(mut slots, count), idx| {
                    let hit = logic::and3(
                        cmp::lt(count, 8),
                        cmp::ne(idx as u8, default_slot),
                        cmp::ne(mask & (1u16 << idx), 0),
                    );
                    let write_idx = count.min(7);
                    slots[write_idx] = mux::mux2(hit, idx as u8, slots[write_idx]);
                    (slots, count.saturating_add(usize::from(hit)))
                },
            )
        },
        || {
            cold.classifier
                .priority_order
                .iter()
                .enumerate()
                .take(7)
                .fold(
                    ([default_slot; 8], 0usize),
                    |(mut slots, count), (idx, route_name)| {
                        let non_default = cmp::ne(*route_name, cold.classifier.default_route);
                        let triggered = logic::and(
                            non_default,
                            ordered(cold.classifier.signal_rules, |row| {
                                logic::and(
                                    cmp::eq(row.route_name, *route_name),
                                    hot.turn_facts.matches_predicate(row.predicate),
                                )
                            })
                            .is_some(),
                        );
                        let write_idx = count.min(7);
                        slots[write_idx] = mux::mux2(triggered, idx as u8, slots[write_idx]);
                        (slots, count.saturating_add(usize::from(triggered)))
                    },
                )
        },
    );

    let first_slot = candidate_slots[0];
    let first_is_compaction = cold
        .classifier
        .priority_order
        .get(first_slot as usize)
        .is_some_and(|name| cmp::eq(*name, cold.classifier.compaction_route));
    let truncated_len = mux::mux2(
        logic::and(
            cold.classifier.truncate_candidates_on_compaction,
            first_is_compaction,
        ),
        1,
        raw_len,
    );
    let can_append_default = cmp::lt(truncated_len, 8);
    let append_idx = truncated_len.min(7);
    candidate_slots[append_idx] = mux::mux2(
        can_append_default,
        default_slot,
        candidate_slots[append_idx],
    );
    let non_empty_len = truncated_len.saturating_add(usize::from(can_append_default));
    let is_empty = cmp::eq(raw_len, 0);
    let final_len = mux::mux2(is_empty, 1, non_empty_len);
    let primary_signal_slot = mux::mux2(is_empty, default_slot, first_slot);
    let is_compaction = logic::or(
        hot.turn_facts.is_compaction,
        cmp::eq(
            cold.classifier
                .priority_order
                .get(primary_signal_slot as usize),
            Some(&cold.classifier.compaction_route),
        ),
    );

    Ok(V3RouteClassifiedPort {
        primary_signal_slot,
        candidate_slots,
        candidate_len: final_len as u8,
        is_compaction,
        hot,
    })
}

fn select_cold_pool_for_signal(
    cold: &V3RouteClassifyAndHitColdTable,
    hot: &V3RouteHitHotInput,
    signal_slot: u8,
) -> Result<Option<u16>, String> {
    let signal_name = cold
        .classifier
        .priority_order
        .get(signal_slot as usize)
        .copied();
    let find_cold_for = |cap_name: Option<&str>, target_pool_id: Option<&str>| {
        let signal_cap_bit = cap_name
            .and_then(|name| {
                position(cold.capability_vocabulary, |cap| cmp::eq(*cap, name))
                    .map(|slot| 1u32 << slot)
            })
            .unwrap_or(0);
        let effective_caps = hot.request_capability_mask | signal_cap_bit;

        precedence(cold.pools.as_ref(), |pool| {
            let eligible_pool = logic::and3(
                logic::not(pool.is_default),
                pool.has_match_rule,
                logic::not(pool.targets.is_empty()),
            );
            let protocol_ok = pool
                .entry_protocol_slot
                .is_none_or(|slot| cmp::eq(slot, hot.entry_protocol_slot));
            let caps_ok = cmp::eq(
                pool.required_capability_mask & effective_caps,
                pool.required_capability_mask,
            );
            let min_ok = pool
                .min_input_tokens
                .is_none_or(|min_t| cmp::ge(hot.current_turn_input_tokens, min_t));
            let max_ok = pool
                .max_input_tokens
                .is_none_or(|max_t| cmp::le(hot.current_turn_input_tokens, max_t));
            let signal_mask_ok = cmp::ne(pool.signal_slot_mask & (1u16 << signal_slot), 0);
            let signal_ok =
                target_pool_id.map_or(signal_mask_ok, |id| cmp::eq(pool.pool_id.as_str(), id));
            let all_ok = logic::all(&[
                eligible_pool,
                protocol_ok,
                caps_ok,
                min_ok,
                max_ok,
                signal_ok,
            ]);
            mux::gate_opt(all_ok, pool.precedence)
        })
        .map(|opt| {
            opt.and_then(|winner| {
                position(cold.pools.as_ref(), |row| {
                    cmp::eq(row.pool_id.as_str(), winner.pool_id.as_str())
                })
                .map(|idx| idx as u16)
            })
        })
        .map_err(|ties| {
            let ids: Vec<&str> = ties.into_iter().map(|p| p.pool_id.as_str()).collect();
            format!("ambiguous matching pools in cold table: {ids:?}")
        })
    };

    let primary = find_cold_for(signal_name, None)?;
    mux::mux_opt_lazy(
        primary,
        |idx| Ok(Some(idx)),
        || {
            mux::mux_opt_lazy(
                signal_name.and_then(simplified_pool_for_signal),
                |simplified| find_cold_for(Some(simplified), Some(simplified)),
                || Ok(None),
            )
        },
    )
}

fn require_non_empty_default_pool(cold: &V3RouteClassifyAndHitColdTable) -> Result<u16, String> {
    let default_idx =
        mux::require_some(cold.default_pool_idx, "default pool missing in cold table")
            .map_err(str::to_owned)?;
    let default_pool = mux::require_some(
        cold.pools.get(default_idx as usize),
        "default pool index out of bounds",
    )
    .map_err(str::to_owned)?;
    mux::require(
        logic::not(default_pool.targets.is_empty()),
        "default pool is empty",
    )
    .map_err(str::to_owned)?;
    Ok(default_idx)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoolTierResolverKind {
    RoutePolicy,
    Compaction,
    DirectModel,
    Classified,
}

fn resolve_pool_tier_path(
    kind: PoolTierResolverKind,
    cold: &V3RouteClassifyAndHitColdTable,
    classified: &V3RouteClassifiedPort,
    op_ctx: &V3VirtualRouterOpContext,
) -> Result<([u16; 4], u8), String> {
    mux::mux2_lazy(
        cmp::eq(kind, PoolTierResolverKind::RoutePolicy),
        (),
        |_| resolve_route_policy_tiers(cold, classified, op_ctx),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, PoolTierResolverKind::Compaction),
                (),
                |_| resolve_compaction_tiers(cold, classified, op_ctx),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, PoolTierResolverKind::DirectModel),
                        (),
                        |_| resolve_direct_model_tiers(cold, classified, op_ctx),
                        |_| resolve_classified_tiers(cold, classified, op_ctx),
                    )
                },
            )
        },
    )
}

fn resolve_route_policy_tiers(
    cold: &V3RouteClassifyAndHitColdTable,
    classified: &V3RouteClassifiedPort,
    _op_ctx: &V3VirtualRouterOpContext,
) -> Result<([u16; 4], u8), String> {
    let idx = mux::require_some(
        classified.hot.route_policy_pool_idx,
        "route policy pool index missing",
    )
    .map_err(str::to_owned)?;
    let pool = mux::require_some(
        cold.pools.get(idx as usize),
        "route policy pool out of bounds",
    )
    .map_err(str::to_owned)?;
    mux::require(
        logic::not(pool.targets.is_empty()),
        "route policy pool is empty",
    )
    .map_err(str::to_owned)?;
    Ok(([idx, 0, 0, 0], 1))
}

fn resolve_compaction_tiers(
    cold: &V3RouteClassifyAndHitColdTable,
    _classified: &V3RouteClassifiedPort,
    _op_ctx: &V3VirtualRouterOpContext,
) -> Result<([u16; 4], u8), String> {
    let compact_idx_non_empty = cold.compact_pool_idx.filter(|&idx| {
        cold.pools
            .get(idx as usize)
            .is_some_and(|pool| logic::not(pool.targets.is_empty()))
    });
    let choice = resolve_compaction_pool_choice(cmp::is_some(&compact_idx_non_empty));
    let selected_idx = mux::mux2_lazy(
        cmp::eq(choice, V3CompactionPoolChoice::UseCompactPool),
        (cold, compact_idx_non_empty),
        |(_, compact_idx)| {
            mux::require_some(compact_idx, "non-empty compact pool selected").map_err(str::to_owned)
        },
        |(cold_table, _)| require_non_empty_default_pool(cold_table),
    )?;
    Ok(([selected_idx, 0, 0, 0], 1))
}

fn resolve_direct_model_tiers(
    _cold: &V3RouteClassifyAndHitColdTable,
    _classified: &V3RouteClassifiedPort,
    _op_ctx: &V3VirtualRouterOpContext,
) -> Result<([u16; 4], u8), String> {
    Ok(([0; 4], 0))
}

fn resolve_first_non_default_tier_pool(
    cold: &V3RouteClassifyAndHitColdTable,
    classified: &V3RouteClassifiedPort,
    default_slot: u8,
    required_signal: Option<u8>,
) -> Result<Option<u16>, String> {
    (0..(classified.candidate_len as usize)).try_fold(None, |found, pos_idx| {
        mux::mux_opt_lazy(
            found,
            |winner| Ok(Some(winner)),
            || {
                let cand_slot = classified.candidate_slots[pos_idx];
                let slot_eligible = logic::and(
                    cmp::ne(cand_slot, default_slot),
                    lut::cell_eq(required_signal, cand_slot),
                );
                mux::mux2_lazy(
                    slot_eligible,
                    (cold, &classified.hot, cand_slot),
                    |(c, h, slot)| select_cold_pool_for_signal(c, h, slot),
                    |_| Ok(None),
                )
            },
        )
    })
}

fn resolve_classified_tiers(
    cold: &V3RouteClassifyAndHitColdTable,
    classified: &V3RouteClassifiedPort,
    op_ctx: &V3VirtualRouterOpContext,
) -> Result<([u16; 4], u8), String> {
    let default_idx = require_non_empty_default_pool(cold)?;
    let missing_match_pool = cold
        .pools
        .iter()
        .find(|pool| logic::and(logic::not(pool.is_default), logic::not(pool.has_match_rule)));
    mux::mux_opt_lazy(
        missing_match_pool,
        |bad_pool| {
            Err(format!(
                "non-default pool {} missing match declaration",
                bad_pool.pool_id
            ))
        },
        || Ok(()),
    )?;

    let default_slot = position(cold.classifier.priority_order, |r| {
        cmp::eq(*r, cold.classifier.default_route)
    })
    .unwrap_or(0) as u8;
    let tier_specs = classified_tiers_with_rules(cold.classified_tier_rules, op_ctx)?;
    let (tier_pool_indices, tier_len) =
        tier_specs
            .iter()
            .take(4)
            .try_fold(([0u16; 4], 0usize), |(mut indices, len), spec| {
                let maybe_pool = mux::mux_opt_lazy(
                    spec.non_default_signal_slot(),
                    |required_signal| {
                        resolve_first_non_default_tier_pool(
                            cold,
                            classified,
                            default_slot,
                            required_signal,
                        )
                    },
                    || Ok(Some(default_idx)),
                )?;
                let write_idx = len.min(3);
                indices[write_idx] = mux::mux_opt(maybe_pool, indices[write_idx]);
                let next_len = len.saturating_add(usize::from(cmp::is_some(&maybe_pool)));
                Ok::<([u16; 4], usize), String>((indices, next_len))
            })?;
    Ok((tier_pool_indices, tier_len as u8))
}

// @table:decisions object=VirtualRouterPoolTierResolver module=virtual-router
const POOL_TIER_RESOLVER_TABLE: &[(V3VirtualRouterPoolPath, PoolTierResolverKind)] = &[
    (
        V3VirtualRouterPoolPath::RoutePolicyPool,
        PoolTierResolverKind::RoutePolicy,
    ),
    (
        V3VirtualRouterPoolPath::CompactionPool,
        PoolTierResolverKind::Compaction,
    ),
    (
        V3VirtualRouterPoolPath::DirectModelPool,
        PoolTierResolverKind::DirectModel,
    ),
    (
        V3VirtualRouterPoolPath::ClassifiedPool,
        PoolTierResolverKind::Classified,
    ),
];

fn chip_resolve_pool_tiers(
    cold: &V3RouteClassifyAndHitColdTable,
    classified: V3RouteClassifiedPort,
) -> Result<V3RouteTiersResolvedPort, String> {
    let op_ctx = V3VirtualRouterOpContext {
        is_compaction: classified.is_compaction,
        has_image: classified.hot.has_image_capability,
        has_unprojected_history_images: classified.hot.has_unprojected_history_images,
        has_route_policy_pool: cmp::is_some(&classified.hot.route_policy_pool_idx),
        has_direct_model_match: classified.hot.has_direct_model_match,
    };
    let pool_path = resolve_pool_path_with_rules(cold.pool_path_rules, &op_ctx)?;
    let resolver = decide_one(
        POOL_TIER_RESOLVER_TABLE,
        |(candidate, _)| cmp::eq(*candidate, pool_path),
        |(_, kind)| *kind,
    )
    .map_err(|_| "pool tier resolver table incomplete".to_string())?;
    let (tier_pool_indices, tier_len) =
        resolve_pool_tier_path(resolver, cold, &classified, &op_ctx)?;

    Ok(V3RouteTiersResolvedPort {
        pool_path,
        primary_signal_slot: classified.primary_signal_slot,
        tier_pool_indices,
        tier_len,
        deterministic_sample: classified.hot.deterministic_sample,
        rr_cursors: classified.hot.rr_cursors,
    })
}

// @table:decisions object=RoutePoolPickStrategy module=virtual-router
const ROUTE_POOL_PICK_STRATEGY_TABLE: &[(V3SelectionStrategy, V3L0PickStrategy)] = &[
    (
        V3SelectionStrategy::RoundRobin,
        V3L0PickStrategy::RoundRobin,
    ),
    (
        V3SelectionStrategy::Weighted,
        V3L0PickStrategy::WeightedSample,
    ),
    (
        V3SelectionStrategy::Priority,
        V3L0PickStrategy::PriorityFirst,
    ),
    (V3SelectionStrategy::Sticky, V3L0PickStrategy::PriorityFirst),
    (
        V3SelectionStrategy::ActiveQueue,
        V3L0PickStrategy::PriorityFirst,
    ),
];

impl V3L0CandidatePickPolicy<V3RouteTiersResolvedPort, V3RouteHitDecision>
    for V3RouteClassifyAndHitColdTable
{
    fn prepare_pick(&self, resolved: &V3RouteTiersResolvedPort) -> Result<V3L0PickRequest, String> {
        mux::mux2_lazy(
            cmp::eq(resolved.pool_path, V3VirtualRouterPoolPath::DirectModelPool),
            (self, resolved),
            |_| {
                Ok(V3L0PickRequest {
                    strategy: V3L0PickStrategy::PassthroughNone,
                    candidate_count: 0,
                    direct_slot: None,
                    rr_cursor: 0,
                    sample: 0,
                    session_seed: 0,
                })
            },
            |(cold, port)| {
                mux::require(cmp::gt(port.tier_len, 0), "selection plan is empty")
                    .map_err(str::to_owned)?;
                let first_pool_idx = port.tier_pool_indices[0];
                let first_pool = mux::require_some(
                    cold.pools.get(first_pool_idx as usize),
                    "resolved primary pool out of bounds",
                )
                .map_err(str::to_owned)?;
                mux::require(
                    logic::not(first_pool.targets.is_empty()),
                    "resolved primary pool has zero targets",
                )
                .map_err(str::to_owned)?;
                let strategy = decide_one(
                    ROUTE_POOL_PICK_STRATEGY_TABLE,
                    |(s, _)| cmp::eq(s, &first_pool.strategy),
                    |(_, mapped)| *mapped,
                )
                .map_err(|_| "route pool pick strategy table incomplete".to_string())?;
                Ok(V3L0PickRequest {
                    strategy,
                    candidate_count: first_pool.targets.len(),
                    direct_slot: None,
                    rr_cursor: port.rr_cursors[0],
                    sample: port.deterministic_sample,
                    session_seed: 0,
                })
            },
        )
    }

    fn candidate_lane(
        &self,
        resolved: &V3RouteTiersResolvedPort,
        index: usize,
    ) -> V3L0CandidateLane {
        self.pools
            .get(resolved.tier_pool_indices[0] as usize)
            .and_then(|pool| pool.targets.get(index))
            .map_or(
                V3L0CandidateLane {
                    eligible: false,
                    priority: 0,
                    weight: 1,
                    identity_hash: index as u64,
                },
                |target| V3L0CandidateLane {
                    eligible: true,
                    priority: target.priority,
                    weight: u64::from(target.weight.max(1)),
                    identity_hash: index as u64,
                },
            )
    }

    fn finalize_pick(
        &self,
        resolved: V3RouteTiersResolvedPort,
        picked: V3L0PickResult,
    ) -> Result<V3RouteHitDecision, String> {
        Ok(mux::mux2_lazy(
            cmp::eq(resolved.pool_path, V3VirtualRouterPoolPath::DirectModelPool),
            (self, resolved, picked),
            |(_, port, _)| V3RouteHitDecision {
                pool_path: port.pool_path,
                primary_signal_slot: port.primary_signal_slot,
                tier_pool_indices: port.tier_pool_indices,
                tier_len: 0,
                primary_pool_idx: None,
                primary_target_idx: 0,
                rr_next_cursors: port.rr_cursors,
            },
            |(cold, port, pick_res)| {
                let active_tiers = (port.tier_len as usize).min(4);
                let rr_next_cursors =
                    (0..active_tiers).fold(port.rr_cursors, |mut cursors, tier_slot| {
                        let pool_idx = port.tier_pool_indices[tier_slot];
                        let advance = cold.pools.get(pool_idx as usize).is_some_and(|pool| {
                            logic::and(
                                cmp::eq(&pool.strategy, &V3SelectionStrategy::RoundRobin),
                                logic::not(pool.targets.is_empty()),
                            )
                        });
                        cursors[tier_slot] = mux::mux2(
                            advance,
                            port.rr_cursors[tier_slot].wrapping_add(1),
                            cursors[tier_slot],
                        );
                        cursors
                    });
                V3RouteHitDecision {
                    pool_path: port.pool_path,
                    primary_signal_slot: port.primary_signal_slot,
                    tier_pool_indices: port.tier_pool_indices,
                    tier_len: port.tier_len,
                    primary_pool_idx: Some(port.tier_pool_indices[0]),
                    primary_target_idx: pick_res.chosen_index.unwrap_or(0) as u16,
                    rr_next_cursors,
                }
            },
        ))
    }
}

#[compile_chips(typed)]
pub fn v3_route_classify_and_hit_circuit(
) -> impl CompositeChip<V3RouteClassifyAndHitColdTable, V3RouteHitHotInput, V3RouteHitDecision> {
    StaticChain::bind_chips(
        "routecodex.v3.route.classify_and_hit",
        "route-hot-facts",
        "route-hit-decision",
        [
            Chip::new(
                "classify_turn_signals",
                "route-hot-facts",
                "route-classified-signals",
                Effect::Pure,
                chip_classify_turn_signals,
            ),
            Chip::new(
                "resolve_pool_tiers",
                "route-classified-signals",
                "route-resolved-tiers",
                Effect::Pure,
                chip_resolve_pool_tiers,
            ),
            Chip::new(
                "routecodex.v3.l0.weighted_candidate_pick",
                "route-resolved-tiers",
                "route-hit-decision",
                Effect::Pure,
                l0_weighted_candidate_pick,
            ),
        ],
    )
}

pub fn v3_route_classify_and_hit_chain_descriptor() -> Value {
    describe_chip_inspection(&v3_route_classify_and_hit_circuit().inspect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_path_table_enforces_exact_precedence_and_hot_ports_fit_128b() {
        assert!(std::mem::size_of::<V3RouteHitHotInput>() <= 128);
        assert!(std::mem::size_of::<V3RouteClassifiedPort>() <= 128);
        assert!(std::mem::size_of::<V3RouteTiersResolvedPort>() <= 128);
        assert!(std::mem::size_of::<V3RouteHitDecision>() <= 128);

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

    #[test]
    fn route_classify_and_hit_swaps_pool_behavior_purely_via_cold_table() {
        let cold_a = V3RouteClassifyAndHitColdTable {
            pools: Arc::from([
                V3ColdPoolRow {
                    pool_id: "default".to_string(),
                    is_default: true,
                    has_match_rule: false,
                    precedence: 100,
                    entry_protocol_slot: None,
                    required_capability_mask: 0,
                    signal_slot_mask: 0,
                    min_input_tokens: None,
                    max_input_tokens: None,
                    strategy: V3SelectionStrategy::RoundRobin,
                    targets: vec![V3ColdPoolTargetRow {
                        priority: 1,
                        weight: 1,
                    }],
                },
                V3ColdPoolRow {
                    pool_id: "long_a".to_string(),
                    is_default: false,
                    has_match_rule: true,
                    precedence: 10,
                    entry_protocol_slot: None,
                    required_capability_mask: 0,
                    signal_slot_mask: 1u16 << 2,
                    min_input_tokens: Some(50_000),
                    max_input_tokens: None,
                    strategy: V3SelectionStrategy::Weighted,
                    targets: vec![
                        V3ColdPoolTargetRow {
                            priority: 1,
                            weight: 1,
                        },
                        V3ColdPoolTargetRow {
                            priority: 1,
                            weight: 9,
                        },
                    ],
                },
            ]),
            default_pool_idx: Some(0),
            compact_pool_idx: None,
            ..V3RouteClassifyAndHitColdTable::default()
        };
        let mut cold_b = cold_a.clone();
        cold_b.pools = Arc::from([
            cold_a.pools[0].clone(),
            V3ColdPoolRow {
                min_input_tokens: Some(200_000),
                ..cold_a.pools[1].clone()
            },
        ]);

        let hot = V3RouteHitHotInput {
            turn_facts: V3RouteTurnFactsHot {
                reached_long_context: true,
                latest_message_from_user: true,
                ..V3RouteTurnFactsHot::default()
            },
            current_turn_input_tokens: 80_000,
            deterministic_sample: 5,
            ..V3RouteHitHotInput::default()
        };

        let circuit = v3_route_classify_and_hit_circuit();
        let hit_a = circuit.run(&cold_a, hot).unwrap();
        let hit_b = circuit.run(&cold_b, hot).unwrap();
        assert_eq!(hit_a.primary_pool_idx, Some(1));
        assert_eq!(hit_a.primary_target_idx, 1);
        assert_eq!(hit_b.primary_pool_idx, Some(0));

        static FORCE_CLASSIFIED_POOL_RULES: &[V3PoolPathDecisionRow] = &[V3PoolPathDecisionRow {
            require_compaction: None,
            require_no_images_for_policy: false,
            require_route_policy_pool: None,
            require_direct_model_match: None,
            path: V3VirtualRouterPoolPath::ClassifiedPool,
        }];
        let direct_ctx = V3VirtualRouterOpContext {
            has_direct_model_match: true,
            ..V3VirtualRouterOpContext::default()
        };
        assert!(evaluate_virtual_router_transition(
            V3VirtualRouterState::Classified,
            V3VirtualRouterOp::SelectDirectModelPool,
            &direct_ctx,
        )
        .is_ok());
        assert!(evaluate_virtual_router_transition_with_rules(
            FORCE_CLASSIFIED_POOL_RULES,
            V3VirtualRouterState::Classified,
            V3VirtualRouterOp::SelectDirectModelPool,
            &direct_ctx,
        )
        .is_err());
        assert!(evaluate_virtual_router_transition_with_rules(
            FORCE_CLASSIFIED_POOL_RULES,
            V3VirtualRouterState::Classified,
            V3VirtualRouterOp::SelectClassifiedPool,
            &direct_ctx,
        )
        .is_ok());
    }

    #[test]
    fn route_chip_compaction_uses_explicit_compact_or_falls_back_to_default() {
        let default_row = V3ColdPoolRow {
            pool_id: "default".to_string(),
            is_default: true,
            has_match_rule: false,
            precedence: 100,
            entry_protocol_slot: None,
            required_capability_mask: 0,
            signal_slot_mask: 0,
            min_input_tokens: None,
            max_input_tokens: None,
            strategy: V3SelectionStrategy::Priority,
            targets: vec![V3ColdPoolTargetRow {
                priority: 1,
                weight: 1,
            }],
        };
        let compact_non_empty = V3ColdPoolRow {
            pool_id: "compact".to_string(),
            is_default: false,
            has_match_rule: true,
            precedence: 10,
            entry_protocol_slot: None,
            required_capability_mask: 0,
            signal_slot_mask: 1,
            min_input_tokens: None,
            max_input_tokens: None,
            strategy: V3SelectionStrategy::Priority,
            targets: vec![V3ColdPoolTargetRow {
                priority: 1,
                weight: 1,
            }],
        };
        let compact_empty = V3ColdPoolRow {
            targets: Vec::new(),
            ..compact_non_empty.clone()
        };
        let hot = V3RouteHitHotInput {
            turn_facts: V3RouteTurnFactsHot {
                is_compaction: true,
                ..V3RouteTurnFactsHot::default()
            },
            ..V3RouteHitHotInput::default()
        };
        let circuit = v3_route_classify_and_hit_circuit();

        let cold_explicit = V3RouteClassifyAndHitColdTable {
            pools: Arc::from([default_row.clone(), compact_non_empty]),
            default_pool_idx: Some(0),
            compact_pool_idx: Some(1),
            ..V3RouteClassifyAndHitColdTable::default()
        };
        assert_eq!(
            circuit.run(&cold_explicit, hot).unwrap().primary_pool_idx,
            Some(1)
        );

        let cold_empty = V3RouteClassifyAndHitColdTable {
            pools: Arc::from([default_row.clone(), compact_empty]),
            default_pool_idx: Some(0),
            compact_pool_idx: Some(1),
            ..V3RouteClassifyAndHitColdTable::default()
        };
        assert_eq!(
            circuit.run(&cold_empty, hot).unwrap().primary_pool_idx,
            Some(0)
        );

        let cold_absent = V3RouteClassifyAndHitColdTable {
            pools: Arc::from([default_row]),
            default_pool_idx: Some(0),
            compact_pool_idx: None,
            ..V3RouteClassifyAndHitColdTable::default()
        };
        assert_eq!(
            circuit.run(&cold_absent, hot).unwrap().primary_pool_idx,
            Some(0)
        );
    }
}
