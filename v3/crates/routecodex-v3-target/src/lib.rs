use routecodex_v3_config::{
    V3Config05ManifestPublished, V3ForwarderTargetManifest,
    V3ProviderRequestCleanupAuthoringConfig, V3ReasoningEffort, V3ResponsesTransportKind,
    V3RouteGroupManifest, V3RoutePoolManifest, V3RoutePoolTargetManifest, V3RouteTargetKind,
    V3SelectionStrategy, V3WebSearchExecutionMode,
};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityReader, V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
use routecodex_v3_virtual_router::{priority_tier_indices, V3Router07OpaqueTargetHitOnce};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

mod active_keys;
pub use active_keys::*;
mod active_keys_fsm;
pub use active_keys_fsm::*;
mod affinity;
pub use affinity::*;
mod account_rotation;
pub use account_rotation::V3ProviderAccountSelection;
mod scheduler_fsm;
pub use scheduler_fsm::{
    apply_target_scheduler_transition, enabled_target_scheduler_operations,
    evaluate_target_scheduler_transition, resolve_bucket_selection_action,
    resolve_candidate_eligibility, resolve_cooldown_revival_decision,
    V3CandidateEligibilityVerdict, V3CandidateLiveFacts, V3CooldownRevivalDecision,
    V3HealthBlockKind, V3ScopedFactState, V3TargetSchedulerEnabledOp, V3TargetSchedulerOp,
    V3TargetSchedulerOpContext, V3TargetSchedulerState, V3TargetSchedulerTransitionPlan,
    V3TargetSelectionStrategy,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Target08KindClassified {
    pub route: V3Router07OpaqueTargetHitOnce,
}

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3TargetCandidate {
    pub provider_id: String,
    pub interface_id: String,
    pub provider_type: String,
    pub auth_alias: String,
    pub model_id: String,
    pub wire_model: String,
    pub visible_model_ids: Vec<String>,
    pub model_capabilities: Vec<String>,
    pub model_availability:
        Option<routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig>,
    pub web_search_execution_mode: V3WebSearchExecutionMode,
    pub max_context_tokens: Option<u64>,
    pub max_tokens: Option<u64>,
    pub context_token_estimate_scale_bps: u64,
    pub base_url: String,
    pub responses_process: Option<String>,
    pub responses_transport: V3ResponsesTransportKind,
    pub websocket_v2_url: Option<String>,
    pub provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig,
    pub reasoning_effort: Option<V3ReasoningEffort>,
    pub request_timeout_ms: u64,
    pub sse_first_frame_timeout_ms: Option<u64>,
    pub initial_concurrency_budget: u32,
    pub concurrency_acquire_timeout_ms: u64,
    pub compatibility_profile: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub env_name: Option<String>,
    pub token_file: Option<String>,
    pub secret_file: Option<String>,
    pub secret_key: Option<String>,
    pub api_key: Option<String>,
    pub oauth_declaration: Option<routecodex_v3_config::V3OAuthDeclaration>,
    pub required_capabilities: Vec<String>,
    pub priority: i32,
    pub weight: u32,
    pub pool_ids: Vec<String>,
    /// Route-plan pool occurrences that produced this concrete identity.
    pub occurrences: Vec<V3TargetOccurrence>,
    pub default_pool_member: bool,
    pub path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3TargetOccurrence {
    pub pool_id: String,
    pub tier_index: usize,
    pub plan_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3TargetOccurrenceEligibility {
    pub occurrence: V3TargetOccurrence,
    pub identities: BTreeSet<V3ActiveKeyIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Target09CandidateSetExpanded {
    pub route: V3Router07OpaqueTargetHitOnce,
    pub candidates: Vec<V3TargetCandidate>,
    /// Unmerged declaration rows retain occurrence-local route properties.
    /// `candidates` remains the legacy complete-identity view.
    pub occurrence_candidates: Vec<V3TargetCandidate>,
    pub provider_priority_schedule: routecodex_v3_config::V3ProviderPriorityScheduleAuthoringConfig,
    pub route_pool_tier_priorities: BTreeMap<String, Vec<i32>>,
    pub active_pools: BTreeMap<String, V3ActiveKeyPool>,
    pub account_rotation_initial_aliases: BTreeMap<String, String>,
    pub turn_limit_exceeded_identities: BTreeSet<V3ActiveKeyIdentity>,
    pub protocol_incompatible_identities: BTreeSet<V3ActiveKeyIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ActiveKeyPool {
    pub policy: routecodex_v3_config::V3ActiveKeyPolicy,
    pub strategy: V3SelectionStrategy,
    pub universe: Vec<V3ActiveKeyIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3Target10ConcreteProviderSelected {
    pub route: V3Router07OpaqueTargetHitOnce,
    pub candidate: V3TargetCandidate,
    pub candidate_count: usize,
    pub unavailable_candidates: Vec<String>,
    pub attempts: usize,
    pub default_floor_protected: bool,
    pub active_selection: Option<V3ActiveKeySelection>,
    pub account_rotation: Option<V3ProviderAccountSelection>,
    pub occurrence: V3TargetOccurrence,
    pub selected_via_auto_cooldown_revival: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("selected target exhausted after {attempted_candidates:?}")]
pub struct V3TargetExhaustion {
    pub route: Box<V3Router07OpaqueTargetHitOnce>,
    pub attempted_candidates: Vec<String>,
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum V3TargetError {
    #[error("route group or default pool is absent for selected target")]
    SelectedPoolMissing,
    #[error("selected opaque target index is invalid")]
    OpaqueTargetMissing,
    #[error("forwarder {0} is absent or disabled")]
    ForwarderMissing(String),
    #[error("forwarder cycle detected at {0}")]
    ForwarderCycle(String),
    #[error("provider target declaration is incomplete")]
    ProviderTargetIncomplete,
    #[error("provider {0} is absent or disabled")]
    ProviderMissing(String),
    #[error("provider {provider_id} model {model_id} is absent")]
    ModelMissing {
        provider_id: String,
        model_id: String,
    },
    #[error("provider {provider_id} auth key {auth_alias} is absent")]
    AuthMissing {
        provider_id: String,
        auth_alias: String,
    },
    #[error("provider {provider_id} interface {interface_id} is absent or disabled")]
    InterfaceMissing {
        provider_id: String,
        interface_id: String,
    },
    #[error("selected target has no concrete candidates")]
    CandidateSetEmpty,
    #[error("all concrete candidates exceeded or reached their configured estimated turn limit")]
    EstimatedTurnLimitReached,
}

#[derive(Debug, Clone, Default)]
pub struct V3TargetInterpreter {
    cursors: Arc<Mutex<BTreeMap<String, usize>>>,
}

/// Adapts legacy availability-only callers to the canonical health-aware
/// selector without creating a second selection algorithm.
pub struct V3AvailabilitySchedulingAdapter<'a, R> {
    availability: &'a R,
}

impl<'a, R: V3ProviderAvailabilityReader> V3AvailabilitySchedulingAdapter<'a, R> {
    pub fn new(availability: &'a R) -> Self {
        Self { availability }
    }
}

impl<R: V3ProviderAvailabilityReader> V3ProviderSchedulingReader
    for V3AvailabilitySchedulingAdapter<'_, R>
{
    fn scheduling_projection_for_interface(
        &self,
        key_ref: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
        let routecodex_v3_provider_responses::V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        let availability = self.availability.availability_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        );
        let mut projection = routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            priority,
            1_000,
            base_weight,
        );
        projection.available = availability.available;
        projection.blocked_scopes = availability.blocked_scopes;
        projection
    }

    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
        let availability = self.availability.availability_for_interface(
            provider_id,
            "default",
            Some(auth_alias),
            Some(model_id),
            now_ms,
        );
        let mut projection = routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
            provider_id,
            "default",
            auth_alias,
            model_id,
            priority,
            1_000,
            base_weight,
        );
        projection.available = availability.available;
        projection.blocked_scopes = availability.blocked_scopes;
        projection
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct V3TargetExpansionScope {
    path: Vec<String>,
    pool_ids: Vec<String>,
    default_pool_member: bool,
    required_capabilities: Vec<String>,
    visible_model_ids: Vec<String>,
    interface_filter: Option<String>,
}

struct ExpandProviderOptions {
    priority: i32,
    weight: u32,
    sample: u64,
    scope: V3TargetExpansionScope,
}

pub const V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST: u8 = 3;

pub struct V3RequestFactScope<'a> {
    pub excluded_provider_ids: &'a BTreeSet<String>,
    pub undispatched_skipped_identities: &'a BTreeSet<V3ActiveKeyIdentity>,
    pub blocked_compact_providers: &'a BTreeSet<String>,
    pub attempt_counts: &'a BTreeMap<V3ActiveKeyIdentity, u8>,
}

pub fn classify_health_block_kind(
    projection: &V3ProviderSchedulingProjection,
    cooldown_until_ms: Option<u64>,
) -> V3HealthBlockKind {
    if projection.available {
        return V3HealthBlockKind::None;
    }
    if !projection.blocked_scopes.is_empty()
        && projection.blocked_scopes.iter().all(|scope| {
            matches!(
                scope.as_str(),
                "provider_key_health_cooldown" | "provider_cooldown_probe_pending"
            )
        })
    {
        return V3HealthBlockKind::RevivableAutoCooldown {
            until_ms: cooldown_until_ms.unwrap_or(0),
        };
    }
    V3HealthBlockKind::HardBlocked
}

pub struct V3TopologyTargetFactInput<'a> {
    pub manifest: &'a V3Config05ManifestPublished,
    pub listener_id: &'a str,
    pub routing_group_id: &'a str,
    pub pool_id: &'a str,
    pub pool_has_active_keys: bool,
    pub target: &'a routecodex_v3_config::V3RoutePoolTargetManifest,
}

pub fn collect_v3_topology_target_live_facts<R: V3ProviderSchedulingReader>(
    input: V3TopologyTargetFactInput<'_>,
    scheduling: &R,
    active_keys: Option<&V3ActiveKeySelectionState>,
    now_ms: u64,
) -> (V3CandidateLiveFacts, V3CandidateEligibilityVerdict) {
    let provider_id = input.target.provider.as_deref().unwrap_or("");
    let model_id = input.target.model.as_deref().unwrap_or("");
    let interface_id = input.target.interface.as_deref().unwrap_or("default");
    let provider = input.manifest.providers.get(provider_id);
    let auth_alias = input
        .target
        .key
        .as_deref()
        .or_else(|| {
            provider
                .and_then(|p| p.auth.entries.first())
                .map(|entry| entry.alias.as_str())
        })
        .unwrap_or("");
    let interface = provider.and_then(|p| p.interfaces.get(interface_id));
    let model = provider.and_then(|p| p.models.get(model_id));
    let provider_enabled = provider.is_some_and(|p| p.enabled);
    let interface_enabled = interface.is_some_and(|i| i.enabled);
    let max_in_flight = provider
        .and_then(|p| p.concurrency.as_ref().map(|c| c.max_in_flight))
        .unwrap_or(0);
    let account_allowed = provider
        .and_then(|p| p.account_rotation.as_ref())
        .is_none_or(|rot| {
            if let Some(keys) = active_keys {
                let rotation = keys.preview_provider_accounts(
                    std::iter::once(&provider_id.to_string()),
                    std::time::Instant::now(),
                );
                rotation.get(provider_id).map_or_else(
                    || rot.members.first().is_some_and(|m| m == auth_alias),
                    |sel| sel.alias() == auth_alias,
                )
            } else {
                rot.members.first().is_some_and(|m| m == auth_alias)
            }
        });
    let active_pool_selectable = active_keys
        .filter(|_| input.pool_has_active_keys)
        .is_none_or(|keys| {
            let scope = V3ActiveKeyScope {
                listener_id: input.listener_id.to_string(),
                routing_group_id: input.routing_group_id.to_string(),
                pool_id: input.pool_id.to_string(),
            };
            let identity = V3ActiveKeyIdentity {
                provider_id: provider_id.to_string(),
                interface_id: interface_id.to_string(),
                auth_alias: auth_alias.to_string(),
                model_id: model_id.to_string(),
            };
            keys.selectable(&scope, &identity)
        });
    let occurrence = V3TargetOccurrence {
        pool_id: input.pool_id.to_string(),
        tier_index: 0,
        plan_index: 0,
    };
    let (mut facts, _, _, _) = collect_v3_candidate_live_facts_core(
        None,
        provider_id,
        interface_id,
        auth_alias,
        model_id,
        model.and_then(|m| m.availability.as_ref()),
        max_in_flight,
        input.target.priority.unwrap_or(0),
        input.target.weight.unwrap_or(1),
        &occurrence,
        scheduling,
        now_ms,
        account_allowed,
        None,
        None,
    );
    facts.provider_enabled = provider_enabled;
    facts.interface_enabled = interface_enabled;
    facts.active_pool_selectable = active_pool_selectable;
    let verdict = resolve_candidate_eligibility(&facts);
    (facts, verdict)
}

#[allow(clippy::too_many_arguments)]
pub fn collect_v3_candidate_live_facts<R: V3ProviderSchedulingReader>(
    expanded: Option<&V3Target09CandidateSetExpanded>,
    candidate: &V3TargetCandidate,
    occurrence: &V3TargetOccurrence,
    scheduling: &R,
    now_ms: u64,
    account_allowed: bool,
    active: Option<&V3ActiveKeySelectionContext<'_>>,
    request_scope: Option<&V3RequestFactScope<'_>>,
) -> (
    V3CandidateLiveFacts,
    V3ProviderSchedulingProjection,
    u8,
    u64,
) {
    collect_v3_candidate_live_facts_core(
        expanded,
        &candidate.provider_id,
        &candidate.interface_id,
        &candidate.auth_alias,
        &candidate.model_id,
        candidate.model_availability.as_ref(),
        candidate.initial_concurrency_budget,
        candidate.priority,
        candidate.weight,
        occurrence,
        scheduling,
        now_ms,
        account_allowed,
        active,
        request_scope,
    )
}

#[allow(clippy::too_many_arguments)]
fn collect_v3_candidate_live_facts_core<R: V3ProviderSchedulingReader>(
    expanded: Option<&V3Target09CandidateSetExpanded>,
    provider_id: &str,
    interface_id: &str,
    auth_alias: &str,
    model_id: &str,
    model_availability: Option<&routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig>,
    initial_concurrency_budget: u32,
    priority: i32,
    weight: u32,
    occurrence: &V3TargetOccurrence,
    scheduling: &R,
    now_ms: u64,
    account_allowed: bool,
    active: Option<&V3ActiveKeySelectionContext<'_>>,
    request_scope: Option<&V3RequestFactScope<'_>>,
) -> (
    V3CandidateLiveFacts,
    V3ProviderSchedulingProjection,
    u8,
    u64,
) {
    let identity = V3ActiveKeyIdentity {
        provider_id: provider_id.to_string(),
        interface_id: interface_id.to_string(),
        auth_alias: auth_alias.to_string(),
        model_id: model_id.to_string(),
    };
    let supports_request_protocol_constraint =
        !expanded.is_some_and(|e| e.protocol_incompatible_identities.contains(&identity));
    let within_estimated_turn_limit =
        !expanded.is_some_and(|e| e.turn_limit_exceeded_identities.contains(&identity));

    let (
        request_provider_exclusion,
        undispatched_identity_or_episode,
        session_compact_gate,
        attempt_count,
    ) = match request_scope {
        Some(scope) => {
            let attempt_count = scope.attempt_counts.get(&identity).copied().unwrap_or(0);
            let provider_excluded = if scope.excluded_provider_ids.contains(provider_id) {
                V3ScopedFactState::Blocked
            } else {
                V3ScopedFactState::Allowed
            };
            let identity_excluded = if attempt_count >= V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST
                || scope.undispatched_skipped_identities.contains(&identity)
                || active.is_some_and(|context| context.excluded.contains(&identity))
            {
                V3ScopedFactState::Blocked
            } else {
                V3ScopedFactState::Allowed
            };
            let compact_blocked = if scope.blocked_compact_providers.contains(provider_id) {
                V3ScopedFactState::Blocked
            } else {
                V3ScopedFactState::Allowed
            };
            (
                provider_excluded,
                identity_excluded,
                compact_blocked,
                attempt_count,
            )
        }
        None => {
            let identity_excluded =
                if active.is_some_and(|context| context.excluded.contains(&identity)) {
                    V3ScopedFactState::Blocked
                } else {
                    V3ScopedFactState::NotApplicable
                };
            (
                V3ScopedFactState::NotApplicable,
                identity_excluded,
                V3ScopedFactState::NotApplicable,
                0,
            )
        }
    };

    let active_pool_selectable = !active
        .and_then(|context| {
            let e = expanded?;
            e.active_pools
                .contains_key(&occurrence.pool_id)
                .then_some((context, e.route.routing_group_id.as_str()))
        })
        .is_some_and(|(context, routing_group_id)| {
            let scope = V3ActiveKeyScope {
                listener_id: context.listener_id.to_string(),
                routing_group_id: routing_group_id.to_string(),
                pool_id: occurrence.pool_id.clone(),
            };
            !context.state.selectable(&scope, &identity)
        });

    let within_availability_window =
        model_availability.is_none_or(|availability| availability.is_available_at(now_ms));
    let in_flight = scheduling.in_flight_count(provider_id, auth_alias);
    let key_ref =
        routecodex_v3_provider_responses::V3ProviderKeyRef::new(provider_id, auth_alias, model_id);
    let projection = scheduling.scheduling_projection_for_interface(
        key_ref,
        interface_id,
        priority,
        weight,
        now_ms,
    );
    let cooldown_until_ms = scheduling
        .scheduling_cooldown_until_ms_for_interface(key_ref, interface_id)
        .unwrap_or(0);
    let is_manual_hold =
        scheduling.scheduling_is_manual_hold_for_interface(key_ref, interface_id, now_ms);
    let health_block_kind = if is_manual_hold {
        V3HealthBlockKind::HardBlocked
    } else {
        classify_health_block_kind(&projection, Some(cooldown_until_ms))
    };
    let facts = V3CandidateLiveFacts {
        provider_enabled: true,
        interface_enabled: true,
        supports_request_protocol_constraint,
        request_provider_exclusion,
        undispatched_identity_or_episode,
        session_compact_gate,
        within_estimated_turn_limit,
        account_rotation_current: account_allowed,
        active_pool_selectable,
        within_availability_window,
        in_flight,
        max_in_flight: initial_concurrency_budget,
        health_available: projection.available,
        health_block_kind,
    };
    (facts, projection, attempt_count, cooldown_until_ms)
}

struct EligibleOccurrence<'a> {
    index: usize,
    candidate: &'a V3TargetCandidate,
    occurrence: &'a V3TargetOccurrence,
    account_rotation: Option<V3ProviderAccountSelection>,
    projection: V3ProviderSchedulingProjection,
    selected_via_auto_cooldown_revival: bool,
    bucket: (
        std::cmp::Reverse<u8>,
        std::cmp::Reverse<u64>,
        usize,
        i32,
        bool,
        i32,
    ),
}

impl V3TargetInterpreter {
    pub fn observe_eligible_occurrences<R: V3ProviderSchedulingReader>(
        &self,
        expanded: &V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        excluded: &BTreeSet<V3ActiveKeyIdentity>,
        listener_id: &str,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
    ) -> Vec<V3TargetOccurrenceEligibility> {
        let attempt_counts = excluded
            .iter()
            .cloned()
            .map(|id| (id, V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST))
            .collect();
        self.observe_eligible_occurrences_with_attempts(
            expanded,
            scheduling,
            now_ms,
            &attempt_counts,
            listener_id,
            active,
        )
    }

    pub fn observe_eligible_occurrences_with_attempts<R: V3ProviderSchedulingReader>(
        &self,
        expanded: &V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        attempt_counts: &BTreeMap<V3ActiveKeyIdentity, u8>,
        listener_id: &str,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
    ) -> Vec<V3TargetOccurrenceEligibility> {
        let empty_providers = BTreeSet::new();
        let empty_identities = BTreeSet::new();
        let scope = V3RequestFactScope {
            excluded_provider_ids: &empty_providers,
            undispatched_skipped_identities: &empty_identities,
            blocked_compact_providers: &empty_providers,
            attempt_counts,
        };
        self.observe_eligible_occurrences_with_scope(
            expanded,
            scheduling,
            now_ms,
            &scope,
            listener_id,
            active,
        )
    }

    pub fn observe_eligible_occurrences_with_scope<R: V3ProviderSchedulingReader>(
        &self,
        expanded: &V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        request_scope: &V3RequestFactScope<'_>,
        _listener_id: &str,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
    ) -> Vec<V3TargetOccurrenceEligibility> {
        let mut observed = BTreeMap::<(String, usize, usize), BTreeSet<V3ActiveKeyIdentity>>::new();
        let (eligible, _) = self.eligible_occurrences_with_scope(
            expanded,
            scheduling,
            now_ms,
            request_scope,
            active,
            active.map(|context| context.state),
        );
        for item in eligible {
            let occurrence = item.occurrence;
            observed
                .entry((
                    occurrence.pool_id.clone(),
                    occurrence.tier_index,
                    occurrence.plan_index,
                ))
                .or_default()
                .insert(item.candidate.active_key_identity());
        }
        observed
            .into_iter()
            .map(
                |((pool_id, tier_index, plan_index), identities)| V3TargetOccurrenceEligibility {
                    occurrence: V3TargetOccurrence {
                        pool_id,
                        tier_index,
                        plan_index,
                    },
                    identities,
                },
            )
            .collect()
    }

    fn eligible_occurrences_with_scope<'a, R: V3ProviderSchedulingReader>(
        &self,
        expanded: &'a V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        request_scope: &V3RequestFactScope<'_>,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
        account_state: Option<&V3ActiveKeySelectionState>,
    ) -> (Vec<EligibleOccurrence<'a>>, Vec<String>) {
        let rotation = account_state.map_or_else(BTreeMap::new, |state| {
            state.preview_provider_accounts(
                expanded.account_rotation_initial_aliases.keys(),
                std::time::Instant::now(),
            )
        });
        let account_allowed = |candidate: &V3TargetCandidate| {
            expanded
                .account_rotation_initial_aliases
                .get(&candidate.provider_id)
                .is_none_or(|initial| {
                    rotation.get(&candidate.provider_id).map_or_else(
                        || account_state.is_none() && candidate.auth_alias == *initial,
                        |selection| selection.alias() == candidate.auth_alias,
                    )
                })
        };
        let indices = expanded
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, candidate)| account_allowed(candidate))
            .map(|(index, candidate)| (candidate.active_key_identity(), index))
            .collect::<BTreeMap<_, _>>();
        let admitted_count = expanded
            .candidates
            .iter()
            .filter(|candidate| {
                account_allowed(candidate) && Self::candidate_admitted(candidate, now_ms)
            })
            .count();
        let mut eligible = Vec::new();
        let mut revivable = Vec::new();
        let mut unavailable = Vec::new();
        let mut record_unavailable = |reason: String| {
            if !unavailable.contains(&reason) {
                unavailable.push(reason);
            }
        };
        let selection_rows = if expanded.active_pools.is_empty() {
            &expanded.candidates
        } else {
            &expanded.occurrence_candidates
        };
        for candidate in selection_rows {
            let identity = candidate.active_key_identity();
            let Some(index) = indices.get(&identity).copied() else {
                continue;
            };
            let Some(occurrence) = candidate.occurrences.first() else {
                continue;
            };
            let (facts, mut projection, attempt_count, cooldown_until_ms) =
                collect_v3_candidate_live_facts(
                    Some(expanded),
                    candidate,
                    occurrence,
                    scheduling,
                    now_ms,
                    true,
                    active,
                    Some(request_scope),
                );
            let base_verdict = resolve_candidate_eligibility(&facts);
            match resolve_cooldown_revival_decision(base_verdict, facts.health_block_kind, true) {
                V3CooldownRevivalDecision::AdmittedNormal => {
                    eligible.push(self.build_eligible_occurrence(
                        expanded,
                        index,
                        candidate,
                        occurrence,
                        projection,
                        rotation.get(&candidate.provider_id).cloned(),
                        attempt_count,
                        0,
                        now_ms,
                        false,
                    ));
                }
                V3CooldownRevivalDecision::AdmittedCooldownRevival {
                    cooldown_until_ms: until_ms,
                } => {
                    projection.available = true;
                    projection.blocked_scopes.clear();
                    let key_ref = routecodex_v3_provider_responses::V3ProviderKeyRef::new(
                        &candidate.provider_id,
                        &candidate.auth_alias,
                        &candidate.model_id,
                    );
                    let has_manual_hold = scheduling
                        .scheduling_has_manual_hold_entry_for_interface(
                            key_ref,
                            &candidate.interface_id,
                        );
                    let occurrence_item = self.build_eligible_occurrence(
                        expanded,
                        index,
                        candidate,
                        occurrence,
                        projection,
                        rotation.get(&candidate.provider_id).cloned(),
                        attempt_count,
                        until_ms.max(cooldown_until_ms),
                        now_ms,
                        admitted_count > 1 && !has_manual_hold,
                    );
                    if admitted_count == 1 {
                        eligible.push(occurrence_item);
                    } else {
                        revivable.push((candidate, facts, occurrence_item));
                    }
                }
                V3CooldownRevivalDecision::Rejected(verdict) => {
                    let reason = match verdict {
                        V3CandidateEligibilityVerdict::ProtocolCapabilityIncompatible => format!(
                            "{}:{}:{}:{}:protocol_capability_incompatible",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::ProviderExcludedForRequest => format!(
                            "{}:{}:{}:{}:provider_excluded_for_request",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::ExcludedAttemptOrKey
                        | V3CandidateEligibilityVerdict::ActivePoolUnselectable => format!(
                            "{}:{}:{}:{}:active_key_excluded",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::SessionBlockedUntilCompact => format!(
                            "{}:{}:{}:{}:session_blocked_until_compact",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::TurnLimitExceeded => format!(
                            "{}:{}:{}:{}:turn_limit_exceeded",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::AvailabilityInactive => format!(
                            "{}:{}:{}:{}:availability_inactive",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::ConcurrencySaturated => format!(
                            "{}:{}:{}:{}:provider_concurrency_saturated",
                            candidate.provider_id,
                            candidate.interface_id,
                            candidate.auth_alias,
                            candidate.model_id
                        ),
                        V3CandidateEligibilityVerdict::HealthBlocked
                        | V3CandidateEligibilityVerdict::ProviderDisabled
                        | V3CandidateEligibilityVerdict::AccountRotationNotCurrent
                        | V3CandidateEligibilityVerdict::Eligible => {
                            format_candidate_scheduling_unavailable(candidate, &projection)
                        }
                    };
                    record_unavailable(reason);
                }
            }
        }
        if eligible.is_empty() && admitted_count > 1 && !revivable.is_empty() {
            for (_candidate, _facts, occurrence_item) in revivable {
                eligible.push(occurrence_item);
            }
        } else {
            for (candidate, _facts, occurrence_item) in revivable {
                record_unavailable(format_candidate_scheduling_unavailable(
                    candidate,
                    &occurrence_item.projection,
                ));
            }
        }
        (eligible, unavailable)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_eligible_occurrence<'a>(
        &self,
        expanded: &V3Target09CandidateSetExpanded,
        index: usize,
        candidate: &'a V3TargetCandidate,
        occurrence: &'a V3TargetOccurrence,
        mut projection: V3ProviderSchedulingProjection,
        account_rotation: Option<V3ProviderAccountSelection>,
        attempt_count: u8,
        cooldown_until_ms: u64,
        now_ms: u64,
        selected_via_auto_cooldown_revival: bool,
    ) -> EligibleOccurrence<'a> {
        let rank = expanded
            .route
            .target_plan
            .len()
            .saturating_sub(occurrence.tier_index);
        let scheduled_priority =
            self.provider_priority_schedule_priority(expanded, candidate, now_ms);
        projection.effective_priority = projection
            .effective_priority
            .saturating_add(scheduled_priority.saturating_sub(candidate.priority))
            .saturating_add((rank as i32).saturating_mul(1_000_000));
        let near_limit =
            context_window_exceeded_reason(expanded.route.request_input_tokens, candidate)
                .is_some()
                || context_window_near_limit_reason(expanded.route.request_input_tokens, candidate)
                    .is_some();
        let bucket = (
            std::cmp::Reverse(attempt_count),
            std::cmp::Reverse(cooldown_until_ms),
            rank,
            scheduled_priority,
            !near_limit,
            projection.effective_priority,
        );
        EligibleOccurrence {
            index,
            candidate,
            occurrence,
            account_rotation,
            projection,
            selected_via_auto_cooldown_revival,
            bucket,
        }
    }

    pub fn classify_kind(&self, route: V3Router07OpaqueTargetHitOnce) -> V3Target08KindClassified {
        V3Target08KindClassified { route }
    }

    pub fn expand_candidates(
        &self,
        manifest: &V3Config05ManifestPublished,
        classified: V3Target08KindClassified,
        deterministic_sample: u64,
    ) -> Result<V3Target09CandidateSetExpanded, V3TargetError> {
        let group = manifest
            .route_groups
            .get(&classified.route.routing_group_id)
            .ok_or(V3TargetError::SelectedPoolMissing)?;
        let mut candidates: Vec<V3TargetCandidate> = Vec::new();
        let mut occurrence_candidates = Vec::new();
        let mut candidate_indices = BTreeMap::<(String, String, String, String), usize>::new();
        let mut last_error = None;
        let route_required_capabilities =
            selected_route_required_capabilities(group, &classified.route);
        for (plan_index, entry) in classified.route.target_plan.iter().enumerate() {
            // `provider.model` direct entries carry their own provider/model
            // pin and have no manifest pool to consult.
            if let Some((provider_id, model_id)) = &entry.direct_provider_model {
                match self.expand_provider(
                    manifest,
                    Some(provider_id),
                    Some(model_id),
                    None,
                    entry.interface.as_deref(),
                    ExpandProviderOptions {
                        priority: entry.priority,
                        weight: entry.weight,
                        sample: deterministic_sample,
                        scope: V3TargetExpansionScope {
                            path: vec![format!("direct:{provider_id}.{model_id}")],
                            pool_ids: vec![entry.pool_id.clone()],
                            default_pool_member: false,
                            required_capabilities: Vec::new(),
                            visible_model_ids: Vec::new(),
                            interface_filter: entry.interface.clone(),
                        },
                    },
                ) {
                    Ok(expanded) => {
                        for mut candidate in expanded {
                            candidate.occurrences.push(V3TargetOccurrence {
                                pool_id: entry.pool_id.clone(),
                                tier_index: entry.tier_index,
                                plan_index,
                            });
                            occurrence_candidates.push(candidate.clone());
                            let key = (
                                candidate.provider_id.clone(),
                                candidate.interface_id.clone(),
                                candidate.auth_alias.clone(),
                                candidate.model_id.clone(),
                            );
                            if let Some(index) = candidate_indices.get(&key).copied() {
                                merge_candidate_route_provenance(
                                    &mut candidates[index],
                                    &candidate,
                                );
                            } else {
                                candidate_indices.insert(key, candidates.len());
                                candidates.push(candidate);
                            }
                        }
                    }
                    Err(error) => {
                        last_error = Some(error);
                    }
                }
                continue;
            }
            let pool = group
                .pools
                .get(&entry.pool_id)
                .ok_or(V3TargetError::SelectedPoolMissing)?;
            let requires_vision = entry.pool_id != "default"
                && (entry.pool_id == "multimodal"
                    || pool.match_rule.as_ref().is_some_and(|rule| {
                        rule.required_capabilities
                            .iter()
                            .any(|capability| capability == "multimodal")
                    }));
            let target = pool.targets.get(entry.target_index);
            let Some(target) = target else {
                last_error = Some(V3TargetError::OpaqueTargetMissing);
                continue;
            };
            let mut required_capabilities = route_required_capabilities.clone();
            // The default tier is reached after capability tiers are absent or
            // exhausted. ProviderReqCompat projects retained images to the
            // session placeholder for a selected text-only target.
            if entry.pool_id == "default" {
                required_capabilities.retain(|capability| {
                    !matches!(capability.as_str(), "web_search" | "multimodal" | "vision")
                });
            }
            let mut visited = BTreeSet::new();
            match self.expand_route_target(
                manifest,
                target,
                deterministic_sample.wrapping_add(plan_index as u64),
                &mut visited,
                V3TargetExpansionScope {
                    path: vec![format!("pool:{}", entry.pool_id)],
                    pool_ids: vec![entry.pool_id.clone()],
                    default_pool_member: entry.pool_id == "default",
                    required_capabilities,
                    visible_model_ids: Vec::new(),
                    interface_filter: entry.interface.clone(),
                },
            ) {
                Ok(expanded) => {
                    for mut candidate in expanded {
                        candidate.occurrences.push(V3TargetOccurrence {
                            pool_id: entry.pool_id.clone(),
                            tier_index: entry.tier_index,
                            plan_index,
                        });
                        if pool.active_keys.as_ref().is_some_and(|policy| {
                            !policy.members.iter().any(|member| {
                                member.provider == candidate.provider_id
                                    && member.alias == candidate.auth_alias
                            })
                        }) {
                            continue;
                        }
                        if requires_vision && !candidate.supports_vision() {
                            continue;
                        }
                        occurrence_candidates.push(candidate.clone());
                        let key = (
                            candidate.provider_id.clone(),
                            candidate.interface_id.clone(),
                            candidate.auth_alias.clone(),
                            candidate.model_id.clone(),
                        );
                        if let Some(index) = candidate_indices.get(&key).copied() {
                            if !candidates[index]
                                .occurrences
                                .contains(&candidate.occurrences[0])
                            {
                                candidates[index]
                                    .occurrences
                                    .push(candidate.occurrences[0].clone());
                            }
                            merge_candidate_route_provenance(&mut candidates[index], &candidate);
                        } else {
                            candidate_indices.insert(key, candidates.len());
                            candidates.push(candidate);
                        }
                    }
                }
                Err(error) => last_error = Some(error),
            }
        }
        if candidates.is_empty() {
            return Err(last_error.unwrap_or(V3TargetError::CandidateSetEmpty));
        }
        let provider_priority_schedule = manifest
            .servers
            .get(&classified.route.server_id)
            .map(|server| server.provider_priority_schedule.clone())
            .unwrap_or_default();
        let mut active_pools = BTreeMap::new();
        for entry in &classified.route.target_plan {
            let Some(pool) = group.pools.get(&entry.pool_id) else {
                continue;
            };
            if active_pools.contains_key(&entry.pool_id) {
                continue;
            }
            if let Some(declaration) =
                self.active_key_pool_declaration(manifest, &entry.pool_id, pool)
            {
                active_pools.insert(entry.pool_id.clone(), declaration);
            }
        }
        let tier_rows = if active_pools.is_empty() {
            &candidates
        } else {
            &occurrence_candidates
        };
        let mut route_pool_tiers = BTreeMap::<String, BTreeSet<i32>>::new();
        for candidate in tier_rows {
            for pool_id in &candidate.pool_ids {
                // Synthetic pools (for example `implicit:<capability>` and
                // `direct`) have no declared route-pool tier list. They keep
                // their intrinsic candidate priority and are outside the
                // provider-priority schedule contract.
                if !group.pools.contains_key(pool_id) {
                    continue;
                }
                route_pool_tiers
                    .entry(pool_id.clone())
                    .or_default()
                    .insert(candidate.priority);
            }
        }
        let route_pool_tier_priorities = route_pool_tiers
            .into_iter()
            .map(|(pool_id, tiers)| {
                let mut priorities = tiers.into_iter().collect::<Vec<_>>();
                priorities.sort_unstable_by(|left, right| right.cmp(left));
                (pool_id, priorities)
            })
            .collect();
        let turn_limit_exceeded_identities: BTreeSet<V3ActiveKeyIdentity> = candidates
            .iter()
            .filter(|candidate| {
                !Self::candidate_within_turn_limit(manifest, &classified.route, candidate)
            })
            .map(V3TargetCandidate::active_key_identity)
            .collect();
        if !candidates.is_empty() && turn_limit_exceeded_identities.len() == candidates.len() {
            return Err(V3TargetError::EstimatedTurnLimitReached);
        }
        let account_rotation_initial_aliases = candidates
            .iter()
            .filter_map(|candidate| {
                let provider = manifest.providers.get(&candidate.provider_id)?;
                let initial = provider.account_rotation.as_ref()?.members.first()?;
                Some((candidate.provider_id.clone(), initial.clone()))
            })
            .collect();
        Ok(V3Target09CandidateSetExpanded {
            route: classified.route,
            candidates,
            occurrence_candidates,
            provider_priority_schedule,
            route_pool_tier_priorities,
            active_pools,
            account_rotation_initial_aliases,
            turn_limit_exceeded_identities,
            protocol_incompatible_identities: BTreeSet::new(),
        })
    }

    /// Listener controls use the same declared-target expansion as requests.
    /// Enumerating every provider model/interface would invent queue members.
    pub fn active_key_pool_declarations(
        &self,
        manifest: &V3Config05ManifestPublished,
        routing_group_id: &str,
    ) -> Result<BTreeMap<String, V3ActiveKeyPool>, V3TargetError> {
        let group = manifest
            .route_groups
            .get(routing_group_id)
            .ok_or(V3TargetError::SelectedPoolMissing)?;
        Ok(group
            .pools
            .iter()
            .filter_map(|(id, pool)| {
                self.active_key_pool_declaration(manifest, id, pool)
                    .map(|declaration| (id.clone(), declaration))
            })
            .collect())
    }

    fn active_key_pool_declaration(
        &self,
        manifest: &V3Config05ManifestPublished,
        pool_id: &str,
        pool: &V3RoutePoolManifest,
    ) -> Option<V3ActiveKeyPool> {
        let policy = pool.active_keys.as_ref()?;
        let mut universe = Vec::new();
        for target in &pool.targets {
            if let Ok(expanded) = self.expand_route_target(
                manifest,
                target,
                0,
                &mut BTreeSet::new(),
                V3TargetExpansionScope {
                    path: Vec::new(),
                    pool_ids: vec![pool_id.to_owned()],
                    default_pool_member: pool_id == "default",
                    required_capabilities: Vec::new(),
                    visible_model_ids: Vec::new(),
                    interface_filter: None,
                },
            ) {
                for candidate in expanded {
                    let identity = candidate.active_key_identity();
                    if !universe.contains(&identity) {
                        universe.push(identity);
                    }
                }
            }
        }
        Some(V3ActiveKeyPool {
            policy: policy.clone(),
            strategy: pool.selection.strategy.clone(),
            universe,
        })
    }

    pub fn candidate_within_turn_limit(
        manifest: &V3Config05ManifestPublished,
        route: &V3Router07OpaqueTargetHitOnce,
        candidate: &V3TargetCandidate,
    ) -> bool {
        let Some(estimate) = route.estimated_history_turns else {
            return true;
        };
        manifest
            .providers
            .get(&candidate.provider_id)
            .and_then(|provider| provider.models.get(&candidate.model_id))
            .and_then(|model| model.exclude_at_estimated_turns)
            .is_none_or(|threshold| estimate < threshold.get())
    }

    pub fn ignores_single_candidate_automatic_cooldown(
        candidate_count: usize,
        blocked_scopes: &[String],
    ) -> bool {
        candidate_count == 1
            && !blocked_scopes.is_empty()
            && blocked_scopes.iter().all(|scope| {
                matches!(
                    scope.as_str(),
                    "provider_key_health_cooldown" | "provider_cooldown_probe_pending"
                )
            })
    }

    /// Whether `now_ms` falls inside the candidate's declared availability
    /// window. A candidate without a declared window is always inside it. This
    /// predicate is shared by admission, the direct send gate and real provider
    /// probes, so a probe cannot touch a minute that routing itself would
    /// refuse.
    pub fn candidate_in_availability_window(candidate: &V3TargetCandidate, now_ms: u64) -> bool {
        candidate
            .model_availability
            .as_ref()
            .is_none_or(|availability| availability.is_available_at(now_ms))
    }

    /// Declared availability windows control route visibility. Capability
    /// declarations are routing signals, never request admission constraints.
    pub fn candidate_admitted(candidate: &V3TargetCandidate, now_ms: u64) -> bool {
        Self::candidate_in_availability_window(candidate, now_ms)
    }

    /// Number of candidates inside their declared availability windows.
    pub fn admitted_candidate_count(
        expanded: &V3Target09CandidateSetExpanded,
        now_ms: u64,
    ) -> usize {
        expanded
            .candidates
            .iter()
            .filter(|candidate| Self::candidate_admitted(candidate, now_ms))
            .count()
    }

    pub fn select_available_with_health<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        self.select_available_with_health_inner(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            None,
        )
    }

    /// Runtime supplies listener-local custody and request-local closed episode
    /// identities. Selection remains inside the unchanged final health bucket.
    pub fn select_available_with_health_active<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: &V3ActiveKeySelectionContext<'_>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        self.select_available_with_health_inner(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            Some(active),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn select_available_with_health_attempts<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
        attempt_counts: &BTreeMap<V3ActiveKeyIdentity, u8>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        self.select_available_with_health_inner_with_attempts_mode(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            active,
            active.map(|context| context.state),
            attempt_counts,
            false,
        )
    }

    fn select_available_with_health_inner<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        let attempt_counts = BTreeMap::new();
        self.select_available_with_health_inner_with_attempts_mode(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            active,
            active.map(|context| context.state),
            &attempt_counts,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn select_available_with_health_and_request_scope<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
        request_scope: &V3RequestFactScope<'_>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        self.select_available_with_health_inner_with_scope(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            active,
            active.map(|context| context.state),
            request_scope,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn select_available_with_health_inner_with_attempts_mode<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
        account_state: Option<&V3ActiveKeySelectionState>,
        attempt_counts: &BTreeMap<V3ActiveKeyIdentity, u8>,
        read_only_preview: bool,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        let empty_providers = BTreeSet::new();
        let empty_identities = BTreeSet::new();
        let request_scope = V3RequestFactScope {
            excluded_provider_ids: &empty_providers,
            undispatched_skipped_identities: &empty_identities,
            blocked_compact_providers: &empty_providers,
            attempt_counts,
        };
        self.select_available_with_health_inner_with_scope(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            active,
            account_state,
            &request_scope,
            read_only_preview,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn select_available_with_health_inner_with_scope<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        deterministic_sample: u64,
        active: Option<&V3ActiveKeySelectionContext<'_>>,
        account_state: Option<&V3ActiveKeySelectionState>,
        request_scope: &V3RequestFactScope<'_>,
        read_only_preview: bool,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        if let Some(context) = active {
            for (pool_id, pool) in &expanded.active_pools {
                context
                    .state
                    .configure(
                        V3ActiveKeyScope {
                            listener_id: context.listener_id.to_string(),
                            routing_group_id: expanded.route.routing_group_id.clone(),
                            pool_id: pool_id.clone(),
                        },
                        pool.policy.clone(),
                        pool.strategy.clone(),
                        &pool.universe,
                    )
                    .expect("compiled active pool policy");
            }
        }
        let (mut eligible, mut unavailable) = self.eligible_occurrences_with_scope(
            &expanded,
            scheduling,
            now_ms,
            request_scope,
            active,
            account_state,
        );
        let mut scheduler_state = V3TargetSchedulerState::ScanningBuckets;
        while let Some(best) = eligible.iter().map(|item| item.bucket).max() {
            let pool_id = eligible
                .iter()
                .filter(|item| item.bucket == best)
                .min_by_key(|item| item.occurrence.plan_index)
                .unwrap()
                .occurrence
                .pool_id
                .clone();
            let mut seen = BTreeSet::new();
            let tier = eligible
                .iter()
                .filter(|item| item.bucket == best && item.occurrence.pool_id == pool_id)
                .filter(|item| seen.insert(item.candidate.active_key_identity()))
                .collect::<Vec<_>>();
            let is_active = expanded.active_pools.contains_key(&pool_id);
            let active_selection = if is_active {
                active.and_then(|context| {
                    let scope = V3ActiveKeyScope {
                        listener_id: context.listener_id.to_string(),
                        routing_group_id: expanded.route.routing_group_id.clone(),
                        pool_id: pool_id.clone(),
                    };
                    let identities = tier
                        .iter()
                        .map(|item| item.candidate.active_key_identity())
                        .collect();
                    if read_only_preview {
                        context
                            .state
                            .preview_choose(
                                &scope,
                                &identities,
                                context.excluded,
                                context.session_id,
                            )
                            .expect("configured active pool")
                    } else {
                        context
                            .state
                            .choose(&scope, &identities, context.excluded, context.session_id)
                            .expect("configured active pool")
                    }
                })
            } else {
                None
            };
            let active_position = active_selection.as_ref().and_then(|selection| {
                tier.iter()
                    .position(|item| item.candidate.active_key_identity() == selection.identity)
            });
            let session_id = active
                .and_then(|context| context.session_id)
                .filter(|value| !value.trim().is_empty());
            let route_affinity_enabled = !read_only_preview
                && active.is_some_and(|context| context.state.route_affinity_enabled());
            let sticky_position = if !is_active && route_affinity_enabled {
                if let (Some(context), Some(session_id)) = (active, session_id) {
                    let eligible_identities: BTreeSet<_> = tier
                        .iter()
                        .map(|item| item.candidate.active_key_identity())
                        .collect();
                    context
                        .state
                        .choose_route_affinity(
                            context.listener_id,
                            &expanded.route.routing_group_id,
                            &pool_id,
                            session_id,
                            &eligible_identities,
                            now_ms,
                        )
                        .and_then(|(preferred, _)| {
                            tier.iter()
                                .position(|item| item.candidate.active_key_identity() == preferred)
                        })
                } else {
                    None
                }
            } else {
                None
            };

            let scheduler_ctx = V3TargetSchedulerOpContext {
                has_bucket: !tier.is_empty(),
                is_active_pool: is_active,
                active_selection_available: active_position.is_some(),
                has_session_id: session_id.is_some(),
                route_affinity_enabled,
                sticky_affinity_hit: sticky_position.is_some(),
            };
            let plan = resolve_bucket_selection_action(scheduler_state, &scheduler_ctx);
            scheduler_state = apply_target_scheduler_transition(scheduler_state, &plan);
            let chosen = match plan {
                V3TargetSchedulerTransitionPlan::DropBucketAndContinue => {
                    // Observation is not a selection witness. A concurrent hold
                    // makes this bucket unavailable; only declared successors remain.
                    unavailable.push(format!("{pool_id}:active_bucket_unavailable"));
                    eligible
                        .retain(|item| item.bucket != best || item.occurrence.pool_id != pool_id);
                    continue;
                }
                V3TargetSchedulerTransitionPlan::ExhaustTarget => break,
                V3TargetSchedulerTransitionPlan::SelectCandidate { strategy } => match strategy {
                    V3TargetSelectionStrategy::ActiveKeyQueue => {
                        active_position.expect("active selection enabled by scheduler_fsm")
                    }
                    V3TargetSelectionStrategy::RouteAffinitySticky => {
                        sticky_position.expect("sticky affinity enabled by scheduler_fsm")
                    }
                    V3TargetSelectionStrategy::RouteAffinityHrw => {
                        let weighted_identities: Vec<_> = tier
                            .iter()
                            .map(|item| {
                                (
                                    item.candidate.active_key_identity(),
                                    item.projection.effective_weight_milli,
                                )
                            })
                            .collect();
                        affinity::choose_hrw_weighted(
                            session_id.expect("session_id enabled by scheduler_fsm"),
                            &weighted_identities,
                        )
                    }
                    V3TargetSelectionStrategy::DeterministicWeightedSample => {
                        let total_weight = tier
                            .iter()
                            .map(|item| item.projection.effective_weight_milli)
                            .sum::<u64>();
                        let mut point = deterministic_sample % total_weight.max(1);
                        let mut selected_idx = 0;
                        for (index, item) in tier.iter().enumerate() {
                            if point < item.projection.effective_weight_milli {
                                selected_idx = index;
                                break;
                            }
                            point = point.saturating_sub(item.projection.effective_weight_milli);
                        }
                        selected_idx
                    }
                },
            };
            let item = tier[chosen];
            let candidate_count = eligible
                .iter()
                .map(|item| item.candidate.active_key_identity())
                .collect::<BTreeSet<_>>()
                .len()
                .max(1);
            let mut route = expanded.route.clone();
            route.pool_id = pool_id;
            return Ok(V3Target10ConcreteProviderSelected {
                route,
                candidate: item.candidate.clone(),
                occurrence: item.occurrence.clone(),
                candidate_count,
                unavailable_candidates: unavailable,
                attempts: item.index + 1,
                default_floor_protected: false,
                active_selection,
                account_rotation: item.account_rotation.clone(),
                selected_via_auto_cooldown_revival: item.selected_via_auto_cooldown_revival,
            });
        }
        Err(V3TargetExhaustion {
            route: Box::new(expanded.route),
            attempted_candidates: unavailable,
        })
    }

    /// Returns the captured route-plan tier containing a concrete candidate.
    ///
    /// Target owns this provenance lookup so runtime rescue logic can inspect
    /// tier precedence without copying route-plan semantics.
    pub fn route_tier_index_for_candidate(
        route: &V3Router07OpaqueTargetHitOnce,
        candidate: &V3TargetCandidate,
    ) -> usize {
        candidate
            .pool_ids
            .iter()
            .filter_map(|pool_id| {
                route
                    .target_plan
                    .iter()
                    .find(|entry| entry.pool_id == *pool_id)
                    .map(|entry| entry.tier_index)
            })
            .min()
            .unwrap_or(usize::MAX)
    }

    fn provider_priority_schedule_priority(
        &self,
        expanded: &V3Target09CandidateSetExpanded,
        candidate: &V3TargetCandidate,
        now_ms: u64,
    ) -> i32 {
        let Some(pool_id) = candidate.pool_ids.iter().find(|pool_id| {
            expanded
                .route
                .target_plan
                .iter()
                .any(|entry| &entry.pool_id == *pool_id)
        }) else {
            return candidate.priority;
        };
        let Some(tier_priorities) = expanded.route_pool_tier_priorities.get(pool_id) else {
            return candidate.priority;
        };
        expanded.provider_priority_schedule.priority_for_provider(
            &candidate.provider_id,
            candidate.priority,
            tier_priorities,
            now_ms,
        )
    }

    pub fn select_available<R: V3ProviderAvailabilityReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        availability: &R,
        now_ms: u64,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        self.preview_available(expanded, availability, now_ms, None)
    }

    /// Dry-run observes the listener's current account without consuming a
    /// queue turn, starting a period, or advancing the shared cursor.
    pub fn preview_available<R: V3ProviderAvailabilityReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        availability: &R,
        now_ms: u64,
        account_state: Option<&V3ActiveKeySelectionState>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        let scheduling = V3AvailabilitySchedulingAdapter::new(availability);
        let normalize = |candidates: &mut Vec<String>| {
            for unavailable in candidates {
                if let Some(candidate) = expanded.candidates.iter().find(|candidate| {
                    format!(
                        "{}:{}:{}:{}:health_cooldown",
                        candidate.provider_id,
                        candidate.interface_id,
                        candidate.auth_alias,
                        candidate.model_id
                    ) == *unavailable
                }) {
                    let projection = availability.availability_for_interface(
                        &candidate.provider_id,
                        &candidate.interface_id,
                        Some(&candidate.auth_alias),
                        Some(&candidate.model_id),
                        now_ms,
                    );
                    *unavailable =
                        format_candidate_availability_unavailable(candidate, &projection);
                }
            }
        };
        let deterministic_sample = legacy_selection_sample(&expanded);
        match self.select_available_with_health_inner_with_attempts_mode(
            expanded.clone(),
            &scheduling,
            now_ms,
            deterministic_sample,
            None,
            account_state,
            &BTreeMap::new(),
            true,
        ) {
            Ok(mut selected) => {
                normalize(&mut selected.unavailable_candidates);
                Ok(selected)
            }
            Err(mut exhausted) => {
                normalize(&mut exhausted.attempted_candidates);
                Err(exhausted)
            }
        }
    }

    pub fn preview_available_with_scheduling<R: V3ProviderSchedulingReader>(
        &self,
        expanded: V3Target09CandidateSetExpanded,
        scheduling: &R,
        now_ms: u64,
        listener_id: &str,
        session_id: Option<&str>,
        account_state: Option<&V3ActiveKeySelectionState>,
    ) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
        let deterministic_sample = legacy_selection_sample(&expanded);
        let empty_excluded = BTreeSet::new();
        let active = account_state.map(|state| V3ActiveKeySelectionContext {
            listener_id,
            session_id,
            state,
            excluded: &empty_excluded,
        });
        self.select_available_with_health_inner_with_attempts_mode(
            expanded,
            scheduling,
            now_ms,
            deterministic_sample,
            active.as_ref(),
            account_state,
            &BTreeMap::new(),
            true,
        )
    }

    fn expand_route_target(
        &self,
        manifest: &V3Config05ManifestPublished,
        target: &V3RoutePoolTargetManifest,
        sample: u64,
        visited: &mut BTreeSet<String>,
        scope: V3TargetExpansionScope,
    ) -> Result<Vec<V3TargetCandidate>, V3TargetError> {
        match target.kind {
            V3RouteTargetKind::ProviderModel => self.expand_provider(
                manifest,
                target.provider.as_deref(),
                target.model.as_deref(),
                target.key.as_deref(),
                target.interface.as_deref(),
                ExpandProviderOptions {
                    priority: target.priority.unwrap_or(0),
                    weight: target.weight.unwrap_or(1),
                    sample,
                    scope,
                },
            ),
            V3RouteTargetKind::Forwarder => self.expand_forwarder(
                manifest,
                target
                    .id
                    .as_deref()
                    .ok_or(V3TargetError::ProviderTargetIncomplete)?,
                sample,
                visited,
                scope,
            ),
        }
    }

    fn expand_forwarder(
        &self,
        manifest: &V3Config05ManifestPublished,
        forwarder_id: &str,
        sample: u64,
        visited: &mut BTreeSet<String>,
        mut scope: V3TargetExpansionScope,
    ) -> Result<Vec<V3TargetCandidate>, V3TargetError> {
        if !visited.insert(forwarder_id.to_string()) {
            return Err(V3TargetError::ForwarderCycle(forwarder_id.to_string()));
        }
        scope.path.push(format!("forwarder:{forwarder_id}"));
        let forwarder = manifest
            .forwarders
            .get(forwarder_id)
            .filter(|forwarder| forwarder.enabled)
            .ok_or_else(|| V3TargetError::ForwarderMissing(forwarder_id.to_string()))?;
        // The forwarder model is the configured client-visible target identity.
        // Validation still happens at the provider layer after the nested wire
        // model is resolved.
        push_unique_visible_model_id(&mut scope.visible_model_ids, &forwarder.model);
        for alias in &forwarder.aliases {
            push_unique_visible_model_id(&mut scope.visible_model_ids, alias);
        }
        for target in &forwarder.targets {
            if let Some(model) = target.model.as_deref() {
                push_unique_visible_model_id(&mut scope.visible_model_ids, model);
            }
        }
        let order = self.policy_order(
            &forwarder.selection.strategy,
            &forwarder.targets,
            sample,
            forwarder_id,
        );
        let mut candidates = Vec::new();
        let mut last_error = None;
        for index in order {
            let target = &forwarder.targets[index];
            let nested = match target.kind {
                V3RouteTargetKind::ProviderModel => self.expand_provider(
                    manifest,
                    target.provider.as_deref(),
                    target.model.as_deref().or(Some(forwarder.model.as_str())),
                    target.key.as_deref(),
                    target.interface.as_deref(),
                    ExpandProviderOptions {
                        priority: target.priority.unwrap_or(0),
                        weight: target.weight.unwrap_or(1),
                        sample: sample.wrapping_add(index as u64),
                        scope: scope.clone(),
                    },
                ),
                V3RouteTargetKind::Forwarder => self.expand_forwarder(
                    manifest,
                    target
                        .id
                        .as_deref()
                        .ok_or(V3TargetError::ProviderTargetIncomplete)?,
                    sample.wrapping_add(index as u64),
                    visited,
                    scope.clone(),
                ),
            };
            match nested {
                Ok(mut nested) => candidates.append(&mut nested),
                Err(error) => last_error = Some(error),
            }
        }
        visited.remove(forwarder_id);
        if candidates.is_empty() {
            Err(last_error.unwrap_or(V3TargetError::CandidateSetEmpty))
        } else {
            Ok(candidates)
        }
    }

    fn expand_provider(
        &self,
        manifest: &V3Config05ManifestPublished,
        provider_id: Option<&str>,
        model_id: Option<&str>,
        key: Option<&str>,
        interface_id: Option<&str>,
        options: ExpandProviderOptions,
    ) -> Result<Vec<V3TargetCandidate>, V3TargetError> {
        let ExpandProviderOptions {
            priority,
            weight,
            sample,
            mut scope,
        } = options;
        let provider_id = provider_id.ok_or(V3TargetError::ProviderTargetIncomplete)?;
        let provider = manifest
            .providers
            .get(provider_id)
            .filter(|provider| provider.enabled)
            .ok_or_else(|| V3TargetError::ProviderMissing(provider_id.to_string()))?;
        let model_id = model_id
            .or_else(|| provider.models.keys().next().map(String::as_str))
            .ok_or_else(|| V3TargetError::ModelMissing {
                provider_id: provider_id.to_string(),
                model_id: "<route-model>".to_string(),
            })?;
        let model = provider
            .models
            .get(model_id)
            .ok_or_else(|| V3TargetError::ModelMissing {
                provider_id: provider_id.to_string(),
                model_id: model_id.to_string(),
            })?;
        let visible_model_ids = if scope.visible_model_ids.is_empty() {
            normalized_model_visible_ids(&model.id, &model.aliases, Some(&model.wire_name))
        } else {
            scope.visible_model_ids.clone()
        };
        scope.path.push(format!("provider:{provider_id}"));
        let entries = if let Some(key) = key {
            vec![provider
                .auth
                .entries
                .iter()
                .find(|entry| entry.alias == key)
                .ok_or_else(|| V3TargetError::AuthMissing {
                    provider_id: provider_id.to_string(),
                    auth_alias: key.to_string(),
                })?]
        } else {
            // 不指明 key：展开 provider 全部 auth entries（key1/key2/...）。
            // 同 priority 候选按序选第一个可用（select_available），若不轮换
            // 起点会永远命中第一个 key——用每请求 deterministic_sample
            // （request_id FNV hash）旋转展开起点，使多 key 轮流成为首选。
            let mut entries: Vec<_> = provider.auth.entries.iter().collect();
            let offset = (sample % entries.len() as u64) as usize;
            entries.rotate_left(offset);
            entries
        };
        let interfaces = if let Some(interface_id) = interface_id {
            vec![provider
                .interfaces
                .get(interface_id)
                .filter(|interface| interface.enabled)
                .ok_or_else(|| V3TargetError::InterfaceMissing {
                    provider_id: provider_id.to_string(),
                    interface_id: interface_id.to_string(),
                })?]
        } else {
            provider
                .interfaces
                .values()
                .filter(|interface| interface.enabled)
                .collect::<Vec<_>>()
        };
        Ok(entries
            .into_iter()
            .flat_map(|entry| {
                interfaces.iter().map(|interface| V3TargetCandidate {
                    provider_id: provider_id.to_string(),
                    interface_id: interface.id.clone(),
                    provider_type: interface.provider_type.clone(),
                    auth_alias: entry.alias.clone(),
                    model_id: model.id.clone(),
                    wire_model: model.wire_name.clone(),
                    visible_model_ids: visible_model_ids.clone(),
                    model_capabilities: model.capabilities.clone(),
                    model_availability: model.availability.clone(),
                    web_search_execution_mode: model.web_search_execution_mode,
                    max_context_tokens: model.max_context_tokens,
                    max_tokens: model.max_tokens,
                    context_token_estimate_scale_bps: model.context_token_estimate_scale_bps,
                    base_url: interface.base_url.clone(),
                    responses_process: interface
                        .responses
                        .as_ref()
                        .map(|responses| responses.process.clone()),
                    responses_transport: interface
                        .responses
                        .as_ref()
                        .map(|responses| responses.transport)
                        .unwrap_or_default(),
                    websocket_v2_url: interface
                        .responses
                        .as_ref()
                        .and_then(|responses| responses.websocket_v2_url.clone()),
                    provider_request_cleanup: provider.provider_request_cleanup.clone(),
                    reasoning_effort: provider.reasoning_effort,
                    request_timeout_ms: provider.request_timeout_ms,
                    sse_first_frame_timeout_ms: provider.sse_first_frame_timeout_ms,
                    initial_concurrency_budget: provider
                        .concurrency
                        .as_ref()
                        .map_or(40, |concurrency| concurrency.max_in_flight),
                    concurrency_acquire_timeout_ms: provider
                        .concurrency
                        .as_ref()
                        .map_or(60_000, |concurrency| concurrency.acquire_timeout_ms),
                    compatibility_profile: interface
                        .compatibility_profile
                        .clone()
                        .or_else(|| provider.compatibility_profile.clone()),
                    headers: provider.headers.clone(),
                    env_name: entry.env.clone(),
                    token_file: entry.token_file.clone(),
                    secret_file: entry.secret_file.clone(),
                    secret_key: entry.secret_key.clone(),
                    api_key: entry.api_key.clone(),
                    oauth_declaration: entry.oauth_declaration.clone(),
                    required_capabilities: scope.required_capabilities.clone(),
                    priority,
                    weight: weight.max(1),
                    pool_ids: scope.pool_ids.clone(),
                    occurrences: Vec::new(),
                    default_pool_member: scope.default_pool_member,
                    path: scope.path.clone(),
                })
            })
            .collect())
    }

    fn policy_order(
        &self,
        strategy: &V3SelectionStrategy,
        targets: &[V3ForwarderTargetManifest],
        sample: u64,
        forwarder_id: &str,
    ) -> Vec<usize> {
        let mut order = (0..targets.len()).collect::<Vec<_>>();
        match strategy {
            V3SelectionStrategy::Priority => {
                order = priority_tier_indices(targets, |target| target.priority)
                    .into_iter()
                    .flatten()
                    .collect();
            }
            V3SelectionStrategy::Weighted => {
                order.clear();
                for mut tier in priority_tier_indices(targets, |target| target.priority) {
                    let total = tier
                        .iter()
                        .map(|index| u64::from(targets[*index].weight.unwrap_or(1)))
                        .sum::<u64>();
                    let mut point = sample % total;
                    let mut chosen = 0;
                    for (tier_index, target_index) in tier.iter().enumerate() {
                        let weight = u64::from(targets[*target_index].weight.unwrap_or(1));
                        if point < weight {
                            chosen = tier_index;
                            break;
                        }
                        point -= weight;
                    }
                    tier.rotate_left(chosen);
                    order.extend(tier);
                }
            }
            V3SelectionStrategy::RoundRobin => {
                let mut cursors = self.cursors.lock().expect("target cursor lock");
                let cursor = cursors.entry(forwarder_id.to_string()).or_default();
                let start = *cursor % targets.len();
                *cursor = cursor.wrapping_add(1);
                order.rotate_left(start);
            }
            // A forwarder target is not a concrete provider, so it has no
            // sticky identity. Order it deterministically by declared priority
            // and let the concrete provider selection downstream own stickiness.
            V3SelectionStrategy::ActiveQueue | V3SelectionStrategy::Sticky => {
                order = priority_tier_indices(targets, |target| target.priority)
                    .into_iter()
                    .flatten()
                    .collect();
            }
        }
        order
    }
}

