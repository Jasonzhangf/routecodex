use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

const PERSISTENCE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum V3ProviderFailureKind {
    Auth,
    QuotaBilling,
    RateLimit,
    TransientTransport,
    ProviderServer,
    ProviderSemantic,
    HealthNeutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderAttemptMode {
    Reselect,
    RetrySame,
    Project,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderAttemptPolicy {
    pub mode: V3ProviderAttemptMode,
    pub max_attempts: u32,
    pub backoff_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderHealthAction {
    Ignore,
    CountCooldown,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderFailureScope {
    SelfKey,
    Parent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderCooldownPolicy {
    pub failure_threshold: u32,
    pub base_ms: u64,
    pub multiplier: u32,
    pub max_ms: u64,
}

impl V3ProviderCooldownPolicy {
    pub const fn none() -> Self {
        Self {
            failure_threshold: u32::MAX,
            base_ms: 0,
            multiplier: 1,
            max_ms: 0,
        }
    }

    pub fn duration_ms(self, backoff_level: u32) -> u64 {
        if self.base_ms == 0 {
            return 0;
        }
        let mut duration = self.base_ms;
        for _ in 0..backoff_level {
            duration = duration.saturating_mul(u64::from(self.multiplier.max(1)));
            if duration >= self.max_ms {
                return self.max_ms;
            }
        }
        duration.min(self.max_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderProjectionPolicy {
    ProviderFailure,
    PreserveOriginal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderFailureDispositionRow {
    pub kind: V3ProviderFailureKind,
    pub attempt: V3ProviderAttemptPolicy,
    pub health: V3ProviderHealthAction,
    pub scope: V3ProviderFailureScope,
    pub cooldown: V3ProviderCooldownPolicy,
    pub projection: V3ProviderProjectionPolicy,
}

const fn reselect_policy() -> V3ProviderAttemptPolicy {
    V3ProviderAttemptPolicy {
        mode: V3ProviderAttemptMode::Reselect,
        max_attempts: 1,
        backoff_ms: 0,
    }
}

// @table:decisions object=ProviderFailureDisposition module=provider-health
#[rustfmt::skip]
pub const V3_PROVIDER_FAILURE_DISPOSITION_TABLE: &[V3ProviderFailureDispositionRow] = &[
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::Auth,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::Block,
        scope: V3ProviderFailureScope::Parent,
        cooldown: V3ProviderCooldownPolicy::none(),
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::QuotaBilling,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::Block,
        scope: V3ProviderFailureScope::Parent,
        cooldown: V3ProviderCooldownPolicy::none(),
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::RateLimit,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::CountCooldown,
        scope: V3ProviderFailureScope::SelfKey,
        cooldown: V3ProviderCooldownPolicy {
            failure_threshold: 1,
            base_ms: 15_000,
            multiplier: 2,
            max_ms: 3_600_000,
        },
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::TransientTransport,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::CountCooldown,
        scope: V3ProviderFailureScope::SelfKey,
        cooldown: V3ProviderCooldownPolicy {
            failure_threshold: 3,
            base_ms: 5_000,
            multiplier: 2,
            max_ms: 300_000,
        },
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::ProviderServer,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::CountCooldown,
        scope: V3ProviderFailureScope::SelfKey,
        cooldown: V3ProviderCooldownPolicy {
            failure_threshold: 3,
            base_ms: 10_000,
            multiplier: 2,
            max_ms: 600_000,
        },
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::ProviderSemantic,
        attempt: reselect_policy(),
        health: V3ProviderHealthAction::CountCooldown,
        scope: V3ProviderFailureScope::SelfKey,
        cooldown: V3ProviderCooldownPolicy {
            failure_threshold: 3,
            base_ms: 30_000,
            multiplier: 2,
            max_ms: 1_800_000,
        },
        projection: V3ProviderProjectionPolicy::ProviderFailure,
    },
    V3ProviderFailureDispositionRow {
        kind: V3ProviderFailureKind::HealthNeutral,
        attempt: V3ProviderAttemptPolicy {
            mode: V3ProviderAttemptMode::Project,
            max_attempts: 0,
            backoff_ms: 0,
        },
        health: V3ProviderHealthAction::Ignore,
        scope: V3ProviderFailureScope::SelfKey,
        cooldown: V3ProviderCooldownPolicy::none(),
        projection: V3ProviderProjectionPolicy::PreserveOriginal,
    },
];

pub fn v3_provider_failure_disposition(
    kind: V3ProviderFailureKind,
) -> &'static V3ProviderFailureDispositionRow {
    V3_PROVIDER_FAILURE_DISPOSITION_TABLE
        .iter()
        .find(|row| row.kind == kind)
        .expect("provider failure disposition table must be exhaustive")
}

pub fn classify_v3_provider_http_status(status: u16) -> V3ProviderFailureKind {
    match status {
        401 => V3ProviderFailureKind::Auth,
        402 => V3ProviderFailureKind::QuotaBilling,
        403 => V3ProviderFailureKind::Auth,
        429 => V3ProviderFailureKind::RateLimit,
        408 => V3ProviderFailureKind::TransientTransport,
        500..=599 => V3ProviderFailureKind::ProviderServer,
        400..=499 => V3ProviderFailureKind::HealthNeutral,
        _ => V3ProviderFailureKind::HealthNeutral,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ProviderHealthSessionKey {
    pub server_id: String,
    pub routing_group: String,
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ProviderHealthKey {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
    pub session: Option<V3ProviderHealthSessionKey>,
}

impl V3ProviderHealthKey {
    pub fn provider_key_model(
        provider_id: impl Into<String>,
        interface_id: impl Into<String>,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            interface_id: interface_id.into(),
            auth_alias: auth_alias.map(str::to_owned),
            model_id: model_id.map(str::to_owned),
            session: None,
        }
    }

    pub fn with_session(&self, session: V3ProviderHealthSessionKey) -> Self {
        let mut key = self.clone();
        key.session = Some(session);
        key
    }

    fn without_session(&self) -> Self {
        let mut key = self.clone();
        key.session = None;
        key
    }

    fn provider_interface_parent(&self) -> Self {
        Self {
            provider_id: self.provider_id.clone(),
            interface_id: self.interface_id.clone(),
            auth_alias: None,
            model_id: None,
            session: None,
        }
    }

    fn ancestors(&self) -> Vec<Self> {
        let mut keys = vec![self.clone()];
        let without_session = self.without_session();
        if without_session != *self {
            keys.push(without_session);
        }
        if self.auth_alias.is_some() || self.model_id.is_some() {
            let parent = self.provider_interface_parent();
            if !keys.contains(&parent) {
                keys.push(parent);
            }
        }
        keys
    }

    fn observation_target(&self, scope: V3ProviderFailureScope) -> Self {
        match scope {
            V3ProviderFailureScope::SelfKey => self.clone(),
            V3ProviderFailureScope::Parent => self.without_session(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ProviderBlockSource {
    Manual,
    AutoUntilRestart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum V3ProviderHealthRecordState {
    Healthy,
    Cooling {
        until_ms: u64,
        failure_kind: V3ProviderFailureKind,
        streak: u32,
        backoff_level: u32,
    },
    Probing {
        failure_kind: V3ProviderFailureKind,
        streak: u32,
        backoff_level: u32,
        trial_acquisition_id: Option<u64>,
    },
    Blocked {
        source: V3ProviderBlockSource,
        failure_kind: Option<V3ProviderFailureKind>,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderHealthRecord {
    pub state: V3ProviderHealthRecordState,
    pub pending_failure_kind: Option<V3ProviderFailureKind>,
    pub pending_streak: u32,
    pub pending_backoff_level: u32,
    pub generation: u64,
    pub updated_at_ms: u64,
}

impl Default for V3ProviderHealthRecord {
    fn default() -> Self {
        Self {
            state: V3ProviderHealthRecordState::Healthy,
            pending_failure_kind: None,
            pending_streak: 0,
            pending_backoff_level: 0,
            generation: 0,
            updated_at_ms: 0,
        }
    }
}

impl V3ProviderHealthRecord {
    fn bump(&mut self, now_ms: u64) {
        self.generation = self.generation.saturating_add(1);
        self.updated_at_ms = now_ms;
    }

    fn clear_pending(&mut self) {
        self.pending_failure_kind = None;
        self.pending_streak = 0;
        self.pending_backoff_level = 0;
    }

    fn normalize(&mut self, now_ms: u64) {
        let next = match &self.state {
            V3ProviderHealthRecordState::Cooling {
                until_ms,
                failure_kind,
                streak,
                backoff_level,
            } if *until_ms <= now_ms => Some(V3ProviderHealthRecordState::Probing {
                failure_kind: *failure_kind,
                streak: *streak,
                backoff_level: *backoff_level,
                trial_acquisition_id: None,
            }),
            _ => None,
        };
        if let Some(state) = next {
            self.state = state;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderHealthProjection {
    pub key: V3ProviderHealthKey,
    pub available: bool,
    pub state: V3ProviderHealthRecordState,
    pub failure_kind: Option<V3ProviderFailureKind>,
    pub failure_streak: u32,
    pub backoff_level: u32,
    pub cooldown_until_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderHealthPermit {
    pub key: V3ProviderHealthKey,
    pub acquisition_id: u64,
    pub expected_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ProviderTrialAcquisition {
    NotRequired,
    Acquired(V3ProviderHealthPermit),
    Contended,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderFailureObservation {
    pub disposition: V3ProviderFailureDispositionRow,
    pub state: V3ProviderHealthRecordState,
    pub failure_streak: u32,
    pub cooldown_until_ms: Option<u64>,
    pub blocked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderHealthPersistenceFile {
    pub schema_version: u32,
    pub records: Vec<(V3ProviderHealthKey, V3ProviderHealthRecord)>,
}

#[derive(Debug, Default)]
struct V3ProviderHealthMachineInner {
    records: BTreeMap<V3ProviderHealthKey, V3ProviderHealthRecord>,
}

#[derive(Debug, Clone)]
pub struct V3ProviderHealthMachine {
    inner: Arc<RwLock<V3ProviderHealthMachineInner>>,
    next_acquisition_id: Arc<AtomicU64>,
}

impl Default for V3ProviderHealthMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl V3ProviderHealthMachine {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(V3ProviderHealthMachineInner::default())),
            next_acquisition_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn load_persisted(
        file: V3ProviderHealthPersistenceFile,
        now_ms: u64,
    ) -> Result<Self, String> {
        if file.schema_version != PERSISTENCE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported provider health schema {}",
                file.schema_version
            ));
        }
        let machine = Self::new();
        {
            let mut inner = machine.inner.write().expect("health lock poisoned");
            for (key, mut record) in file.records {
                record.normalize(now_ms);
                match &record.state {
                    V3ProviderHealthRecordState::Blocked {
                        source: V3ProviderBlockSource::AutoUntilRestart,
                        ..
                    } => {
                        inner.records.remove(&key);
                        continue;
                    }
                    V3ProviderHealthRecordState::Probing {
                        failure_kind,
                        streak,
                        backoff_level,
                        ..
                    } => {
                        let row = v3_provider_failure_disposition(*failure_kind);
                        let until_ms =
                            now_ms.saturating_add(row.cooldown.duration_ms(*backoff_level));
                        record.state = V3ProviderHealthRecordState::Cooling {
                            until_ms,
                            failure_kind: *failure_kind,
                            streak: *streak,
                            backoff_level: *backoff_level,
                        };
                    }
                    _ => {}
                }
                inner.records.insert(key, record);
            }
        }
        Ok(machine)
    }

    pub fn export_persisted(&self, now_ms: u64) -> V3ProviderHealthPersistenceFile {
        let inner = self.inner.read().expect("health lock poisoned");
        let records = inner
            .records
            .iter()
            .filter_map(|(key, record)| {
                let mut record = record.clone();
                record.normalize(now_ms);
                match record.state {
                    V3ProviderHealthRecordState::Healthy
                        if record.pending_failure_kind.is_none() =>
                    {
                        None
                    }
                    V3ProviderHealthRecordState::Blocked {
                        source: V3ProviderBlockSource::AutoUntilRestart,
                        ..
                    } => None,
                    _ => Some((key.clone(), record)),
                }
            })
            .collect();
        V3ProviderHealthPersistenceFile {
            schema_version: PERSISTENCE_SCHEMA_VERSION,
            records,
        }
    }

    pub fn projection(&self, key: &V3ProviderHealthKey, now_ms: u64) -> V3ProviderHealthProjection {
        let mut inner = self.inner.write().expect("health lock poisoned");
        for ancestor in key.ancestors() {
            if let Some(record) = inner.records.get_mut(&ancestor) {
                record.normalize(now_ms);
            }
        }
        let constraints = effective_constraints(&inner.records, key, now_ms);
        constraints.into_projection(key)
    }

    pub fn record_failure(
        &self,
        key: &V3ProviderHealthKey,
        kind: V3ProviderFailureKind,
        now_ms: u64,
    ) -> V3ProviderFailureObservation {
        let disposition = *v3_provider_failure_disposition(kind);
        let mut inner = self.inner.write().expect("health lock poisoned");
        let target = key.observation_target(disposition.scope);
        let record = inner.records.entry(target).or_default();
        record.normalize(now_ms);

        if matches!(record.state, V3ProviderHealthRecordState::Blocked { .. }) {
            return observation_for_record(disposition, record);
        }

        match disposition.health {
            V3ProviderHealthAction::Ignore => {}
            V3ProviderHealthAction::Block => {
                record.state = V3ProviderHealthRecordState::Blocked {
                    source: V3ProviderBlockSource::AutoUntilRestart,
                    failure_kind: Some(kind),
                    reason: format!("auto_blocked:{kind:?}"),
                };
                record.clear_pending();
                record.bump(now_ms);
            }
            V3ProviderHealthAction::CountCooldown => {
                let threshold = disposition.cooldown.failure_threshold.max(1);
                match &mut record.state {
                    V3ProviderHealthRecordState::Cooling {
                        until_ms,
                        failure_kind,
                        streak,
                        backoff_level,
                    } => {
                        if *failure_kind == kind {
                            *streak = streak.saturating_add(1);
                        } else {
                            *failure_kind = kind;
                            *streak = 1;
                            *backoff_level = 0;
                        }
                        let extended =
                            now_ms.saturating_add(disposition.cooldown.duration_ms(*backoff_level));
                        *until_ms = (*until_ms).max(extended);
                        record.bump(now_ms);
                    }
                    V3ProviderHealthRecordState::Probing {
                        failure_kind,
                        streak,
                        backoff_level,
                        ..
                    } => {
                        let next_level = backoff_level.saturating_add(1);
                        let until_ms =
                            now_ms.saturating_add(disposition.cooldown.duration_ms(next_level));
                        let next_streak = if *failure_kind == kind {
                            streak.saturating_add(1)
                        } else {
                            1
                        };
                        record.state = V3ProviderHealthRecordState::Cooling {
                            until_ms,
                            failure_kind: kind,
                            streak: next_streak,
                            backoff_level: next_level,
                        };
                        record.clear_pending();
                        record.bump(now_ms);
                    }
                    V3ProviderHealthRecordState::Healthy => {
                        if record.pending_failure_kind == Some(kind) {
                            record.pending_streak = record.pending_streak.saturating_add(1);
                        } else {
                            record.pending_failure_kind = Some(kind);
                            record.pending_streak = 1;
                            record.pending_backoff_level = 0;
                        }
                        if record.pending_streak >= threshold {
                            let streak = record.pending_streak;
                            let backoff_level = record.pending_backoff_level;
                            let until_ms = now_ms
                                .saturating_add(disposition.cooldown.duration_ms(backoff_level));
                            record.state = V3ProviderHealthRecordState::Cooling {
                                until_ms,
                                failure_kind: kind,
                                streak,
                                backoff_level,
                            };
                            record.clear_pending();
                        }
                        record.bump(now_ms);
                    }
                    V3ProviderHealthRecordState::Blocked { .. } => unreachable!(),
                }
            }
        }
        observation_for_record(disposition, record)
    }

    pub fn record_success(&self, key: &V3ProviderHealthKey, now_ms: u64) -> bool {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let Some(record) = inner.records.get_mut(key) else {
            return true;
        };
        record.normalize(now_ms);
        match &record.state {
            V3ProviderHealthRecordState::Healthy => {
                if record.pending_failure_kind.take().is_some() {
                    record.clear_pending();
                    record.bump(now_ms);
                }
                true
            }
            V3ProviderHealthRecordState::Probing {
                trial_acquisition_id: None,
                ..
            } => true,
            V3ProviderHealthRecordState::Probing { .. }
            | V3ProviderHealthRecordState::Cooling { .. }
            | V3ProviderHealthRecordState::Blocked { .. } => false,
        }
    }

    pub fn acquire_trial(
        &self,
        key: &V3ProviderHealthKey,
        now_ms: u64,
    ) -> V3ProviderTrialAcquisition {
        self.acquire_trial_with_id(key, None, now_ms)
    }

    /// Acquire one half-open trial while allowing the caller (the Runtime
    /// permit bridge) to supply the process-local acquisition id. The id is
    /// still validated against generation and the Probing record, so a stale
    /// or foreign permit cannot complete the trial.
    pub fn acquire_trial_with_id(
        &self,
        key: &V3ProviderHealthKey,
        acquisition_id: Option<u64>,
        now_ms: u64,
    ) -> V3ProviderTrialAcquisition {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let ancestors = key.ancestors();
        for ancestor in &ancestors {
            if let Some(record) = inner.records.get_mut(ancestor) {
                record.normalize(now_ms);
            }
        }
        let constraints = effective_constraints(&inner.records, key, now_ms);
        match constraints {
            EffectiveConstraint::Healthy { .. } => return V3ProviderTrialAcquisition::NotRequired,
            EffectiveConstraint::Blocked { .. } | EffectiveConstraint::Cooling { .. } => {
                return V3ProviderTrialAcquisition::Contended;
            }
            EffectiveConstraint::Probing { record_key, .. } => {
                let record = inner
                    .records
                    .get_mut(&record_key)
                    .expect("probing key must exist");
                let V3ProviderHealthRecordState::Probing {
                    trial_acquisition_id,
                    ..
                } = &mut record.state
                else {
                    return V3ProviderTrialAcquisition::Contended;
                };
                if trial_acquisition_id.is_some() {
                    return V3ProviderTrialAcquisition::Contended;
                }
                let acquisition_id = acquisition_id
                    .unwrap_or_else(|| self.next_acquisition_id.fetch_add(1, Ordering::Relaxed));
                if acquisition_id == 0 {
                    return V3ProviderTrialAcquisition::Contended;
                }
                *trial_acquisition_id = Some(acquisition_id);
                record.bump(now_ms);
                V3ProviderTrialAcquisition::Acquired(V3ProviderHealthPermit {
                    key: record_key,
                    acquisition_id,
                    expected_generation: record.generation,
                })
            }
        }
    }

    pub fn complete_trial_success(&self, permit: &V3ProviderHealthPermit, now_ms: u64) -> bool {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let Some(record) = inner.records.get_mut(&permit.key) else {
            return false;
        };
        let matches = record.generation == permit.expected_generation
            && matches!(
                &record.state,
                V3ProviderHealthRecordState::Probing {
                    trial_acquisition_id: Some(acquisition_id),
                    ..
                } if *acquisition_id == permit.acquisition_id
            );
        if !matches {
            return false;
        }
        record.state = V3ProviderHealthRecordState::Healthy;
        record.clear_pending();
        record.bump(now_ms);
        true
    }

    pub fn complete_trial_failure(
        &self,
        permit: &V3ProviderHealthPermit,
        kind: V3ProviderFailureKind,
        now_ms: u64,
    ) -> Option<V3ProviderFailureObservation> {
        let disposition = *v3_provider_failure_disposition(kind);
        let mut inner = self.inner.write().expect("health lock poisoned");
        let record = inner.records.get_mut(&permit.key)?;
        let (existing_streak, existing_level, existing_kind) = match &record.state {
            V3ProviderHealthRecordState::Probing {
                failure_kind,
                streak,
                backoff_level,
                trial_acquisition_id: Some(acquisition_id),
            } if record.generation == permit.expected_generation
                && *acquisition_id == permit.acquisition_id =>
            {
                (*streak, *backoff_level, *failure_kind)
            }
            _ => return None,
        };
        match disposition.health {
            V3ProviderHealthAction::Ignore => {
                if let V3ProviderHealthRecordState::Probing {
                    trial_acquisition_id,
                    ..
                } = &mut record.state
                {
                    *trial_acquisition_id = None;
                }
                record.bump(now_ms);
            }
            V3ProviderHealthAction::Block => {
                record.state = V3ProviderHealthRecordState::Blocked {
                    source: V3ProviderBlockSource::AutoUntilRestart,
                    failure_kind: Some(kind),
                    reason: format!("auto_blocked:{kind:?}"),
                };
                record.clear_pending();
                record.bump(now_ms);
            }
            V3ProviderHealthAction::CountCooldown => {
                let next_level = existing_level.saturating_add(1);
                let streak = if existing_kind == kind {
                    existing_streak.saturating_add(1)
                } else {
                    1
                };
                let until_ms = now_ms.saturating_add(disposition.cooldown.duration_ms(next_level));
                record.state = V3ProviderHealthRecordState::Cooling {
                    until_ms,
                    failure_kind: kind,
                    streak,
                    backoff_level: next_level,
                };
                record.clear_pending();
                record.bump(now_ms);
            }
        }
        Some(observation_for_record(disposition, record))
    }

    pub fn cancel_trial(&self, permit: &V3ProviderHealthPermit, now_ms: u64) -> bool {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let Some(record) = inner.records.get_mut(&permit.key) else {
            return false;
        };
        let matches = record.generation == permit.expected_generation
            && matches!(
                &record.state,
                V3ProviderHealthRecordState::Probing {
                    trial_acquisition_id: Some(acquisition_id),
                    ..
                } if *acquisition_id == permit.acquisition_id
            );
        if !matches {
            return false;
        }
        if let V3ProviderHealthRecordState::Probing {
            trial_acquisition_id,
            ..
        } = &mut record.state
        {
            *trial_acquisition_id = None;
        }
        record.bump(now_ms);
        true
    }

    pub fn set_manual_block(
        &self,
        key: &V3ProviderHealthKey,
        reason: impl Into<String>,
        now_ms: u64,
    ) {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let record = inner.records.entry(key.without_session()).or_default();
        record.state = V3ProviderHealthRecordState::Blocked {
            source: V3ProviderBlockSource::Manual,
            failure_kind: None,
            reason: reason.into(),
        };
        record.clear_pending();
        record.bump(now_ms);
    }

    pub fn clear_manual_block(&self, key: &V3ProviderHealthKey, now_ms: u64) -> bool {
        let mut inner = self.inner.write().expect("health lock poisoned");
        let parent = key.without_session();
        let Some(record) = inner.records.get_mut(&parent) else {
            return false;
        };
        let is_manual = matches!(
            record.state,
            V3ProviderHealthRecordState::Blocked {
                source: V3ProviderBlockSource::Manual,
                ..
            }
        );
        if !is_manual {
            return false;
        }
        record.state = V3ProviderHealthRecordState::Healthy;
        record.clear_pending();
        record.bump(now_ms);
        true
    }

    pub fn snapshot_records(
        &self,
        now_ms: u64,
    ) -> Vec<(V3ProviderHealthKey, V3ProviderHealthRecord)> {
        let mut inner = self.inner.write().expect("health lock poisoned");
        for record in inner.records.values_mut() {
            record.normalize(now_ms);
        }
        inner
            .records
            .iter()
            .map(|(key, record)| (key.clone(), record.clone()))
            .collect()
    }

    /// Remove one concrete record. Used by the explicit operator release API
    /// and by config-driven clearing; callers remain responsible for their own
    /// key matching policy.
    pub fn remove_record(&self, key: &V3ProviderHealthKey) -> bool {
        self.inner
            .write()
            .expect("health lock poisoned")
            .records
            .remove(key)
            .is_some()
    }

    pub fn generation_for_key(&self, key: &V3ProviderHealthKey) -> u64 {
        self.inner
            .read()
            .expect("health lock poisoned")
            .records
            .iter()
            .filter(|(record_key, _)| {
                key.ancestors()
                    .iter()
                    .any(|ancestor| ancestor == *record_key)
            })
            .map(|(_, record)| record.generation)
            .max()
            .unwrap_or(0)
    }

    pub fn record_count(&self) -> usize {
        self.inner
            .read()
            .expect("health lock poisoned")
            .records
            .len()
    }
}

enum EffectiveConstraint {
    Healthy {
        failure_streak: u32,
    },
    Cooling {
        until_ms: u64,
        failure_kind: V3ProviderFailureKind,
        streak: u32,
        backoff_level: u32,
    },
    Probing {
        record_key: V3ProviderHealthKey,
        failure_kind: V3ProviderFailureKind,
        streak: u32,
        backoff_level: u32,
        trial_in_flight: bool,
    },
    Blocked {
        source: V3ProviderBlockSource,
        reason: String,
        failure_kind: Option<V3ProviderFailureKind>,
    },
}

impl EffectiveConstraint {
    fn into_projection(self, key: &V3ProviderHealthKey) -> V3ProviderHealthProjection {
        match self {
            EffectiveConstraint::Healthy { failure_streak } => V3ProviderHealthProjection {
                key: key.clone(),
                available: true,
                state: V3ProviderHealthRecordState::Healthy,
                failure_kind: None,
                failure_streak,
                backoff_level: 0,
                cooldown_until_ms: None,
            },
            EffectiveConstraint::Cooling {
                until_ms,
                failure_kind,
                streak,
                backoff_level,
            } => V3ProviderHealthProjection {
                key: key.clone(),
                available: false,
                state: V3ProviderHealthRecordState::Cooling {
                    until_ms,
                    failure_kind,
                    streak,
                    backoff_level,
                },
                failure_kind: Some(failure_kind),
                failure_streak: streak,
                backoff_level,
                cooldown_until_ms: Some(until_ms),
            },
            EffectiveConstraint::Probing {
                failure_kind,
                streak,
                backoff_level,
                trial_in_flight,
                ..
            } => V3ProviderHealthProjection {
                key: key.clone(),
                available: !trial_in_flight,
                state: V3ProviderHealthRecordState::Probing {
                    failure_kind,
                    streak,
                    backoff_level,
                    trial_acquisition_id: None,
                },
                failure_kind: Some(failure_kind),
                failure_streak: streak,
                backoff_level,
                cooldown_until_ms: None,
            },
            EffectiveConstraint::Blocked {
                source,
                reason,
                failure_kind,
            } => V3ProviderHealthProjection {
                key: key.clone(),
                available: false,
                state: V3ProviderHealthRecordState::Blocked {
                    source,
                    failure_kind,
                    reason: reason.clone(),
                },
                failure_kind,
                failure_streak: 0,
                backoff_level: 0,
                cooldown_until_ms: None,
            },
        }
    }
}

fn effective_constraints(
    records: &BTreeMap<V3ProviderHealthKey, V3ProviderHealthRecord>,
    key: &V3ProviderHealthKey,
    now_ms: u64,
) -> EffectiveConstraint {
    let mut blocked: Option<EffectiveConstraint> = None;
    let mut cooling: Option<EffectiveConstraint> = None;
    let mut probing: Option<EffectiveConstraint> = None;
    let mut failure_streak = 0;

    for ancestor in key.ancestors() {
        let Some(record) = records.get(&ancestor) else {
            continue;
        };
        match &record.state {
            V3ProviderHealthRecordState::Healthy => {
                failure_streak = failure_streak.max(record.pending_streak);
            }
            V3ProviderHealthRecordState::Cooling {
                until_ms,
                failure_kind,
                streak,
                backoff_level,
            } if *until_ms > now_ms => {
                if cooling.is_none() {
                    cooling = Some(EffectiveConstraint::Cooling {
                        until_ms: *until_ms,
                        failure_kind: *failure_kind,
                        streak: *streak,
                        backoff_level: *backoff_level,
                    });
                }
            }
            V3ProviderHealthRecordState::Cooling { .. } => {}
            V3ProviderHealthRecordState::Probing {
                failure_kind,
                streak,
                backoff_level,
                trial_acquisition_id,
            } => {
                if probing.is_none() {
                    probing = Some(EffectiveConstraint::Probing {
                        record_key: ancestor.clone(),
                        failure_kind: *failure_kind,
                        streak: *streak,
                        backoff_level: *backoff_level,
                        trial_in_flight: trial_acquisition_id.is_some(),
                    });
                }
            }
            V3ProviderHealthRecordState::Blocked {
                source,
                failure_kind,
                reason,
            } => {
                if blocked.is_none() {
                    blocked = Some(EffectiveConstraint::Blocked {
                        source: *source,
                        reason: reason.clone(),
                        failure_kind: *failure_kind,
                    });
                }
            }
        }
    }

    if let Some(blocked) = blocked {
        return blocked;
    }
    if let Some(cooling) = cooling {
        return cooling;
    }
    if let Some(probing) = probing {
        return probing;
    }
    EffectiveConstraint::Healthy { failure_streak }
}

fn observation_for_record(
    disposition: V3ProviderFailureDispositionRow,
    record: &V3ProviderHealthRecord,
) -> V3ProviderFailureObservation {
    match &record.state {
        V3ProviderHealthRecordState::Healthy => V3ProviderFailureObservation {
            disposition,
            state: V3ProviderHealthRecordState::Healthy,
            failure_streak: record.pending_streak,
            cooldown_until_ms: None,
            blocked: false,
        },
        V3ProviderHealthRecordState::Cooling {
            until_ms, streak, ..
        } => V3ProviderFailureObservation {
            disposition,
            state: record.state.clone(),
            failure_streak: *streak,
            cooldown_until_ms: Some(*until_ms),
            blocked: false,
        },
        V3ProviderHealthRecordState::Probing { streak, .. } => V3ProviderFailureObservation {
            disposition,
            state: record.state.clone(),
            failure_streak: *streak,
            cooldown_until_ms: None,
            blocked: false,
        },
        V3ProviderHealthRecordState::Blocked { .. } => V3ProviderFailureObservation {
            disposition,
            state: record.state.clone(),
            failure_streak: 0,
            cooldown_until_ms: None,
            blocked: true,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> V3ProviderHealthKey {
        V3ProviderHealthKey::provider_key_model(
            "provider-a",
            "default",
            Some("key-a"),
            Some("model-a"),
        )
    }

    fn session_key() -> V3ProviderHealthKey {
        key().with_session(V3ProviderHealthSessionKey {
            server_id: "server-a".into(),
            routing_group: "rg".into(),
            session_id: "session-a".into(),
        })
    }

    #[test]
    fn disposition_table_is_exhaustive_and_unique() {
        assert_eq!(V3_PROVIDER_FAILURE_DISPOSITION_TABLE.len(), 7);
        for kind in [
            V3ProviderFailureKind::Auth,
            V3ProviderFailureKind::QuotaBilling,
            V3ProviderFailureKind::RateLimit,
            V3ProviderFailureKind::TransientTransport,
            V3ProviderFailureKind::ProviderServer,
            V3ProviderFailureKind::ProviderSemantic,
            V3ProviderFailureKind::HealthNeutral,
        ] {
            assert_eq!(v3_provider_failure_disposition(kind).kind, kind);
        }
    }

    #[test]
    fn cooldown_policy_applies_exponential_backoff_with_cap() {
        let row = v3_provider_failure_disposition(V3ProviderFailureKind::ProviderServer);
        assert_eq!(row.cooldown.duration_ms(0), 10_000);
        assert_eq!(row.cooldown.duration_ms(1), 20_000);
        assert_eq!(row.cooldown.duration_ms(2), 40_000);
        assert_eq!(row.cooldown.duration_ms(99), 600_000);
    }

    #[test]
    fn failure_threshold_enters_cooling_and_expiry_enters_probing() {
        let machine = V3ProviderHealthMachine::new();
        let key = key();
        for now in [100, 200] {
            let observed = machine.record_failure(&key, V3ProviderFailureKind::ProviderServer, now);
            assert!(!observed.blocked);
            assert_eq!(observed.failure_streak, if now == 100 { 1 } else { 2 });
        }
        assert!(machine.projection(&key, 200).available);
        let observed = machine.record_failure(&key, V3ProviderFailureKind::ProviderServer, 300);
        assert_eq!(observed.cooldown_until_ms, Some(10_300));
        let projection = machine.projection(&key, 300);
        assert!(!projection.available);
        assert_eq!(projection.failure_streak, 3);

        let probing = machine.projection(&key, 10_300);
        assert!(probing.available);
        assert!(matches!(
            probing.state,
            V3ProviderHealthRecordState::Probing { .. }
        ));
    }

    #[test]
    fn half_open_trial_is_single_owner_and_success_recovers() {
        let machine = V3ProviderHealthMachine::new();
        let key = key();
        machine.record_failure(&key, V3ProviderFailureKind::RateLimit, 100);
        let V3ProviderTrialAcquisition::Acquired(permit) = machine.acquire_trial(&key, 15_100)
        else {
            panic!("expected trial acquisition");
        };
        assert_eq!(
            machine.acquire_trial(&key, 15_101),
            V3ProviderTrialAcquisition::Contended
        );
        let projection = machine.projection(&key, 15_101);
        assert!(!projection.available);

        assert!(machine.complete_trial_success(&permit, 15_200));
        assert!(machine.projection(&key, 15_200).available);
        assert!(matches!(
            machine.projection(&key, 15_200).state,
            V3ProviderHealthRecordState::Healthy
        ));
    }

    #[test]
    fn half_open_trial_failure_escalates_backoff() {
        let machine = V3ProviderHealthMachine::new();
        let key = key();
        machine.record_failure(&key, V3ProviderFailureKind::RateLimit, 100);
        let V3ProviderTrialAcquisition::Acquired(permit) = machine.acquire_trial(&key, 15_100)
        else {
            panic!("expected trial acquisition");
        };
        let observed = machine
            .complete_trial_failure(&permit, V3ProviderFailureKind::RateLimit, 15_200)
            .expect("trial must match");
        assert_eq!(observed.cooldown_until_ms, Some(15_200 + 30_000));
        assert_eq!(observed.failure_streak, 2);
    }

    #[test]
    fn auth_and_quota_block_parent_until_restart() {
        let machine = V3ProviderHealthMachine::new();
        let session = session_key();
        machine.record_failure(&session, V3ProviderFailureKind::Auth, 100);
        let projection = machine.projection(&key(), 100);
        assert!(!projection.available);
        assert!(matches!(
            projection.state,
            V3ProviderHealthRecordState::Blocked {
                source: V3ProviderBlockSource::AutoUntilRestart,
                ..
            }
        ));
        assert_eq!(machine.record_count(), 1);
        let persisted = machine.export_persisted(100);
        assert!(persisted.records.is_empty());
    }

    #[test]
    fn session_row_can_only_harden_parent_constraint() {
        let machine = V3ProviderHealthMachine::new();
        let base = key();
        let session = session_key();
        machine.record_failure(&base, V3ProviderFailureKind::RateLimit, 100);
        assert!(!machine.projection(&session, 100).available);
        machine.record_failure(&session, V3ProviderFailureKind::ProviderServer, 100);
        assert!(!machine.projection(&session, 100).available);
        // Session success may clear its local pending streak, but cannot
        // override the parent cooling constraint.
        let _ = machine.record_success(&session, 200);
        assert!(!machine.projection(&session, 200).available);
    }

    #[test]
    fn manual_block_persists_and_can_be_cleared() {
        let machine = V3ProviderHealthMachine::new();
        let key = key();
        machine.set_manual_block(&key, "operator", 100);
        assert!(!machine.projection(&key, 100).available);
        let persisted = machine.export_persisted(100);
        assert_eq!(persisted.records.len(), 1);
        let loaded =
            V3ProviderHealthMachine::load_persisted(persisted, 200).expect("schema must load");
        assert!(!loaded.projection(&key, 200).available);
        assert!(loaded.clear_manual_block(&key, 300));
        assert!(loaded.projection(&key, 300).available);
    }

    #[test]
    fn persisted_cooling_keeps_deadline_and_probing_degrades_to_cooling() {
        let machine = V3ProviderHealthMachine::new();
        let key = key();
        machine.record_failure(&key, V3ProviderFailureKind::RateLimit, 100);
        let V3ProviderTrialAcquisition::Acquired(_) = machine.acquire_trial(&key, 15_100) else {
            panic!("expected trial acquisition");
        };
        let persisted = machine.export_persisted(15_100);
        assert!(matches!(
            persisted.records[0].1.state,
            V3ProviderHealthRecordState::Probing { .. }
        ));
        let loaded =
            V3ProviderHealthMachine::load_persisted(persisted, 20_000).expect("schema must load");
        let projection = loaded.projection(&key, 20_000);
        assert!(!projection.available);
        assert_eq!(projection.cooldown_until_ms, Some(35_000));
    }
}
