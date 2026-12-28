pub mod health_chip;
mod health_plan;
mod health_types;
pub mod single_state;

pub use health_chip::{
    apply_cooldown_transition, classify_failure_action, decide_provider_correlation_action,
    derive_probe_cooldown_state, enabled_cooldown_operations, evaluate_cooldown_transition,
    schedule_episode_and_probe, v3_health_record_and_schedule_probe_chain_descriptor,
    v3_health_record_and_schedule_probe_circuit, V3CooldownEnabledOp, V3CooldownEntryKind,
    V3CooldownLifecycleState, V3CooldownOp, V3CooldownOpContext, V3CooldownTransitionPlan,
    V3EpisodePlan, V3HealthColdTable, V3HealthFoldedPort, V3HealthHotEvent, V3HealthRecordHotInput,
    V3HealthRuleResolvedPort, V3HealthScheduleDecision, V3HealthStreakKind, V3MatchedPolicyHot,
    V3ProviderCorrelationAction, MAX_PROBE_INTERVAL_MS,
};
pub use health_plan::{V3HealthStreakCounter, V3StreakMutationPlan};
pub use single_state::*;

use crate::key_health::{
    V3ProbeAcquisitionId, V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthProbePermit,
    V3ProviderKeyHealthProjection, V3ProviderProbePurpose, V3ProviderSchedulingProjection,
    V3ProviderSchedulingReader,
};
use crate::provider_identity::{V3ProviderIdentityRef, V3ProviderKeyRef};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{
    V3ProviderErrorFingerprint, V3ProviderFailureAction, V3ProviderFailureSessionScope,
    V3ProviderHealthScope, V3ProviderRecoveryKind,
};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// 手动冷却时长上限（24 小时）。这是操作员输入时长的唯一真源。
pub const V3_COOLDOWN_MANUAL_MAX_MS: u64 = 24 * 60 * 60 * 1000;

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
    pub advisory_probe: bool,
    pub cooldown_scope: V3ProviderFailureCooldownScope,
}