impl V3TargetCandidate {
    pub fn active_key_identity(&self) -> V3ActiveKeyIdentity {
        V3ActiveKeyIdentity {
            provider_id: self.provider_id.clone(),
            interface_id: self.interface_id.clone(),
            model_id: self.model_id.clone(),
            auth_alias: self.auth_alias.clone(),
        }
    }

    pub fn supports_vision(&self) -> bool {
        self.model_capabilities
            .iter()
            .any(|value| value == "vision")
    }
}

fn selected_route_required_capabilities(
    group: &V3RouteGroupManifest,
    route: &V3Router07OpaqueTargetHitOnce,
) -> Vec<String> {
    let mut capabilities = BTreeSet::new();
    for capability in &route.request_capabilities {
        capabilities.insert(capability.clone());
    }
    for entry in &route.target_plan {
        if entry.pool_id == "default" {
            continue;
        }
        let Some(pool) = group.pools.get(&entry.pool_id) else {
            continue;
        };
        let Some(rule) = &pool.match_rule else {
            continue;
        };
        for capability in &rule.required_capabilities {
            capabilities.insert(capability.clone());
        }
    }
    capabilities.into_iter().collect()
}

fn normalized_model_visible_ids(
    model_id: &str,
    aliases: &[String],
    wire_name: Option<&str>,
) -> Vec<String> {
    let mut ids = Vec::new();
    push_unique_visible_model_id(&mut ids, model_id);
    // Aliases are client-visible names of the same provider model. Record
    // them, but never let them filter the selected route pool.
    for alias in aliases {
        push_unique_visible_model_id(&mut ids, alias);
    }
    // wire_name is the upstream wire model identity: a client requesting the
    // wire name must be able to match this provider's model even when its
    // local model id differs (e.g. distinct web_search execution mode
    // profiles sharing the same upstream model).
    if let Some(wire_name) = wire_name {
        push_unique_visible_model_id(&mut ids, wire_name);
    }
    ids
}

