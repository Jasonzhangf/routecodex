use crate::provider_failure_runtime_policy::{
    v3_relay_provider_candidate_key_parts, V3ProviderFailureRuntimeHealth,
};
use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    V3ProviderFailureAction, V3ProviderFailurePolicy, V3ProviderFailureRecord,
    V3ProviderRecoveryKind,
};

impl V3ProviderFailureRuntimeHealth {
    pub(crate) fn defer_provider_health_action(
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
            return Ok(record);
        }
        if matched_policy_id.is_none()
            && policy.is_none()
            && matches!(
                action.recovery,
                V3ProviderRecoveryKind::NotProviderHealth
                    | V3ProviderRecoveryKind::HealthNeutralTransient
            )
        {
            return Ok(record);
        }
        if auth_alias.is_none() || model_id.is_none() {
            return Err(
                "provider observation requires a complete provider/interface/auth/model identity"
                    .into(),
            );
        }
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
            record.state = if cooled.cooldown {
                "cooldown"
            } else {
                "provider_failure_observed"
            }
            .into();
            record.failure_count = cooled.failure_streak;
            record.cooldown_until_ms = cooled.cooldown_until_ms;
            return Ok(record);
        }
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
            }
            .into();
            return Ok(record);
        }
        let projection = self.store.record_provider_failure_action_for_interface(
            provider_id,
            interface_id,
            auth_alias.unwrap(),
            model_id.unwrap(),
            action,
            now_ms,
        )?;
        record.state = if projection.cooldown {
            "cooldown"
        } else {
            "provider_failure_observed"
        }
        .into();
        record.failure_count = projection.failure_streak;
        record.cooldown_until_ms = projection.cooldown_until_ms;
        Ok(record)
    }
}
