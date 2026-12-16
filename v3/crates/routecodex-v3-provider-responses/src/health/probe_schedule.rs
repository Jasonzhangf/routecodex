use super::{
    persistence, runtime_projection, V3ProviderHealthError, V3ProviderHealthState,
    V3ProviderHealthStore,
};
use crate::global_cooldown::V3ProviderCorrelationKey;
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
        if let (Some(alias), Some(model)) = (auth_alias, model_id) {
            let corr_key = V3ProviderCorrelationKey {
                provider_id: provider_id.to_string(),
                interface_id: interface_id.to_string(),
                model_id: model.to_string(),
            };
            let configured_count = state
                .configured_provider_key_counts
                .get(provider_id)
                .copied()
                .unwrap_or(0);
            if let Some(corr) = state.provider_correlations.get(&corr_key) {
                if corr.stage >= 1 {
                    if corr.active_trial_acquisition_id.is_some()
                        || corr.cooldown_until_ms.is_some_and(|d| d > now_ms)
                        || corr.next_trial_at_ms.is_some_and(|d| d > now_ms)
                    {
                        return Ok(V3ProviderBusinessRecoveryAcquisition::Contended);
                    }
                    let all_keys_tested =
                        configured_count > 0 && corr.tested_trial_keys.len() >= configured_count;
                    if !all_keys_tested && corr.tested_trial_keys.iter().any(|k| k == alias) {
                        return Ok(V3ProviderBusinessRecoveryAcquisition::Contended);
                    }
                    let acquisition_id = V3ProbeAcquisitionId::allocate()?;
                    let expected_generation = state
                        .adaptive_history
                        .get(&provider_cooldown_probe_key_for_interface(
                            provider_id,
                            interface_id,
                            Some(alias),
                            Some(model),
                        ))
                        .map_or(0, |history| history.score_generation);
                    let business_cooldown_until_ms = corr.cooldown_until_ms;
                    let corr_mut = state
                        .provider_correlations
                        .get_mut(&corr_key)
                        .expect("provider correlation must remain under write lock");
                    if all_keys_tested {
                        corr_mut.tested_trial_keys.clear();
                    }
                    corr_mut.active_trial_auth_alias = Some(alias.to_string());
                    corr_mut.active_trial_acquisition_id = Some(acquisition_id.raw());
                    persist_cooldown_state(state);
                    let mut permit = V3ProviderHealthProbePermit::new_with_purpose(
                        provider_id.to_string(),
                        interface_id.to_string(),
                        Some(alias.to_string()),
                        Some(model.to_string()),
                        expected_generation,
                        acquisition_id,
                        V3ProviderProbePurpose::BusinessRecovery,
                    )
                    .with_provider_correlation_trial();
                    permit.business_cooldown_until_ms = business_cooldown_until_ms;
                    return Ok(V3ProviderBusinessRecoveryAcquisition::Acquired(permit));
                }
            }
        }
        let key = provider_cooldown_probe_key_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        );
        if runtime_projection::retire_expired_timer_cooldown_if_due(&mut state, &key, now_ms) {
            persist_cooldown_state(state);
            return Ok(V3ProviderBusinessRecoveryAcquisition::NotRequired);
        }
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
        if !probe_state.requires_business_trial {
            return Ok(
                if probe_state
                    .blocked_until_ms
                    .is_some_and(|deadline| deadline > now_ms)
                {
                    V3ProviderBusinessRecoveryAcquisition::Contended
                } else {
                    V3ProviderBusinessRecoveryAcquisition::NotRequired
                },
            );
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
                probe_state.requires_business_trial
                    && probe_state.active_probe.is_none()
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
        persist_cooldown_state(state);
        self.publish_availability_change();
        Ok(())
    }
}

pub(super) fn release_probe_acquisition(
    state: &mut V3ProviderHealthState,
    permit: &V3ProviderHealthProbePermit,
) -> bool {
    if permit.is_provider_correlation_trial() {
        let Some(model_id) = permit.model_id() else {
            return false;
        };
        let corr_key = V3ProviderCorrelationKey {
            provider_id: permit.provider_id().to_string(),
            interface_id: permit.interface_id().to_string(),
            model_id: model_id.to_string(),
        };
        let Some(corr) = state.provider_correlations.get_mut(&corr_key) else {
            return false;
        };
        if corr.active_trial_acquisition_id != Some(permit.acquisition_id.raw()) {
            return false;
        }
        corr.active_trial_auth_alias = None;
        corr.active_trial_acquisition_id = None;
        return true;
    }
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