fn push_unique_visible_model_id(ids: &mut Vec<String>, value: &str) {
    let value = value.trim();
    if value.is_empty() || ids.iter().any(|existing| existing == value) {
        return;
    }
    ids.push(value.to_string());
}

fn merge_candidate_route_provenance(
    existing: &mut V3TargetCandidate,
    duplicate: &V3TargetCandidate,
) {
    for occurrence in &duplicate.occurrences {
        if !existing.occurrences.contains(occurrence) {
            existing.occurrences.push(occurrence.clone());
        }
    }
    for pool_id in &duplicate.pool_ids {
        if !existing.pool_ids.iter().any(|existing| existing == pool_id) {
            existing.pool_ids.push(pool_id.clone());
        }
    }
    for capability in &duplicate.required_capabilities {
        if !existing
            .required_capabilities
            .iter()
            .any(|existing| existing == capability)
        {
            existing.required_capabilities.push(capability.clone());
        }
    }
    for visible_id in &duplicate.visible_model_ids {
        if !existing
            .visible_model_ids
            .iter()
            .any(|existing| existing == visible_id)
        {
            existing.visible_model_ids.push(visible_id.clone());
        }
    }
    existing.default_pool_member |= duplicate.default_pool_member;
}

fn legacy_selection_sample(expanded: &V3Target09CandidateSetExpanded) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for value in [
        expanded.route.server_id.as_str(),
        expanded.route.routing_group_id.as_str(),
        expanded.route.pool_id.as_str(),
    ] {
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    }
    hash
}

