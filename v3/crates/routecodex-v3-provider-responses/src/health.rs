mod cooldown_fsm;
mod manual;
mod persistence;
mod probe_schedule;
mod rate_limit;

pub use cooldown_fsm::{
    apply_cooldown_transition, derive_probe_cooldown_state, enabled_cooldown_operations,
    evaluate_cooldown_transition, V3CooldownEnabledOp, V3CooldownEntryKind,
    V3CooldownLifecycleState, V3CooldownOp, V3CooldownOpContext, V3CooldownTransitionPlan,
};
pub use manual::V3_COOLDOWN_MANUAL_MAX_MS;

use crate::global_cooldown::{V3ProviderCooldownFailureClass, V3ProviderRateLimitEpisode};
use crate::key_health::{
    V3ProviderHealthProbePermit, V3ProviderKeyHealthProjection, V3ProviderProbePurpose,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
use crate::probe_backoff::{
    long_probe_backoff_ms, probe_backoff_ms, provider_failure_cooldown_ms, MAX_PROBE_INTERVAL_MS,
};
use crate::provider_cooldown_probe::{
    provider_cooldown_probe_key_for_interface, resolve_provider_cooldown_probe_key_for_interface,
    V3ProviderCooldownProbeKey, V3ProviderCooldownProbeState,
    V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
};
use crate::provider_identity::{V3ProviderIdentityRef, V3ProviderKeyRef};
use persistence::{
    listener_scoped_state_suffix, persist_cooldown_state,
    provider_cooldown_state_path_for_listener, provider_cooldown_state_path_for_manifest,
    start_provider_health_persistence, V3ProviderHealthPersistenceWriter,
};
use routecodex_v3_config::{V3Config05ManifestPublished, V3ProviderDispositionStepManifest};
use routecodex_v3_error::{
    V3ProviderErrorFingerprint, V3ProviderFailureAction, V3ProviderFailureSessionScope,
    V3ProviderHealthScope, V3ProviderRecoveryKind, V3_PROVIDER_HEALTH_COOLDOWN_MS,
    V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderAvailabilityProjection {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
    pub available: bool,
    pub blocked_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderQuotaState {
    pub scope_label: String,
    pub remaining: u64,
    pub reset_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderConcurrencyState {
    pub provider_id: String,
    pub in_flight: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum V3ProviderFailureCooldownScope {
    Session,
    ProviderKeyModel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailurePolicy {
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    pub probe_interval_ms: u64,
    pub max_probe_interval_ms: Option<u64>,
    pub long_probe_backoff: bool,
    pub until_restart: bool,
    /// Advisory probe policy: probe outcome updates only the probe cadence and
    /// never blocks the identity. See `V3ProviderHealthAuthoringConfig`.
    pub advisory_probe: bool,
    pub cooldown_scope: V3ProviderFailureCooldownScope,
}

impl Default for V3ProviderFailurePolicy {
    fn default() -> Self {
        Self {
            failure_threshold: V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD,
            cooldown_ms: 5_000,
            probe_interval_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
            max_probe_interval_ms: None,
            long_probe_backoff: false,
            until_restart: false,
            advisory_probe: false,
            cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
        }
    }
}

pub const V3_PROVIDER_TRANSIENT_BYPASS_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailureRecord {
    pub scope_label: String,
    pub provider_key: String,
    pub state: String,
    pub failure_count: u32,
    pub cooldown_until_ms: Option<u64>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderGlobalSubscriptionPolicy {
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
    pub probe_interval_ms: u64,
}

impl Default for V3ProviderGlobalSubscriptionPolicy {
    fn default() -> Self {
        Self {
            failure_threshold: V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD,
            cooldown_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
            probe_interval_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderGlobalSubscriptionDecision {
    ProviderBlocked { blocked_until_ms: u64 },
    SessionFailure { count: u32 },
}

pub trait V3ProviderAvailabilityReader {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let _ = interface_id;
        self.availability(provider_id, auth_alias, model_id, now_ms)
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection;
}

#[derive(Debug, Clone, Default)]
pub struct V3ProviderAllAvailable;

impl V3ProviderAvailabilityReader for V3ProviderAllAvailable {
    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        V3ProviderAvailabilityProjection {
            provider_id: provider_id.to_string(),
            interface_id: "default".to_string(),
            auth_alias: auth_alias.map(ToOwned::to_owned),
            model_id: model_id.map(ToOwned::to_owned),
            available: true,
            blocked_scopes: Vec::new(),
        }
    }
}

/// Typed identity of one business listener that owns provider health state.
///
/// The server passes this scope in; it never decides persistence. Provider
/// health owns the mapping from listener scope to state file so two listeners
/// can never share one mutable store or one persistence writer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderHealthListenerScope {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
    pub scope_fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct V3ProviderHealthStore {
    pub(super) state: Arc<RwLock<V3ProviderHealthState>>,
    availability_generation: Arc<tokio::sync::watch::Sender<u64>>,
}

impl Default for V3ProviderHealthStore {
    fn default() -> Self {
        Self {
            state: Arc::new(RwLock::new(V3ProviderHealthState::default())),
            availability_generation: Arc::new(tokio::sync::watch::channel(0).0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct V3ProviderAvailabilityRegistry {
    store: V3ProviderHealthStore,
}

#[derive(Debug, Clone)]
pub struct V3ProviderSessionAvailabilityReader {
    store: V3ProviderHealthStore,
    failure_session_scope: V3ProviderFailureSessionScope,
}

impl V3ProviderSessionAvailabilityReader {
    pub fn new(
        store: V3ProviderHealthStore,
        failure_session_scope: V3ProviderFailureSessionScope,
    ) -> Self {
        Self {
            store,
            failure_session_scope,
        }
    }
}

impl V3ProviderAvailabilityReader for V3ProviderSessionAvailabilityReader {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_session_for_interface(
            &self.failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_session(
            &self.failure_session_scope,
            provider_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }
}

impl V3ProviderAvailabilityRegistry {
    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self {
            store: V3ProviderHealthStore::from_manifest(manifest),
        }
    }

    pub fn from_store(store: V3ProviderHealthStore) -> Self {
        Self { store }
    }
}

impl V3ProviderAvailabilityReader for V3ProviderAvailabilityRegistry {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store
            .availability(provider_id, auth_alias, model_id, now_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderMatchedPolicyRule<'a> {
    pub policy_id: &'a str,
    pub failure_threshold: u32,
    pub cooldown_ms: u64,
}

#[derive(Debug, Default)]
pub(super) struct V3ProviderHealthState {
    last_probe_acquisition_id: u64,
    persistence: Option<V3ProviderHealthPersistenceWriter>,
    configured_disabled: BTreeSet<String>,
    health_disabled: BTreeSet<String>,
    failure_policies: BTreeMap<String, V3ProviderFailurePolicy>,
    consecutive_failures: BTreeMap<V3ProviderFailureSessionKey, V3ProviderConsecutiveFailure>,
    cooldowns: BTreeMap<V3ProviderFailureSessionKey, V3ProviderCooldown>,
    auth_key_cooldowns: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderCooldown>,
    provider_cooldown_probes: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderCooldownProbeState>,
    /// Ephemeral physical ownership of a pre-cool observation probe.
    ///
    /// This is a control resource for the single probe slot only: it creates no
    /// cooldown entry, no schedule and no health classification, and it is
    /// never persisted.
    precool_observation_probes:
        BTreeMap<V3ProviderCooldownProbeKey, crate::key_health::V3ProbeAcquisitionId>,
    adaptive_history: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderAdaptiveHistory>,
    quotas: BTreeMap<String, V3ProviderQuotaState>,
    concurrency: BTreeMap<String, V3ProviderConcurrencyState>,
}

#[derive(Debug, Clone)]
#[cfg_attr(any(test, feature = "test-health-observer"), derive(PartialEq, Eq))]
struct V3ProviderAdaptiveHistory {
    rate_limit_episode: Option<V3ProviderRateLimitEpisode>,
    attempts: u32,
    failures: u32,
    recovery_ewma_ms: Option<u64>,
    probe_failure_count: u8,
    score_milli: u32,
    failure_streak: u32,
    /// The last failure fingerprint is diagnostic evidence only. The shared
    /// failure streak is keyed by the complete provider identity.
    failure_fingerprint: Option<V3ProviderErrorFingerprint>,
    /// Separate consecutive failure streak per matched internal/declared policy
    /// id so unrelated HTTP failures cannot piggyback toward a lower threshold.
    policy_streaks: BTreeMap<String, u32>,
    success_streak: u32,
    last_success_at_ms: Option<u64>,
    score_generation: u64,
}

impl Default for V3ProviderAdaptiveHistory {
    fn default() -> Self {
        Self {
            rate_limit_episode: None,
            attempts: 0,
            failures: 0,
            recovery_ewma_ms: None,
            probe_failure_count: 0,
            score_milli: 100,
            failure_streak: 0,
            failure_fingerprint: None,
            policy_streaks: BTreeMap::new(),
            success_streak: 0,
            last_success_at_ms: None,
            score_generation: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct V3ProviderFailureSessionKey {
    server_id: String,
    routing_group: String,
    session_id: String,
    provider_id: String,
    interface_id: String,
    auth_alias: Option<String>,
    model_id: Option<String>,
    provider_runtime_identity: String,
}

#[derive(Debug, Clone)]
#[cfg_attr(any(test, feature = "test-health-observer"), derive(PartialEq, Eq))]
struct V3ProviderCooldown {
    reason: String,
    until_ms: Option<u64>,
}

#[derive(Debug, Clone)]
#[cfg_attr(any(test, feature = "test-health-observer"), derive(PartialEq, Eq))]
struct V3ProviderConsecutiveFailure {
    failure_count: u32,
    last_failure_at_ms: u64,
    reason: Option<String>,
    /// Typed identity of the counted streak. A failure with a different
    /// fingerprint starts a new consecutive-failure streak, so different
    /// recoverable errors never add up to one cooldown.
    fingerprint: Option<V3ProviderErrorFingerprint>,
}

#[derive(Debug, thiserror::Error)]
pub enum V3ProviderHealthError {
    #[error("provider probe acquisition identity exhausted")]
    ProbeAcquisitionExhausted,
    #[error("provider probe permit purpose does not match this completion path")]
    ProbePurposeMismatch,
    #[error("provider health state lock poisoned: {0}")]
    Poisoned(String),
    #[error("invalid manual cooldown request: {0}")]
    InvalidManualCooldown(String),
}

impl V3ProviderHealthError {
    /// 供无法命名本枚举的调用边界（listener / admin）区分操作员输入错误与
    /// 状态损坏：输入错误映射 400，其余映射 500。
    pub fn is_invalid_manual_cooldown(&self) -> bool {
        matches!(self, Self::InvalidManualCooldown(_))
    }
}

impl V3ProviderHealthStore {
    pub fn interrupt_http_403_streak(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
    ) -> Result<(), String> {
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        let mut state = self.state.write().map_err(|error| error.to_string())?;
        if let Some(history) = state.adaptive_history.get_mut(&key) {
            if let Some(episode) = history.rate_limit_episode.as_mut() {
                if episode.failure_streak_is_http_403 {
                    history.failure_streak = 0;
                    history.failure_fingerprint = None;
                    episode.failure_count = 0;
                    episode.failure_streak_is_http_403 = false;
                    persist_cooldown_state(state);
                }
            }
        }
        Ok(())
    }

    pub fn publish_availability_change(&self) {
        let next = self.availability_generation.borrow().wrapping_add(1);
        self.availability_generation.send_replace(next);
    }

    pub fn availability_generation(&self) -> u64 {
        *self.availability_generation.borrow()
    }

    pub async fn wait_for_availability_change(
        &self,
        observed_generation: u64,
    ) -> Result<u64, V3ProviderHealthError> {
        let mut receiver = self.availability_generation.subscribe();
        loop {
            let current = *receiver.borrow_and_update();
            if current != observed_generation {
                return Ok(current);
            }
            receiver
                .changed()
                .await
                .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        }
    }

    pub fn configured_failure_policy(
        &self,
        provider_id: &str,
    ) -> Result<V3ProviderFailurePolicy, String> {
        self.state
            .read()
            .map_err(|error| format!("provider health state poisoned: {error}"))
            .map(|state| {
                state
                    .failure_policies
                    .get(provider_id)
                    .copied()
                    .unwrap_or_default()
            })
    }

    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        let persistence_path = provider_cooldown_state_path_for_manifest(manifest);
        Self::from_manifest_internal(manifest, Some(persistence_path), None)
    }

    /// Build the store owned by one business listener.
    pub fn from_manifest_for_listener(
        manifest: &V3Config05ManifestPublished,
        listener: &V3ProviderHealthListenerScope,
    ) -> Self {
        let persistence_path = provider_cooldown_state_path_for_listener(manifest, listener);
        let multi_listener = manifest
            .servers
            .values()
            .filter(|server| server.enabled)
            .count()
            > 1;
        let prune_scope_suffix = multi_listener.then(|| listener_scoped_state_suffix(listener));
        Self::from_manifest_internal(manifest, Some(persistence_path), prune_scope_suffix)
    }

    pub fn from_manifest_without_persistence(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_internal(manifest, None, None)
    }

    pub fn from_manifest_with_persistence_path(
        manifest: &V3Config05ManifestPublished,
        persistence_path: PathBuf,
    ) -> Self {
        Self::from_manifest_internal(manifest, Some(persistence_path), None)
    }

    fn from_manifest_internal(
        manifest: &V3Config05ManifestPublished,
        persistence_path: Option<PathBuf>,
        prune_scope_suffix: Option<String>,
    ) -> Self {
        let configured_disabled = manifest
            .providers
            .values()
            .filter(|provider| !provider.enabled)
            .map(|provider| provider.id.clone())
            .collect();
        let mut health_disabled = BTreeSet::new();
        let mut failure_policies = BTreeMap::new();
        for provider in manifest.providers.values() {
            match provider.health.as_ref() {
                Some(health) if !health.enabled => {
                    health_disabled.insert(provider.id.clone());
                }
                Some(health) => {
                    failure_policies.insert(
                        provider.id.clone(),
                        V3ProviderFailurePolicy {
                            failure_threshold: health.failure_threshold.max(1),
                            cooldown_ms: health.cooldown_ms.max(1),
                            probe_interval_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
                            max_probe_interval_ms: health.probe_interval_ms,
                            long_probe_backoff: false,
                            until_restart: false,
                            advisory_probe: health.advisory_probe,
                            cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
                        },
                    );
                }
                None => {
                    failure_policies.insert(
                        provider.id.clone(),
                        default_failure_policy_from_manifest(manifest),
                    );
                }
            }
        }
        let mut state = V3ProviderHealthState {
            configured_disabled,
            health_disabled,
            failure_policies,
            ..V3ProviderHealthState::default()
        };
        if let Some((writer, persisted_entries, episodes)) =
            start_provider_health_persistence(persistence_path, prune_scope_suffix)
        {
            for (key, blocked_until_ms, next_probe_at_ms) in persisted_entries {
                if !matches!(
                    key.failure_class,
                    V3ProviderCooldownFailureClass::Semantic
                        | V3ProviderCooldownFailureClass::RateLimit
                        | V3ProviderCooldownFailureClass::ProbeLong
                        | V3ProviderCooldownFailureClass::ManualAuth
                ) {
                    continue;
                }
                if state.health_disabled.contains(&key.provider_id)
                    || state.configured_disabled.contains(&key.provider_id)
                {
                    continue;
                }
                let probe_key = provider_cooldown_probe_key_for_interface(
                    &key.provider_id,
                    &key.interface_id,
                    key.auth_alias.as_deref(),
                    key.model_id.as_deref(),
                );
                if key.failure_class == V3ProviderCooldownFailureClass::ManualAuth {
                    state.auth_key_cooldowns.insert(
                        probe_key.clone(),
                        V3ProviderCooldown {
                            reason: "manual".into(),
                            until_ms: Some(blocked_until_ms),
                        },
                    );
                } else if key.auth_alias.is_none() || key.model_id.is_none() {
                    // Retired automatic broad cooldowns cannot block exact identities.
                    continue;
                }
                state.provider_cooldown_probes.insert(
                    probe_key.clone(),
                    V3ProviderCooldownProbeState {
                        cooldown_cause: (key.failure_class
                            == V3ProviderCooldownFailureClass::RateLimit)
                            .then_some(V3ProviderCooldownFailureClass::RateLimit),
                        blocked_until_ms: Some(blocked_until_ms),
                        next_probe_at_ms: Some(next_probe_at_ms),
                        probe_interval_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
                        max_probe_interval_ms: state
                            .failure_policies
                            .get(&key.provider_id)
                            .and_then(|policy| policy.max_probe_interval_ms),
                        probe_failure_count: 0,
                        long_probe_backoff: key.failure_class
                            == V3ProviderCooldownFailureClass::ProbeLong,
                        observed_attempts: 0,
                        observed_failures: 0,
                        recovery_ewma_ms: None,
                        cooldown_started_at_ms: blocked_until_ms,
                        active_probe: None,
                        probe_model_id: probe_key.model_id.clone(),
                        rescue_probe_attempted: false,
                        advisory_probe: state
                            .failure_policies
                            .get(&key.provider_id)
                            .is_some_and(|policy| policy.advisory_probe),
                    },
                );
            }
            for (key, episode) in episodes {
                if !persistence::manifest_contains_cooldown_key(manifest, &key)
                    || state.health_disabled.contains(&key.provider_id)
                    || state.configured_disabled.contains(&key.provider_id)
                {
                    continue;
                }
                let key = provider_cooldown_probe_key_for_interface(
                    &key.provider_id,
                    &key.interface_id,
                    key.auth_alias.as_deref(),
                    key.model_id.as_deref(),
                );
                let history = state.adaptive_history.entry(key).or_default();
                history.failure_streak = episode.failure_count;
                history.rate_limit_episode = Some(episode);
            }
            state.persistence = Some(writer);
        }
        Self {
            state: Arc::new(RwLock::new(state)),
            availability_generation: Arc::new(tokio::sync::watch::channel(0).0),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_provider_failure_in_session_with_policy_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        failure_fingerprint: Option<V3ProviderErrorFingerprint>,
        now_ms: u64,
        policy_override: Option<V3ProviderFailurePolicy>,
    ) -> Result<V3ProviderFailureRecord, V3ProviderHealthError> {
        self.record_provider_failure_in_session_with_matched_policy_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            reason,
            failure_fingerprint,
            now_ms,
            None,
            policy_override,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_provider_failure_in_session_with_matched_policy_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        failure_fingerprint: Option<V3ProviderErrorFingerprint>,
        now_ms: u64,
        matched_policy_id: Option<&str>,
        policy_override: Option<V3ProviderFailurePolicy>,
    ) -> Result<V3ProviderFailureRecord, V3ProviderHealthError> {
        let provider_key = provider_key_label(provider_id, interface_id, auth_alias, model_id);
        let key = provider_failure_session_key_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let scope_label = provider_failure_session_scope_label(&key);
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if state.health_disabled.contains(provider_id) {
            return Ok(V3ProviderFailureRecord {
                scope_label,
                provider_key,
                state: "health_disabled".to_string(),
                failure_count: 0,
                cooldown_until_ms: None,
                reason: reason.map(str::to_string),
            });
        }
        let mut policy = policy_override.unwrap_or_else(|| {
            state
                .failure_policies
                .get(provider_id)
                .copied()
                .unwrap_or_default()
        });
        if let Some(configured_max_probe_interval_ms) = state
            .failure_policies
            .get(provider_id)
            .and_then(|configured| configured.max_probe_interval_ms)
        {
            policy.max_probe_interval_ms = Some(
                policy
                    .max_probe_interval_ms
                    .map_or(configured_max_probe_interval_ms, |maximum| {
                        maximum.min(configured_max_probe_interval_ms)
                    }),
            );
        }
        if policy.cooldown_scope == V3ProviderFailureCooldownScope::ProviderKeyModel {
            if let (Some(alias), Some(model)) = (auth_alias, model_id) {
                drop(state);
                let mut action = V3ProviderFailureAction::recoverable("provider_failure");
                action.failure_threshold = policy.failure_threshold;
                action.failure_fingerprint = failure_fingerprint;
                action.cooldown_ms = policy.cooldown_ms;
                action.long_probe_backoff = policy.long_probe_backoff;
                action.advisory_probe = policy.advisory_probe;
                let matched_rule =
                    matched_policy_id
                        .zip(policy_override)
                        .map(|(policy_id, override_policy)| V3ProviderMatchedPolicyRule {
                            policy_id,
                            failure_threshold: override_policy.failure_threshold,
                            cooldown_ms: override_policy.cooldown_ms,
                        });
                let (projection, active_policy_streak) = self
                    .record_provider_failure_action_impl(
                        V3ProviderKeyRef::new(provider_id, alias, model),
                        interface_id,
                        &action,
                        now_ms,
                        false,
                        matched_rule,
                    )
                    .map_err(V3ProviderHealthError::Poisoned)?
                    .ok_or_else(|| {
                        V3ProviderHealthError::Poisoned(
                            "unconditional provider failure observation was not applied".into(),
                        )
                    })?;
                let failure_count = active_policy_streak.unwrap_or(projection.failure_streak);
                return Ok(V3ProviderFailureRecord {
                    scope_label,
                    provider_key,
                    state: if projection.cooldown {
                        "cooldown"
                    } else {
                        "healthy"
                    }
                    .into(),
                    failure_count,
                    cooldown_until_ms: projection.cooldown_until_ms,
                    reason: reason.map(str::to_string),
                });
            }
        }
        if state
            .cooldowns
            .get(&key)
            .is_some_and(|cooldown| cooldown.until_ms.is_some_and(|until| until > now_ms))
        {
            let failure_count = state
                .consecutive_failures
                .get(&key)
                .map_or(0, |failure| failure.failure_count);
            let cooldown_until_ms = state
                .cooldowns
                .get(&key)
                .and_then(|cooldown| cooldown.until_ms);
            return Ok(V3ProviderFailureRecord {
                scope_label,
                provider_key,
                state: "cooldown".to_string(),
                failure_count,
                cooldown_until_ms,
                reason: reason.map(str::to_string),
            });
        }
        if state
            .cooldowns
            .get(&key)
            .is_some_and(|cooldown| cooldown.until_ms.is_some_and(|until| until <= now_ms))
        {
            state.cooldowns.remove(&key);
            state.consecutive_failures.remove(&key);
        }
        let failure =
            state
                .consecutive_failures
                .entry(key.clone())
                .or_insert(V3ProviderConsecutiveFailure {
                    failure_count: 0,
                    last_failure_at_ms: now_ms,
                    reason: None,
                    fingerprint: None,
                });
        if failure.fingerprint != failure_fingerprint {
            failure.failure_count = 0;
        }
        failure.fingerprint = failure_fingerprint;
        failure.failure_count = failure.failure_count.saturating_add(1);
        failure.last_failure_at_ms = now_ms;
        if let Some(reason) = reason.filter(|value| !value.trim().is_empty()) {
            failure.reason = Some(reason.to_string());
        }
        let failure_count = failure.failure_count;
        let record_reason = failure.reason.clone();
        let mut cooldown_until_ms = None;
        let mut record_state = "healthy".to_string();
        // 失败计数绑定完整 session + provider key；不同 session、不同 key
        // 独立计数，不能互相污染。
        if failure_count >= policy.failure_threshold {
            cooldown_until_ms = (!policy.until_restart)
                .then(|| now_ms.saturating_add(provider_failure_cooldown_ms(failure_count, 0, 0)));
            record_state = "cooldown".to_string();
            let cooldown = V3ProviderCooldown {
                reason: record_reason
                    .clone()
                    .unwrap_or_else(|| "provider_consecutive_failures".to_string()),
                until_ms: cooldown_until_ms,
            };
            state.cooldowns.insert(key.clone(), cooldown);
        }
        Ok(V3ProviderFailureRecord {
            scope_label,
            provider_key,
            state: record_state,
            failure_count,
            cooldown_until_ms,
            reason: record_reason,
        })
    }

    /// session 级短期绕行（瞬态失败耗尽 3 次尝试后调用）：在当前 session
    /// scope 内把 provider 短时（`V3_PROVIDER_TRANSIENT_BYPASS_MS`）标记为
    /// 不可用，供 availability 查询绕开；不累计 consecutive_failures、
    /// 不触发 15 分钟 cooldown（health-neutral），超时由
    /// `remove_expired_session_state` 自动清理恢复。若已存在更长的真实
    /// cooldown，保持不动（真实冷却优先）。
    pub fn record_provider_transient_bypass_in_session(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        now_ms: u64,
    ) -> Result<V3ProviderFailureRecord, V3ProviderHealthError> {
        self.record_provider_transient_bypass_in_session_for_interface(
            failure_session_scope,
            V3ProviderIdentityRef::new(provider_id, auth_alias, model_id),
            "default",
            reason,
            now_ms,
        )
    }

    pub fn record_provider_transient_bypass_in_session_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        identity: V3ProviderIdentityRef<'_>,
        interface_id: &str,
        reason: Option<&str>,
        now_ms: u64,
    ) -> Result<V3ProviderFailureRecord, V3ProviderHealthError> {
        let V3ProviderIdentityRef {
            provider_id,
            auth_alias,
            model_id,
        } = identity;
        let provider_key = provider_key_label(provider_id, interface_id, auth_alias, model_id);
        let key = provider_failure_session_key_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let scope_label = provider_failure_session_scope_label(&key);
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if state.health_disabled.contains(provider_id) {
            return Ok(V3ProviderFailureRecord {
                scope_label,
                provider_key,
                state: "health_disabled".to_string(),
                failure_count: 0,
                cooldown_until_ms: None,
                reason: reason.map(str::to_string),
            });
        }
        if let Some(cooldown) = state
            .cooldowns
            .get(&key)
            .filter(|cooldown| cooldown.until_ms.is_none_or(|until| until > now_ms))
        {
            // 已有未过期冷却（真实 cooldown 或更早的 bypass）：保持现状。
            let failure_count = state
                .consecutive_failures
                .get(&key)
                .map_or(0, |failure| failure.failure_count);
            return Ok(V3ProviderFailureRecord {
                scope_label,
                provider_key,
                state: "cooldown".to_string(),
                failure_count,
                cooldown_until_ms: cooldown.until_ms,
                reason: reason.map(str::to_string),
            });
        }
        let until_ms = now_ms.saturating_add(V3_PROVIDER_TRANSIENT_BYPASS_MS);
        state.cooldowns.insert(
            key,
            V3ProviderCooldown {
                reason: reason
                    .map(str::to_string)
                    .unwrap_or_else(|| "provider_transient_exhausted".to_string()),
                until_ms: Some(until_ms),
            },
        );
        Ok(V3ProviderFailureRecord {
            scope_label,
            provider_key,
            state: "transient_bypass".to_string(),
            failure_count: 0,
            cooldown_until_ms: Some(until_ms),
            reason: reason.map(str::to_string),
        })
    }

    /// 成功响应清零该完整 provider/key/model 的连续失败与 cooldown，
    /// 让其他 session 也能立即恢复该精确 key/model。
    pub fn record_provider_success_in_session(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.record_provider_success_in_session_for_interface(
            failure_session_scope,
            provider_id,
            "default",
            auth_alias,
            model_id,
            _now_ms,
        )
    }

    pub fn record_provider_success_in_session_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        let provider_runtime_identity =
            provider_key_label(provider_id, interface_id, auth_alias, model_id);
        let key = provider_failure_session_key_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        state.cooldowns.remove(&key);
        // A real success in any session is recovery evidence for this exact
        // provider:key:model. Close the same identity's consecutive-failure
        // window across sessions while retaining adaptive history.
        state.cooldowns.retain(|session_key, _| {
            session_key.provider_runtime_identity != provider_runtime_identity
        });
        state.consecutive_failures.retain(|session_key, _| {
            session_key.provider_runtime_identity != provider_runtime_identity
        });
        let model_key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        record_adaptive_success(&mut state, &model_key, _now_ms);
        if auth_alias.is_some() && model_id.is_some() {
            Self::record_key_success(&mut state, &model_key, _now_ms);
        }
        // A business success resets session evidence only. A pending provider
        // cooldown remains blocked until the typed probe owner reports probe
        // success; business traffic must never resurrect it.
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(())
    }

    /// post-commit SSE 流失败（流已开始却中断/malformed）直接写 provider 级
    /// 冷却：这是强故障信号（响应已投影却断流），不等 session 计数达阈值。
    /// 冷却到期后由后台 probe 复活；不累计 session 计数（流已开始，session
    /// 计数语义由调用方另行处理）。
    pub fn record_provider_stream_failure_in_provider_scope(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        // 冷却原因由调用方的 failure record 承载；这里只负责 provider 级
        // 冷却与探针状态，不把原因写进共享探针状态。
        _reason: &str,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.record_provider_stream_failure_in_provider_scope_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            _reason,
            now_ms,
        )
    }

    pub fn record_provider_stream_failure_in_provider_scope_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _reason: &str,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if state.health_disabled.contains(provider_id) {
            return Ok(());
        }
        let policy = state
            .failure_policies
            .get(provider_id)
            .copied()
            .unwrap_or_default();
        let history_key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let (failure_streak, attempts, failures) = {
            let history = state.adaptive_history.entry(history_key).or_default();
            history.attempts = history.attempts.saturating_add(1);
            history.failures = history.failures.saturating_add(1);
            history.failure_streak = history.failure_streak.saturating_add(1);
            (history.failure_streak, history.attempts, history.failures)
        };
        let cooldown_until_ms = (!policy.until_restart).then(|| {
            now_ms.saturating_add(provider_failure_cooldown_ms(
                failure_streak,
                attempts,
                failures,
            ))
        });
        if let Some(until_ms) = cooldown_until_ms {
            upsert_provider_cooldown_probe(
                &mut state,
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                now_ms,
                until_ms,
            );
        }
        persist_cooldown_state(state);
        Ok(())
    }

    /// provider 级冷却（跨 session 共享）的独立探针状态：冷却期内与
    /// 待探期内 provider 不可达业务请求；冷却到期不自动恢复，后台探针
    /// 通过才清除并恢复可达。与 `V3ProviderGlobalSubscriptionHealthStore`
    /// 物理隔离，订阅探针状态不得混入 provider 级冷却决策。
    pub fn record_provider_cooldown_failure(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: &str,
        now_ms: u64,
        cooldown_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.record_provider_cooldown_failure_for_interface(
            V3ProviderIdentityRef::new(provider_id, auth_alias, model_id),
            "default",
            reason,
            now_ms,
            cooldown_ms,
        )
    }

    pub fn record_provider_cooldown_failure_for_interface(
        &self,
        identity: V3ProviderIdentityRef<'_>,
        interface_id: &str,
        reason: &str,
        now_ms: u64,
        cooldown_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        let V3ProviderIdentityRef {
            provider_id,
            auth_alias,
            model_id,
        } = identity;
        let blocked_until_ms = now_ms.saturating_add(cooldown_ms.max(1));
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if state.health_disabled.contains(provider_id) {
            return Ok(());
        }
        upsert_provider_cooldown_probe(
            &mut state,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
            blocked_until_ms,
        );
        persist_cooldown_state(state);
        let _ = reason;
        Ok(())
    }

    /// Acquire the only scheduled provider-health probe permit.
    pub fn acquire_provider_cooldown_probe(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<V3ProviderHealthProbePermit>, V3ProviderHealthError> {
        self.acquire_provider_cooldown_probe_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
        )
    }

    pub fn acquire_provider_cooldown_probe_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<V3ProviderHealthProbePermit>, V3ProviderHealthError> {
        self.acquire_provider_cooldown_probe_at_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            None,
        )
    }

    pub fn acquire_provider_cooldown_rescue_probe(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<V3ProviderHealthProbePermit>, V3ProviderHealthError> {
        self.acquire_provider_cooldown_rescue_probe_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
        )
    }

    pub fn acquire_provider_cooldown_rescue_probe_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<V3ProviderHealthProbePermit>, V3ProviderHealthError> {
        self.acquire_provider_cooldown_rescue_probe_impl_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        )
    }

    /// probe 通过：清除 provider 级冷却，provider 复活（业务路由恢复可达）。
    pub fn complete_provider_cooldown_probe_success(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
        )
    }

    pub fn complete_provider_cooldown_probe_success_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_at_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            0,
        )
    }

    pub fn complete_provider_cooldown_probe_success_at(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_at_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn complete_provider_cooldown_probe_success_at_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_impl(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
            None,
        )
        .map(|_| ())
    }

    pub fn complete_provider_cooldown_probe_success_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_if_current_with_permit(permit, now_ms)
            .map(|_| ())
    }

    /// Return the qualified recovery decision from the same locked transition.
    /// Runtime must not infer it from a later availability projection.
    pub fn complete_provider_cooldown_probe_success_if_current_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<bool, V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_success_impl(
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
            now_ms,
            Some(permit),
        )
    }

    fn complete_provider_cooldown_probe_success_impl(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
        permit: Option<&V3ProviderHealthProbePermit>,
    ) -> Result<bool, V3ProviderHealthError> {
        if permit.is_some_and(|permit| permit.purpose() != V3ProviderProbePurpose::CooldownRecovery)
        {
            // A pre-cool observation must close through its own qualified path:
            // this cooldown completion would fabricate recovery/score.
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if let Some(permit) = permit {
            if !probe_schedule::release_probe_acquisition(&mut state, permit) {
                return Ok(false);
            }
        }
        let key = resolve_provider_cooldown_probe_key_for_interface(
            &state.provider_cooldown_probes,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let recovered = complete_provider_probe_success_at_generation(
            &mut state,
            &key,
            now_ms,
            permit.map(V3ProviderHealthProbePermit::expected_generation),
        )
        .map_err(V3ProviderHealthError::Poisoned)?;
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(recovered)
    }

    /// Settle one owned business-recovery trial with the Runtime-sealed
    /// success receipt. The health lock verifies the exact acquisition before
    /// clearing the episode and applying ordinary success accounting.
    pub fn complete_provider_business_recovery_success_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<bool, V3ProviderHealthError> {
        if permit.purpose() != V3ProviderProbePurpose::BusinessRecovery {
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let key = provider_cooldown_probe_key_for_interface(
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
        );
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        let Some(probe) = state.provider_cooldown_probes.get(&key) else {
            return Ok(false);
        };
        if probe.active_probe != Some(permit.acquisition_id)
            || probe.blocked_until_ms != permit.business_cooldown_until_ms
        {
            return Ok(false);
        }
        let generation = state
            .adaptive_history
            .get(&key)
            .map_or(0, |history| history.score_generation);
        let recovered = complete_provider_probe_success_at_generation(
            &mut state,
            &key,
            now_ms,
            Some(generation),
        )
        .map_err(V3ProviderHealthError::Poisoned)?;
        if recovered {
            let identity = provider_key_label(
                permit.provider_id(),
                permit.interface_id(),
                permit.auth_alias(),
                permit.model_id(),
            );
            state
                .cooldowns
                .retain(|key, _| key.provider_runtime_identity != identity);
            state
                .consecutive_failures
                .retain(|key, _| key.provider_runtime_identity != identity);
        }
        persist_cooldown_state(state);
        if recovered {
            self.publish_availability_change();
        }
        Ok(recovered)
    }

    /// probe 失败：保持冷却，推后下一次探针。
    pub fn complete_provider_cooldown_probe_failure(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_failure_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn complete_provider_cooldown_probe_failure_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_failure_impl(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
            None,
        )
    }

    pub fn complete_provider_cooldown_probe_failure_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_failure_impl(
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
            now_ms,
            Some(permit),
        )
    }

    fn complete_provider_cooldown_probe_failure_impl(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
        permit: Option<&V3ProviderHealthProbePermit>,
    ) -> Result<(), V3ProviderHealthError> {
        if permit
            .is_some_and(|permit| permit.purpose() == V3ProviderProbePurpose::PrecoolObservation)
        {
            // A pre-cool observation failure must stay with Runtime's pending
            // action; this path would reschedule a non-existent cooldown.
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if let Some(permit) = permit {
            if !probe_schedule::release_probe_acquisition(&mut state, permit) {
                return Ok(());
            }
        }
        let key = resolve_provider_cooldown_probe_key_for_interface(
            &state.provider_cooldown_probes,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let Some(existing_probe) = state.provider_cooldown_probes.get(&key) else {
            return Ok(());
        };
        let max_probe_interval_ms = existing_probe.max_probe_interval_ms;
        let long_probe_backoff = existing_probe.long_probe_backoff;
        // An advisory probe never accumulates a health ladder. Its failure keeps
        // the probe at the base cadence so recovery is retried at a fixed rate
        // instead of escalating to 30m steps while the upstream is down.
        let advisory_probe = existing_probe.advisory_probe;
        let current_generation = state
            .adaptive_history
            .get(&key)
            .map_or(0, |history| history.score_generation);
        if let Some(permit) = permit {
            let superseded = if permit.purpose() == V3ProviderProbePurpose::BusinessRecovery {
                existing_probe.blocked_until_ms != permit.business_cooldown_until_ms
            } else {
                permit.expected_generation() != current_generation
            };
            if superseded {
                persist_cooldown_state(state);
                self.publish_availability_change();
                return Ok(());
            }
        }
        let next_probe_failure_count = if advisory_probe {
            existing_probe.probe_failure_count
        } else {
            existing_probe.probe_failure_count.saturating_add(1)
        };
        // A cooldown probe is control-plane recovery traffic, not a provider
        // transport attempt. Keep its failure counter on the probe state and
        // preserve the transport history used by candidate scheduling.
        let (observed_attempts, observed_failures) = state
            .adaptive_history
            .get(&key)
            .map(|history| (history.attempts, history.failures))
            .unwrap_or_default();
        // The ladder stays observable; a configured fast-recovery provider
        // only caps how long any step may wait.
        let ladder_interval = if long_probe_backoff {
            long_probe_backoff_ms(next_probe_failure_count)
        } else {
            probe_backoff_ms(next_probe_failure_count)
        };
        let next_interval = max_probe_interval_ms
            .map(|maximum| ladder_interval.min(maximum))
            .unwrap_or(ladder_interval);
        let Some(probe_state) = state.provider_cooldown_probes.get_mut(&key) else {
            return Ok(());
        };
        probe_state.active_probe = None;
        probe_state.probe_failure_count = next_probe_failure_count;
        probe_state.observed_attempts = observed_attempts;
        probe_state.observed_failures = observed_failures;
        probe_state.probe_interval_ms = next_interval;
        probe_state.next_probe_at_ms = Some(now_ms.saturating_add(probe_state.probe_interval_ms));
        // Keep the rescue generation single-flight after a failed rescue. The
        // scheduled probe cadence above is the recovery path; allowing every
        // exhausted request to re-open the same failed generation creates a
        // probe storm and keeps the session in select/exhaust churn.
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(())
    }

    pub fn record_provider_failure_action(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.record_provider_failure_action_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            action,
            now_ms,
        )
    }

    pub fn record_provider_failure_action_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.record_provider_failure_action_with_matched_policy_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            action,
            now_ms,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_provider_failure_action_with_matched_policy_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
        matched_policy: Option<V3ProviderMatchedPolicyRule<'_>>,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.record_provider_failure_action_impl(
            V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
            interface_id,
            action,
            now_ms,
            false,
            matched_policy,
        )?
        .map(|(projection, _)| projection)
        .ok_or_else(|| "unconditional provider failure observation was not applied".into())
    }

    /// A late business failure joins and updates the existing owner atomically.
    /// If recovery already won, the caller must start a fresh observation.
    pub fn record_provider_failure_action_if_cooled_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
    ) -> Result<Option<V3ProviderKeyHealthProjection>, String> {
        self.record_provider_failure_action_if_cooled_with_matched_policy_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            action,
            now_ms,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_provider_failure_action_if_cooled_with_matched_policy_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
        matched_policy: Option<V3ProviderMatchedPolicyRule<'_>>,
    ) -> Result<Option<V3ProviderKeyHealthProjection>, String> {
        Ok(self
            .record_provider_failure_action_impl(
                V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
                interface_id,
                action,
                now_ms,
                true,
                matched_policy,
            )?
            .map(|(projection, _)| projection))
    }

    #[allow(clippy::too_many_arguments)]
    fn record_provider_failure_action_impl(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
        only_if_cooled: bool,
        matched_policy: Option<V3ProviderMatchedPolicyRule<'_>>,
    ) -> Result<Option<(V3ProviderKeyHealthProjection, Option<u32>)>, String> {
        let V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        let mut state = self
            .state
            .write()
            .map_err(|error| format!("provider health state poisoned: {error}"))?;
        // `health.enabled=false` means the provider is always available and
        // no failure may create or join a cooldown or recovery probe. Short
        // circuit before the cooled-only check so an `if_cooled` caller cannot
        // route a health-disabled provider into the pre-cool probe path.
        if state.health_disabled.contains(provider_id) {
            return Ok(Some((key_health_projection(&state, &key, now_ms), None)));
        }
        if only_if_cooled
            && !state
                .provider_cooldown_probes
                .get(&key)
                .is_some_and(|probe| {
                    probe.active_probe.is_some()
                        || probe.blocked_until_ms.is_some()
                        || probe.next_probe_at_ms.is_some()
                })
        {
            return Ok(None);
        }
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::NotProviderHealth
                | V3ProviderRecoveryKind::HealthNeutralTransient
        ) {
            return Ok(Some((key_health_projection(&state, &key, now_ms), None)));
        }
        if state.health_disabled.contains(provider_id) {
            return Ok(Some((key_health_projection(&state, &key, now_ms), None)));
        }
        let configured_max_probe_interval_ms = state
            .failure_policies
            .get(provider_id)
            .and_then(|policy| policy.max_probe_interval_ms);
        // Advisory probe is a per-provider configuration, so it applies to every
        // failure action for that provider. Callers only carry the typed
        // classification; the store is the single owner that stamps configured
        // policy onto the probe state it creates.
        let advisory_probe = action.advisory_probe
            || state
                .failure_policies
                .get(provider_id)
                .is_some_and(|policy| policy.advisory_probe);
        let active_policy_rule = matched_policy.filter(|_| {
            action.recovery == V3ProviderRecoveryKind::RecoverableCounted
                && action.scope == V3ProviderHealthScope::GlobalProviderKey
        });
        let is_http_403 = active_policy_rule.is_none()
            && action
                .failure_fingerprint
                .as_ref()
                .is_some_and(|fingerprint| fingerprint.http_status == 403);
        let is_http_429 = active_policy_rule.is_none()
            && action.recovery == V3ProviderRecoveryKind::RecoverableCounted
            && action
                .failure_fingerprint
                .as_ref()
                .is_some_and(|fingerprint| fingerprint.http_status == 429);
        let policy = routecodex_v3_error::CompiledHealthAndQueuePolicy::default();
        let failure_threshold = match action.recovery {
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown => action.failure_threshold.max(1),
            V3ProviderRecoveryKind::RecoverableCounted => active_policy_rule.map_or(
                if is_http_403 {
                    u32::from(policy.auth_quota_401_402_403_streak_threshold)
                } else {
                    V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD
                },
                |rule| rule.failure_threshold,
            ),
            _ => 0,
        };
        let cooldown_duration_ms = if is_http_429 {
            // Smooth 429 recovery: cap 429 cooldown at 60s instead of 1h so
            // traffic can recover quickly once upstream rate limits clear.
            active_policy_rule.map_or(policy.rate_limit_cooldown_cap_ms, |rule| {
                rule.cooldown_ms.clamp(1, policy.rate_limit_cooldown_cap_ms)
            })
        } else {
            active_policy_rule.map_or(V3_PROVIDER_HEALTH_COOLDOWN_MS, |rule| {
                rule.cooldown_ms.max(1)
            })
        };
        let probe_cooldown_active = state
            .provider_cooldown_probes
            .get(&key)
            .is_some_and(|probe| {
                probe.blocked_until_ms.is_some()
                    || probe.next_probe_at_ms.is_some()
                    || probe.active_probe.is_some()
            });
        let history = state.adaptive_history.entry(key.clone()).or_default();
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
                | V3ProviderRecoveryKind::RecoverableCounted
        ) {
            let delta = if is_http_429 {
                action
                    .score_delta_milli
                    .min(policy.rate_limit_429_score_delta_milli)
            } else {
                action.score_delta_milli
            };
            record_health_delta(history, delta);
        }
        history.success_streak = 0;
        let mut active_policy_streak = None;
        match action.recovery {
            V3ProviderRecoveryKind::RecoverableCounted
                if action.scope == V3ProviderHealthScope::GlobalProviderKey =>
            {
                if let Some(rule) = active_policy_rule {
                    // Each matched provider error policy owns an uninterrupted consecutive
                    // streak without clearing or relabeling generic HTTP/403 streaks.
                    let next = history
                        .policy_streaks
                        .get(rule.policy_id)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(1);
                    history.policy_streaks.retain(|id, _| id == rule.policy_id);
                    history
                        .policy_streaks
                        .insert(rule.policy_id.to_string(), next);
                    active_policy_streak = Some(next);
                } else {
                    history.policy_streaks.clear();
                    // HTTP 403 must form its own uninterrupted streak. The
                    // previous outcome is persisted alongside the count.
                    let previous_was_http_403 = history
                        .rate_limit_episode
                        .as_ref()
                        .is_some_and(|episode| episode.failure_streak_is_http_403);
                    if is_http_403 != previous_was_http_403 {
                        history.failure_streak = 0;
                    }
                    history.failure_streak = history.failure_streak.saturating_add(1);
                    history.failure_fingerprint = action.failure_fingerprint.clone();
                }
            }
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown => {
                history.policy_streaks.clear();
                if history.failure_fingerprint != action.failure_fingerprint {
                    history.failure_streak = 0;
                }
                history.failure_streak = history.failure_streak.saturating_add(1);
                history.failure_fingerprint = action.failure_fingerprint.clone();
            }
            _ => {}
        }
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
                | V3ProviderRecoveryKind::RecoverableCounted
        ) {
            history.attempts = history.attempts.saturating_add(1);
            history.failures = history.failures.saturating_add(1);
            history.score_generation = history.score_generation.saturating_add(1);
            let failure_streak = active_policy_streak.unwrap_or(history.failure_streak);
            let episode = history
                .rate_limit_episode
                .get_or_insert_with(Default::default);
            if active_policy_rule.is_none() {
                episode.failure_count = failure_streak;
                episode.failure_streak_is_http_403 = is_http_403;
            }
            episode.last_failure_at_ms = Some(now_ms);
            let interval = configured_max_probe_interval_ms
                .map(|maximum| V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS.min(maximum))
                .unwrap_or(V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS)
                .min(cooldown_duration_ms);
            let start_probe_cooldown = action.scope == V3ProviderHealthScope::GlobalProviderKey
                && if is_http_429 {
                    history
                        .last_success_at_ms
                        .is_none_or(|success| now_ms >= success)
                        && episode.observe_http_429(now_ms, probe_cooldown_active)
                } else {
                    failure_streak >= failure_threshold
                };
            if start_probe_cooldown && !probe_cooldown_active {
                let blocked_until_ms = episode
                    .not_before_ms
                    .unwrap_or(0)
                    .max(now_ms.saturating_add(cooldown_duration_ms));
                episode.not_before_ms = Some(blocked_until_ms);
                episode.probe_required = true;
                episode.short_cooldown_until_ms = None;
                upsert_provider_cooldown_probe_with_interval(
                    &mut state,
                    provider_id,
                    interface_id,
                    Some(auth_alias),
                    Some(model_id),
                    now_ms,
                    blocked_until_ms,
                    interval,
                    action.long_probe_backoff,
                    advisory_probe,
                );
            }
        }
        let projection = key_health_projection(&state, &key, now_ms);
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(Some((projection, active_policy_streak)))
    }

    pub fn record_provider_key_success(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.record_provider_key_success_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn record_provider_key_success_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        let mut state = self
            .state
            .write()
            .map_err(|error| format!("provider health state poisoned: {error}"))?;
        let projection = Self::record_key_success(&mut state, &key, now_ms);
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(projection)
    }

    fn record_key_success(
        state: &mut V3ProviderHealthState,
        key: &V3ProviderCooldownProbeKey,
        now_ms: u64,
    ) -> V3ProviderKeyHealthProjection {
        let policy = routecodex_v3_error::CompiledHealthAndQueuePolicy::default();
        let history = state.adaptive_history.entry(key.clone()).or_default();
        let decision = routecodex_v3_error::evaluate_identity_policy(
            routecodex_v3_error::IdentityPolicyInput {
                now_ms,
                is_final_or_sole_candidate: false,
                has_untried_normal_successor: true,
                same_session_consecutive_error: false,
                current_health: &routecodex_v3_error::IdentityHealthState {
                    score_milli: history.score_milli.min(u32::from(u16::MAX)) as u16,
                    ..Default::default()
                },
                current_queue: &routecodex_v3_error::ActiveKeyQueueState::default(),
                outcome: &routecodex_v3_error::TypedAttemptOutcome::Success,
                policy: &policy,
            },
        );
        history.attempts = 0;
        history.failures = 0;
        history.score_milli = u32::from(decision.next_health.score_milli);
        history.failure_streak = 0;
        history.failure_fingerprint = None;
        history.policy_streaks.clear();
        history.success_streak = history.success_streak.saturating_add(1);
        history.last_success_at_ms = Some(now_ms);
        history.score_generation = history.score_generation.saturating_add(1);
        history.rate_limit_episode = None;
        state.provider_cooldown_probes.remove(key);
        state.auth_key_cooldowns.remove(key);
        let identity = provider_key_label(
            &key.provider_id,
            &key.interface_id,
            key.auth_alias.as_deref(),
            key.model_id.as_deref(),
        );
        state
            .cooldowns
            .retain(|scope_key, _| scope_key.provider_runtime_identity != identity);
        state
            .consecutive_failures
            .retain(|scope_key, _| scope_key.provider_runtime_identity != identity);
        key_health_projection(state, key, now_ms)
    }

    pub fn complete_probe_success(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.complete_probe_success_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn complete_probe_success_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        self.complete_provider_cooldown_probe_success_at_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        )
        .map_err(|error| error.to_string())?;
        let state = self
            .state
            .read()
            .map_err(|error| format!("provider health state poisoned: {error}"))?;
        Ok(key_health_projection(&state, &key, now_ms))
    }

    pub fn complete_probe_failure(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
        _cooldown_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        self.complete_probe_failure_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
            _cooldown_ms,
        )
    }

    pub fn complete_probe_failure_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
        _cooldown_ms: u64,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        self.complete_provider_cooldown_probe_failure_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        )
        .map_err(|error| error.to_string())?;
        let state = self
            .state
            .read()
            .map_err(|error| format!("provider health state poisoned: {error}"))?;
        Ok(key_health_projection(&state, &key, now_ms))
    }

    pub fn scheduling_projection_for_key(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        _now_ms: u64,
    ) -> Result<V3ProviderSchedulingProjection, String> {
        self.scheduling_projection_for_key_with_interface(
            V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
            "default",
            priority,
            base_weight,
            _now_ms,
        )
    }

    pub fn scheduling_projection_for_key_with_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        _now_ms: u64,
    ) -> Result<V3ProviderSchedulingProjection, String> {
        let V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        );
        let state = self
            .state
            .read()
            .map_err(|error| format!("provider health state poisoned: {error}"))?;
        let (score_milli, score_generation) = state
            .adaptive_history
            .get(&key)
            .map(|history| (history.score_milli.min(150), history.score_generation))
            .unwrap_or((100, 0));
        let auth_key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            Some(auth_alias),
            None,
        );
        let auth_key_cooldown = state
            .auth_key_cooldowns
            .get(&auth_key)
            .is_some_and(|cooldown| cooldown.until_ms.is_none_or(|until| until > _now_ms));
        let auth_key_probe = key_blocks_availability(&state, &auth_key, _now_ms);
        // score 是同一 configured priority bucket 内的调度权重，不是可用性。
        // 低优先级 key 在一次 -5 后可能已经 score=0，但只有连击达到阈值后
        // 创建的 cooldown/probe 状态才允许把候选从 Target selection 中移除。
        let available = !key_blocks_availability(&state, &key, _now_ms)
            && !auth_key_cooldown
            && !auth_key_probe;
        Ok(V3ProviderSchedulingProjection {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli,
            base_weight,
            effective_weight_milli: u64::from(base_weight.max(1))
                .saturating_mul(u64::from(score_milli.max(1))),
            available,
            blocked_scopes: if available {
                Vec::new()
            } else {
                vec!["provider_key_health_cooldown".to_string()]
            },
            score_generation,
        })
    }

    pub fn cooldown_until_ms_for_key_with_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        let state = self.state.read().ok()?;
        let key = provider_cooldown_probe_key_for_interface(
            key_ref.provider_id,
            interface_id,
            Some(key_ref.auth_alias),
            Some(key_ref.model_id),
        );
        let auth_key = provider_cooldown_probe_key_for_interface(
            key_ref.provider_id,
            interface_id,
            Some(key_ref.auth_alias),
            None,
        );
        let probe_until = state
            .provider_cooldown_probes
            .get(&key)
            .and_then(|probe| probe.blocked_until_ms.or(probe.next_probe_at_ms));
        let auth_until = state
            .auth_key_cooldowns
            .get(&auth_key)
            .and_then(|cooldown| cooldown.until_ms);
        [probe_until, auth_until].into_iter().flatten().max()
    }

    pub fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> Result<V3ProviderSchedulingProjection, String> {
        self.scheduling_projection_for_key(
            provider_id,
            auth_alias,
            model_id,
            priority,
            base_weight,
            now_ms,
        )
    }

    pub fn availability_for_session(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_session_for_interface(
            failure_session_scope,
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn availability_for_session_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let key = provider_failure_session_key_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let state = {
            let read_state = self
                .state
                .read()
                .expect("provider health lock should not be poisoned in session projection");
            if !has_expired_session_state(&read_state, now_ms) {
                read_state
            } else {
                drop(read_state);
                let mut write_state = self
                    .state
                    .write()
                    .expect("provider health lock should not be poisoned in session projection");
                remove_expired_session_state(&mut write_state, now_ms);
                drop(write_state);
                self.state
                    .read()
                    .expect("provider health lock should not be poisoned in session projection")
            }
        };
        let mut projection = global_availability_projection(
            &state,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        );
        if let Some(cooldown) = state.auth_key_cooldowns.iter().find_map(|(key, cooldown)| {
            (key.provider_id == provider_id
                && key.interface_id == interface_id
                && key.auth_alias.as_deref() == auth_alias
                && cooldown.until_ms.is_none_or(|until| until > now_ms))
            .then_some(cooldown)
        }) {
            projection.available = false;
            projection.blocked_scopes.push(match cooldown.until_ms {
                Some(until_ms) => format!(
                    "auth_key:{provider_id}:{interface_id}:{}:until:{until_ms}",
                    auth_alias.unwrap_or("-")
                ),
                None => format!(
                    "auth_key:{provider_id}:{interface_id}:{}",
                    auth_alias.unwrap_or("-")
                ),
            });
        }
        let session_cooldown = state
            .cooldowns
            .get(&key)
            .filter(|cooldown| cooldown.until_ms.is_none_or(|until_ms| until_ms > now_ms));
        if let Some(cooldown) = session_cooldown {
            projection.blocked_scopes.push(match cooldown.until_ms {
                Some(until_ms) => format!(
                    "{}:{}:until:{until_ms}",
                    provider_failure_session_scope_label(&key),
                    cooldown.reason
                ),
                None => format!(
                    "{}:{}",
                    provider_failure_session_scope_label(&key),
                    cooldown.reason
                ),
            });
            projection.available = false;
        }
        // provider 级冷却探针（跨 session 共享）：冷却期/待探期/探针执行中，
        // 该 provider 对全部 session 的常规选择不可用，恢复唯一路径是后台
        // An advisory probe never blocks selection: its pending state is a
        // scheduling detail, not an availability decision. Only a real business
        // cooldown may exclude the identity.
        let cooldown_probe_pending = key_blocks_availability(
            &state,
            &provider_cooldown_probe_key_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
            ),
            now_ms,
        );
        if cooldown_probe_pending {
            projection.available = false;
            if !projection
                .blocked_scopes
                .iter()
                .any(|scope| scope == "provider_cooldown_probe_pending")
            {
                projection
                    .blocked_scopes
                    .push("provider_cooldown_probe_pending".to_string());
            }
        }
        projection
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct V3CooldownPoolEntry {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
    pub state: String,
    pub until_ms: Option<u64>,
    pub remaining_ms: Option<i64>,
    pub reason: Option<String>,
    pub failure_count: Option<u32>,
    pub kind: String,
    #[serde(rename = "availableOperations")]
    pub available_operations: Vec<V3CooldownEnabledOp>,
}

impl V3ProviderHealthStore {
    /// Explicit operator action: remove matching cooldown/probe state and
    /// persist the resulting global cooldown projection.
    pub fn remove_cooldown_entry_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        kind: &str,
    ) -> Result<bool, V3ProviderHealthError> {
        let Some(parsed_kind) = V3CooldownEntryKind::parse(kind) else {
            return Ok(false);
        };
        let lifecycle_state = match parsed_kind {
            V3CooldownEntryKind::Session => V3CooldownLifecycleState::SessionCooldown,
            V3CooldownEntryKind::AuthKey => V3CooldownLifecycleState::AuthKeyCooldown,
            V3CooldownEntryKind::Probe => V3CooldownLifecycleState::Blocked,
        };
        let op_ctx = V3CooldownOpContext {
            kind: Some(parsed_kind),
            has_auth_alias: auth_alias.is_some(),
            has_model_id: model_id.is_some(),
            duration_ms: None,
        };
        let Ok(V3CooldownTransitionPlan::ReleaseCooldown { kind: target_kind, .. }) =
            evaluate_cooldown_transition(lifecycle_state, V3CooldownOp::Release, &op_ctx)
        else {
            return Ok(false);
        };
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        let mut removed = false;
        match target_kind {
            V3CooldownEntryKind::Session => {
                let keys = state
                    .cooldowns
                    .keys()
                    .filter(|key| {
                        key.provider_id == provider_id
                            && key.interface_id == interface_id
                            && auth_alias
                                .is_none_or(|alias| key.auth_alias.as_deref() == Some(alias))
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                for key in keys {
                    removed |= state.cooldowns.remove(&key).is_some();
                    state.consecutive_failures.remove(&key);
                }
            }
            V3CooldownEntryKind::AuthKey => {
                let key = provider_cooldown_probe_key_for_interface(
                    provider_id,
                    interface_id,
                    auth_alias,
                    None,
                );
                removed |= state.auth_key_cooldowns.remove(&key).is_some();
                removed |= state.provider_cooldown_probes.remove(&key).is_some();
            }
            V3CooldownEntryKind::Probe => {
                let key = provider_cooldown_probe_key_for_interface(
                    provider_id,
                    interface_id,
                    auth_alias,
                    model_id,
                );
                removed |= state.provider_cooldown_probes.remove(&key).is_some();
                removed |= state
                    .adaptive_history
                    .get(&key)
                    .and_then(|history| history.rate_limit_episode.as_ref())
                    .is_some_and(|episode| episode.short_cooldown_until_ms.is_some());
                if removed {
                    state.adaptive_history.remove(&key);
                }
            }
        }
        if removed {
            persist_cooldown_state(state);
        }
        Ok(removed)
    }

    /// Returns current timer and probe-backed cooldown entries.
    pub fn cooldown_entries(&self, now_ms: u64) -> Vec<V3CooldownPoolEntry> {
        let state = match self.state.read() {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mut entries = Vec::new();

        // Session cooldowns
        for (key, cooldown) in &state.cooldowns {
            let remaining = cooldown.until_ms.map(|u| u.saturating_sub(now_ms) as i64);
            if remaining.is_some_and(|r| r <= 0) {
                continue;
            }
            let failure_count = state.consecutive_failures.get(key).map(|f| f.failure_count);
            let lifecycle_state = V3CooldownLifecycleState::SessionCooldown;
            let op_ctx = V3CooldownOpContext {
                kind: Some(V3CooldownEntryKind::Session),
                has_auth_alias: key.auth_alias.is_some(),
                has_model_id: key.model_id.is_some(),
                duration_ms: None,
            };
            entries.push(V3CooldownPoolEntry {
                provider_id: key.provider_id.clone(),
                interface_id: key.interface_id.clone(),
                auth_alias: key.auth_alias.clone(),
                model_id: key.model_id.clone(),
                state: lifecycle_state.as_str().to_string(),
                until_ms: cooldown.until_ms,
                remaining_ms: remaining,
                reason: Some(cooldown.reason.clone()),
                failure_count,
                kind: V3CooldownEntryKind::Session.as_str().to_string(),
                available_operations: enabled_cooldown_operations(lifecycle_state, &op_ctx),
            });
        }

        // Explicit operator auth-key cooldowns; automatic failures never write these.
        for (key, cooldown) in &state.auth_key_cooldowns {
            let remaining = cooldown.until_ms.map(|u| u.saturating_sub(now_ms) as i64);
            if remaining.is_some_and(|r| r <= 0) {
                continue;
            }
            let lifecycle_state = V3CooldownLifecycleState::AuthKeyCooldown;
            let op_ctx = V3CooldownOpContext {
                kind: Some(V3CooldownEntryKind::AuthKey),
                has_auth_alias: key.auth_alias.is_some(),
                has_model_id: false,
                duration_ms: None,
            };
            entries.push(V3CooldownPoolEntry {
                provider_id: key.provider_id.clone(),
                interface_id: key.interface_id.clone(),
                auth_alias: key.auth_alias.clone(),
                model_id: None,
                state: lifecycle_state.as_str().to_string(),
                until_ms: cooldown.until_ms,
                remaining_ms: remaining,
                reason: Some(cooldown.reason.clone()),
                failure_count: None,
                kind: V3CooldownEntryKind::AuthKey.as_str().to_string(),
                available_operations: enabled_cooldown_operations(lifecycle_state, &op_ctx),
            });
        }

        for (key, history) in &state.adaptive_history {
            let Some(episode) = &history.rate_limit_episode else {
                continue;
            };
            let Some(until_ms) = episode.active_short_cooldown(now_ms) else {
                continue;
            };
            let lifecycle_state = V3CooldownLifecycleState::Blocked;
            let op_ctx = V3CooldownOpContext {
                kind: Some(V3CooldownEntryKind::Probe),
                has_auth_alias: key.auth_alias.is_some(),
                has_model_id: key.model_id.is_some(),
                duration_ms: None,
            };
            entries.push(V3CooldownPoolEntry {
                provider_id: key.provider_id.clone(),
                interface_id: key.interface_id.clone(),
                auth_alias: key.auth_alias.clone(),
                model_id: key.model_id.clone(),
                state: lifecycle_state.as_str().to_string(),
                until_ms: Some(until_ms),
                remaining_ms: Some(until_ms.saturating_sub(now_ms) as i64),
                reason: Some("provider_http_429".to_string()),
                failure_count: Some(episode.real_429_count),
                kind: V3CooldownEntryKind::Probe.as_str().to_string(),
                available_operations: enabled_cooldown_operations(lifecycle_state, &op_ctx),
            });
        }

        // Provider cooldown probes (global)
        for (key, probe) in &state.provider_cooldown_probes {
            let blocked = probe.blocked_until_ms.is_some_and(|u| u > now_ms);
            if key.model_id.is_none() && !blocked && state.auth_key_cooldowns.contains_key(key) {
                continue;
            }
            // A deadline only makes recovery due. Retained exclusions remain
            // in the pool while waiting or probing, until semantic recovery.
            let lifecycle_state = derive_probe_cooldown_state(
                probe.active_probe.is_some(),
                blocked,
                probe.next_probe_at_ms.is_some() || probe.blocked_until_ms.is_some(),
            );
            if matches!(lifecycle_state, V3CooldownLifecycleState::Routable) {
                continue;
            }
            let op_ctx = V3CooldownOpContext {
                kind: Some(V3CooldownEntryKind::Probe),
                has_auth_alias: key.auth_alias.is_some(),
                has_model_id: key.model_id.is_some(),
                duration_ms: None,
            };
            entries.push(V3CooldownPoolEntry {
                provider_id: key.provider_id.clone(),
                interface_id: key.interface_id.clone(),
                auth_alias: key.auth_alias.clone(),
                model_id: key.model_id.clone(),
                state: lifecycle_state.as_str().to_string(),
                until_ms: probe.blocked_until_ms.filter(|u| *u > now_ms),
                remaining_ms: probe
                    .blocked_until_ms
                    .map(|u| u.saturating_sub(now_ms) as i64),
                reason: None,
                failure_count: Some(u32::from(probe.probe_failure_count)),
                kind: V3CooldownEntryKind::Probe.as_str().to_string(),
                available_operations: enabled_cooldown_operations(lifecycle_state, &op_ctx),
            });
        }

        entries
    }
}

#[cfg(test)]
impl V3ProviderHealthStore {
    fn remove_cooldown_entry(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        kind: &str,
    ) -> Result<bool, V3ProviderHealthError> {
        self.remove_cooldown_entry_for_interface(provider_id, "default", auth_alias, model_id, kind)
    }
}

fn default_failure_policy_from_manifest(
    manifest: &V3Config05ManifestPublished,
) -> V3ProviderFailurePolicy {
    let (cooldown_ms, until_restart) = manifest
        .error
        .provider_error_default_path
        .iter()
        .find_map(|step| match step {
            V3ProviderDispositionStepManifest::Cooldown {
                duration_ms: Some(duration_ms),
                ..
            } => Some(((*duration_ms).max(1), false)),
            V3ProviderDispositionStepManifest::Cooldown {
                until_restart: Some(true),
                ..
            } => Some((1, true)),
            _ => None,
        })
        .expect("compiled provider error default path must contain cooldown");
    V3ProviderFailurePolicy {
        failure_threshold: V3_PROVIDER_RECOVERABLE_FAILURE_THRESHOLD,
        cooldown_ms,
        probe_interval_ms: V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
        max_probe_interval_ms: None,
        long_probe_backoff: false,
        until_restart,
        advisory_probe: false,
        cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
    }
}

impl V3ProviderAvailabilityReader for V3ProviderHealthStore {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let state = self
            .state
            .read()
            .expect("provider health lock should not be poisoned in projection");
        global_availability_projection(
            &state,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let state = self
            .state
            .read()
            .expect("provider health lock should not be poisoned in projection");
        global_availability_projection(&state, provider_id, "default", auth_alias, model_id, now_ms)
    }
}

fn global_availability_projection(
    state: &V3ProviderHealthState,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
    now_ms: u64,
) -> V3ProviderAvailabilityProjection {
    let keys = availability_scope_keys(provider_id, interface_id, auth_alias, model_id);
    let mut blocked_scopes = Vec::new();
    if state.configured_disabled.contains(provider_id) {
        blocked_scopes.push(format!(
            "configured_disabled:provider_instance:{provider_id}"
        ));
    }
    // `health.enabled=false` 表示"不启用 health 跟踪"：provider 视为永远可用
    // （失败不记录、不冷却、不阻断，与 record_provider_failure 的
    // health_disabled 短路一致），而不是"被 health 禁用"。只有
    // `provider.enabled=false`（configured_disabled）才是真正的禁用。
    blocked_scopes.extend(
        keys.iter()
            .filter(|key| {
                state.quotas.get(*key).is_some_and(|quota| {
                    quota.remaining == 0
                        && quota
                            .reset_at_ms
                            .is_none_or(|reset_at_ms| reset_at_ms > now_ms)
                })
            })
            .map(|key| format!("quota:{key}")),
    );
    if state
        .concurrency
        .get(provider_id)
        .is_some_and(|concurrency| {
            concurrency.limit > 0 && concurrency.in_flight >= concurrency.limit
        })
    {
        blocked_scopes.push(format!("concurrency:provider_instance:{provider_id}"));
    }
    if key_blocks_availability(
        state,
        &provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, model_id),
        now_ms,
    ) || key_blocks_availability(
        state,
        &provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, None),
        now_ms,
    ) {
        blocked_scopes.push("provider_cooldown_probe_pending".to_string());
    }
    if state.auth_key_cooldowns.iter().any(|(key, cooldown)| {
        key.provider_id == provider_id
            && key.interface_id == interface_id
            && key.auth_alias.as_deref() == auth_alias
            && cooldown.until_ms.is_none_or(|until| until > now_ms)
    }) {
        blocked_scopes.push(format!(
            "auth_key:{provider_id}:{}",
            auth_alias.unwrap_or("-")
        ));
    }
    V3ProviderAvailabilityProjection {
        provider_id: provider_id.to_string(),
        interface_id: interface_id.to_string(),
        auth_alias: auth_alias.map(ToOwned::to_owned),
        model_id: model_id.map(ToOwned::to_owned),
        available: blocked_scopes.is_empty(),
        blocked_scopes,
    }
}

include!("health/runtime_projection.rs");
include!("health/legacy_api.rs");

#[cfg(any(test, feature = "test-health-observer"))]
pub mod test_observer;

#[cfg(test)]
#[path = "health_tests.rs"]
mod tests;
