use routecodex_v3_config::table_fsm::{matching_map, member, precedence};
use routecodex_v3_config::{
    V3Config05ManifestPublished, V3DirectModelResolution, V3RoutePoolManifest,
    V3RoutePoolMatchManifest, V3RoutePoolTargetManifest, V3RouteTargetKind, V3SelectionStrategy,
};
pub use routecodex_v3_route_classifier::RouteClassification;
use routecodex_v3_route_classifier::DEFAULT_ROUTE;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

pub mod route_chip;
mod route_types;
pub use route_chip::{
    apply_virtual_router_transition, enabled_virtual_router_operations,
    evaluate_virtual_router_transition, resolve_virtual_router_pool_path,
    v3_route_classify_and_hit_chain_descriptor, v3_route_classify_and_hit_circuit, V3ColdPoolRow,
    V3ColdPoolTargetRow, V3RouteClassifiedPort, V3RouteClassifyAndHitColdTable, V3RouteHitDecision,
    V3RouteHitHotInput, V3RouteTiersResolvedPort, V3VirtualRouterEnabledOp, V3VirtualRouterOp,
    V3VirtualRouterOpContext, V3VirtualRouterPoolPath, V3VirtualRouterState,
    V3VirtualRouterTransitionPlan,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RouterRequestFacts {
    pub entry_protocol: String,
    pub client_model: Option<String>,
    pub capabilities: BTreeSet<String>,
    /// Complete-request token count. This is the full payload estimate and is
    /// carried to Target for provider capacity/context-window estimation. It
    /// must never drive pool `min_input_tokens`/`max_input_tokens` matching.
    pub input_tokens: u64,
    /// Current-turn token count. Pool classification matching reads only this
    /// value, so completed history cannot push a request into a
    /// min/max-bounded pool. It is not the full request capacity.
    pub current_turn_input_tokens: u64,
    /// Observable history only. Compact requests leave this unset.
    pub estimated_history_turns: Option<u64>,
    pub route_classification: RouteClassification,
}

impl V3RouterRequestFacts {
    pub fn from_endpoint(endpoint: &str) -> Self {
        Self {
            entry_protocol: protocol_from_endpoint(endpoint),
            client_model: None,
            capabilities: BTreeSet::new(),
            input_tokens: 0,
            current_turn_input_tokens: 0,
            estimated_history_turns: None,
            route_classification: RouteClassification::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Router05RequestClassified {
    pub server_id: String,
    pub routing_group_id: String,
    pub endpoint: String,
    pub facts: V3RouterRequestFacts,
    pub route_policy_pool: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct V3Router06RoutePoolResolved {
    server_id: String,
    routing_group_id: String,
    facts: V3RouterRequestFacts,
    tiers: Vec<V3Router06SelectionPlanTier>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Router06SelectionPlanTier {
    pool_id: String,
    selection: V3SelectionStrategy,
    targets: Vec<V3RoutePoolTargetManifest>,
    direct_provider_model: Option<(String, String)>,
}

impl V3Router06RoutePoolResolved {
    pub fn routing_group_id(&self) -> &str {
        &self.routing_group_id
    }

    pub fn tier_count(&self) -> usize {
        self.tiers.len()
    }

    pub fn candidate_count(&self) -> usize {
        self.tiers.iter().map(|tier| tier.targets.len()).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Router07OpaqueTargetHitOnce {
    pub server_id: String,
    pub routing_group_id: String,
    pub pool_id: String,
    pub route_classification_reason: String,
    pub target_index: usize,
    pub target_kind: V3RouteTargetKind,
    pub target_id: Option<String>,
    pub target_plan: Vec<V3Router07OpaqueTargetPlanEntry>,
    pub request_client_model: Option<String>,
    pub request_capabilities: BTreeSet<String>,
    pub request_input_tokens: u64,
    pub estimated_history_turns: Option<u64>,
    pub hit_count: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Router07OpaqueTargetPlanEntry {
    pub tier_index: usize,
    pub pool_id: String,
    pub target_index: usize,
    pub target_kind: V3RouteTargetKind,
    pub target_id: Option<String>,
    /// Optional provider interface pin carried from the route target. Target
    /// expansion uses it to select a single interface candidate set.
    pub interface: Option<String>,
    /// Captured target scheduling controls for synthetic pools whose targets
    /// do not have a manifest pool for Target to look up.
    pub priority: i32,
    pub weight: u32,
    /// The owning pool selects session-sticky providers. Target10 keeps one
    /// primary/standby pair per `(pool, session)` instead of sampling weights.
    /// Set only for `provider.model` direct routes: the resolved provider and
    /// canonical model, carried on the plan because the synthetic `direct`
    /// pool has no manifest declaration for Target to look up.
    pub direct_provider_model: Option<(String, String)>,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum V3VirtualRouterError {
    #[error("server {0} is absent or disabled")]
    ServerUnavailable(String),
    #[error("route group {0} is absent")]
    RouteGroupMissing(String),
    #[error("route group {0} has no explicit default pool")]
    DefaultPoolMissing(String),
    #[error("route group {0} explicit default pool is empty")]
    DefaultPoolEmpty(String),
    #[error("route group {group_id} pool {pool_id} is absent")]
    PoolMissing { group_id: String, pool_id: String },
    #[error("route group {group_id} pool {pool_id} is empty")]
    PoolEmpty { group_id: String, pool_id: String },
    #[error("route group {0} selection plan is empty")]
    SelectionPlanEmpty(String),
    #[error("route group {group_id} has ambiguous matching pools: {pool_ids:?}")]
    AmbiguousPoolMatches {
        group_id: String,
        pool_ids: Vec<String>,
    },
    #[error("route group {group_id} route object {route_object} is absent")]
    RouteObjectMissing {
        group_id: String,
        route_object: String,
    },
    #[error("route group {group_id} non-default pool {pool_id} has no match declaration")]
    PoolMatchMissing { group_id: String, pool_id: String },
    #[error("routing facts entry protocol is empty or does not match endpoint {0}")]
    InvalidRoutingFacts(String),
}

#[derive(Debug, Default)]
struct V3RouterSelectionState {
    cursors: BTreeMap<String, usize>,
    swrr_current: BTreeMap<String, Vec<i64>>,
}

#[derive(Debug, Clone, Default)]
pub struct V3VirtualRouter {
    selection_state: Arc<Mutex<V3RouterSelectionState>>,
}

impl V3VirtualRouter {
    /// Router backed by process-wide selection state so round-robin cursors and
    /// SWRR scores survive across requests. State keys are
    /// `server:group:pool`, so listeners never share a cursor.
    pub fn process_shared() -> Self {
        static SHARED: OnceLock<Arc<Mutex<V3RouterSelectionState>>> = OnceLock::new();
        Self {
            selection_state: SHARED.get_or_init(Default::default).clone(),
        }
    }

    pub fn classify_request(
        &self,
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        endpoint: &str,
    ) -> Result<V3Router05RequestClassified, V3VirtualRouterError> {
        self.classify_request_with_facts(
            manifest,
            server_id,
            endpoint,
            V3RouterRequestFacts::from_endpoint(endpoint),
        )
    }

    pub fn classify_request_with_facts(
        &self,
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        endpoint: &str,
        facts: V3RouterRequestFacts,
    ) -> Result<V3Router05RequestClassified, V3VirtualRouterError> {
        let endpoint_protocol = protocol_from_endpoint(endpoint);
        if facts.entry_protocol.trim().is_empty() || facts.entry_protocol != endpoint_protocol {
            return Err(V3VirtualRouterError::InvalidRoutingFacts(
                endpoint.to_string(),
            ));
        }
        let server = manifest
            .servers
            .get(server_id)
            .filter(|server| server.enabled)
            .ok_or_else(|| V3VirtualRouterError::ServerUnavailable(server_id.to_string()))?;
        Ok(V3Router05RequestClassified {
            server_id: server.id.clone(),
            routing_group_id: server.routing_group.clone(),
            endpoint: endpoint.to_string(),
            facts,
            route_policy_pool: None,
        })
    }

    pub fn with_route_policy_pool(
        mut classified: V3Router05RequestClassified,
        route_policy_pool: Option<String>,
    ) -> V3Router05RequestClassified {
        classified.route_policy_pool = route_policy_pool;
        classified
    }

    pub fn resolve_route_pool_plan(
        &self,
        manifest: &V3Config05ManifestPublished,
        classified: V3Router05RequestClassified,
    ) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
        self.resolve_route_pool_plan_with_history_images(manifest, classified, false)
    }

    pub fn resolve_route_pool_plan_with_history_images(
        &self,
        manifest: &V3Config05ManifestPublished,
        classified: V3Router05RequestClassified,
        has_unprojected_history_images: bool,
    ) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
        let is_openai_images = classified.facts.entry_protocol == "openai_images";
        let is_compaction = !is_openai_images
            && (classified.facts.route_classification.route_name == "compact"
                || classified
                    .endpoint
                    .trim_end_matches('/')
                    .ends_with("/responses/compact"));
        let has_image = !is_openai_images && member(&classified.facts.capabilities, "vision");
        let mut classified = classified;
        let direct_candidate = classified
            .facts
            .client_model
            .as_deref()
            .and_then(
                |requested| match manifest.resolve_direct_provider_model(requested) {
                    V3DirectModelResolution::NotDirect => None,
                    V3DirectModelResolution::Resolved {
                        provider_id,
                        model_id,
                        ..
                    } => {
                        let is_image_provider = manifest
                            .providers
                            .get(&provider_id)
                            .is_some_and(|provider| provider.provider_type == "openai_images");
                        (is_image_provider == is_openai_images).then_some((provider_id, model_id))
                    }
                },
            );
        if is_openai_images {
            return resolve_openai_images_pool_plan(manifest, classified, direct_candidate);
        }
        let router_ctx = V3VirtualRouterOpContext {
            is_compaction,
            has_image,
            has_unprojected_history_images,
            has_route_policy_pool: classified.route_policy_pool.is_some(),
            has_direct_model_match: direct_candidate.is_some(),
        };
        match resolve_virtual_router_pool_path(&router_ctx) {
            V3VirtualRouterPoolPath::RoutePolicyPool => {
                let route_pool_id = classified
                    .route_policy_pool
                    .take()
                    .expect("route policy pool enabled by router_fsm");
                resolve_single_pool_plan(manifest, classified, &route_pool_id)
            }
            V3VirtualRouterPoolPath::CompactionPool => {
                resolve_compaction_pool_plan(manifest, classified)
            }
            V3VirtualRouterPoolPath::DirectModelPool => Ok(resolve_v3_direct_model_plan(
                manifest,
                classified,
                direct_candidate.expect("direct model enabled by router_fsm"),
            )),
            V3VirtualRouterPoolPath::ClassifiedPool => resolve_classified_pool_plan(
                manifest,
                classified,
                route_chip::classified_tiers(&router_ctx),
            ),
        }
    }

    pub fn hit_opaque_target_plan_once(
        &self,
        plan: V3Router06RoutePoolResolved,
        deterministic_sample: u64,
    ) -> Result<V3Router07OpaqueTargetHitOnce, V3VirtualRouterError> {
        self.hit_opaque_target_plan(plan, deterministic_sample, true)
    }

    /// Dry-run variant: computes the same ordering as
    /// `hit_opaque_target_plan_once` from the current selection state without
    /// advancing round-robin cursors or SWRR scores.
    pub fn hit_opaque_target_plan_once_peek(
        &self,
        plan: V3Router06RoutePoolResolved,
        deterministic_sample: u64,
    ) -> Result<V3Router07OpaqueTargetHitOnce, V3VirtualRouterError> {
        self.hit_opaque_target_plan(plan, deterministic_sample, false)
    }

    fn hit_opaque_target_plan(
        &self,
        plan: V3Router06RoutePoolResolved,
        deterministic_sample: u64,
        advance_state: bool,
    ) -> Result<V3Router07OpaqueTargetHitOnce, V3VirtualRouterError> {
        if plan.tiers.is_empty() {
            return Err(V3VirtualRouterError::SelectionPlanEmpty(
                plan.routing_group_id,
            ));
        }
        let mut target_plan = Vec::new();
        let mut seen = BTreeSet::new();
        for (tier_index, tier) in plan.tiers.iter().enumerate() {
            for target_index in ordered_target_indices(
                &tier.selection,
                &tier.targets,
                deterministic_sample.wrapping_add(tier_index as u64),
                &plan.server_id,
                &plan.routing_group_id,
                &tier.pool_id,
                &self.selection_state,
                advance_state,
            ) {
                let target = &tier.targets[target_index];
                // Default has a distinct capability contract after media/search
                // tiers exhaust. Keep its opaque entry for Target to evaluate.
                let semantic_key = (semantic_target_key(target), tier.pool_id == "default");
                if !seen.insert(semantic_key) {
                    continue;
                }
                target_plan.push(V3Router07OpaqueTargetPlanEntry {
                    tier_index,
                    pool_id: tier.pool_id.clone(),
                    target_index,
                    target_kind: target.kind.clone(),
                    target_id: target.id.clone(),
                    interface: target.interface.clone(),
                    priority: target.priority.unwrap_or(0),
                    weight: target.weight.unwrap_or(1),
                    direct_provider_model: tier.direct_provider_model.clone(),
                });
            }
        }
        let first = target_plan.first().ok_or_else(|| {
            V3VirtualRouterError::SelectionPlanEmpty(plan.routing_group_id.clone())
        })?;
        Ok(V3Router07OpaqueTargetHitOnce {
            server_id: plan.server_id,
            routing_group_id: plan.routing_group_id,
            pool_id: first.pool_id.clone(),
            route_classification_reason: plan.facts.route_classification.reasoning.clone(),
            target_index: first.target_index,
            target_kind: first.target_kind.clone(),
            target_id: first.target_id.clone(),
            target_plan,
            request_client_model: plan.facts.client_model,
            request_capabilities: plan.facts.capabilities,
            request_input_tokens: plan.facts.input_tokens,
            estimated_history_turns: plan.facts.estimated_history_turns,
            hit_count: 1,
        })
    }
}

fn resolve_openai_images_pool_plan(
    manifest: &V3Config05ManifestPublished,
    classified: V3Router05RequestClassified,
    direct_candidate: Option<(String, String)>,
) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
    if let Some((direct_provider_id, direct_model_id)) = direct_candidate {
        let mut facts = classified.facts;
        facts.client_model = Some(direct_model_id.clone());
        return Ok(V3Router06RoutePoolResolved {
            server_id: classified.server_id,
            routing_group_id: classified.routing_group_id,
            facts,
            tiers: vec![V3Router06SelectionPlanTier {
                pool_id: "direct".to_string(),
                selection: V3SelectionStrategy::RoundRobin,
                targets: vec![V3RoutePoolTargetManifest {
                    kind: V3RouteTargetKind::ProviderModel,
                    id: None,
                    provider: Some(direct_provider_id.clone()),
                    model: Some(direct_model_id.clone()),
                    key: None,
                    interface: None,
                    priority: Some(1),
                    weight: Some(1),
                }],
                direct_provider_model: Some((direct_provider_id, direct_model_id)),
            }],
        });
    }
    resolve_single_pool_plan(manifest, classified, "image")
}

fn resolve_compaction_pool_plan(
    manifest: &V3Config05ManifestPublished,
    classified: V3Router05RequestClassified,
) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
    let group = manifest
        .route_groups
        .get(&classified.routing_group_id)
        .ok_or_else(|| {
            V3VirtualRouterError::RouteGroupMissing(classified.routing_group_id.clone())
        })?;
    let compact_pool_id = match group.compact_route_object.as_deref() {
        Some(compact_route_object) => Some(
            group
                .route_pool_for_object(compact_route_object)
                .ok_or_else(|| V3VirtualRouterError::RouteObjectMissing {
                    group_id: classified.routing_group_id.clone(),
                    route_object: compact_route_object.to_string(),
                })?,
        ),
        None => None,
    };
    let has_non_empty_compact = compact_pool_id
        .and_then(|pool_id| group.pools.get(pool_id))
        .is_some_and(|pool| !pool.targets.is_empty());
    match route_chip::resolve_compaction_pool_choice(has_non_empty_compact) {
        route_chip::V3CompactionPoolChoice::UseCompactPool => resolve_single_pool_plan(
            manifest,
            classified,
            compact_pool_id.expect("non-empty compact pool selected"),
        ),
        route_chip::V3CompactionPoolChoice::FallbackDefaultPool => {
            let default_pool = group.pools.get(DEFAULT_ROUTE).ok_or_else(|| {
                V3VirtualRouterError::DefaultPoolMissing(classified.routing_group_id.clone())
            })?;
            if default_pool.targets.is_empty() {
                return Err(V3VirtualRouterError::DefaultPoolEmpty(
                    classified.routing_group_id,
                ));
            }
            resolve_single_pool_plan(manifest, classified, DEFAULT_ROUTE)
        }
    }
}

fn resolve_classified_pool_plan(
    manifest: &V3Config05ManifestPublished,
    classified: V3Router05RequestClassified,
    tier_plan: &[route_chip::V3ClassifiedTierSpec],
) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
    let group = manifest
        .route_groups
        .get(&classified.routing_group_id)
        .ok_or_else(|| {
            V3VirtualRouterError::RouteGroupMissing(classified.routing_group_id.clone())
        })?;

    let default_pool = group.pools.get(DEFAULT_ROUTE).ok_or_else(|| {
        V3VirtualRouterError::DefaultPoolMissing(classified.routing_group_id.clone())
    })?;
    if default_pool.targets.is_empty() {
        return Err(V3VirtualRouterError::DefaultPoolEmpty(
            classified.routing_group_id,
        ));
    }

    for (pool_id, pool) in &group.pools {
        if pool_id == DEFAULT_ROUTE {
            continue;
        }
        if pool.match_rule.is_none() {
            return Err(V3VirtualRouterError::PoolMatchMissing {
                group_id: classified.routing_group_id.clone(),
                pool_id: pool_id.clone(),
            });
        }
    }

    let mut tiers = Vec::with_capacity(tier_plan.len());
    for tier in tier_plan {
        let pool = match tier {
            route_chip::V3ClassifiedTierSpec::Default => Some(default_pool),
            route_chip::V3ClassifiedTierSpec::FirstNonDefault { signal_slot } => matching_map(
                &classified.facts.route_classification.candidates,
                |candidate| {
                    let required_signal = signal_slot.and_then(|slot| {
                        routecodex_v3_route_classifier::ROUTE_PRIORITY
                            .get(slot as usize)
                            .copied()
                    });
                    if candidate == DEFAULT_ROUTE
                        || required_signal.is_some_and(|required| required != candidate)
                    {
                        return None;
                    }
                    select_best_matching_pool(
                        &classified.routing_group_id,
                        &group.pools,
                        &classified.facts,
                        candidate,
                    )
                    .transpose()
                },
            )
            .next()
            .transpose()?,
        };
        tiers.extend(pool.map(build_plan_tier));
    }

    Ok(V3Router06RoutePoolResolved {
        server_id: classified.server_id,
        routing_group_id: classified.routing_group_id,
        facts: classified.facts,
        tiers,
    })
}

fn resolve_single_pool_plan(
    manifest: &V3Config05ManifestPublished,
    classified: V3Router05RequestClassified,
    pool_id: &str,
) -> Result<V3Router06RoutePoolResolved, V3VirtualRouterError> {
    let group = manifest
        .route_groups
        .get(&classified.routing_group_id)
        .ok_or_else(|| {
            V3VirtualRouterError::RouteGroupMissing(classified.routing_group_id.clone())
        })?;
    let pool = group
        .pools
        .get(pool_id)
        .ok_or_else(|| V3VirtualRouterError::PoolMissing {
            group_id: classified.routing_group_id.clone(),
            pool_id: pool_id.to_string(),
        })?;
    if pool.targets.is_empty() {
        return Err(V3VirtualRouterError::PoolEmpty {
            group_id: classified.routing_group_id.clone(),
            pool_id: pool_id.to_string(),
        });
    }
    Ok(V3Router06RoutePoolResolved {
        server_id: classified.server_id,
        routing_group_id: classified.routing_group_id,
        facts: classified.facts,
        tiers: vec![build_plan_tier(pool)],
    })
}

fn build_plan_tier(pool: &V3RoutePoolManifest) -> V3Router06SelectionPlanTier {
    V3Router06SelectionPlanTier {
        pool_id: pool.id.clone(),
        selection: pool.selection.strategy.clone(),
        targets: pool.targets.clone(),
        direct_provider_model: None,
    }
}

fn select_best_matching_pool<'a>(
    group_id: &str,
    pools: &'a BTreeMap<String, V3RoutePoolManifest>,
    facts: &V3RouterRequestFacts,
    route_signal: &str,
) -> Result<Option<&'a V3RoutePoolManifest>, V3VirtualRouterError> {
    let find_for_signal = |signal: &str| {
        precedence(pools, |(pool_id, pool)| {
            let rule = pool.match_rule.as_ref()?;
            (*pool_id != DEFAULT_ROUTE
                && !pool.targets.is_empty()
                && pool_matches(rule, facts, signal)
                && pool_route_signal_matches(pool_id, rule, signal))
            .then_some(rule.precedence)
        })
        .map(|selected| selected.map(|(_, pool)| pool))
        .map_err(|ties| V3VirtualRouterError::AmbiguousPoolMatches {
            group_id: group_id.to_string(),
            pool_ids: ties.into_iter().map(|(id, _)| id.clone()).collect(),
        })
    };
    if let Some(pool) = find_for_signal(route_signal)? {
        return Ok(Some(pool));
    }
    if let Some(simplified) = route_chip::simplified_pool_for_signal(route_signal) {
        return find_for_signal(simplified);
    }
    Ok(None)
}

/// Materialize the config-resolved provider/model only after the FSM selects it.
/// When `direct_model_backup_to_default` is enabled (default), append the group's
/// `default` pool as the backup tier if available and non-empty.
fn resolve_v3_direct_model_plan(
    manifest: &V3Config05ManifestPublished,
    classified: V3Router05RequestClassified,
    (direct_provider_id, direct_model_id): (String, String),
) -> V3Router06RoutePoolResolved {
    let mut facts = classified.facts;
    // Rewrite to the bare canonical model so downstream requested-model
    // filtering matches the provider's visible model ids.
    facts.client_model = Some(direct_model_id.clone());
    let backup_to_default = manifest
        .servers
        .get(&classified.server_id)
        .is_none_or(|server| server.direct_model_backup_to_default);
    let mut tiers = vec![V3Router06SelectionPlanTier {
        pool_id: "direct".to_string(),
        selection: V3SelectionStrategy::RoundRobin,
        targets: vec![V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some(direct_provider_id.clone()),
            model: Some(direct_model_id.clone()),
            key: None,
            interface: None,
            priority: Some(1),
            weight: Some(1),
        }],
        direct_provider_model: Some((direct_provider_id, direct_model_id)),
    }];
    if backup_to_default {
        if let Some(default_pool) = manifest
            .route_groups
            .get(&classified.routing_group_id)
            .and_then(|group| group.pools.get(DEFAULT_ROUTE))
            .filter(|pool| !pool.targets.is_empty())
        {
            tiers.push(build_plan_tier(default_pool));
        }
    }
    V3Router06RoutePoolResolved {
        server_id: classified.server_id,
        routing_group_id: classified.routing_group_id,
        facts,
        tiers,
    }
}

fn pool_matches(
    rule: &V3RoutePoolMatchManifest,
    facts: &V3RouterRequestFacts,
    route_signal: &str,
) -> bool {
    rule.entry_protocol
        .as_ref()
        .is_none_or(|protocol| protocol == &facts.entry_protocol)
        // The classifier already selected the request route. A route label
        // repeated in required_capabilities is a pool selector, not a second
        // request-capability gate (e.g. 7777 thinking/search/tools pools).
        && rule.required_capabilities.iter().all(|capability| {
            route_signal == capability || member(&facts.capabilities, capability)
        })
        && rule
            .min_input_tokens
            .is_none_or(|minimum| facts.current_turn_input_tokens >= minimum)
        && rule
            .max_input_tokens
            .is_none_or(|maximum| facts.current_turn_input_tokens <= maximum)
}

fn pool_route_signal_matches(pool_id: &str, rule: &V3RoutePoolMatchManifest, signal: &str) -> bool {
    pool_id == signal
        || rule
            .required_capabilities
            .iter()
            .any(|capability| capability == signal)
}

#[allow(clippy::too_many_arguments)]
fn ordered_target_indices(
    strategy: &V3SelectionStrategy,
    targets: &[V3RoutePoolTargetManifest],
    _sample: u64,
    server_id: &str,
    routing_group_id: &str,
    pool_id: &str,
    selection_state: &Arc<Mutex<V3RouterSelectionState>>,
    advance_state: bool,
) -> Vec<usize> {
    match strategy {
        V3SelectionStrategy::Priority
        | V3SelectionStrategy::Sticky
        | V3SelectionStrategy::ActiveQueue => {
            priority_tier_indices(targets, |target| target.priority)
                .into_iter()
                .flatten()
                .collect()
        }
        V3SelectionStrategy::Weighted => {
            let mut state = selection_state.lock().expect("router selection state lock");
            let mut order = Vec::with_capacity(targets.len());
            for tier in priority_tier_indices(targets, |target| target.priority) {
                let priority = targets[tier[0]].priority.unwrap_or(0);
                let key = format!("{server_id}:{routing_group_id}:{pool_id}:priority:{priority}");
                let current = state.swrr_current.get(&key).map(Vec::as_slice);
                let (indices, next) = swrr_order(targets, &tier, current, advance_state);
                if let Some(scores) = next {
                    state.swrr_current.insert(key, scores);
                }
                order.extend(indices);
            }
            order
        }
        V3SelectionStrategy::RoundRobin => {
            let key = format!("{server_id}:{routing_group_id}:{pool_id}");
            let mut state = selection_state.lock().expect("router selection state lock");
            let cursor = state.cursors.get(&key).copied().unwrap_or_default();
            let start = cursor % targets.len();
            if advance_state {
                state.cursors.insert(key, cursor.wrapping_add(1));
            }
            (0..targets.len())
                .map(|offset| (start + offset) % targets.len())
                .collect()
        }
    }
}

/// Returns stable target-index buckets ordered by descending numeric priority.
/// Selection policies may reorder only inside one returned bucket; they must
/// never move a lower numeric priority ahead of a higher one.
pub fn priority_tier_indices<T>(
    targets: &[T],
    mut priority: impl FnMut(&T) -> Option<i32>,
) -> Vec<Vec<usize>> {
    let mut tiers = BTreeMap::<i32, Vec<usize>>::new();
    for (index, target) in targets.iter().enumerate() {
        tiers
            .entry(priority(target).unwrap_or(0))
            .or_default()
            .push(index);
    }
    tiers
        .into_iter()
        .rev()
        .map(|(_, indices)| indices)
        .collect()
}

/// Smooth weighted round-robin (nginx SWRR), ported from the V2 engine: each
/// step adds every target's weight to its running score, emits the highest
/// score, then subtracts the total weight from the emitted target. Per request
/// only the first emission advances the persistent scores (`current`); the
/// remaining ranks are secondary ordering computed on a scratch copy.
fn swrr_order(
    targets: &[V3RoutePoolTargetManifest],
    tier: &[usize],
    current: Option<&[i64]>,
    advance_state: bool,
) -> (Vec<usize>, Option<Vec<i64>>) {
    let weights = tier
        .iter()
        .map(|index| i64::from(targets[*index].weight.unwrap_or(1).max(1)))
        .collect::<Vec<_>>();
    let total_weight: i64 = weights.iter().sum();
    let mut scratch = current
        .filter(|scores| scores.len() == tier.len())
        .map_or_else(|| vec![0; tier.len()], <[i64]>::to_vec);
    let mut next = None;
    let mut order = Vec::with_capacity(tier.len());
    let mut emitted = vec![false; tier.len()];
    for rank in 0..tier.len() {
        for (index, weight) in weights.iter().enumerate() {
            scratch[index] += weight;
        }
        let selected = (0..tier.len())
            .filter(|index| !emitted[*index])
            .max_by_key(|index| (scratch[*index], std::cmp::Reverse(*index)))
            .expect("non-empty unemitted target set");
        scratch[selected] -= total_weight;
        emitted[selected] = true;
        order.push(tier[selected]);
        if rank == 0 && advance_state {
            next = Some(scratch.clone());
        }
    }
    (order, next)
}

type SemanticTargetKey<'a> = (
    u8,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
    Option<&'a str>,
);

fn semantic_target_key(target: &V3RoutePoolTargetManifest) -> SemanticTargetKey<'_> {
    let kind_rank = match target.kind {
        V3RouteTargetKind::ProviderModel => 0,
        V3RouteTargetKind::Forwarder => 1,
    };
    (
        kind_rank,
        target.id.as_deref(),
        target.provider.as_deref(),
        target.model.as_deref(),
        target.key.as_deref(),
        target.interface.as_deref(),
    )
}