impl Default for V3ProviderFailurePolicy {
    fn default() -> Self {
        Self {
            failure_threshold: 1,
            cooldown_ms: 5_000,
            probe_interval_ms: 5_000,
            max_probe_interval_ms: None,
            long_probe_backoff: false,
            until_restart: false,
            advisory_probe: false,
            cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
        }
    }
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderHealthListenerScope {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
    pub scope_fingerprint: String,
}

#[derive(Debug, Clone)]
pub struct V3ProviderHealthStore {
    machine: V3ProviderHealthMachine,
    disabled_providers: BTreeSet<String>,
    persistence_path: Option<PathBuf>,
    persistence_alarm: Arc<RwLock<Option<String>>>,
    availability_generation: Arc<tokio::sync::watch::Sender<u64>>,
}

impl Default for V3ProviderHealthStore {
    fn default() -> Self {
        Self {
            machine: V3ProviderHealthMachine::new(),
            disabled_providers: BTreeSet::new(),
            persistence_path: None,
            persistence_alarm: Arc::new(RwLock::new(None)),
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
    pub fn is_invalid_manual_cooldown(&self) -> bool {
        matches!(self, Self::InvalidManualCooldown(_))
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn default_provider_cooldown_state_path() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rcc")
        .join("state")
        .join("provider-cooldowns.json")
}

fn provider_cooldown_state_path_for_manifest(manifest: &V3Config05ManifestPublished) -> PathBuf {
    if let Ok(path) = std::env::var("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE") {
        return PathBuf::from(path);
    }
    default_provider_cooldown_state_path().with_file_name(format!(
        "provider-cooldowns-{}.json",
        manifest.scope_fingerprint
    ))
}

fn provider_cooldown_state_path_for_listener(
    manifest: &V3Config05ManifestPublished,
    listener: &V3ProviderHealthListenerScope,
) -> PathBuf {
    let listener_count = manifest
        .servers
        .values()
        .filter(|server| server.enabled)
        .count();
    if listener_count <= 1 {
        return provider_cooldown_state_path_for_manifest(manifest);
    }
    let file_name = format!(
        "provider-cooldowns-{}-{}.json",
        manifest.provider_scope_fingerprint, listener.scope_fingerprint
    );
    if let Ok(path) = std::env::var("ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE") {
        let base = PathBuf::from(path);
        let directory = base
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return directory.join(file_name);
    }
    default_provider_cooldown_state_path().with_file_name(file_name)
}

fn failure_kind_from_http_status(status: u16) -> V3ProviderFailureKind {
    classify_v3_provider_http_status(status)
}

fn failure_kind_from_fingerprint(
    fingerprint: Option<&V3ProviderErrorFingerprint>,
) -> Option<V3ProviderFailureKind> {
    fingerprint
        .map(|fp| fp.http_status)
        .filter(|status| *status >= 400)
        .map(failure_kind_from_http_status)
}

fn failure_kind_from_action(action: &V3ProviderFailureAction) -> V3ProviderFailureKind {
    if let Some(kind) = failure_kind_from_fingerprint(action.failure_fingerprint.as_ref()) {
        return kind;
    }
    let code = action.class_code.to_ascii_lowercase();
    if code.contains("billing") || code.contains("quota") || code.contains("balance") {
        return V3ProviderFailureKind::QuotaBilling;
    }
    if code.contains("auth") || code.contains("forbidden") || code.contains("unauthorized") {
        return V3ProviderFailureKind::Auth;
    }
    if code.contains("rate") || code.contains("throttle") || code.contains("429") {
        return V3ProviderFailureKind::RateLimit;
    }
    if code.contains("timeout")
        || code.contains("transport")
        || code.contains("connect")
        || code.contains("reset")
        || code.contains("dns")
    {
        return V3ProviderFailureKind::TransientTransport;
    }
    if code.contains("semantic")
        || code.contains("tool")
        || code.contains("invalid")
        || code.contains("parse")
    {
        return V3ProviderFailureKind::ProviderSemantic;
    }
    match action.recovery {
        routecodex_v3_error::V3ProviderRecoveryKind::NotProviderHealth
        | routecodex_v3_error::V3ProviderRecoveryKind::HealthNeutralTransient => {
            V3ProviderFailureKind::HealthNeutral
        }
        routecodex_v3_error::V3ProviderRecoveryKind::IrrecoverableGlobalCooldown => {
            V3ProviderFailureKind::Auth
        }
        routecodex_v3_error::V3ProviderRecoveryKind::RecoverableCounted => {
            V3ProviderFailureKind::ProviderServer
        }
    }
}

fn failure_kind_from_signature(signature: Option<&str>) -> V3ProviderFailureKind {
    let Some(signature) = signature else {
        return V3ProviderFailureKind::ProviderServer;
    };
    let lower = signature.to_ascii_lowercase();
    if lower.contains("429") || lower.contains("rate") || lower.contains("throttle") {
        return V3ProviderFailureKind::RateLimit;
    }
    if lower.contains("401")
        || lower.contains("403")
        || lower.contains("auth")
        || lower.contains("forbidden")
    {
        return V3ProviderFailureKind::Auth;
    }
    if lower.contains("402") || lower.contains("billing") || lower.contains("quota") {
        return V3ProviderFailureKind::QuotaBilling;
    }
    if lower.contains("408") || lower.contains("timeout") || lower.contains("transport") {
        return V3ProviderFailureKind::TransientTransport;
    }
    if lower.contains("semantic") || lower.contains("tool") || lower.contains("parse") {
        return V3ProviderFailureKind::ProviderSemantic;
    }
    V3ProviderFailureKind::ProviderServer
}

fn session_key_for_scope(scope: &V3ProviderFailureSessionScope) -> V3ProviderHealthSessionKey {
    V3ProviderHealthSessionKey {
        server_id: scope.server_id().to_string(),
        routing_group: scope.routing_group().to_string(),
        session_id: scope.session_id().to_string(),
    }
}

fn health_key(
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> V3ProviderHealthKey {
    V3ProviderHealthKey::provider_key_model(provider_id, interface_id, auth_alias, model_id)
}

fn blocked_scopes_for_projection(
    projection: &V3ProviderHealthProjection,
    disabled: bool,
) -> Vec<String> {
    let mut scopes = Vec::new();
    if disabled {
        scopes.push("provider_disabled".to_string());
    }
    if !projection.available {
        let label = match &projection.state {
            V3ProviderHealthRecordState::Cooling { .. } => "provider_cooldown_probe_pending",
            V3ProviderHealthRecordState::Probing { .. } => "provider_cooldown_probe_pending",
            V3ProviderHealthRecordState::Blocked {
                source: V3ProviderBlockSource::Manual,
                ..
            } => "provider_manual_block",
            V3ProviderHealthRecordState::Blocked {
                source: V3ProviderBlockSource::AutoUntilRestart,
                ..
            } => "provider_blocked_until_restart",
            V3ProviderHealthRecordState::Healthy => "provider_health_unavailable",
        };
        scopes.push(label.to_string());
    }
    scopes
}

fn state_label(projection: &V3ProviderHealthProjection) -> String {
    match &projection.state {
        V3ProviderHealthRecordState::Healthy => "healthy".to_string(),
        V3ProviderHealthRecordState::Cooling { .. } => "cooling".to_string(),
        V3ProviderHealthRecordState::Probing { .. } => "probing".to_string(),
        V3ProviderHealthRecordState::Blocked { .. } => "blocked".to_string(),
    }
}

fn failure_streak(projection: &V3ProviderHealthProjection) -> u32 {
    projection.failure_streak
}

fn record_state_reason(state: &V3ProviderHealthRecordState) -> Option<String> {
    match state {
        V3ProviderHealthRecordState::Blocked { reason, .. } => Some(reason.clone()),
        V3ProviderHealthRecordState::Cooling { failure_kind, .. } => {
            Some(format!("cooling:{failure_kind:?}"))
        }
        V3ProviderHealthRecordState::Probing { failure_kind, .. } => {
            Some(format!("probing:{failure_kind:?}"))
        }
        V3ProviderHealthRecordState::Healthy => None,
    }
}

fn key_matches(
    key: &V3ProviderHealthKey,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> bool {
    key.provider_id == provider_id
        && key.interface_id == interface_id
        && auth_alias.is_none_or(|alias| key.auth_alias.as_deref() == Some(alias))
        && model_id.is_none_or(|model| key.model_id.as_deref() == Some(model))
}

impl V3ProviderHealthStore {
    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        let path = provider_cooldown_state_path_for_manifest(manifest);
        Self::from_manifest_internal(manifest, Some(path))
    }

    pub fn from_manifest_for_listener(
        manifest: &V3Config05ManifestPublished,
        listener: &V3ProviderHealthListenerScope,
    ) -> Self {
        let path = provider_cooldown_state_path_for_listener(manifest, listener);
        Self::from_manifest_internal(manifest, Some(path))
    }

    pub fn from_manifest_without_persistence(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_internal(manifest, None)
    }

    pub fn from_manifest_with_persistence_path(
        manifest: &V3Config05ManifestPublished,
        persistence_path: PathBuf,
    ) -> Self {
        Self::from_manifest_internal(manifest, Some(persistence_path))
    }

    fn from_manifest_internal(
        manifest: &V3Config05ManifestPublished,
        persistence_path: Option<PathBuf>,
    ) -> Self {
        let disabled_providers = manifest
            .providers
            .values()
            .filter(|provider| {
                !provider.enabled
                    || provider
                        .health
                        .as_ref()
                        .is_some_and(|health| !health.enabled)
            })
            .map(|provider| provider.id.clone())
            .collect::<BTreeSet<_>>();
        let now_ms = now_unix_ms();
        let mut alarm = None;
        let machine = match persistence_path.as_ref() {
            Some(path) => match std::fs::read(path) {
                Ok(bytes) => {
                    match serde_json::from_slice::<V3ProviderHealthPersistenceFile>(&bytes) {
                        Ok(file) => match V3ProviderHealthMachine::load_persisted(file, now_ms) {
                            Ok(machine) => machine,
                            Err(error) => {
                                alarm = Some(error);
                                V3ProviderHealthMachine::new()
                            }
                        },
                        Err(error) => {
                            alarm = Some(format!("provider health persistence reset: {error}"));
                            V3ProviderHealthMachine::new()
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    V3ProviderHealthMachine::new()
                }
                Err(error) => {
                    alarm = Some(format!("provider health persistence read failed: {error}"));
                    V3ProviderHealthMachine::new()
                }
            },
            None => V3ProviderHealthMachine::new(),
        };
        for (key, _) in machine.snapshot_records(now_ms) {
            if disabled_providers.contains(&key.provider_id) {
                machine.remove_record(&key);
            }
        }
        Self {
            machine,
            disabled_providers,
            persistence_path,
            persistence_alarm: Arc::new(RwLock::new(alarm)),
            availability_generation: Arc::new(tokio::sync::watch::channel(0).0),
        }
    }

    pub fn publish_availability_change(&self) {
        let next = self.availability_generation.borrow().wrapping_add(1);
        self.availability_generation.send_replace(next);
    }

    pub fn availability_generation(&self) -> u64 {
        *self.availability_generation.borrow()
    }

    pub fn persistence_alarm(&self) -> Option<String> {
        self.persistence_alarm
            .read()
            .ok()
            .and_then(|alarm| alarm.clone())
    }

    pub fn flush_persistence(&self) -> Result<(), String> {
        let Some(path) = self.persistence_path.as_ref() else {
            return Ok(());
        };
        let now_ms = now_unix_ms();
        let file = self.machine.export_persisted(now_ms);
        let bytes = serde_json::to_vec_pretty(&file)
            .map_err(|error| format!("provider health persistence encode failed: {error}"))?;
        let write_result = (|| -> Result<(), String> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    format!("provider health persistence directory failed: {error}")
                })?;
            }
            let tmp = PathBuf::from(format!("{}.tmp", path.display()));
            std::fs::write(&tmp, bytes)
                .map_err(|error| format!("provider health persistence write failed: {error}"))?;
            std::fs::rename(&tmp, path)
                .map_err(|error| format!("provider health persistence replace failed: {error}"))
        })();
        match &write_result {
            Ok(()) => {
                if let Ok(mut alarm) = self.persistence_alarm.write() {
                    *alarm = None;
                }
            }
            Err(error) => {
                if let Ok(mut alarm) = self.persistence_alarm.write() {
                    *alarm = Some(error.clone());
                }
            }
        }
        write_result
    }

    pub async fn flush_persistence_for_exec(&self) -> Result<(), String> {
        self.flush_persistence()
    }

    fn persist_best_effort(&self) {
        let _ = self.flush_persistence();
    }

    pub fn configured_failure_policy(
        &self,
        _provider_id: &str,
    ) -> Result<V3ProviderFailurePolicy, String> {
        Ok(V3ProviderFailurePolicy::default())
    }

    pub fn interrupt_http_403_streak(
        &self,
        _provider_id: &str,
        _interface_id: &str,
        _auth_alias: &str,
        _model_id: &str,
    ) -> Result<(), String> {
        Ok(())
    }

    fn projection_for_key(
        &self,
        key: &V3ProviderHealthKey,
        now_ms: u64,
    ) -> V3ProviderHealthProjection {
        self.machine.projection(key, now_ms)
    }

    fn availability_from_projection(
        &self,
        key: &V3ProviderHealthKey,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let projection = self.projection_for_key(key, now_ms);
        let disabled = self.disabled_providers.contains(&key.provider_id);
        V3ProviderAvailabilityProjection {
            provider_id: key.provider_id.clone(),
            interface_id: key.interface_id.clone(),
            auth_alias: key.auth_alias.clone(),
            model_id: key.model_id.clone(),
            available: projection.available && !disabled,
            blocked_scopes: blocked_scopes_for_projection(&projection, disabled),
        }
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
        _matched_policy: Option<V3ProviderMatchedPolicyRule<'_>>,
    ) -> Result<V3ProviderKeyHealthProjection, String> {
        let key = health_key(provider_id, interface_id, Some(auth_alias), Some(model_id));
        let kind = failure_kind_from_action(action);
        self.machine.record_failure(&key, kind, now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(key_health_projection(
            &self.projection_for_key(&key, now_ms),
            self.machine.generation_for_key(&key),
        ))
    }

    pub fn record_provider_failure_action_if_cooled_with_matched_policy_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        action: &V3ProviderFailureAction,
        now_ms: u64,
        _matched_policy: Option<V3ProviderMatchedPolicyRule<'_>>,
    ) -> Result<Option<V3ProviderKeyHealthProjection>, String> {
        let key = health_key(provider_id, interface_id, Some(auth_alias), Some(model_id));
        let current = self.projection_for_key(&key, now_ms);
        if matches!(current.state, V3ProviderHealthRecordState::Healthy) {
            return Ok(None);
        }
        let kind = failure_kind_from_action(action);
        self.machine.record_failure(&key, kind, now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(Some(key_health_projection(
            &self.projection_for_key(&key, now_ms),
            self.machine.generation_for_key(&key),
        )))
    }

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
        _matched_policy_id: Option<&str>,
        policy_override: Option<V3ProviderFailurePolicy>,
    ) -> Result<V3ProviderFailureRecord, V3ProviderHealthError> {
        if policy_override.is_some_and(|policy| policy.failure_threshold == u32::MAX) {
            return Ok(V3ProviderFailureRecord {
                scope_label: "session".to_string(),
                provider_key: provider_id.to_string(),
                state: "healthy".to_string(),
                failure_count: 0,
                cooldown_until_ms: None,
                reason: reason.map(ToOwned::to_owned),
            });
        }
        let base = health_key(provider_id, interface_id, auth_alias, model_id);
        let key = base.with_session(session_key_for_scope(failure_session_scope));
        let kind = failure_kind_from_fingerprint(failure_fingerprint.as_ref())
            .or_else(|| {
                policy_override.and_then(|policy| {
                    policy.until_restart.then_some(
                        if reason
                            .is_some_and(|reason| reason.to_ascii_lowercase().contains("billing"))
                        {
                            V3ProviderFailureKind::QuotaBilling
                        } else {
                            V3ProviderFailureKind::Auth
                        },
                    )
                })
            })
            .unwrap_or(V3ProviderFailureKind::ProviderServer);
        let observation = self.machine.record_failure(&key, kind, now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(V3ProviderFailureRecord {
            scope_label: "session".to_string(),
            provider_key: provider_id.to_string(),
            state: format!("{:?}", observation.state).to_ascii_lowercase(),
            failure_count: observation.failure_streak,
            cooldown_until_ms: observation.cooldown_until_ms,
            reason: reason.map(ToOwned::to_owned),
        })
    }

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
        let base = health_key(provider_id, interface_id, auth_alias, model_id);
        let session_key = base.with_session(session_key_for_scope(failure_session_scope));
        let cleared_session = self.machine.record_success(&session_key, now_ms);
        let cleared_base = self.machine.record_success(&base, now_ms);
        if cleared_session || cleared_base {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(())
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
        let key = health_key(provider_id, interface_id, Some(auth_alias), Some(model_id));
        let cleared = self.machine.record_success(&key, now_ms);
        if cleared {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(key_health_projection(
            &self.projection_for_key(&key, now_ms),
            self.machine.generation_for_key(&key),
        ))
    }

    fn probe_permit_to_machine_permit(
        permit: &V3ProviderHealthProbePermit,
    ) -> V3ProviderHealthPermit {
        V3ProviderHealthPermit {
            key: health_key(
                permit.provider_id(),
                permit.interface_id(),
                permit.auth_alias(),
                permit.model_id(),
            ),
            acquisition_id: permit.acquisition_id.raw(),
            expected_generation: permit.expected_generation(),
        }
    }

    pub fn acquire_provider_business_recovery_trial_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthError> {
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        match self.machine.acquire_trial(&key, now_ms) {
            V3ProviderTrialAcquisition::NotRequired => {
                Ok(V3ProviderBusinessRecoveryAcquisition::NotRequired)
            }
            V3ProviderTrialAcquisition::Contended => {
                Ok(V3ProviderBusinessRecoveryAcquisition::Contended)
            }
            V3ProviderTrialAcquisition::Acquired(permit) => {
                let acquisition_id = V3ProbeAcquisitionId::from_raw(permit.acquisition_id);
                let probe_permit = V3ProviderHealthProbePermit::new_with_purpose(
                    provider_id.to_string(),
                    interface_id.to_string(),
                    auth_alias.map(ToOwned::to_owned),
                    model_id.map(ToOwned::to_owned),
                    permit.expected_generation,
                    acquisition_id,
                    V3ProviderProbePurpose::BusinessRecovery,
                );
                self.persist_best_effort();
                self.publish_availability_change();
                Ok(V3ProviderBusinessRecoveryAcquisition::Acquired(
                    probe_permit,
                ))
            }
        }
    }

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
        _scope: Option<&V3ProviderFailureSessionScope>,
        now_ms: u64,
    ) -> Result<bool, V3ProviderHealthError> {
        if permit.purpose() != V3ProviderProbePurpose::BusinessRecovery {
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let machine_permit = Self::probe_permit_to_machine_permit(permit);
        let completed = self.machine.complete_trial_success(&machine_permit, now_ms);
        if completed {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(completed)
    }

    pub fn complete_provider_cooldown_probe_failure_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), V3ProviderHealthError> {
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        self.machine
            .record_failure(&key, V3ProviderFailureKind::ProviderServer, now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(())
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
        if permit.purpose() != V3ProviderProbePurpose::BusinessRecovery {
            return Err(V3ProviderHealthError::ProbePurposeMismatch);
        }
        let machine_permit = Self::probe_permit_to_machine_permit(permit);
        let kind = failure_kind_from_signature(error_signature);
        let observation = self
            .machine
            .complete_trial_failure(&machine_permit, kind, now_ms);
        if observation.is_some() {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(())
    }

    pub fn cancel_provider_cooldown_probe(
        &self,
        permit: &V3ProviderHealthProbePermit,
    ) -> Result<(), V3ProviderHealthError> {
        let machine_permit = Self::probe_permit_to_machine_permit(permit);
        let now_ms = now_unix_ms();
        if self.machine.cancel_trial(&machine_permit, now_ms) {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(())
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
        let key = health_key(provider_id, interface_id, Some(auth_alias), Some(model_id));
        self.machine
            .record_failure(&key, V3ProviderFailureKind::ProviderServer, now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(key_health_projection(
            &self.projection_for_key(&key, now_ms),
            self.machine.generation_for_key(&key),
        ))
    }

    pub fn scheduling_projection_for_key(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> Result<V3ProviderSchedulingProjection, String> {
        self.scheduling_projection_for_key_with_interface(
            V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
            "default",
            priority,
            base_weight,
            now_ms,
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
        let key = health_key(provider_id, interface_id, Some(auth_alias), Some(model_id));
        let projection = self.projection_for_key(&key, now_ms);
        let disabled = self.disabled_providers.contains(provider_id);
        let score_milli = 1000;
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
                .saturating_mul(u64::from(score_milli)),
            available: projection.available && !disabled,
            blocked_scopes: blocked_scopes_for_projection(&projection, disabled),
            score_generation: self.machine.generation_for_key(&key),
        })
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

    pub fn cooldown_until_ms_for_key_with_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        let key = health_key(
            key_ref.provider_id,
            interface_id,
            Some(key_ref.auth_alias),
            Some(key_ref.model_id),
        );
        self.projection_for_key(&key, now_unix_ms())
            .cooldown_until_ms
    }

    pub fn is_manual_cooldown_hold_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        let key = health_key(
            key_ref.provider_id,
            interface_id,
            Some(key_ref.auth_alias),
            Some(key_ref.model_id),
        );
        matches!(
            self.projection_for_key(&key, now_ms).state,
            V3ProviderHealthRecordState::Blocked {
                source: V3ProviderBlockSource::Manual,
                ..
            }
        )
    }

    pub fn has_manual_cooldown_hold_entry_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        self.is_manual_cooldown_hold_for_interface(key_ref, interface_id, now_unix_ms())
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
        let key = health_key(provider_id, interface_id, auth_alias, model_id)
            .with_session(session_key_for_scope(failure_session_scope));
        self.availability_from_projection(&key, now_ms)
    }

    pub fn provider_cooldown_probe_keys(
        &self,
        _now_ms: u64,
        _startup: bool,
    ) -> Result<Vec<crate::V3ProviderCooldownProbeKey>, V3ProviderHealthError> {
        Ok(Vec::new())
    }

    pub fn provider_cooldown_probe_keys_due(
        &self,
        _now_ms: u64,
    ) -> Result<Vec<(String, Option<String>, Option<String>)>, V3ProviderHealthError> {
        Ok(Vec::new())
    }

    pub fn provider_cooldown_probe_keys_with_interface(
        &self,
        _now_ms: u64,
        _startup: bool,
    ) -> Result<Vec<(String, String, Option<String>, Option<String>)>, V3ProviderHealthError> {
        Ok(Vec::new())
    }

    pub fn provider_cooldown_probe_next_deadline_ms(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<u64>, V3ProviderHealthError> {
        self.provider_cooldown_probe_next_deadline_ms_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
        )
    }

    pub fn provider_cooldown_probe_next_deadline_ms_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<Option<u64>, V3ProviderHealthError> {
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        let projection = self.projection_for_key(&key, now_unix_ms());
        Ok(projection.cooldown_until_ms)
    }

    pub fn has_provider_cooldown_probe_pending_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<bool, V3ProviderHealthError> {
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        let projection = self.projection_for_key(&key, now_unix_ms());
        Ok(!matches!(
            projection.state,
            V3ProviderHealthRecordState::Healthy
        ))
    }

    pub fn cooldown_entries(&self, now_ms: u64) -> Vec<V3CooldownPoolEntry> {
        let snapshot = self.machine.snapshot_records(now_ms);
        let mut entries = Vec::new();
        for (key, record) in snapshot {
            if matches!(record.state, V3ProviderHealthRecordState::Healthy) {
                continue;
            }
            let (lifecycle_state, kind) = match &record.state {
                V3ProviderHealthRecordState::Cooling { .. } => (
                    V3CooldownLifecycleState::Waiting,
                    V3CooldownEntryKind::Probe,
                ),
                V3ProviderHealthRecordState::Probing { .. } => (
                    V3CooldownLifecycleState::Probing,
                    V3CooldownEntryKind::Probe,
                ),
                V3ProviderHealthRecordState::Blocked {
                    source: V3ProviderBlockSource::Manual,
                    ..
                } => (
                    V3CooldownLifecycleState::Blocked,
                    if key.model_id.is_none() {
                        V3CooldownEntryKind::AuthKey
                    } else {
                        V3CooldownEntryKind::Probe
                    },
                ),
                V3ProviderHealthRecordState::Blocked { .. } => (
                    V3CooldownLifecycleState::Blocked,
                    V3CooldownEntryKind::Probe,
                ),
                V3ProviderHealthRecordState::Healthy => continue,
            };
            let projection = self.projection_for_key(&key, now_ms);
            let until_ms = projection.cooldown_until_ms;
            let remaining_ms = until_ms.map(|until| until.saturating_sub(now_ms) as i64);
            let op_ctx = V3CooldownOpContext {
                kind: Some(kind),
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
                until_ms,
                remaining_ms,
                reason: record_state_reason(&record.state),
                failure_count: Some(record.pending_streak.max(projection.failure_streak)),
                kind: kind.as_str().to_string(),
                available_operations: enabled_cooldown_operations(lifecycle_state, &op_ctx),
            });
        }
        entries
    }

    pub fn remove_cooldown_entry_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _kind: &str,
    ) -> Result<bool, V3ProviderHealthError> {
        let now_ms = now_unix_ms();
        let snapshot = self.machine.snapshot_records(now_ms);
        let mut removed = false;
        for (key, record) in snapshot {
            if key_matches(&key, provider_id, interface_id, auth_alias, model_id)
                && !matches!(record.state, V3ProviderHealthRecordState::Healthy)
            {
                removed |= self.machine.remove_record(&key);
            }
        }
        if removed {
            self.persist_best_effort();
            self.publish_availability_change();
        }
        Ok(removed)
    }

    pub fn add_cooldown_entry_for_interface(
        &self,
        identity: V3ProviderIdentityRef<'_>,
        interface_id: &str,
        kind: &str,
        duration_ms: u64,
        now_ms: u64,
    ) -> Result<u64, V3ProviderHealthError> {
        let V3ProviderIdentityRef {
            provider_id,
            auth_alias,
            model_id,
        } = identity;
        let provider_id = provider_id.trim();
        if provider_id.is_empty() {
            return Err(V3ProviderHealthError::InvalidManualCooldown(
                "provider_id must not be empty".to_string(),
            ));
        }
        let parsed_kind = V3CooldownEntryKind::parse(kind).ok_or_else(|| {
            V3ProviderHealthError::InvalidManualCooldown(
                "manual cooldown kind must be auth_key or probe".to_string(),
            )
        })?;
        if matches!(parsed_kind, V3CooldownEntryKind::Session) {
            return Err(V3ProviderHealthError::InvalidManualCooldown(
                "manual cooldown only supports auth_key or probe".to_string(),
            ));
        }
        if !(1..=V3_COOLDOWN_MANUAL_MAX_MS).contains(&duration_ms) {
            return Err(V3ProviderHealthError::InvalidManualCooldown(format!(
                "duration_ms must be within 1..={V3_COOLDOWN_MANUAL_MAX_MS}"
            )));
        }
        let model_id = match parsed_kind {
            V3CooldownEntryKind::AuthKey => None,
            V3CooldownEntryKind::Probe => model_id,
            V3CooldownEntryKind::Session => unreachable!(),
        };
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        self.machine
            .set_manual_block(&key, "manual_cooldown", now_ms);
        self.persist_best_effort();
        self.publish_availability_change();
        Ok(now_ms.saturating_add(duration_ms))
    }

    pub fn trigger_probe_now_for_interface(
        &self,
        _provider_id: &str,
        _interface_id: &str,
        _auth_alias: Option<&str>,
        _model_id: Option<&str>,
        _now_ms: u64,
    ) -> Result<bool, V3ProviderHealthError> {
        Ok(false)
    }
}

impl V3ProviderSchedulingReader for V3ProviderHealthStore {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let V3ProviderKeyRef {
            provider_id,
            auth_alias,
            model_id,
        } = key_ref;
        self.scheduling_projection_for_key_with_interface(
            key_ref,
            interface_id,
            priority,
            base_weight,
            now_ms,
        )
        .unwrap_or_else(|_| V3ProviderSchedulingProjection {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli: 0,
            base_weight,
            effective_weight_milli: 0,
            available: false,
            blocked_scopes: vec!["provider_key_health_projection_failed".to_string()],
            score_generation: 0,
        })
    }

    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        self.scheduling_projection_for_key_with_interface(
            V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
            "default",
            priority,
            base_weight,
            now_ms,
        )
        .unwrap_or_else(|_| V3ProviderSchedulingProjection {
            provider_id: provider_id.to_string(),
            interface_id: "default".to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli: 0,
            base_weight,
            effective_weight_milli: 0,
            available: false,
            blocked_scopes: vec!["provider_key_health_projection_failed".to_string()],
            score_generation: 0,
        })
    }

    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        self.cooldown_until_ms_for_key_with_interface(key_ref, interface_id)
    }

    fn scheduling_is_manual_hold_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        self.is_manual_cooldown_hold_for_interface(key_ref, interface_id, now_ms)
    }

    fn scheduling_has_manual_hold_entry_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        self.has_manual_cooldown_hold_entry_for_interface(key_ref, interface_id)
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
        let key = health_key(provider_id, interface_id, auth_alias, model_id);
        self.availability_from_projection(&key, now_ms)
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

fn key_health_projection(
    projection: &V3ProviderHealthProjection,
    score_generation: u64,
) -> V3ProviderKeyHealthProjection {
    V3ProviderKeyHealthProjection {
        provider_id: projection.key.provider_id.clone(),
        interface_id: projection.key.interface_id.clone(),
        auth_alias: projection.key.auth_alias.clone().unwrap_or_default(),
        model_id: projection.key.model_id.clone().unwrap_or_default(),
        score_milli: 1000,
        failure_streak: failure_streak(projection),
        success_streak: 0,
        cooldown: matches!(
            projection.state,
            V3ProviderHealthRecordState::Cooling { .. }
                | V3ProviderHealthRecordState::Probing { .. }
        ),
        cooldown_until_ms: projection.cooldown_until_ms,
        available: projection.available,
        score_generation,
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