fn context_window_exceeded_reason(
    request_input_tokens: u64,
    candidate: &V3TargetCandidate,
) -> Option<String> {
    let max_context_tokens = candidate.max_context_tokens?;
    let scaled_input_tokens = (u128::from(request_input_tokens)
        * u128::from(candidate.context_token_estimate_scale_bps))
    .div_ceil(10_000)
    .min(u128::from(u64::MAX)) as u64;
    (scaled_input_tokens > max_context_tokens).then(|| {
        format!(
            "{}:{}:{}:context_window_exceeded(input_tokens={},max_context_tokens={})",
            candidate.provider_id,
            candidate.auth_alias,
            candidate.model_id,
            scaled_input_tokens,
            max_context_tokens
        )
    })
}

fn context_window_near_limit_reason(
    request_input_tokens: u64,
    candidate: &V3TargetCandidate,
) -> Option<String> {
    let max_context_tokens = candidate.max_context_tokens?;
    let scaled_input_tokens = scaled_context_input_tokens(candidate, request_input_tokens);
    (u128::from(scaled_input_tokens) * 100 >= u128::from(max_context_tokens) * 90).then(|| {
        format!(
            "{}:{}:{}:context_window_near_limit(input_tokens={},max_context_tokens={})",
            candidate.provider_id,
            candidate.auth_alias,
            candidate.model_id,
            scaled_input_tokens,
            max_context_tokens
        )
    })
}

