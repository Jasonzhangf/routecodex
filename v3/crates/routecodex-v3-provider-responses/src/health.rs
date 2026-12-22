pub mod health_chip;
mod health_types;
mod manual;
mod persistence;
mod probe_schedule;
mod rate_limit;

pub use health_chip::{
    apply_cooldown_transition, decide_provider_correlation_action, derive_probe_cooldown_state,
    enabled_cooldown_operations, evaluate_cooldown_transition,
    v3_health_record_and_schedule_probe_chain_descriptor,
    v3_health_record_and_schedule_probe_circuit, V3CooldownEnabledOp, V3CooldownEntryKind,
    V3CooldownLifecycleState, V3CooldownOp, V3CooldownOpContext, V3CooldownTransitionPlan,
    V3EpisodePlan, V3HealthColdTable, V3HealthFoldedPort, V3HealthHotEvent, V3HealthRecordHotInput,
    V3HealthRuleResolvedPort, V3HealthScheduleDecision, V3HealthStreakKind, V3MatchedPolicyHot,
    V3ProviderCorrelationAction, MAX_PROBE_INTERVAL_MS,
};
pub use manual::V3_COOLDOWN_MANUAL_MAX_MS;

use crate::global_cooldown::{
    V3ProviderCooldownFailureClass, V3ProviderCorrelationKey, V3ProviderCorrelationState,
    V3ProviderRateLimitEpisode,
};
use crate::key_health::{
    V3ProviderHealthProbePermit, V3ProviderKeyHealthProjection, V3ProviderProbePurpose,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
use crate::provider_cooldown_probe::{
    provider_cooldown_probe_key_for_interface, resolve_provider_cooldown_probe_key_for_interface,
    V3ProviderCooldownProbeKey, V3ProviderCooldownProbeState,
    V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
};
use crate::provider_identity::V3ProviderKeyRef;
use persistence::{
    listener_scoped_state_suffix, persist_cooldown_state,
    provider_cooldown_state_path_for_listener, provider_cooldown_state_path_for_manifest,
    start_provider_health_persistence, V3ProviderHealthPersistenceWriter,
};
use pipeline_runtime::ontology::CompositeChip;
use routecodex_v3_config::{
    table_fsm, V3Config05ManifestPublished, V3ProviderDispositionStepManifest,
};
use routecodex_v3_error::policy_table::session::{
    session_evidence_action, SessionEvidenceAction, SessionEvidenceKind, SessionSuccessFacts,
};
use routecodex_v3_error::{
    V3ProviderErrorFingerprint, V3ProviderFailureAction, V3ProviderFailureSessionScope,
    V3ProviderHealthScope, V3ProviderRecoveryKind,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

pub fn provider_correlation_signature(action: &V3ProviderFailureAction) -> String {
    match action.failure_fingerprint.as_ref() {
        Some(fp) => format!(
            "{}:{}:{}:{}",
            fp.http_status, fp.reason_code, fp.provider_code, fp.semantic_signature
        ),
        None => format!("class:{}", action.class_code),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderAvailabilityProjection {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
    pub available: bool,
    pub blocked_scopes: Vec<String>,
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
            failure_threshold: routecodex_v3_config::internal::v3_internal_health_policy()
                .recoverable_streak_threshold,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionFailureAction {
    KeepHealthy,
    EnterTimedCooldown,
    EnterUntilRestartCooldown,
}

pub(super) type SessionFailureRow = (bool, Option<bool>, SessionFailureAction);

// Threshold reached, until_restart, action.
// @table:decisions object=SessionFailure module=provider-health
#[rustfmt::skip]
pub(super) const SESSION_FAILURE_RULES: &[SessionFailureRow] = &[
    (false, None,        SessionFailureAction::KeepHealthy),
    (true,  Some(false), SessionFailureAction::EnterTimedCooldown),
    (true,  Some(true),  SessionFailureAction::EnterUntilRestartCooldown),
];

pub(super) fn decide_session_failure_action(
    rows: &[SessionFailureRow],
    threshold_reached: bool,
    until_restart: bool,
) -> Result<SessionFailureAction, table_fsm::DecisionError> {
    table_fsm::decide_one(
        rows,
        |(reached, restart, _)| {
            *reached == threshold_reached && restart.is_none_or(|value| value == until_restart)
        },
        |row| row.2,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailureRecord {
    pub scope_label: String,
    pub provider_key: String,
    pub state: String,
    pub failure_count: u32,
    pub cooldown_until_ms: Option<u64>,
    pub reason: Option<String>,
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
    persistence: Option<V3ProviderHealthPersistenceWriter>,
    configured_disabled: BTreeSet<String>,
    health_disabled: BTreeSet<String>,
    failure_policies: BTreeMap<String, V3ProviderFailurePolicy>,
    consecutive_failures: BTreeMap<V3ProviderFailureSessionKey, V3ProviderConsecutiveFailure>,
    cooldowns: BTreeMap<V3ProviderFailureSessionKey, V3ProviderCooldown>,
    auth_key_cooldowns: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderCooldown>,
    provider_cooldown_probes: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderCooldownProbeState>,
    adaptive_history: BTreeMap<V3ProviderCooldownProbeKey, V3ProviderAdaptiveHistory>,
    provider_correlations: BTreeMap<V3ProviderCorrelationKey, V3ProviderCorrelationState>,
    configured_provider_key_counts: BTreeMap<String, usize>,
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
    http_403_streak: u32,
    auth_quota_streak: u32,
    cooldown_stage: u8,
    stage1_until_ms: Option<u64>,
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
            score_milli: routecodex_v3_config::internal::v3_internal_health_policy()
                .initial_score_milli,
            failure_streak: 0,
            http_403_streak: 0,
            auth_quota_streak: 0,
            cooldown_stage: 0,
            stage1_until_ms: None,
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
    evidence: SessionEvidenceKind,
    observed_ms: Option<u64>,
}

impl V3ProviderHealthState {
    fn settle_session_evidence(
        &mut self,
        identity: &V3ProviderCooldownProbeKey,
        scope: Option<&V3ProviderFailureSessionScope>,
        success_ms: u64,
    ) {
        let retain = |key: &V3ProviderFailureSessionKey, evidence, observed_ms: Option<u64>| {
            let facts = SessionSuccessFacts {
                evidence,
                same_identity: key.provider_id == identity.provider_id
                    && key.interface_id == identity.interface_id
                    && key.auth_alias == identity.auth_alias
                    && key.model_id == identity.model_id
                    && scope.is_none_or(|s| key.server_id == s.server_id()),
                same_session: scope.is_some_and(|s| {
                    key.routing_group == s.routing_group() && key.session_id == s.session_id()
                }),
                newer_success: observed_ms.is_some_and(|at| success_ms > at),
            };
            session_evidence_action(facts) == SessionEvidenceAction::Retain
        };
        self.cooldowns
            .retain(|key, cooldown| retain(key, cooldown.evidence, cooldown.observed_ms));
        self.consecutive_failures.retain(|key, failure| {
            retain(
                key,
                SessionEvidenceKind::SessionFailure,
                Some(failure.last_failure_at_ms),
            )
        });
    }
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
                if episode.failure_streak_is_http_403 || episode.failure_streak_is_auth_quota {
                    history.http_403_streak = 0;
                    history.auth_quota_streak = 0;
                    history.failure_fingerprint = None;
                    episode.failure_count = 0;
                    episode.failure_streak_is_http_403 = false;
                    episode.failure_streak_is_auth_quota = false;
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
        let mut configured_provider_key_counts = BTreeMap::new();
        for provider in manifest.providers.values() {
            if provider.enabled {
                // When account_rotation restricts active eligibility to `active_size`
                // members, only that many keys can participate in correlation recovery
                // trials before resetting `tested_trial_keys`.
                let effective_key_count = provider
                    .account_rotation
                    .as_ref()
                    .filter(|rot| !rot.members.is_empty())
                    .map_or(provider.auth.entries.len(), |rot| {
                        rot.active_size
                            .unwrap_or(1)
                            .max(1)
                            .min(rot.members.len())
                            .min(provider.auth.entries.len())
                    });
                configured_provider_key_counts.insert(provider.id.clone(), effective_key_count);
            }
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
            configured_provider_key_counts,
            ..V3ProviderHealthState::default()
        };
        if let Some((writer, persisted_entries, episodes, correlations)) =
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
                if table_fsm::member(&state.health_disabled, &key.provider_id)
                    || table_fsm::member(&state.configured_disabled, &key.provider_id)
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
                            evidence: SessionEvidenceKind::ManualAuth,
                            observed_ms: None,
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
                        advisory_probe: state
                            .failure_policies
                            .get(&key.provider_id)
                            .is_some_and(|policy| policy.advisory_probe),
                        manual_hold: false,
                        requires_business_trial: key.failure_class
                            != V3ProviderCooldownFailureClass::RateLimit,
                    },
                );
            }
            for (corr_key, mut corr_state) in correlations {
                let Some(provider) = manifest.providers.get(&corr_key.provider_id) else {
                    continue;
                };
                if !provider.enabled
                    || table_fsm::member(&state.health_disabled, &corr_key.provider_id)
                    || table_fsm::member(&state.configured_disabled, &corr_key.provider_id)
                    || !provider
                        .interfaces
                        .get(&corr_key.interface_id)
                        .is_some_and(|iface| iface.enabled)
                    || !provider.models.contains_key(&corr_key.model_id)
                {
                    continue;
                }
                corr_state.active_trial_auth_alias = None;
                corr_state.active_trial_acquisition_id = None;
                state.provider_correlations.insert(corr_key, corr_state);
            }
            for (key, episode) in episodes {
                if !persistence::manifest_contains_cooldown_key(manifest, &key)
                    || table_fsm::member(&state.health_disabled, &key.provider_id)
                    || table_fsm::member(&state.configured_disabled, &key.provider_id)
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
                if episode.failure_streak_is_http_403 {
                    history.http_403_streak = episode.failure_count;
                } else if episode.failure_streak_is_auth_quota {
                    history.auth_quota_streak = episode.failure_count;
                } else {
                    history.failure_streak = episode.failure_count;
                }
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
        self.record_provider_failure_in_session_with_rules(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            reason,
            failure_fingerprint,
            now_ms,
            matched_policy_id,
            policy_override,
            SESSION_FAILURE_RULES,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record_provider_failure_in_session_with_rules(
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
        rules: &[SessionFailureRow],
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
        if table_fsm::member(&state.health_disabled, provider_id) {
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
                action.failure_fingerprint = failure_fingerprint;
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
        let expiry = runtime_projection::session_expiry(
            state.cooldowns.get(&key),
            state.consecutive_failures.get(&key),
            now_ms,
        );
        if expiry == runtime_projection::SessionExpiry::Hold {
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
        // 失败计数绑定完整 session + provider key；不同 session、不同 key
        // 独立计数，不能互相污染。先完成规则表裁决，冲突或无匹配时不写入状态。
        let prior_count = if expiry == runtime_projection::SessionExpiry::Reset {
            0
        } else {
            state
                .consecutive_failures
                .get(&key)
                .filter(|failure| failure.fingerprint == failure_fingerprint)
                .map_or(0, |failure| failure.failure_count)
        };
        let failure_count = prior_count.saturating_add(1);
        let action = decide_session_failure_action(
            rules,
            failure_count >= policy.failure_threshold,
            policy.until_restart,
        )
        .map_err(|error| {
            V3ProviderHealthError::Poisoned(format!(
                "session failure rule table decision failed: {error:?}"
            ))
        })?;
        if expiry == runtime_projection::SessionExpiry::Reset {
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
        let (record_state, cooldown_until_ms) = match action {
            SessionFailureAction::KeepHealthy => ("healthy".to_string(), None),
            SessionFailureAction::EnterTimedCooldown => {
                let cold = V3HealthColdTable::from_internal_policy(
                    routecodex_v3_config::internal::v3_internal_health_policy(),
                    V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
                );
                let until_ms = now_ms.saturating_add(
                    health_chip::provider_failure_cooldown_with_cold(&cold, failure_count, 0, 0),
                );
                let cooldown = V3ProviderCooldown {
                    evidence: SessionEvidenceKind::SessionFailure,
                    observed_ms: Some(now_ms),
                    reason: record_reason
                        .clone()
                        .unwrap_or_else(|| "provider_consecutive_failures".to_string()),
                    until_ms: Some(until_ms),
                };
                state.cooldowns.insert(key.clone(), cooldown);
                ("cooldown".to_string(), Some(until_ms))
            }
            SessionFailureAction::EnterUntilRestartCooldown => {
                let cooldown = V3ProviderCooldown {
                    evidence: SessionEvidenceKind::SessionFailure,
                    observed_ms: Some(now_ms),
                    reason: record_reason
                        .clone()
                        .unwrap_or_else(|| "provider_consecutive_failures".to_string()),
                    until_ms: None,
                };
                state.cooldowns.insert(key.clone(), cooldown);
                ("cooldown".to_string(), None)
            }
        };
        Ok(V3ProviderFailureRecord {
            scope_label,
            provider_key,
            state: record_state,
            failure_count,
            cooldown_until_ms,
            reason: record_reason,
        })
    }

    /// A newer success clears this session's failures.
    pub fn record_provider_success_in_session(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.record_provider_success_in_session_for_interface(
            failure_session_scope,
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn record_provider_success_in_session_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        let model_key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        state.settle_session_evidence(&model_key, Some(failure_session_scope), now_ms);
        runtime_projection::retire_expired_timer_cooldown_if_due(&mut state, &model_key, now_ms);
        if !runtime_projection::allows_episode_settlement(&state, &model_key, None, now_ms) {
            return Ok(());
        }
        record_adaptive_success(&mut state, &model_key, now_ms);
        if auth_alias.is_some() && model_id.is_some() {
            Self::record_key_success(&mut state, &model_key, now_ms);
        } else {
            runtime_projection::settle_success_counts(
                state.adaptive_history.entry(model_key).or_default(),
                runtime_projection::SuccessSource::PartialIdentity,
            );
        }
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(())
    }

    /// Settle one owned business-recovery trial with the Runtime-sealed
    /// success receipt. The health lock verifies the exact acquisition before
    /// clearing the episode and applying ordinary success accounting.
    pub fn complete_provider_business_recovery_success_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<bool, V3ProviderHealthError> {
        self.complete_provider_business_recovery_success_in_session(permit, None, now_ms)
    }

    pub fn complete_provider_business_recovery_success_in_session(
        &self,
        permit: &V3ProviderHealthProbePermit,
        scope: Option<&V3ProviderFailureSessionScope>,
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
        if permit.is_provider_correlation_trial() {
            let Some(model_id) = permit.model_id() else {
                return Ok(false);
            };
            let corr_key = V3ProviderCorrelationKey {
                provider_id: permit.provider_id().to_string(),
                interface_id: permit.interface_id().to_string(),
                model_id: model_id.to_string(),
            };
            let Some(corr) = state.provider_correlations.get(&corr_key) else {
                return Ok(false);
            };
            if corr.active_trial_acquisition_id != Some(permit.acquisition_id.raw()) {
                return Ok(false);
            }
            state.provider_correlations.remove(&corr_key);
            if permit.auth_alias().is_some() {
                Self::record_key_success(&mut state, &key, now_ms);
            }
            state.settle_session_evidence(&key, scope, now_ms);
            persist_cooldown_state(state);
            self.publish_availability_change();
            return Ok(true);
        }
        let Some(probe) = state.provider_cooldown_probes.get(&key) else {
            return Ok(false);
        };
        if probe.active_probe != Some(permit.acquisition_id)
            || probe.blocked_until_ms != permit.business_cooldown_until_ms
            || !runtime_projection::allows_episode_settlement(&state, &key, Some(permit), now_ms)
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
            runtime_projection::SuccessSource::BusinessTrial,
        )
        .map_err(V3ProviderHealthError::Poisoned)?;
        if recovered {
            state.settle_session_evidence(&key, scope, now_ms);
        }
        persist_cooldown_state(state);
        if recovered {
            self.publish_availability_change();
        }
        Ok(recovered)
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
            None,
        )
    }

    pub fn complete_provider_cooldown_probe_failure_with_permit(
        &self,
        permit: &V3ProviderHealthProbePermit,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_failure_with_permit_and_signature(
            permit, None, now_ms,
        )
    }

    pub fn complete_provider_cooldown_probe_failure_with_permit_and_signature(
        &self,
        permit: &V3ProviderHealthProbePermit,
        error_signature: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        self.complete_provider_cooldown_probe_failure_impl(
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
            now_ms,
            Some(permit),
            error_signature,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_provider_cooldown_probe_failure_impl(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
        permit: Option<&V3ProviderHealthProbePermit>,
        error_signature: Option<&str>,
    ) -> Result<(), V3ProviderHealthError> {
        if permit.is_some_and(|permit| permit.purpose() != V3ProviderProbePurpose::BusinessRecovery)
        {
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if let Some(permit) = permit.filter(|p| p.is_provider_correlation_trial()) {
            let Some(model) = permit.model_id() else {
                return Ok(());
            };
            let corr_key = V3ProviderCorrelationKey {
                provider_id: permit.provider_id().to_string(),
                interface_id: permit.interface_id().to_string(),
                model_id: model.to_string(),
            };
            let Some(existing_corr) = state.provider_correlations.get(&corr_key) else {
                return Ok(());
            };
            if existing_corr.active_trial_acquisition_id != Some(permit.acquisition_id.raw()) {
                return Ok(());
            }
            let same_signature = error_signature
                .is_none_or(|sig| existing_corr.error_signature.as_deref() == Some(sig));
            let duration_ms = routecodex_v3_config::internal::v3_internal_health_policy()
                .provider_correlation_stage2_cooldown_ms;
            if same_signature {
                if let Some(corr) = state.provider_correlations.get_mut(&corr_key) {
                    corr.active_trial_auth_alias = None;
                    corr.active_trial_acquisition_id = None;
                    if let Some(alias) = permit.auth_alias() {
                        if !corr.tested_trial_keys.iter().any(|k| k == alias) {
                            corr.tested_trial_keys.push(alias.to_string());
                        }
                    }
                    corr.stage = 2;
                    let until_ms = now_ms.saturating_add(duration_ms);
                    corr.cooldown_until_ms = Some(until_ms);
                    corr.next_trial_at_ms = Some(until_ms);
                }
            } else {
                state.provider_correlations.remove(&corr_key);
            }
            persist_cooldown_state(state);
            self.publish_availability_change();
            return Ok(());
        }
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
        if !runtime_projection::allows_episode_settlement(&state, &key, permit, now_ms) {
            return Ok(());
        }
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
        let (observed_attempts, observed_failures) = state
            .adaptive_history
            .get(&key)
            .map(|history| (history.attempts, history.failures))
            .unwrap_or_default();
        let cold = V3HealthColdTable::from_internal_policy(
            routecodex_v3_config::internal::v3_internal_health_policy(),
            V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
        );
        let schedule = v3_health_record_and_schedule_probe_circuit()
            .run(
                &cold,
                V3HealthRecordHotInput {
                    event: V3HealthHotEvent::ProbeFailureComplete {
                        advisory_probe,
                        long_probe_backoff,
                    },
                    current_streak_for_mode: 0,
                    observed_attempts,
                    observed_failures,
                    probe_failure_count: existing_probe.probe_failure_count,
                    probe_cooldown_active: true,
                    existing_not_before_ms: existing_probe.blocked_until_ms,
                    max_probe_interval_ms,
                    now_ms,
                    cooldown_stage: 0,
                },
            )
            .expect("health.record_and_schedule_probe pure circuit");
        let Some(probe_state) = state.provider_cooldown_probes.get_mut(&key) else {
            return Ok(());
        };
        probe_state.active_probe = None;
        probe_state.probe_failure_count = schedule.next_probe_failure_count;
        probe_state.observed_attempts = observed_attempts;
        probe_state.observed_failures = observed_failures;
        probe_state.probe_interval_ms = schedule.probe_interval_ms;
        probe_state.next_probe_at_ms = schedule.next_probe_at_ms;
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
        if table_fsm::member(&state.health_disabled, provider_id) {
            return Ok(Some((key_health_projection(&state, &key, now_ms), None)));
        }
        runtime_projection::retire_expired_timer_cooldown_if_due(&mut state, &key, now_ms);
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
        let internal_policy = routecodex_v3_config::internal::v3_internal_health_policy();
        let cold = V3HealthColdTable::from_internal_policy(
            internal_policy,
            V3_PROVIDER_COOLDOWN_PROBE_INTERVAL_MS,
        );
        let http_status = action
            .failure_fingerprint
            .as_ref()
            .map(|fingerprint| fingerprint.http_status);
        let matched_hot = matched_policy.map(|m| V3MatchedPolicyHot {
            policy_slot: 0,
            failure_threshold: m.failure_threshold,
            cooldown_ms: m.cooldown_ms,
        });
        let configured_max_probe_interval_ms = state
            .failure_policies
            .get(provider_id)
            .and_then(|policy| policy.max_probe_interval_ms);
        let advisory_probe = state
            .failure_policies
            .get(provider_id)
            .is_some_and(|policy| policy.advisory_probe);
        let probe_cooldown_active = state
            .provider_cooldown_probes
            .get(&key)
            .is_some_and(|probe| {
                probe.blocked_until_ms.is_some()
                    || probe.next_probe_at_ms.is_some()
                    || probe.active_probe.is_some()
            });

        // Probe rule classification first via pure circuit to check updates_history
        // and determine which streak counter applies.
        let circuit = v3_health_record_and_schedule_probe_circuit();
        let pre_decision = circuit
            .run(
                &cold,
                V3HealthRecordHotInput {
                    event: V3HealthHotEvent::FailureAction {
                        recovery: action.recovery,
                        scope: action.scope,
                        http_status,
                        matched_policy: matched_hot,
                        default_cooldown_ms: internal_policy.recoverable_cooldown_ms,
                        rate_limit_triggered: None,
                    },
                    current_streak_for_mode: 0,
                    observed_attempts: 0,
                    observed_failures: 0,
                    probe_failure_count: 0,
                    probe_cooldown_active,
                    existing_not_before_ms: None,
                    max_probe_interval_ms: configured_max_probe_interval_ms,
                    now_ms,
                    cooldown_stage: 0,
                },
            )
            .expect("health.record_and_schedule_probe pure classification");
        if !pre_decision.updates_history {
            return Ok(Some((key_health_projection(&state, &key, now_ms), None)));
        }

        let history = state.adaptive_history.entry(key.clone()).or_default();
        let prior_streak = match pre_decision.streak_kind {
            V3HealthStreakKind::PolicySlot(_) => matched_policy
                .and_then(|m| history.policy_streaks.get(m.policy_id).copied())
                .unwrap_or(0),
            V3HealthStreakKind::Http403 => history.http_403_streak,
            V3HealthStreakKind::ImmediateAuth => history.auth_quota_streak,
            V3HealthStreakKind::GenericRecoverable => history.failure_streak,
            V3HealthStreakKind::RateLimit | V3HealthStreakKind::None => 0,
        };
        let prior_attempts = history.attempts;
        let prior_failures = history.failures;
        let last_success_at_ms = history.last_success_at_ms;
        let current_cooldown_stage = history.cooldown_stage;
        record_health_delta(history, pre_decision.score_delta_milli);
        history.success_streak = 0;

        match pre_decision.streak_kind {
            V3HealthStreakKind::PolicySlot(_) => {
                let policy_id = matched_policy.expect("policy rule matched").policy_id;
                let next = prior_streak.saturating_add(1);
                history.policy_streaks.retain(|id, _| id == policy_id);
                history.policy_streaks.insert(policy_id.to_string(), next);
            }
            V3HealthStreakKind::Http403 => {
                history.policy_streaks.clear();
                history.failure_streak = 0;
                history.auth_quota_streak = 0;
                history.http_403_streak = prior_streak.saturating_add(1);
                history.failure_fingerprint = action.failure_fingerprint.clone();
            }
            V3HealthStreakKind::ImmediateAuth => {
                history.policy_streaks.clear();
                history.failure_streak = 0;
                history.http_403_streak = 0;
                history.auth_quota_streak = prior_streak.saturating_add(1);
                history.failure_fingerprint = action.failure_fingerprint.clone();
            }
            V3HealthStreakKind::GenericRecoverable => {
                history.policy_streaks.clear();
                history.http_403_streak = 0;
                history.auth_quota_streak = 0;
                history.failure_streak = prior_streak.saturating_add(1);
                history.failure_fingerprint = action.failure_fingerprint.clone();
            }
            V3HealthStreakKind::RateLimit => {
                history.http_403_streak = 0;
                history.auth_quota_streak = 0;
                if history.failure_streak == 0 {
                    history.failure_fingerprint = None;
                }
            }
            V3HealthStreakKind::None => {}
        }
        let saved_failure_streak = history.failure_streak;
        history.attempts = prior_attempts.saturating_add(1);
        history.failures = prior_failures.saturating_add(1);
        history.score_generation = history.score_generation.saturating_add(1);

        let episode = history
            .rate_limit_episode
            .get_or_insert_with(Default::default);
        let existing_not_before = episode.not_before_ms;
        let rate_limit = (pre_decision.streak_kind == V3HealthStreakKind::RateLimit).then(|| {
            episode.failure_streak_is_http_403 = false;
            episode.failure_streak_is_auth_quota = false;
            episode.failure_count = saved_failure_streak;
            episode.observe_http_429(now_ms, last_success_at_ms, probe_cooldown_active)
        });

        let decision = circuit
            .run(
                &cold,
                V3HealthRecordHotInput {
                    event: V3HealthHotEvent::FailureAction {
                        recovery: action.recovery,
                        scope: action.scope,
                        http_status,
                        matched_policy: matched_hot,
                        default_cooldown_ms: internal_policy.recoverable_cooldown_ms,
                        rate_limit_triggered: rate_limit,
                    },
                    current_streak_for_mode: prior_streak,
                    observed_attempts: prior_attempts,
                    observed_failures: prior_failures,
                    probe_failure_count: 0,
                    probe_cooldown_active,
                    existing_not_before_ms: existing_not_before,
                    max_probe_interval_ms: configured_max_probe_interval_ms,
                    now_ms,
                    cooldown_stage: current_cooldown_stage,
                },
            )
            .expect("health.record_and_schedule_probe pure schedule");

        if matches!(
            decision.streak_kind,
            V3HealthStreakKind::Http403
                | V3HealthStreakKind::ImmediateAuth
                | V3HealthStreakKind::GenericRecoverable
        ) {
            episode.failure_count = decision.next_active_streak;
            episode.failure_streak_is_http_403 =
                decision.streak_kind == V3HealthStreakKind::Http403;
            episode.failure_streak_is_auth_quota =
                decision.streak_kind == V3HealthStreakKind::ImmediateAuth;
        }
        episode.last_failure_at_ms = Some(now_ms);

        if let V3EpisodePlan::Start { business_trial } = decision.episode_plan {
            routecodex_v3_config::ontology::check_health_cooldown_episode_count(
                usize::from(probe_cooldown_active).saturating_add(1),
            )
            .map_err(str::to_string)?;
            let blocked_until_ms = decision
                .blocked_until_ms
                .expect("Start episode plan carries blocked_until_ms");
            episode.not_before_ms = Some(blocked_until_ms);
            episode.probe_required = business_trial;
            episode.short_cooldown_until_ms = None;
            let history = state.adaptive_history.entry(key.clone()).or_default();
            history.cooldown_stage = decision.next_cooldown_stage;
            history.stage1_until_ms =
                (!business_trial && decision.next_cooldown_stage == 1).then_some(blocked_until_ms);
            upsert_provider_cooldown_probe_with_interval(
                &mut state,
                provider_id,
                interface_id,
                Some(auth_alias),
                Some(model_id),
                now_ms,
                blocked_until_ms,
                decision.probe_interval_ms,
                false,
                advisory_probe,
            );
            let requires_trial =
                business_trial || matches!(decision.streak_kind, V3HealthStreakKind::PolicySlot(_));
            if let Some(probe) = state.provider_cooldown_probes.get_mut(&key) {
                probe.requires_business_trial = requires_trial;
                if !requires_trial {
                    probe.next_probe_at_ms = Some(blocked_until_ms);
                }
            }
            if matches!(
                decision.streak_kind,
                V3HealthStreakKind::Http403
                    | V3HealthStreakKind::ImmediateAuth
                    | V3HealthStreakKind::GenericRecoverable
            ) {
                let signature = provider_correlation_signature(action);
                let corr_key = V3ProviderCorrelationKey {
                    provider_id: provider_id.to_string(),
                    interface_id: interface_id.to_string(),
                    model_id: model_id.to_string(),
                };
                let corr = state
                    .provider_correlations
                    .entry(corr_key.clone())
                    .or_default();
                let same_signature = corr.error_signature.as_deref() == Some(signature.as_str());
                let prospective_distinct = if same_signature {
                    let already = corr.failed_keys.iter().any(|k| k == auth_alias);
                    corr.failed_keys.len().saturating_add(usize::from(!already)) as u32
                } else {
                    1
                };
                match decide_provider_correlation_action(
                    &cold,
                    corr.stage,
                    same_signature,
                    prospective_distinct,
                )
                .map_err(|err| format!("provider correlation decision failed: {err:?}"))?
                {
                    V3ProviderCorrelationAction::ResetAndTrackFirst => {
                        corr.error_signature = Some(signature);
                        corr.failed_keys.clear();
                        corr.failed_keys.push(auth_alias.to_string());
                        corr.stage = 0;
                        corr.cooldown_until_ms = None;
                        corr.tested_trial_keys.clear();
                        corr.next_trial_at_ms = None;
                        corr.active_trial_auth_alias = None;
                        corr.active_trial_acquisition_id = None;
                    }
                    V3ProviderCorrelationAction::Observe => {
                        if !corr.failed_keys.iter().any(|k| k == auth_alias) {
                            corr.failed_keys.push(auth_alias.to_string());
                        }
                    }
                    V3ProviderCorrelationAction::EnterStage1 { duration_ms } => {
                        if !corr.failed_keys.iter().any(|k| k == auth_alias) {
                            corr.failed_keys.push(auth_alias.to_string());
                        }
                        corr.stage = 1;
                        let until_ms = now_ms.saturating_add(duration_ms);
                        corr.cooldown_until_ms = Some(until_ms);
                        corr.next_trial_at_ms = Some(until_ms);
                        corr.tested_trial_keys = corr.failed_keys.clone();
                        corr.active_trial_auth_alias = None;
                        corr.active_trial_acquisition_id = None;
                    }
                    V3ProviderCorrelationAction::EscalateOrRenewStage2 { duration_ms } => {
                        if !corr.tested_trial_keys.iter().any(|k| k == auth_alias) {
                            corr.tested_trial_keys.push(auth_alias.to_string());
                        }
                        corr.stage = 2;
                        let until_ms = now_ms.saturating_add(duration_ms);
                        corr.cooldown_until_ms = Some(until_ms);
                        corr.next_trial_at_ms = Some(until_ms);
                        corr.active_trial_auth_alias = None;
                        corr.active_trial_acquisition_id = None;
                    }
                    V3ProviderCorrelationAction::ClearOnDifferentError => {
                        state.provider_correlations.remove(&corr_key);
                    }
                }
            }
        }
        let active_policy_streak =
            matches!(decision.streak_kind, V3HealthStreakKind::PolicySlot(_))
                .then_some(decision.next_active_streak);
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
        state.settle_session_evidence(&key, None, now_ms);
        runtime_projection::retire_expired_timer_cooldown_if_due(&mut state, &key, now_ms);
        if !runtime_projection::allows_episode_settlement(&state, &key, None, now_ms) {
            return Ok(key_health_projection(&state, &key, now_ms));
        }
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
        let policy = routecodex_v3_config::internal::v3_internal_health_policy();
        let history = state.adaptive_history.entry(key.clone()).or_default();
        let [min_score, max_score] = policy.score_clamp_milli;
        let next_score = (history.score_milli as i32)
            .saturating_add(policy.success_recovery_delta_milli)
            .clamp(min_score as i32, max_score as i32) as u32;
        runtime_projection::settle_success_counts(
            history,
            runtime_projection::SuccessSource::OrdinaryBusiness,
        );
        history.score_milli = next_score;
        history.last_success_at_ms = Some(now_ms);
        history.score_generation = history.score_generation.saturating_add(1);
        history.rate_limit_episode = None;
        history.cooldown_stage = 0;
        history.stage1_until_ms = None;
        if let Some(model_id) = key.model_id.as_deref() {
            state
                .provider_correlations
                .remove(&V3ProviderCorrelationKey {
                    provider_id: key.provider_id.clone(),
                    interface_id: key.interface_id.clone(),
                    model_id: model_id.to_string(),
                });
        }
        state.provider_cooldown_probes.remove(key);
        state.auth_key_cooldowns.remove(key);
        key_health_projection(state, key, now_ms)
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
        now_ms: u64,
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
        let health_policy = routecodex_v3_config::internal::v3_internal_health_policy();
        let (score_milli, score_generation) = state
            .adaptive_history
            .get(&key)
            .map(|history| {
                (
                    history.score_milli.min(health_policy.score_clamp_milli[1]),
                    history.score_generation,
                )
            })
            .unwrap_or((health_policy.initial_score_milli, 0));
        let availability = global_availability_projection(
            &state,
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            now_ms,
        );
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
            available: availability.available,
            blocked_scopes: availability.blocked_scopes,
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

    pub fn is_manual_cooldown_hold_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        let Ok(state) = self.state.read() else {
            return false;
        };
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
        let is_manual = [&key, &auth_key].into_iter().any(|probe_key| {
            state
                .provider_cooldown_probes
                .get(probe_key)
                .is_some_and(|probe| {
                    probe.manual_hold
                        && probe
                            .next_probe_at_ms
                            .or(probe.blocked_until_ms)
                            .is_some_and(|until| until > now_ms)
                })
        });
        is_manual
    }

    pub fn has_manual_cooldown_hold_entry_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        let Ok(state) = self.state.read() else {
            return false;
        };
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
        let has_manual = [&key, &auth_key].into_iter().any(|probe_key| {
            state
                .provider_cooldown_probes
                .get(probe_key)
                .is_some_and(|probe| probe.manual_hold)
        });
        has_manual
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
        let probe_key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let cooldown_probe_pending = key_blocks_availability(&state, &probe_key, now_ms);
        if cooldown_probe_pending {
            let scope_label = cooldown_probe_block_scope(&state, &probe_key, None);
            projection.available = false;
            if !projection
                .blocked_scopes
                .iter()
                .any(|scope| scope == scope_label)
            {
                projection.blocked_scopes.push(scope_label.to_string());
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
        let Ok(V3CooldownTransitionPlan::ReleaseCooldown {
            kind: target_kind, ..
        }) = evaluate_cooldown_transition(lifecycle_state, V3CooldownOp::Release, &op_ctx)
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
    use V3ProviderDispositionStepManifest::Cooldown;
    let health_policy = routecodex_v3_config::internal::v3_internal_health_policy();
    let (cooldown_ms, until_restart) =
        match table_fsm::ordered(&manifest.error.provider_error_default_path, |step| {
            matches!(
                step,
                Cooldown {
                    duration_ms: Some(_),
                    ..
                } | Cooldown {
                    until_restart: Some(true),
                    ..
                }
            )
        }) {
            Some(Cooldown {
                duration_ms: Some(ms),
                ..
            }) => ((*ms).max(1), false),
            Some(Cooldown {
                duration_ms: None, ..
            }) => (1, true),
            _ => (health_policy.recoverable_cooldown_ms.max(1), false),
        };
    V3ProviderFailurePolicy {
        failure_threshold: health_policy.recoverable_streak_threshold,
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

fn cooldown_probe_block_scope(
    state: &V3ProviderHealthState,
    exact_probe_key: &V3ProviderCooldownProbeKey,
    key_without_model: Option<&V3ProviderCooldownProbeKey>,
) -> &'static str {
    let has_in_flight_probe = state
        .provider_cooldown_probes
        .get(exact_probe_key)
        .is_some_and(|probe| probe.active_probe.is_some())
        || key_without_model.is_some_and(|key| {
            state
                .provider_cooldown_probes
                .get(key)
                .is_some_and(|probe| probe.active_probe.is_some())
        });
    if has_in_flight_probe {
        "provider_cooldown_probe_in_flight"
    } else if state.provider_cooldown_probes.contains_key(exact_probe_key)
        || key_without_model.is_some_and(|key| state.provider_cooldown_probes.contains_key(key))
    {
        "provider_cooldown_probe_pending"
    } else {
        "provider_key_health_cooldown"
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
    let mut blocked_scopes = Vec::new();
    if table_fsm::member(&state.configured_disabled, provider_id) {
        blocked_scopes.push(format!(
            "configured_disabled:provider_instance:{provider_id}"
        ));
    }
    // `health.enabled=false` 表示"不启用 health 跟踪"：provider 视为永远可用
    // （失败不记录、不冷却、不阻断，与 record_provider_failure 的
    // health_disabled 短路一致），而不是"被 health 禁用"。只有
    // `provider.enabled=false`（configured_disabled）才是真正的禁用。
    let exact_probe_key =
        provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, model_id);
    let key_without_model =
        provider_cooldown_probe_key_for_interface(provider_id, interface_id, auth_alias, None);
    if key_blocks_availability(state, &exact_probe_key, now_ms)
        || key_blocks_availability(state, &key_without_model, now_ms)
    {
        blocked_scopes.push(
            cooldown_probe_block_scope(state, &exact_probe_key, Some(&key_without_model))
                .to_string(),
        );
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
    if let Some(model_id) = model_id {
        let corr_key = V3ProviderCorrelationKey {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            model_id: model_id.to_string(),
        };
        if let Some(corr) = state.provider_correlations.get(&corr_key) {
            if corr.stage >= 1 {
                if corr.active_trial_acquisition_id.is_some()
                    || corr.cooldown_until_ms.is_some_and(|u| u > now_ms)
                    || corr.next_trial_at_ms.is_some_and(|u| u > now_ms)
                {
                    blocked_scopes.push("provider_correlation_cooldown".to_string());
                } else if let Some(alias) = auth_alias {
                    let configured_count = state
                        .configured_provider_key_counts
                        .get(provider_id)
                        .copied()
                        .unwrap_or(0);
                    let all_keys_tested =
                        configured_count > 0 && corr.tested_trial_keys.len() >= configured_count;
                    if !all_keys_tested && corr.tested_trial_keys.iter().any(|k| k == alias) {
                        blocked_scopes.push("provider_correlation_already_tested_key".to_string());
                    }
                }
            }
        }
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

mod runtime_projection;

use runtime_projection::{
    complete_provider_probe_success_at_generation, has_expired_session_state,
    key_blocks_availability, key_health_projection, provider_failure_session_key_for_interface,
    provider_failure_session_scope_label, provider_key_label, record_adaptive_success,
    record_health_delta, remove_expired_session_state,
    upsert_provider_cooldown_probe_with_interval,
};

#[cfg(any(test, feature = "test-health-observer"))]
pub mod test_observer;

#[cfg(test)]
#[path = "health_tests.rs"]
mod tests;
