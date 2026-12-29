use crate::provider_failure_runtime_policy::{
    v3_relay_provider_candidate_key_parts, V3ProviderFailureRuntimeHealth,
};
use routecodex_v3_config::table_fsm::decide_one;
use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    V3ProviderFailureAction, V3ProviderFailureRecord, V3ProviderKeyHealthProjection,
    V3ProviderRecoveryKind,
};

#[derive(Debug, Clone, Copy)]
struct DeferredHealthStateRule {
    cooldown: Option<bool>,
    available: Option<bool>,
    state: &'static str,
}

// @table:decisions object=DeferredHealthState module=failure-policy
const DEFERRED_HEALTH_STATE_RULES: &[DeferredHealthStateRule] = &[
    DeferredHealthStateRule {
        cooldown: Some(true),
        available: None,
        state: "cooldown",
    },
    DeferredHealthStateRule {
        cooldown: Some(false),
        available: Some(false),
        state: "blocked",
    },
    DeferredHealthStateRule {
        cooldown: Some(false),
        available: Some(true),
        state: "provider_failure_observed",
    },
];

fn deferred_health_state(
    projection: &V3ProviderKeyHealthProjection,
) -> Result<&'static str, String> {
    decide_one(
        DEFERRED_HEALTH_STATE_RULES,
        |row| {
            row.cooldown.is_none_or(|c| c == projection.cooldown)
                && row.available.is_none_or(|a| a == projection.available)
        },
        |row| row.state,
    )
    .map_err(|error| format!("deferred health state table conflict: {error:?}"))
}

impl V3ProviderFailureRuntimeHealth {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn defer_provider_health_action(
        &self,
        _scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        now_ms: u64,
        action: &V3ProviderFailureAction,
        observed_http_failure: bool,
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
            record.state = deferred_health_state(&projection)?.into();
            record.failure_count = projection.failure_streak;
            record.cooldown_until_ms = projection.cooldown_until_ms;
            return Ok(record);
        }
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::NotProviderHealth
                | V3ProviderRecoveryKind::HealthNeutralTransient
        ) {
            return Ok(record);
        }
        let (Some(auth_alias), Some(model_id)) = (auth_alias, model_id) else {
            return Err(
                "provider observation requires a complete provider/interface/auth/model identity"
                    .into(),
            );
        };
        let now_ms = self.observation_now_ms(now_ms);
        if let Some(cooled) = self
            .store
            .record_provider_failure_action_if_cooled_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                action,
                now_ms,
            )?
        {
            record.state = deferred_health_state(&cooled)?.into();
            record.failure_count = cooled.failure_streak;
            record.cooldown_until_ms = cooled.cooldown_until_ms;
            return Ok(record);
        }
        let projection = self.store.record_provider_failure_action_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            action,
            now_ms,
        )?;
        record.state = deferred_health_state(&projection)?.into();
        record.failure_count = projection.failure_streak;
        record.cooldown_until_ms = projection.cooldown_until_ms;
        Ok(record)
    }
}
