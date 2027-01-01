//! Thin allowlisted mutex shell holding per-provider `ProviderHealthState`,
//! cooldown expiry timestamps, session affinity pins, and pool rotation cursors.
//!
//! All state transitions delegate directly to `PROVIDER_HEALTH_TRANSITIONS`
//! via `pipeline_runtime::operators::fsm::transition_reduce`.

use pipeline_runtime::operators::fsm;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use v4_ontology::sealed::ProviderId;
use v4_ontology::states::{
    ProviderHealthEvent, ProviderHealthState, PROVIDER_HEALTH_TRANSITIONS,
};

pub const DEFAULT_COOLDOWN_MS: u64 = 30_000;
const COOLDOWN_LADDER_MS: &[u64] = &[30_000, 60_000, 180_000, 300_000];

type HealthEntry = (ProviderHealthState, Option<Instant>, u32);
type AffinityPin = (ProviderId, String, String);
type ScopedCooldownKey = (String, String);

fn mark_scoped_cooldown(
    map: &Mutex<HashMap<ScopedCooldownKey, Instant>>,
    provider_id: &ProviderId,
    scope: &str,
    duration_ms: u64,
) {
    let key = (provider_id.as_str().to_owned(), scope.to_owned());
    let mut guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
    if duration_ms == 0 {
        guard.remove(&key);
    } else if let Some(until) = Instant::now().checked_add(Duration::from_millis(duration_ms)) {
        guard.insert(key, until);
    }
}

fn is_scoped_cooldown_active(
    map: &Mutex<HashMap<ScopedCooldownKey, Instant>>,
    provider_id: &ProviderId,
    scope: &str,
) -> bool {
    let now = Instant::now();
    let mut guard = map.lock().unwrap_or_else(|poison| poison.into_inner());
    guard.retain(|_, until| now < *until);
    guard.contains_key(&(provider_id.as_str().to_owned(), scope.to_owned()))
}

/// Single-writer runtime store tracking cyclic health state, cooldown expiry,
/// per-key/per-model cooldowns, session affinity pins, and monotonic round-robin cursors.
pub struct HealthStore {
    cooldown: Duration,
    states: Mutex<HashMap<String, HealthEntry>>,
    key_cooldowns: Mutex<HashMap<ScopedCooldownKey, Instant>>,
    model_unavailable: Mutex<HashMap<ScopedCooldownKey, Instant>>,
    pins: Mutex<HashMap<String, AffinityPin>>,
    rotation_counters: Mutex<HashMap<String, Arc<AtomicUsize>>>,
}

impl HealthStore {
    pub fn new() -> Self {
        Self::with_cooldown_ms(DEFAULT_COOLDOWN_MS)
    }

    pub fn with_cooldown_ms(cooldown_ms: u64) -> Self {
        Self {
            cooldown: Duration::from_millis(cooldown_ms),
            states: Mutex::new(HashMap::new()),
            key_cooldowns: Mutex::new(HashMap::new()),
            model_unavailable: Mutex::new(HashMap::new()),
            pins: Mutex::new(HashMap::new()),
            rotation_counters: Mutex::new(HashMap::new()),
        }
    }

    pub fn mark_key_cooldown(&self, provider_id: &ProviderId, key_alias: &str, duration_ms: u64) {
        mark_scoped_cooldown(&self.key_cooldowns, provider_id, key_alias, duration_ms);
    }

    pub fn is_key_cooling_down(&self, provider_id: &ProviderId, key_alias: &str) -> bool {
        is_scoped_cooldown_active(&self.key_cooldowns, provider_id, key_alias)
    }

    pub fn mark_model_unavailable(&self, provider_id: &ProviderId, model: &str, duration_ms: u64) {
        mark_scoped_cooldown(&self.model_unavailable, provider_id, model, duration_ms);
    }

    pub fn is_model_unavailable(&self, provider_id: &ProviderId, model: &str) -> bool {
        is_scoped_cooldown_active(&self.model_unavailable, provider_id, model)
    }

    pub fn state(&self, provider_id: &ProviderId) -> ProviderHealthState {
        let mut guard = self
            .states
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some((state, until_opt, streak)) = guard.get(provider_id.as_str()).copied() else {
            return ProviderHealthState::Healthy;
        };
        if state == ProviderHealthState::CoolingDown {
            if let Some(until) = until_opt {
                if Instant::now() >= until {
                    if let Ok(transition) = fsm::transition_reduce(
                        PROVIDER_HEALTH_TRANSITIONS,
                        ProviderHealthState::CoolingDown,
                        ProviderHealthEvent::ProbeElapsed,
                    ) {
                        guard.insert(
                            provider_id.as_str().to_owned(),
                            (transition.to, None, streak),
                        );
                        return transition.to;
                    }
                }
            }
        }
        state
    }