fn protocol_from_endpoint(endpoint: &str) -> String {
    enum Pattern {
        Exact(&'static str),
        ModelAction(&'static str),
        Any,
    }
    enum Protocol {
        Named(&'static str),
        DeriveFromPath,
    }
    use Pattern::{Any, Exact, ModelAction};
    use Protocol::{DeriveFromPath, Named};

    // @table:decisions object=RouterEndpoint module=virtual-router
    const ENDPOINTS: &[(Pattern, i32, Protocol)] = &[
        (Exact("/v1/responses"), 0, Named("responses")),
        (Exact("/v1/responses/compact"), 0, Named("responses")),
        (Exact("/v1/messages"), 0, Named("anthropic")),
        (Exact("/v1beta/models"), 0, Named("gemini")),
        (Exact("/v1/chat/completions"), 0, Named("openai_chat")),
        (Exact("/v1/images/generations"), 0, Named("openai_images")),
        (Exact("/v1/images/edits"), 0, Named("openai_images")),
        (ModelAction("/generateContent"), 0, Named("gemini")),
        (ModelAction(":generateContent"), 0, Named("gemini")),
        (ModelAction(":streamGenerateContent"), 0, Named("gemini")),
        (Any, 1, DeriveFromPath),
    ];
    let endpoint = endpoint.trim();
    let decision = precedence(ENDPOINTS, |(pattern, rank, _)| {
        let matches = match pattern {
            Exact(path) => endpoint == *path,
            ModelAction(action) => {
                endpoint.starts_with("/v1beta/models/") && endpoint.ends_with(action)
            }
            Any => true,
        };
        matches.then_some(*rank)
    });
    // The infallible facts constructor represents invalid facts by an empty
    // protocol. classify_request_with_facts rejects it before pool selection.
    let Ok(Some((_, _, plan))) = decision else {
        return String::new();
    };
    match plan {
        Named(protocol) => (*protocol).to_owned(),
        DeriveFromPath => endpoint.trim_matches('/').replace('/', "_"),
    }
}

#[cfg(test)]
mod tests;
