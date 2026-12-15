use super::{persistence, V3ProviderHealthError, V3ProviderHealthState, V3ProviderHealthStore};
use crate::key_health::{
    V3ProbeAcquisitionId, V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthProbePermit,
    V3ProviderProbePurpose,
};
use crate::provider_cooldown_probe::{
    provider_cooldown_probe_key_for_interface, resolve_provider_cooldown_probe_key_for_interface,
};
use persistence::persist_cooldown_state;

pub type V3ProviderCooldownProbeKey = (String, Option<String>, Option<String>);
pub type V3ProviderCooldownProbeKeyWithInterface = (String, String, Option<String>, Option<String>);

impl V3ProviderHealthStore {
    /// Let one genuine business attempt own an expired recovery episode.
    /// Selection reads stay non-mutating; only the selected attempt calls this.
    pub fn acquire_provider_business_recovery_trial_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthError> {
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        let Some(probe_state) = state.provider_cooldown_probes.get(&key) else {
            return Ok(V3ProviderBusinessRecoveryAcquisition::NotRequired);
        };
        if auth_alias.is_none()
            || model_id.is_none()
            || probe_state.blocked_until_ms.is_none()
            || probe_state.cooldown_cause
                == Some(crate::global_cooldown::V3ProviderCooldownFailureClass::RateLimit)
        {
            return Ok(V3ProviderBusinessRecoveryAcquisition::NotRequired);
        }
        let post_trial_permits = usize::from(probe_state.active_probe.is_some()) + 1;
        if routecodex_v3_config::ontology::check_cooldown_trial_permit_count(post_trial_permits)
            .is_err()
            || probe_state
                .blocked_until_ms
                .is_some_and(|deadline| deadline > now_ms)
            || probe_state
                .next_probe_at_ms
                .is_some_and(|deadline| deadline > now_ms)
        {
            return Ok(V3ProviderBusinessRecoveryAcquisition::Contended);
        }
        let business_cooldown_until_ms = probe_state.blocked_until_ms;
        let acquisition_id = V3ProbeAcquisitionId::allocate()?;
        let probe_state = state
            .provider_cooldown_probes
            .get_mut(&key)
            .expect("selected recovery episode must remain present under the health lock");
        probe_state.active_probe = Some(acquisition_id);
        let expected_generation = state
            .adaptive_history
            .get(&key)
            .map_or(0, |history| history.score_generation);
        persist_cooldown_state(state);
        let mut permit = V3ProviderHealthProbePermit::new_with_purpose(
            provider_id.to_string(),
            key.interface_id.clone(),
            auth_alias.map(str::to_string),
            key.model_id.clone(),
            expected_generation,
            acquisition_id,
            V3ProviderProbePurpose::BusinessRecovery,
        );
        permit.business_cooldown_until_ms = business_cooldown_until_ms;
        Ok(V3ProviderBusinessRecoveryAcquisition::Acquired(permit))
    }

    /// provider 级冷却中、冷却已到期且 probe 到期的 provider 列表
    /// （(provider_id, auth_alias, model_id)）。
    #[allow(clippy::type_complexity)]
    pub fn provider_cooldown_probe_keys(
        &self,
        now_ms: u64,
        startup: bool,
    ) -> Result<Vec<V3ProviderCooldownProbeKey>, V3ProviderHealthError> {
        Ok(self
            .provider_cooldown_probe_keys_with_interface(now_ms, startup)?
            .into_iter()
            .map(|(provider_id, _, auth_alias, model_id)| (provider_id, auth_alias, model_id))
            .collect())
    }

    #[allow(clippy::type_complexity)]
    pub fn provider_cooldown_probe_keys_with_interface(
        &self,
        now_ms: u64,
        startup: bool,
    ) -> Result<Vec<V3ProviderCooldownProbeKeyWithInterface>, V3ProviderHealthError> {
        let state = self
            .state
            .read()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        Ok(state
            .provider_cooldown_probes
            .iter()
            .filter(|(_, probe_state)| {
                probe_state.active_probe.is_none()
                    && probe_state.blocked_until_ms.is_some()
                    && (startup
                        || probe_state
                            .next_probe_at_ms
                            .is_some_and(|next_probe_at_ms| next_probe_at_ms <= now_ms))
            })
            .map(|(key, probe_state)| {
                (
                    key.provider_id.clone(),
                    key.interface_id.clone(),
                    key.auth_alias.clone(),
                    probe_state.probe_model_id.clone(),
                )
            })
            .collect())
    }

    pub fn provider_cooldown_probe_keys_due(
        &self,
        now_ms: u64,
    ) -> Result<Vec<V3ProviderCooldownProbeKey>, V3ProviderHealthError> {
        self.provider_cooldown_probe_keys(now_ms, false)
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
        let state = self
            .state
            .read()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        let key = resolve_provider_cooldown_probe_key_for_interface(
            &state.provider_cooldown_probes,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        Ok(state
            .provider_cooldown_probes
            .get(&key)
            .filter(|probe_state| probe_state.active_probe.is_none())
            .and_then(|probe_state| probe_state.next_probe_at_ms))
    }

    pub fn has_provider_cooldown_probe_pending(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<bool, V3ProviderHealthError> {
        self.has_provider_cooldown_probe_pending_for_interface(
            provider_id,
            "default",
            auth_alias,
            model_id,
        )
    }

    pub fn has_provider_cooldown_probe_pending_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> Result<bool, V3ProviderHealthError> {
        let state = self
            .state
            .read()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        Ok(state
            .provider_cooldown_probes
            .iter()
            .any(|(key, probe_state)| {
                key.provider_id == provider_id
                    && key.interface_id == interface_id
                    && key.auth_alias.as_deref() == auth_alias
                    && (key.model_id.as_deref() == model_id || key.model_id.is_none())
                    && (probe_state.active_probe.is_some()
                        || probe_state.next_probe_at_ms.is_some()
                        || probe_state.blocked_until_ms.is_some())
            }))
    }

    /// Release this acquisition without changing health or its stored schedule.
    pub fn cancel_provider_cooldown_probe(
        &self,
        permit: &V3ProviderHealthProbePermit,
    ) -> Result<(), V3ProviderHealthError> {
        let mut state = self
            .state
            .write()
            .map_err(|error| V3ProviderHealthError::Poisoned(error.to_string()))?;
        if !release_probe_acquisition(&mut state, permit) {
            return Ok(());
        }
        drop(state);
        self.publish_availability_change();
        Ok(())
    }
}

pub(super) fn release_probe_acquisition(
    state: &mut V3ProviderHealthState,
    permit: &V3ProviderHealthProbePermit,
) -> bool {
    // Use the acquired key exactly; never resolve an old permit onto a new scope.
    let key = provider_cooldown_probe_key_for_interface(
        permit.provider_id(),
        permit.interface_id(),
        permit.auth_alias(),
        permit.model_id(),
    );
    let Some(probe) = state.provider_cooldown_probes.get_mut(&key) else {
        return false;
    };
    if probe.active_probe != Some(permit.acquisition_id) {
        return false;
    }
    probe.active_probe = None;
    true
}
