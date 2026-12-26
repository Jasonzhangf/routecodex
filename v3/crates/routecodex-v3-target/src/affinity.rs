//! Route-level session/conversation cache affinity control.
//!
//! Control-plane only: never reads or mutates business payloads, never promotes
//! a lower-priority tier, and never overrides provider health or active-key
//! hold rules. Callers supply already-eligible identities from the single
//! highest available bucket.
use crate::V3ActiveKeyIdentity;
use routecodex_v3_config::table_fsm::decide_one as decide;
use std::collections::{BTreeMap, BTreeSet};

pub const DEFAULT_ROUTE_AFFINITY_TTL_MS: u64 = 30 * 60 * 1_000;
pub const DEFAULT_ROUTE_AFFINITY_MAX_ENTRIES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3RouteAffinityMode {
    Off,
    Pool,
    #[default]
    SessionCrossPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RouteAffinityConfig {
    pub mode: V3RouteAffinityMode,
    pub ttl_ms: u64,
    pub max_entries: usize,
}

impl Default for V3RouteAffinityConfig {
    fn default() -> Self {
        Self {
            mode: V3RouteAffinityMode::SessionCrossPool,
            ttl_ms: DEFAULT_ROUTE_AFFINITY_TTL_MS,
            max_entries: DEFAULT_ROUTE_AFFINITY_MAX_ENTRIES,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RouteAffinityDecision {
    PoolHit,
    CrossPoolHit,
    HrwAssigned,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PoolAffinityKey {
    listener_id: String,
    routing_group_id: String,
    pool_id: String,
    session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SessionAffinityKey {
    listener_id: String,
    routing_group_id: String,
    session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AffinityEntry {
    identity: V3ActiveKeyIdentity,
    last_success_ms: u64,
    used_tick: u64,
}

#[derive(Clone, Copy)]
enum BindingSource {
    Session,
    Pool,
    None,
}

// A live session binding outranks an older per-pool binding. When both
// describe the same identity, refresh both LRU entries as a pool hit.
type AffinityRule = (bool, (bool, bool), V3RouteAffinityDecision, BindingSource);
// @table:decisions object=RouteAffinity module=virtual-router-target
const AFFINITY_RULES: &[AffinityRule] = &[
    (
        true,
        (true, true),
        V3RouteAffinityDecision::PoolHit,
        BindingSource::Session,
    ),
    (
        true,
        (true, false),
        V3RouteAffinityDecision::CrossPoolHit,
        BindingSource::Session,
    ),
    (
        true,
        (false, false),
        V3RouteAffinityDecision::CrossPoolHit,
        BindingSource::Session,
    ),
    (
        false,
        (true, false),
        V3RouteAffinityDecision::PoolHit,
        BindingSource::Pool,
    ),
    (
        false,
        (false, false),
        V3RouteAffinityDecision::HrwAssigned,
        BindingSource::None,
    ),
];

pub(super) struct AffinityPlan {
    session_key: SessionAffinityKey,
    pool_key: PoolAffinityKey,
    expired_session: bool,
    expired_pool: bool,
    source: BindingSource,
    pub(super) selected: Option<(V3ActiveKeyIdentity, V3RouteAffinityDecision)>,
}

#[derive(Debug, Clone)]
pub(crate) struct V3RouteAffinityStore {
    config: V3RouteAffinityConfig,
    tick: u64,
    pool_bindings: BTreeMap<PoolAffinityKey, AffinityEntry>,
    session_last_success: BTreeMap<SessionAffinityKey, AffinityEntry>,
}

impl V3RouteAffinityStore {
    pub(crate) fn new(config: V3RouteAffinityConfig) -> Self {
        Self {
            config,
            tick: 0,
            pool_bindings: BTreeMap::new(),
            session_last_success: BTreeMap::new(),
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.config.mode != V3RouteAffinityMode::Off
    }

    pub(super) fn plan_preferred(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        now_ms: u64,
    ) -> Option<AffinityPlan> {
        self.plan_preferred_with_rules(
            listener_id,
            routing_group_id,
            pool_id,
            session_id,
            eligible,
            now_ms,
            AFFINITY_RULES,
        )
        .expect("a binding snapshot has exactly one affinity plan")
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_preferred_with_rules(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        now_ms: u64,
        rules: &[AffinityRule],
    ) -> Result<Option<AffinityPlan>, routecodex_v3_config::table_fsm::DecisionError> {
        if self.config.mode == V3RouteAffinityMode::Off || session_id.trim().is_empty() {
            return Ok(None);
        }
        let ttl_ms = self.config.ttl_ms;

        let pool_key = PoolAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            pool_id: pool_id.to_owned(),
            session_id: session_id.to_owned(),
        };

        let session_key = SessionAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            session_id: session_id.to_owned(),
        };
        let session = self
            .session_last_success
            .get(&session_key)
            .filter(|_| self.config.mode == V3RouteAffinityMode::SessionCrossPool);
        let pool = self.pool_bindings.get(&pool_key);
        let expired = |entry: &AffinityEntry| is_expired(entry.last_success_ms, now_ms, ttl_ms);
        let live = |entry: &&AffinityEntry| !expired(entry) && eligible.contains(&entry.identity);
        let session_hit = session.filter(live);
        let pool_hit = pool.filter(live);
        let same = session_hit
            .zip(pool_hit)
            .is_some_and(|(a, b)| a.identity == b.identity);
        let (source, decision) = decide(
            rules,
            |(s, (p, identical), ..)| {
                (*s, *p, *identical) == (session_hit.is_some(), pool_hit.is_some(), same)
            },
            |(_, _, decision, source)| (*source, *decision),
        )?;
        let selected = match source {
            BindingSource::Session => session_hit,
            BindingSource::Pool => pool_hit,
            BindingSource::None => None,
        }
        .map(|entry| (entry.identity.clone(), decision));
        Ok(Some(AffinityPlan {
            session_key,
            pool_key,
            expired_session: session.is_some_and(expired),
            expired_pool: pool.is_some_and(expired),
            source,
            selected,
        }))
    }

    pub(super) fn apply_preferred(&mut self, plan: &AffinityPlan) {
        self.tick = self.tick.wrapping_add(1);
        if plan.expired_session {
            self.session_last_success.remove(&plan.session_key);
        } else if matches!(plan.source, BindingSource::Session) {
            self.session_last_success
                .get_mut(&plan.session_key)
                .unwrap()
                .used_tick = self.tick;
        }
        if plan.expired_pool {
            self.pool_bindings.remove(&plan.pool_key);
        } else if matches!(plan.selected, Some((_, V3RouteAffinityDecision::PoolHit))) {
            self.pool_bindings
                .get_mut(&plan.pool_key)
                .unwrap()
                .used_tick = self.tick;
        }
    }

    #[cfg(test)]
    fn choose_preferred(
        &mut self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        now_ms: u64,
    ) -> Option<(V3ActiveKeyIdentity, V3RouteAffinityDecision)> {
        let plan = self.plan_preferred(
            listener_id,
            routing_group_id,
            pool_id,
            session_id,
            eligible,
            now_ms,
        )?;
        self.apply_preferred(&plan);
        plan.selected
    }

    /// Record a binding only after accepted business success.
    pub(crate) fn record_success(
        &mut self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        identity: &V3ActiveKeyIdentity,
        now_ms: u64,
    ) {
        if self.config.mode == V3RouteAffinityMode::Off || session_id.trim().is_empty() {
            return;
        }
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let entry = AffinityEntry {
            identity: identity.clone(),
            last_success_ms: now_ms,
            used_tick: tick,
        };
        let pool_key = PoolAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            pool_id: pool_id.to_owned(),
            session_id: session_id.to_owned(),
        };
        self.pool_bindings.insert(pool_key, entry.clone());
        evict_if_over_capacity(&mut self.pool_bindings, self.config.max_entries);

        if self.config.mode == V3RouteAffinityMode::SessionCrossPool {
            let session_key = SessionAffinityKey {
                listener_id: listener_id.to_owned(),
                routing_group_id: routing_group_id.to_owned(),
                session_id: session_id.to_owned(),
            };
            self.session_last_success.insert(session_key, entry);
            evict_if_over_capacity(&mut self.session_last_success, self.config.max_entries);
        }
    }

    pub(crate) fn bound_session_counts(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        eligible: &BTreeSet<V3ActiveKeyIdentity>,
        now_ms: u64,
    ) -> BTreeMap<V3ActiveKeyIdentity, usize> {
        let mut counts = BTreeMap::new();
        if self.config.mode == V3RouteAffinityMode::Off {
            return counts;
        }
        let ttl_ms = self.config.ttl_ms;
        let mut counted_sessions: BTreeSet<&str> = BTreeSet::new();
        for (key, entry) in &self.pool_bindings {
            if key.listener_id == listener_id
                && key.routing_group_id == routing_group_id
                && key.pool_id == pool_id
                && !is_expired(entry.last_success_ms, now_ms, ttl_ms)
                && eligible.contains(&entry.identity)
            {
                *counts.entry(entry.identity.clone()).or_insert(0) += 1;
                counted_sessions.insert(key.session_id.as_str());
            }
        }
        if self.config.mode == V3RouteAffinityMode::SessionCrossPool {
            for (key, entry) in &self.session_last_success {
                if key.listener_id == listener_id
                    && key.routing_group_id == routing_group_id
                    && !counted_sessions.contains(key.session_id.as_str())
                    && !is_expired(entry.last_success_ms, now_ms, ttl_ms)
                    && eligible.contains(&entry.identity)
                {
                    *counts.entry(entry.identity.clone()).or_insert(0) += 1;
                }
            }
        }
        counts
    }

    pub(crate) fn bind_if_absent(
        &mut self,
        listener_id: &str,
        routing_group_id: &str,
        pool_id: &str,
        session_id: &str,
        identity: &V3ActiveKeyIdentity,
        now_ms: u64,
    ) {
        if self.config.mode == V3RouteAffinityMode::Off || session_id.trim().is_empty() {
            return;
        }
        let ttl_ms = self.config.ttl_ms;
        let pool_key = PoolAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            pool_id: pool_id.to_owned(),
            session_id: session_id.to_owned(),
        };
        let need_pool = self
            .pool_bindings
            .get(&pool_key)
            .is_none_or(|entry| is_expired(entry.last_success_ms, now_ms, ttl_ms));
        if need_pool {
            self.tick = self.tick.wrapping_add(1);
            let entry = AffinityEntry {
                identity: identity.clone(),
                last_success_ms: now_ms,
                used_tick: self.tick,
            };
            self.pool_bindings.insert(pool_key, entry);
            evict_if_over_capacity(&mut self.pool_bindings, self.config.max_entries);
        }
        if self.config.mode == V3RouteAffinityMode::SessionCrossPool {
            let session_key = SessionAffinityKey {
                listener_id: listener_id.to_owned(),
                routing_group_id: routing_group_id.to_owned(),
                session_id: session_id.to_owned(),
            };
            let need_session = self
                .session_last_success
                .get(&session_key)
                .is_none_or(|entry| is_expired(entry.last_success_ms, now_ms, ttl_ms));
            if need_session {
                self.tick = self.tick.wrapping_add(1);
                let entry = AffinityEntry {
                    identity: identity.clone(),
                    last_success_ms: now_ms,
                    used_tick: self.tick,
                };
                self.session_last_success.insert(session_key, entry);
                evict_if_over_capacity(&mut self.session_last_success, self.config.max_entries);
            }
        }
    }

    pub(super) fn lookup_live_session_binding(
        &self,
        listener_id: &str,
        routing_group_id: &str,
        session_id: &str,
        now_ms: u64,
    ) -> Option<V3ActiveKeyIdentity> {
        if self.config.mode != V3RouteAffinityMode::SessionCrossPool || session_id.trim().is_empty()
        {
            return None;
        }
        let session_key = SessionAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            session_id: session_id.to_owned(),
        };
        let entry = self.session_last_success.get(&session_key)?;
        (!is_expired(entry.last_success_ms, now_ms, self.config.ttl_ms))
            .then(|| entry.identity.clone())
    }

    pub(super) fn refresh_session_binding_tick(
        &mut self,
        listener_id: &str,
        routing_group_id: &str,
        session_id: &str,
        now_ms: u64,
    ) {
        if self.config.mode != V3RouteAffinityMode::SessionCrossPool || session_id.trim().is_empty()
        {
            return;
        }
        let session_key = SessionAffinityKey {
            listener_id: listener_id.to_owned(),
            routing_group_id: routing_group_id.to_owned(),
            session_id: session_id.to_owned(),
        };
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        if let Some(entry) = self.session_last_success.get_mut(&session_key) {
            if !is_expired(entry.last_success_ms, now_ms, self.config.ttl_ms) {
                entry.used_tick = tick;
            }
        }
    }

    pub(crate) fn invalidate_provider_alias(&mut self, provider_id: &str, auth_alias: &str) {
        self.pool_bindings.retain(|_, entry| {
            !(entry.identity.provider_id == provider_id && entry.identity.auth_alias == auth_alias)
        });
        self.session_last_success.retain(|_, entry| {
            !(entry.identity.provider_id == provider_id && entry.identity.auth_alias == auth_alias)
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3StickyOverrideAction {
    KeepBound,
    WaitForBoundSlot,
    NormalTierSelect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3StickyOverrideFacts {
    pub policy: routecodex_v3_config::V3ServerStickyPolicy,
    pub has_live_bound: bool,
    pub bound_cache_stable: bool,
    pub is_long_context: bool,
    pub bound_eligible: bool,
    pub bound_saturated_waitable: bool,
}

type StickyOverrideRule = (
    routecodex_v3_config::V3ServerStickyPolicy,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3StickyOverrideAction,
);

// @table:decisions object=StickyOverrideAction module=virtual-router-target
const STICKY_OVERRIDE_RULES: &[StickyOverrideRule] = &[
    // cache_lock: pin live cache-stable target regardless of context length.
    (
        routecodex_v3_config::V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        Some(true),
        None,
        V3StickyOverrideAction::KeepBound,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        Some(false),
        Some(true),
        V3StickyOverrideAction::WaitForBoundSlot,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::CacheLock,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
    // quota_sticky: keep live cache-stable target on long context; short context / compaction / unstable fail back normally.
    (
        routecodex_v3_config::V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        Some(true),
        None,
        V3StickyOverrideAction::KeepBound,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        Some(false),
        Some(true),
        V3StickyOverrideAction::WaitForBoundSlot,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::QuotaSticky,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
    // local_fifo: rely on normal tier priority + local FIFO queue.
    (
        routecodex_v3_config::V3ServerStickyPolicy::LocalFifo,
        None,
        None,
        None,
        None,
        None,
        V3StickyOverrideAction::NormalTierSelect,
    ),
];

fn opt_bool_matches(rule: Option<bool>, actual: bool) -> bool {
    rule.is_none_or(|expected| expected == actual)
}

pub fn resolve_sticky_override_action(facts: &V3StickyOverrideFacts) -> V3StickyOverrideAction {
    routecodex_v3_config::table_fsm::ordered(STICKY_OVERRIDE_RULES, |row| {
        row.0 == facts.policy
            && opt_bool_matches(row.1, facts.has_live_bound)
            && opt_bool_matches(row.2, facts.bound_cache_stable)
            && opt_bool_matches(row.3, facts.is_long_context)
            && opt_bool_matches(row.4, facts.bound_eligible)
            && opt_bool_matches(row.5, facts.bound_saturated_waitable)
    })
    .map(|row| row.6)
    .expect("sticky override table covers every policy and state")
}

type AccountRotationSoftDrainRule = (
    routecodex_v3_config::V3ServerStickyPolicy,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    bool,
);

// @table:decisions object=AccountRotationSoftDrain module=virtual-router-target
const ACCOUNT_ROTATION_SOFT_DRAIN_RULES: &[AccountRotationSoftDrainRule] = &[
    (
        routecodex_v3_config::V3ServerStickyPolicy::CacheLock,
        Some(true),
        Some(true),
        None,
        true,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::QuotaSticky,
        Some(true),
        Some(true),
        Some(true),
        true,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::CacheLock,
        None,
        None,
        None,
        false,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::QuotaSticky,
        None,
        None,
        None,
        false,
    ),
    (
        routecodex_v3_config::V3ServerStickyPolicy::LocalFifo,
        None,
        None,
        None,
        false,
    ),
];

pub fn allow_account_rotation_soft_drain(
    policy: routecodex_v3_config::V3ServerStickyPolicy,
    is_long_context: bool,
    cache_stable: bool,
    matches_live_bound: bool,
) -> bool {
    routecodex_v3_config::table_fsm::ordered(ACCOUNT_ROTATION_SOFT_DRAIN_RULES, |row| {
        row.0 == policy
            && opt_bool_matches(row.1, matches_live_bound)
            && opt_bool_matches(row.2, cache_stable)
            && opt_bool_matches(row.3, is_long_context)
    })
    .map(|row| row.4)
    .expect("account rotation soft drain table covers every policy and state")
}

pub(crate) fn choose_least_loaded_hrw(
    session_id: &str,
    candidates: &[(V3ActiveKeyIdentity, u64, usize)],
) -> usize {
    debug_assert!(!candidates.is_empty());
    let min_load = candidates
        .iter()
        .map(|(_, _, load)| *load)
        .min()
        .unwrap_or(0);
    let mut tied_indices = Vec::new();
    let mut tied_weighted = Vec::new();
    for (index, (identity, weight_milli, load)) in candidates.iter().enumerate() {
        if *load == min_load {
            tied_indices.push(index);
            tied_weighted.push((identity.clone(), *weight_milli));
        }
    }
    let chosen_in_tied = choose_hrw_weighted(session_id, &tied_weighted);
    tied_indices[chosen_in_tied]
}

/// Weighted Rendezvous Hashing (HRW) over `(session_id, complete_identity)`.
///
/// Properties:
/// - Order-invariant: immune to key/target slice rotation.
/// - Cold-start deterministic: identical sessions land on the same candidate
///   even after restart or before the first response commits.
/// - Proportional to `effective_weight_milli`: P(i wins) = w_i / sum(w).
/// - Minimal disruption: when one candidate enters cooldown, only sessions
///   assigned to that candidate migrate.
pub(crate) fn choose_hrw_weighted(
    session_id: &str,
    candidates: &[(V3ActiveKeyIdentity, u64)],
) -> usize {
    debug_assert!(!candidates.is_empty());
    let mut best_index = 0usize;
    let mut best_score = f64::NEG_INFINITY;
    for (index, (identity, weight_milli)) in candidates.iter().enumerate() {
        let weight = (*weight_milli).max(1) as f64;
        let hash = hrw_hash(session_id, identity);
        // Map 53 bits uniformly into (0, 1) so -ln(u) is strictly positive and finite.
        let uniform = (((hash >> 11) as f64) + 0.5) / ((1u64 << 53) as f64);
        let score = weight / (-uniform.ln());
        let wins = if score > best_score {
            true
        } else if (score - best_score).abs() == 0.0 {
            identity < &candidates[best_index].0
        } else {
            false
        };
        if wins {
            best_score = score;
            best_index = index;
        }
    }
    best_index
}

fn is_expired(last_success_ms: u64, now_ms: u64, ttl_ms: u64) -> bool {
    ttl_ms > 0 && now_ms.saturating_sub(last_success_ms) > ttl_ms
}

fn evict_if_over_capacity<K: Ord + Clone>(
    map: &mut BTreeMap<K, AffinityEntry>,
    max_entries: usize,
) {
    let limit = max_entries.max(1);
    while map.len() > limit {
        if let Some(oldest) = map
            .iter()
            .min_by_key(|(_, entry)| entry.used_tick)
            .map(|(key, _)| key.clone())
        {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

fn hrw_hash(session_id: &str, identity: &V3ActiveKeyIdentity) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in [
        session_id,
        identity.provider_id.as_str(),
        identity.interface_id.as_str(),
        identity.auth_alias.as_str(),
        identity.model_id.as_str(),
    ] {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    // SplitMix64 finalizer for uniform avalanche across similar session IDs.
    hash ^= hash >> 30;
    hash = hash.wrapping_mul(0xbf58476d1ce4e5b9);
    hash ^= hash >> 27;
    hash = hash.wrapping_mul(0x94d049bb133111eb);
    hash ^ (hash >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(provider: &str, key: &str, model: &str) -> V3ActiveKeyIdentity {
        V3ActiveKeyIdentity {
            provider_id: provider.to_string(),
            interface_id: "default".to_string(),
            model_id: model.to_string(),
            auth_alias: key.to_string(),
        }
    }

    #[test]
    fn pool_hit_and_cross_pool_carry_over_preserve_exact_provider_key_model() {
        let mut store = V3RouteAffinityStore::new(V3RouteAffinityConfig::default());
        let a_k1 = id("xingchiapi", "k1", "gpt-6.1-sol");
        let a_k2 = id("xingchiapi", "k2", "gpt-6.1-sol");
        let b_k1 = id("goaichat", "k1", "qwen4-max-preview");
        let c_k1 = id("inxk", "k1", "deepseek-v4.1-flash");

        store.record_success("s1", "g1", "thinking", "sess-1::conv-1", &a_k2, 1_000);

        let thinking_tier = BTreeSet::from([a_k1.clone(), a_k2.clone(), b_k1.clone()]);
        assert_eq!(
            store.choose_preferred(
                "s1",
                "g1",
                "thinking",
                "sess-1::conv-1",
                &thinking_tier,
                2_000
            ),
            Some((a_k2.clone(), V3RouteAffinityDecision::PoolHit))
        );

        // Next turn classifies into `tools` pool where `xingchiapi/k2/gpt-6.1-sol` is also in Tier 1.
        let tools_tier = BTreeSet::from([a_k1.clone(), a_k2.clone(), c_k1.clone()]);
        assert_eq!(
            store.choose_preferred("s1", "g1", "tools", "sess-1::conv-1", &tools_tier, 3_000),
            Some((a_k2.clone(), V3RouteAffinityDecision::CrossPoolHit))
        );
    }

    #[test]
    fn cross_pool_latest_session_success_overrides_stale_pool_binding_to_prevent_ping_pong() {
        let mut store = V3RouteAffinityStore::new(V3RouteAffinityConfig::default());
        let xingchi = id("xingchiapi", "xingchi38", "gpt-6.1-sol");
        let devsail = id("devsail", "key1", "deepseek-v4.1-flash-1017");
        let shared_tier = BTreeSet::from([xingchi.clone(), devsail.clone()]);

        // Turn 1: tools lands on xingchiapi.
        store.record_success("s1", "g1", "tools", "sess-pingpong", &xingchi, 1_000);
        // Turn 2: thinking fails over to devsail.
        store.record_success("s1", "g1", "thinking", "sess-pingpong", &devsail, 2_000);
        // Turn 3: next tools request MUST stick to devsail (session latest), not ping-pong back to stale xingchiapi.
        assert_eq!(
            store.choose_preferred("s1", "g1", "tools", "sess-pingpong", &shared_tier, 3_000),
            Some((devsail.clone(), V3RouteAffinityDecision::CrossPoolHit))
        );
        // If devsail is unavailable in tools, fall back to the still-eligible tools binding (xingchiapi).
        let without_devsail = BTreeSet::from([xingchi.clone()]);
        assert_eq!(
            store.choose_preferred(
                "s1",
                "g1",
                "tools",
                "sess-pingpong",
                &without_devsail,
                4_000
            ),
            Some((xingchi, V3RouteAffinityDecision::PoolHit))
        );
    }

    #[test]
    fn ttl_expiry_clears_stale_affinity_binding() {
        let mut store = V3RouteAffinityStore::new(V3RouteAffinityConfig {
            mode: V3RouteAffinityMode::SessionCrossPool,
            ttl_ms: 5_000,
            max_entries: 16,
        });
        let a = id("a", "k1", "m1");
        let eligible = BTreeSet::from([a.clone()]);
        store.record_success("s1", "g1", "default", "conv-ttl", &a, 10_000);
        assert!(store
            .choose_preferred("s1", "g1", "default", "conv-ttl", &eligible, 15_000)
            .is_some());
        assert_eq!(
            store.choose_preferred("s1", "g1", "default", "conv-ttl", &eligible, 15_001),
            None
        );
    }

    #[test]
    fn hrw_weighted_is_order_invariant_and_deterministic() {
        let a = id("a", "k1", "m1");
        let b = id("a", "k2", "m1");
        let c = id("b", "k1", "m2");
        let forward = vec![(a.clone(), 100), (b.clone(), 100), (c.clone(), 200)];
        let rotated = vec![(c.clone(), 200), (a.clone(), 100), (b.clone(), 100)];
        for i in 0..32 {
            let sid = format!("codex-conv-{i}");
            let i1 = choose_hrw_weighted(&sid, &forward);
            let i2 = choose_hrw_weighted(&sid, &rotated);
            assert_eq!(forward[i1].0, rotated[i2].0);
        }
    }

    #[test]
    fn affinity_rules_mutation_changes_behavior_and_conflict_rejects_without_write() {
        let mut store = V3RouteAffinityStore::new(V3RouteAffinityConfig::default());
        let xingchi = id("xingchiapi", "k1", "m1");
        let devsail = id("devsail", "k1", "m1");
        let eligible = BTreeSet::from([xingchi.clone(), devsail.clone()]);

        // Populate a pool binding in `tools` -> xingchi, then a newer session binding in
        // `thinking` -> devsail, creating the (session_hit=true, pool_hit=true, same=false) case.
        store.record_success("s1", "g1", "tools", "sess-tbl", &xingchi, 1_000);
        store.record_success("s1", "g1", "thinking", "sess-tbl", &devsail, 2_000);
        let baseline_tick = store.tick;
        let baseline_sessions = store.session_last_success.clone();
        let baseline_pools = store.pool_bindings.clone();

        // 1. Mutating the matching AFFINITY_RULES row flips behavior without code changes.
        let mut mutated = AFFINITY_RULES.to_vec();
        let row = mutated
            .iter_mut()
            .find(|(s, (p, same), ..)| (*s, *p, *same) == (true, true, false))
            .expect("(true, true, false) rule");
        *row = (
            true,
            (true, false),
            V3RouteAffinityDecision::PoolHit,
            BindingSource::Pool,
        );
        let plan = store
            .plan_preferred_with_rules("s1", "g1", "tools", "sess-tbl", &eligible, 3_000, &mutated)
            .expect("mutated table succeeds")
            .expect("plan present");
        assert_eq!(
            plan.selected,
            Some((xingchi.clone(), V3RouteAffinityDecision::PoolHit))
        );

        // 2. Conflicting duplicate row is rejected by Table Engine and performs ZERO state write.
        let mut conflicting = AFFINITY_RULES.to_vec();
        conflicting.push((
            true,
            (true, false),
            V3RouteAffinityDecision::PoolHit,
            BindingSource::Pool,
        ));
        let err = store.plan_preferred_with_rules(
            "s1",
            "g1",
            "tools",
            "sess-tbl",
            &eligible,
            3_000,
            &conflicting,
        );
        assert!(matches!(
            err,
            Err(routecodex_v3_config::table_fsm::DecisionError::Ambiguous)
        ));
        assert_eq!(store.tick, baseline_tick);
        assert_eq!(store.session_last_success, baseline_sessions);
        assert_eq!(store.pool_bindings, baseline_pools);
    }
}
