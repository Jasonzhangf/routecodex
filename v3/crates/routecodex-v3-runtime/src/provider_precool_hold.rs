type V3PrecoolIdentity = routecodex_v3_provider_responses::V3ProviderCooldownProbeKey;
#[cfg(test)]
type V3PrecoolProbeKeyResult =
    Result<Vec<(String, String, Option<String>, Option<String>)>, String>;

#[derive(Debug)]
struct V3DeferredHealthAction {
    ticket: crate::provider_action_gate::V3ProviderActionRecoveryTicket,
}

fn precool_identity(
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
) -> V3PrecoolIdentity {
    V3PrecoolIdentity {
        provider_id: provider_id.into(),
        interface_id: interface_id.into(),
        auth_alias: auth_alias.map(str::to_owned),
        model_id: model_id.map(str::to_owned),
    }
}

impl V3ProviderFailureRuntimeHealth {
    fn apply_precool_availability(
        &self,
        projection: &mut V3ProviderAvailabilityProjection,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) {
        let identity = precool_identity(provider_id, interface_id, auth_alias, model_id);
        match self.precool.lock() {
            Ok(pending) if pending.contains_key(&identity) => {
                projection.available = false;
                projection
                    .blocked_scopes
                    .push("provider_pre_cool_observation".into());
            }
            Err(_) => {
                projection.available = false;
                projection
                    .blocked_scopes
                    .push("provider_pre_cool_control_unavailable".into());
            }
            _ => {}
        }
    }

    fn defer_provider_health_action(
        &self,
        scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        now_ms: u64,
        action: &V3ProviderFailureAction,
        observed_http_failure: bool,
        matched_policy_id: Option<&str>,
        policy: Option<V3ProviderFailurePolicy>,
        _minimum_delay_ms: u64,
    ) -> Result<V3ProviderFailureRecord, String> {
        let provider_key = v3_relay_provider_candidate_key_parts(
            provider_id,
            Some(interface_id),
            auth_alias,
            model_id,
        );
        let mut record = V3ProviderFailureRecord {
            scope_label: provider_key.clone(),
            provider_key,
            state: "healthy".into(),
            failure_count: 0,
            cooldown_until_ms: None,
            reason: reason.map(str::to_owned),
        };
        if observed_http_failure
            && matches!(
                action.recovery,
                V3ProviderRecoveryKind::RecoverableCounted
                    | V3ProviderRecoveryKind::IrrecoverableGlobalCooldown
            )
        {
            let (Some(auth_alias), Some(model_id)) = (auth_alias, model_id) else {
                return Err(
                    "provider HTTP error observation requires a complete provider/interface/auth/model identity"
                        .into(),
                );
            };
            let projection = self.store.record_provider_failure_action_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                action,
                self.observation_now_ms(now_ms),
            )?;
            record.state = if projection.cooldown {
                "cooldown"
            } else {
                "provider_failure_observed"
            }
            .into();
            record.failure_count = projection.failure_streak;
            record.cooldown_until_ms = projection.cooldown_until_ms;
            if projection.cooldown {
                let mut pending = self.precool.lock().map_err(|error| error.to_string())?;
                if let Some(previous) = pending.remove(&precool_identity(
                    provider_id,
                    interface_id,
                    Some(auth_alias),
                    Some(model_id),
                )) {
                    self.action_gate.record_success(previous.ticket.key())?;
                }
            }
            return Ok(record);
        }
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::NotProviderHealth
                | V3ProviderRecoveryKind::HealthNeutralTransient
        ) {
            return Ok(record);
        }
        if auth_alias.is_none() || model_id.is_none() {
            return Err(
                "provider observation requires a complete provider/interface/auth/model identity"
                    .into(),
            );
        }
        let identity = precool_identity(provider_id, interface_id, auth_alias, model_id);
        let mut pending = self.precool.lock().map_err(|error| error.to_string())?;
        let mut late_action = action.clone();
        if let Some(policy) = policy {
            late_action = V3ProviderFailureAction::recoverable("provider_failure");
            late_action.failure_fingerprint = action.failure_fingerprint.clone();
            late_action.failure_threshold = policy.failure_threshold;
            late_action.cooldown_ms = policy.cooldown_ms;
            late_action.long_probe_backoff = policy.long_probe_backoff;
        }
        if let Some(cooled) = self
            .store
            .record_provider_failure_action_if_cooled_with_matched_policy_for_interface(
                provider_id,
                interface_id,
                auth_alias.unwrap(),
                model_id.unwrap(),
                &late_action,
                now_ms,
                matched_policy_id
                    .zip(policy)
                    .map(|(policy_id, override_policy)| {
                        routecodex_v3_provider_responses::V3ProviderMatchedPolicyRule {
                            policy_id,
                            failure_threshold: override_policy.failure_threshold,
                            cooldown_ms: override_policy.cooldown_ms,
                        }
                    }),
            )?
        {
            // The failure is already retained by the typed Error event. Do
            // not shadow the active recovery owner; count it exactly once.
            if let Some(previous) = pending.remove(&identity) {
                self.action_gate.record_success(previous.ticket.key())?;
            }
            record.state = "cooldown".into();
            record.failure_count = cooled.failure_streak;
            record.cooldown_until_ms = cooled.cooldown_until_ms;
            return Ok(record);
        }
        drop(pending);
        let now_ms = self.observation_now_ms(now_ms);
        if let Some(policy) = policy {
            let mut record = self
                .store
                .record_provider_failure_in_session_with_matched_policy_for_interface(
                    scope,
                    provider_id,
                    interface_id,
                    auth_alias,
                    model_id,
                    reason,
                    action.failure_fingerprint.clone(),
                    now_ms,
                    matched_policy_id,
                    Some(policy),
                )
                .map_err(|error| error.to_string())?;
            record.state = if record.cooldown_until_ms.is_some() {
                "cooldown"
            } else {
                "provider_failure_observed"
            }.into();
            return Ok(record);
        }
        let projection = self.store.record_provider_failure_action_for_interface(
            provider_id, interface_id, auth_alias.unwrap(), model_id.unwrap(), action, now_ms,
        )?;
        record.state = if projection.cooldown { "cooldown" } else { "provider_failure_observed" }.into();
        record.failure_count = projection.failure_streak;
        record.cooldown_until_ms = projection.cooldown_until_ms;
        Ok(record)
    }

    #[cfg(test)]
    fn precool_probe_keys(
        &self,
    ) -> V3PrecoolProbeKeyResult {
        let pending = self.precool.lock().map_err(|error| error.to_string())?;
        Ok(pending
            .keys()
            .map(|key| {
                (
                    key.provider_id.clone(),
                    key.interface_id.clone(),
                    key.auth_alias.clone(),
                    key.model_id.clone(),
                )
            })
            .collect())
    }
}