fn scaled_context_input_tokens(candidate: &V3TargetCandidate, request_input_tokens: u64) -> u64 {
    (u128::from(request_input_tokens) * u128::from(candidate.context_token_estimate_scale_bps))
        .div_ceil(10_000)
        .min(u128::from(u64::MAX)) as u64
}

fn format_candidate_availability_unavailable(
    candidate: &V3TargetCandidate,
    projection: &routecodex_v3_provider_responses::V3ProviderAvailabilityProjection,
) -> String {
    let key = format!(
        "{}:{}:{}:{}",
        candidate.provider_id, candidate.interface_id, candidate.auth_alias, candidate.model_id
    );
    if projection.blocked_scopes.is_empty() {
        return key;
    }
    format!(
        "{}:availability({})",
        key,
        projection.blocked_scopes.join("|")
    )
}

fn format_candidate_scheduling_unavailable(
    candidate: &V3TargetCandidate,
    projection: &routecodex_v3_provider_responses::V3ProviderSchedulingProjection,
) -> String {
    let key = format!(
        "{}:{}:{}:{}",
        candidate.provider_id, candidate.interface_id, candidate.auth_alias, candidate.model_id
    );
    if projection.blocked_scopes.is_empty() {
        return format!("{key}:health_cooldown");
    }
    format!(
        "{}:availability({})",
        key,
        projection.blocked_scopes.join("|")
    )
}