    pub fn cooldown_remaining_ms(&self, provider_id: &ProviderId) -> u64 {
        let guard = self
            .states
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        match guard.get(provider_id.as_str()).copied() {
            Some((ProviderHealthState::CoolingDown, Some(until), _)) => {
                until.saturating_duration_since(Instant::now()).as_millis() as u64
            }
            _ => 0,
        }
    }

    /// Record a failure with escalated cooldown duration floored at `min_cooldown_ms`.
    /// Works across `Healthy`, `Degraded`, `HalfOpenProbe`, and `CoolingDown`.
    pub fn apply_failure_cooldown(
        &self,
        provider_id: &ProviderId,
        min_cooldown_ms: u64,
    ) -> Result<(ProviderHealthState, u64), &'static str> {
        let mut guard = self
            .states
            .lock()
            .map_err(|_| "HEALTH_STORE_LOCK_POISONED")?;
        let (current, _until, prev_streak) = guard
            .get(provider_id.as_str())
            .copied()
            .unwrap_or((ProviderHealthState::Healthy, None, 0));
        let event = if current == ProviderHealthState::HalfOpenProbe {
            ProviderHealthEvent::ProbeFail
        } else {
            ProviderHealthEvent::TripCooldown
        };
        let transition = fsm::transition_reduce(PROVIDER_HEALTH_TRANSITIONS, current, event)?;
        let next_streak = prev_streak.saturating_add(1);
        let idx = (next_streak.saturating_sub(1) as usize).min(COOLDOWN_LADDER_MS.len() - 1);
        let dur_ms = COOLDOWN_LADDER_MS[idx].max(min_cooldown_ms);
        let cooldown_until = Instant::now().checked_add(Duration::from_millis(dur_ms));
        guard.insert(
            provider_id.as_str().to_owned(),
            (transition.to, cooldown_until, next_streak),
        );
        Ok((transition.to, dur_ms))
    }

    pub fn apply_event(
        &self,
        provider_id: &ProviderId,
        event: ProviderHealthEvent,
    ) -> Result<ProviderHealthState, &'static str> {
        let mut guard = self
            .states
            .lock()
            .map_err(|_| "HEALTH_STORE_LOCK_POISONED")?;
        let (current, _, prev_streak) = guard
            .get(provider_id.as_str())
            .copied()
            .unwrap_or((ProviderHealthState::Healthy, None, 0));
        let transition = fsm::transition_reduce(PROVIDER_HEALTH_TRANSITIONS, current, event)?;
        let cooldown_until = if transition.to == ProviderHealthState::CoolingDown {
            Instant::now().checked_add(self.cooldown)
        } else {
            None
        };
        let next_streak = if transition.to == ProviderHealthState::Healthy {
            0
        } else {
            prev_streak
        };
        guard.insert(
            provider_id.as_str().to_owned(),
            (transition.to, cooldown_until, next_streak),
        );
        Ok(transition.to)
    }

    pub fn snapshot(&self) -> Vec<(String, ProviderHealthState)> {
        let guard = self
            .states
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut entries: Vec<(String, ProviderHealthState)> = guard
            .iter()
            .map(|(provider, (state, _, _))| (provider.clone(), *state))
            .collect();
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        entries
    }

    pub fn pinned_route(&self, session_key: &str) -> Option<(ProviderId, String, String)> {
        let guard = self
            .pins
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.get(session_key).cloned()
    }

    pub fn pin_route(
        &self,
        session_key: &str,
        provider_id: ProviderId,
        model: String,
        key_alias: String,
    ) {
        let mut guard = self
            .pins
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.insert(session_key.to_owned(), (provider_id, model, key_alias));
    }

    pub fn clear_pin(&self, session_key: &str) {
        let mut guard = self
            .pins
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.remove(session_key);
    }

    pub fn next_rotation_index(&self, pool: &str) -> usize {
        let counter = {
            let mut guard = self
                .rotation_counters
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            guard
                .entry(pool.to_owned())
                .or_insert_with(|| Arc::new(AtomicUsize::new(0)))
                .clone()
        };
        counter.fetch_add(1, Ordering::Relaxed)
    }
}

impl Default for HealthStore {
    fn default() -> Self {
        Self::new()
    }
}
