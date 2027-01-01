//! Thin allowlisted mutex shell holding per-provider `ProviderHealthState`.
//!
//! All state transitions delegate directly to `PROVIDER_HEALTH_TRANSITIONS`
//! via `pipeline_runtime::operators::fsm::transition_reduce`.

use pipeline_runtime::operators::fsm;
use std::collections::HashMap;
use std::sync::Mutex;
use v4_ontology::sealed::ProviderId;
use v4_ontology::states::{
    ProviderHealthEvent, ProviderHealthState, PROVIDER_HEALTH_TRANSITIONS,
};

/// Single-writer runtime store tracking cyclic health state per provider.
pub struct HealthStore {
    states: Mutex<HashMap<String, ProviderHealthState>>,
}

impl HealthStore {
    pub fn new() -> Self {
        Self {
            states: Mutex::new(HashMap::new()),
        }
    }

    pub fn state(&self, provider_id: &ProviderId) -> ProviderHealthState {
        let guard = self
            .states
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard
            .get(provider_id.as_str())
            .copied()
            .unwrap_or(ProviderHealthState::Healthy)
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
        let current = guard
            .get(provider_id.as_str())
            .copied()
            .unwrap_or(ProviderHealthState::Healthy);
        let transition = fsm::transition_reduce(PROVIDER_HEALTH_TRANSITIONS, current, event)?;
        guard.insert(provider_id.as_str().to_owned(), transition.to);
        Ok(transition.to)
    }

    pub fn snapshot(&self) -> Vec<(String, ProviderHealthState)> {
        let guard = self
            .states
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut entries: Vec<(String, ProviderHealthState)> = guard
            .iter()
            .map(|(provider, state)| (provider.clone(), *state))
            .collect();
        entries.sort_by(|(a, _), (b, _)| a.cmp(b));
        entries
    }
}

impl Default for HealthStore {
    fn default() -> Self {
        Self::new()
    }
}
