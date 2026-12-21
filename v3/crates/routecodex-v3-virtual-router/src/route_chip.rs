//! AppSDK Gateway Chip Candidate: `routecodex.v3.route.classify_and_hit`.
//!
//! - 100% `Effect::Pure`, zero locks, zero clock/env/disk/network IO
//! - Cold table `&V3RouteClassifyAndHitColdTable` adjudicated solely by `appsdk-table-engine`
//! - Hot ports strictly `<= 128` bytes (`Copy`, zero config-tree clones, zero `serde_json::Value`).

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_config::table_fsm::{
    decide_one, matching, ordered, position, precedence, TableFsmEnabledOp, TableFsmOpRule,
    TableFsmSpec,
};
use routecodex_v3_config::V3SelectionStrategy;
use routecodex_v3_route_classifier::{
    V3RouteClassifierColdTable, V3RouteTurnFactsHot, DEFAULT_ROUTE_CLASSIFIER_COLD_TABLE,
};
use serde_json::Value;
use std::sync::Arc;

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
pub enum V3ClassifiedTierSpec {
    FirstNonDefault { signal_slot: Option<u8> },
    Default,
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
        |(has_compact, _)| *has_compact == has_non_empty_compact,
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
    let policy_eligible = !ctx.is_compaction
        && !ctx.has_image
        && !ctx.has_unprojected_history_images
        && ctx.has_route_policy_pool;
    ordered(rules, |row| {
        if row.require_no_images_for_policy {
            return policy_eligible;
        }
        !policy_eligible
            && row
                .require_compaction
                .is_none_or(|c| c == ctx.is_compaction)
            && row
                .require_route_policy_pool
                .is_none_or(|p| p == ctx.has_route_policy_pool)
            && row
                .require_direct_model_match
                .is_none_or(|d| d == ctx.has_direct_model_match)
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
            (*current, *history) == (ctx.has_image, ctx.has_unprojected_history_images)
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
    if !matches!(state, V3VirtualRouterState::Classified) {
        return Err(deny_reason.to_string());
    }
    let resolved = resolve_pool_path_with_rules(eval.pool_path_rules, &eval.op_ctx)?;
    if resolved == expected {
        Ok(())
    } else {
        Err(deny_reason.to_string())
    }
}

const ROUTER_STAGE_TABLE: TableFsmSpec<
    V3VirtualRouterState,
    V3VirtualRouterOp,
    RouterStageEvalCtx,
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
            guard: |s, eval| {
                guard_router_pool_path(
                    s,
                    eval,
                    V3VirtualRouterPoolPath::RoutePolicyPool,
                    "route policy pool not selected by cold table",
                )
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::RoutePolicyPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectCompactionPool,
            guard: |s, eval| {
                guard_router_pool_path(
                    s,
                    eval,
                    V3VirtualRouterPoolPath::CompactionPool,
                    "compaction pool not selected by cold table",
                )
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::CompactionPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectDirectModelPool,
            guard: |s, eval| {
                guard_router_pool_path(
                    s,
                    eval,
                    V3VirtualRouterPoolPath::DirectModelPool,
                    "direct model pool not selected by cold table",
                )
            },
            plan: |_, _| V3VirtualRouterTransitionPlan::ResolvePool {
                path: V3VirtualRouterPoolPath::DirectModelPool,
            },
        },
        TableFsmOpRule {
            op: V3VirtualRouterOp::SelectClassifiedPool,
            guard: |s, eval| {
                guard_router_pool_path(
                    s,
                    eval,
                    V3VirtualRouterPoolPath::ClassifiedPool,
                    "classified pool not selected by cold table",
                )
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

pub fn enabled_virtual_router_operations_with_rules(
    pool_path_rules: &'static [V3PoolPathDecisionRow],
    state: V3VirtualRouterState,
    ctx: &V3VirtualRouterOpContext,
) -> Vec<V3VirtualRouterEnabledOp> {
    let eval = RouterStageEvalCtx {
        op_ctx: *ctx,
        pool_path_rules,
    };
    ROUTER_STAGE_TABLE.enabled_operations(state, &eval)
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
    ROUTER_STAGE_TABLE.evaluate(state, op, &eval)
}

pub fn evaluate_virtual_router_transition(
    state: V3VirtualRouterState,
    op: V3VirtualRouterOp,
    ctx: &V3VirtualRouterOpContext,
) -> Result<V3VirtualRouterTransitionPlan, String> {
    evaluate_virtual_router_transition_with_rules(DEFAULT_POOL_PATH_RULES, state, op, ctx)
}

pub fn apply_virtual_router_transition(
    state: V3VirtualRouterState,
    plan: &V3VirtualRouterTransitionPlan,
) -> V3VirtualRouterState {
    ROUTER_STAGE_TABLE.apply(state, plan)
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
        *r == cold.classifier.default_route
    })
    .unwrap_or(0) as u8;
    let mut candidate_slots = [default_slot; 8];
    let mut len = 0usize;

    if let Some(mask) = hot.preclassified_signal_mask {
        for idx in 0..cold.classifier.priority_order.len().min(8) {
            if idx as u8 != default_slot && (mask & (1u16 << idx)) != 0 {
                candidate_slots[len] = idx as u8;
                len += 1;
            }
        }
    } else {
        for (idx, route_name) in matching(cold.classifier.priority_order, |_| true).enumerate() {
            if idx >= 7 || *route_name == cold.classifier.default_route {
                continue;
            }
            let triggered = ordered(cold.classifier.signal_rules, |row| {
                row.route_name == *route_name && hot.turn_facts.matches_predicate(row.predicate)
            })
            .is_some();
            if triggered {
                candidate_slots[len] = idx as u8;
                len += 1;
            }
        }
    }

    let primary_signal_slot = if len == 0 {
        candidate_slots[0] = default_slot;
        len = 1;
        default_slot
    } else {
        let first = candidate_slots[0];
        let first_name = cold.classifier.priority_order[first as usize];
        if cold.classifier.truncate_candidates_on_compaction
            && first_name == cold.classifier.compaction_route
        {
            len = 1;
        }
        if len < 8 {
            candidate_slots[len] = default_slot;
            len += 1;
        }
        first
    };
    let is_compaction = hot.turn_facts.is_compaction
        || cold
            .classifier
            .priority_order
            .get(primary_signal_slot as usize)
            == Some(&cold.classifier.compaction_route);

    Ok(V3RouteClassifiedPort {
        primary_signal_slot,
        candidate_slots,
        candidate_len: len as u8,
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
                position(cold.capability_vocabulary, |cap| *cap == name).map(|slot| 1u32 << slot)
            })
            .unwrap_or(0);
        let effective_caps = hot.request_capability_mask | signal_cap_bit;

        precedence(cold.pools.as_ref(), |pool| {
            if pool.is_default || !pool.has_match_rule || pool.targets.is_empty() {
                return None;
            }
            let protocol_ok = pool
                .entry_protocol_slot
                .is_none_or(|slot| slot == hot.entry_protocol_slot);
            let caps_ok =
                (pool.required_capability_mask & effective_caps) == pool.required_capability_mask;
            let min_ok = pool
                .min_input_tokens
                .is_none_or(|min_t| hot.current_turn_input_tokens >= min_t);
            let max_ok = pool
                .max_input_tokens
                .is_none_or(|max_t| hot.current_turn_input_tokens <= max_t);
            let signal_ok = match target_pool_id {
                Some(id) => pool.pool_id == id,
                None => (pool.signal_slot_mask & (1u16 << signal_slot)) != 0,
            };
            (protocol_ok && caps_ok && min_ok && max_ok && signal_ok).then_some(pool.precedence)
        })
        .map(|opt| {
            opt.and_then(|winner| {
                position(cold.pools.as_ref(), |row| row.pool_id == winner.pool_id)
                    .map(|idx| idx as u16)
            })
        })
        .map_err(|ties| {
            let ids: Vec<&str> = ties.into_iter().map(|p| p.pool_id.as_str()).collect();
            format!("ambiguous matching pools in cold table: {ids:?}")
        })
    };

    if let Some(idx) = find_cold_for(signal_name, None)? {
        return Ok(Some(idx));
    }
    if let Some(simplified) = signal_name.and_then(simplified_pool_for_signal) {
        return find_cold_for(Some(simplified), Some(simplified));
    }
    Ok(None)
}

fn chip_resolve_pool_tiers(
    cold: &V3RouteClassifyAndHitColdTable,
    classified: V3RouteClassifiedPort,
) -> Result<V3RouteTiersResolvedPort, String> {
    let op_ctx = V3VirtualRouterOpContext {
        is_compaction: classified.is_compaction,
        has_image: classified.hot.has_image_capability,
        has_unprojected_history_images: classified.hot.has_unprojected_history_images,
        has_route_policy_pool: classified.hot.route_policy_pool_idx.is_some(),
        has_direct_model_match: classified.hot.has_direct_model_match,
    };
    let pool_path = resolve_pool_path_with_rules(cold.pool_path_rules, &op_ctx)?;
    let mut tier_pool_indices = [0u16; 4];
    let mut tier_len = 0usize;

    match pool_path {
        V3VirtualRouterPoolPath::RoutePolicyPool => {
            let idx = classified
                .hot
                .route_policy_pool_idx
                .ok_or_else(|| "route policy pool index missing".to_string())?;
            let pool = cold
                .pools
                .get(idx as usize)
                .ok_or_else(|| "route policy pool out of bounds".to_string())?;
            if pool.targets.is_empty() {
                return Err("route policy pool is empty".to_string());
            }
            tier_pool_indices[0] = idx;
            tier_len = 1;
        }
        V3VirtualRouterPoolPath::CompactionPool => {
            let compact_idx_non_empty = cold.compact_pool_idx.filter(|&idx| {
                cold.pools
                    .get(idx as usize)
                    .is_some_and(|pool| !pool.targets.is_empty())
            });
            match resolve_compaction_pool_choice(compact_idx_non_empty.is_some()) {
                V3CompactionPoolChoice::UseCompactPool => {
                    tier_pool_indices[0] =
                        compact_idx_non_empty.expect("non-empty compact pool selected");
                    tier_len = 1;
                }
                V3CompactionPoolChoice::FallbackDefaultPool => {
                    let default_idx = cold
                        .default_pool_idx
                        .ok_or_else(|| "default pool missing in cold table".to_string())?;
                    let default_pool = cold
                        .pools
                        .get(default_idx as usize)
                        .ok_or_else(|| "default pool index out of bounds".to_string())?;
                    if default_pool.targets.is_empty() {
                        return Err("default pool is empty".to_string());
                    }
                    tier_pool_indices[0] = default_idx;
                    tier_len = 1;
                }
            }
        }
        V3VirtualRouterPoolPath::DirectModelPool => {
            tier_len = 0;
        }
        V3VirtualRouterPoolPath::ClassifiedPool => {
            let default_idx = cold
                .default_pool_idx
                .ok_or_else(|| "default pool missing in cold table".to_string())?;
            let default_pool = cold
                .pools
                .get(default_idx as usize)
                .ok_or_else(|| "default pool index out of bounds".to_string())?;
            if default_pool.targets.is_empty() {
                return Err("default pool is empty".to_string());
            }
            for pool in cold.pools.iter() {
                if !pool.is_default && !pool.has_match_rule {
                    return Err(format!(
                        "non-default pool {} missing match declaration",
                        pool.pool_id
                    ));
                }
            }
            let default_slot = position(cold.classifier.priority_order, |r| {
                *r == cold.classifier.default_route
            })
            .unwrap_or(0) as u8;
            let tier_specs = classified_tiers_with_rules(cold.classified_tier_rules, &op_ctx)?;
            for spec in tier_specs.iter().take(4) {
                match spec {
                    V3ClassifiedTierSpec::Default => {
                        tier_pool_indices[tier_len] = default_idx;
                        tier_len += 1;
                    }
                    V3ClassifiedTierSpec::FirstNonDefault { signal_slot } => {
                        for pos_idx in 0..(classified.candidate_len as usize) {
                            let cand_slot = classified.candidate_slots[pos_idx];
                            if cand_slot == default_slot {
                                continue;
                            }
                            if signal_slot.is_some_and(|req| req != cand_slot) {
                                continue;
                            }
                            if let Some(matched_idx) =
                                select_cold_pool_for_signal(cold, &classified.hot, cand_slot)?
                            {
                                tier_pool_indices[tier_len] = matched_idx;
                                tier_len += 1;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(V3RouteTiersResolvedPort {
        pool_path,
        primary_signal_slot: classified.primary_signal_slot,
        tier_pool_indices,
        tier_len: tier_len as u8,
        deterministic_sample: classified.hot.deterministic_sample,
        rr_cursors: classified.hot.rr_cursors,
    })
}

fn chip_order_and_hit_target(
    cold: &V3RouteClassifyAndHitColdTable,
    resolved: V3RouteTiersResolvedPort,
) -> Result<V3RouteHitDecision, String> {
    if resolved.pool_path == V3VirtualRouterPoolPath::DirectModelPool {
        return Ok(V3RouteHitDecision {
            pool_path: resolved.pool_path,
            primary_signal_slot: resolved.primary_signal_slot,
            tier_pool_indices: resolved.tier_pool_indices,
            tier_len: 0,
            primary_pool_idx: None,
            primary_target_idx: 0,
            rr_next_cursors: resolved.rr_cursors,
        });
    }
    if resolved.tier_len == 0 {
        return Err("selection plan is empty".to_string());
    }
    let mut rr_next_cursors = resolved.rr_cursors;
    let first_pool_idx = resolved.tier_pool_indices[0];
    let first_pool = cold
        .pools
        .get(first_pool_idx as usize)
        .ok_or_else(|| "resolved primary pool out of bounds".to_string())?;
    if first_pool.targets.is_empty() {
        return Err("resolved primary pool has zero targets".to_string());
    }

    let primary_target_idx = match first_pool.strategy {
        V3SelectionStrategy::RoundRobin => {
            let cur = resolved.rr_cursors[0] as usize;
            let winner = cur % first_pool.targets.len();
            rr_next_cursors[0] = resolved.rr_cursors[0].wrapping_add(1);
            winner as u16
        }
        V3SelectionStrategy::Weighted => {
            let max_prio = first_pool
                .targets
                .iter()
                .map(|t| t.priority)
                .max()
                .unwrap_or(0);
            let total_weight: u64 = first_pool
                .targets
                .iter()
                .filter(|t| t.priority == max_prio)
                .map(|t| u64::from(t.weight.max(1)))
                .sum();
            let mut point = resolved.deterministic_sample % total_weight.max(1);
            let mut chosen = 0u16;
            for (idx, target) in first_pool.targets.iter().enumerate() {
                if target.priority != max_prio {
                    continue;
                }
                let w = u64::from(target.weight.max(1));
                if point < w {
                    chosen = idx as u16;
                    break;
                }
                point = point.saturating_sub(w);
            }
            chosen
        }
        V3SelectionStrategy::Priority
        | V3SelectionStrategy::Sticky
        | V3SelectionStrategy::ActiveQueue => {
            let max_prio = first_pool
                .targets
                .iter()
                .map(|t| t.priority)
                .max()
                .unwrap_or(0);
            position(&first_pool.targets, |t| t.priority == max_prio).unwrap_or(0) as u16
        }
    };

    for (tier_slot, next_cursor) in rr_next_cursors
        .iter_mut()
        .enumerate()
        .take((resolved.tier_len as usize).min(4))
        .skip(1)
    {
        let pool_idx = resolved.tier_pool_indices[tier_slot];
        if let Some(pool) = cold.pools.get(pool_idx as usize) {
            if matches!(pool.strategy, V3SelectionStrategy::RoundRobin) && !pool.targets.is_empty()
            {
                *next_cursor = resolved.rr_cursors[tier_slot].wrapping_add(1);
            }
        }
    }

    Ok(V3RouteHitDecision {
        pool_path: resolved.pool_path,
        primary_signal_slot: resolved.primary_signal_slot,
        tier_pool_indices: resolved.tier_pool_indices,
        tier_len: resolved.tier_len,
        primary_pool_idx: Some(first_pool_idx),
        primary_target_idx,
        rr_next_cursors,
    })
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
                "order_and_hit_target",
                "route-resolved-tiers",
                "route-hit-decision",
                Effect::Pure,
                chip_order_and_hit_target,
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
        eprintln!(
            "[wave5-evidence] route.classify_and_hit size_of(bytes): HotInput={} ClassifiedPort={} TiersPort={} Decision={}",
            std::mem::size_of::<V3RouteHitHotInput>(),
            std::mem::size_of::<V3RouteClassifiedPort>(),
            std::mem::size_of::<V3RouteTiersResolvedPort>(),
            std::mem::size_of::<V3RouteHitDecision>(),
        );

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
