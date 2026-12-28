use crate::provider_failure_runtime_policy::{
    relay_error_operator_fault, v3_relay_provider_policy_now_epoch_ms,
    V3ProviderFailureRuntimeHealth, V3RelayErrorOperatorFault, V3SessionGlobalAvailabilityReader,
};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{
    build_v3_provider_failure_action_from_v3_error_02, V3Error01SourceRaised, V3ExternalErrorKind,
    V3ProviderFailureSessionScope,
};
use routecodex_v3_provider_responses::{
    V3ProviderFailureAction, V3ProviderFailureRecord, V3ProviderHealthListenerScope,
    V3ProviderHealthStore, V3ProviderKeyHealthProjection, V3ProviderRecoveryKind,
    V3ProviderSessionAvailabilityReader,
};
use serde_json::Value;

#[cfg(test)]
mod business_recovery_stale_settlement;

pub(crate) fn classify_v3_provider_health_source_via_err02(
    source_projection: Value,
    source: V3Error01SourceRaised,
) -> Result<routecodex_v3_error::V3Error02Classified, V3RelayErrorOperatorFault> {
    let original_source = source.clone();
    crate::operation_runner::run_v3_err02_classified_operator(source_projection, source, None)
        .map(|(_projection, classified)| classified)
        .map_err(|error| {
            relay_error_operator_fault(
                "relay_error_operator_sdk_failure",
                error.message,
                Some(original_source),
            )
        })
}

impl V3ProviderFailureRuntimeHealth {
    pub(crate) fn acquire_business_recovery_trial(
        &self,
        request_control: &crate::execution_control::V3RequestExecutionControl,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<bool, String> {
        request_control
            .acquire_business_recovery_trial(
                &self.store,
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                self.observation_now_ms(now_ms),
            )
            .map_err(|error| error.to_string())
    }

    pub(crate) fn record_provider_success_with_business_recovery(
        &self,
        request_control: &crate::execution_control::V3RequestExecutionControl,
        _receipt: &crate::attempt_receipt::V3AttemptSuccessReceipt,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), String> {
        let recovery_settlement = match (auth_alias, model_id) {
            (Some(auth_alias), Some(model_id)) => request_control
                .settle_business_recovery_success(
                    failure_session_scope,
                    provider_id,
                    interface_id,
                    auth_alias,
                    model_id,
                    self.observation_now_ms(now_ms),
                )
                .map_err(|error| error.to_string())?,
            _ => None,
        };
        if recovery_settlement.is_some() {
            // A current permit settled both scopes atomically. A stale permit
            // must not feed ordinary success accounting into a newer episode.
            return Ok(());
        }
        self.record_provider_success_in_failure_scope_for_interface_inner(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_business_recovery_failure_with_signature(
        &self,
        request_control: &crate::execution_control::V3RequestExecutionControl,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
        has_alternative: bool,
        error_signature: Option<&str>,
    ) -> Result<bool, String> {
        request_control
            .settle_business_recovery_failure_with_signature(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                self.observation_now_ms(now_ms),
                has_alternative,
                error_signature,
            )
            .map_err(|error| error.to_string())
    }

    pub fn from_manifest_for_tests(manifest: &V3Config05ManifestPublished) -> Self {
        let store = V3ProviderHealthStore::from_manifest_without_persistence(manifest);
        Self {
            store,
            probe_owner: Default::default(),
            turn_limits: Default::default(),
            learned_compat: Default::default(),
            observation_clock: None,
        }
    }

    pub fn from_manifest_for_isolated_tests(manifest: &V3Config05ManifestPublished) -> Self {
        let store = V3ProviderHealthStore::from_manifest_without_persistence(manifest);
        Self {
            store,
            probe_owner: Default::default(),
            turn_limits: Default::default(),
            learned_compat: Default::default(),
            observation_clock: None,
        }
    }

    /// Build the runtime health owned by one business listener.
    ///
    /// The listener owns its own store, availability generation, failure and
    /// action state, and recovery scheduler owner.
    pub fn from_manifest_for_listener(
        manifest: &V3Config05ManifestPublished,
        listener: &V3ProviderHealthListenerScope,
    ) -> Self {
        let store = V3ProviderHealthStore::from_manifest_for_listener(manifest, listener);
        Self {
            store,
            probe_owner: Default::default(),
            turn_limits: Default::default(),
            learned_compat: Default::default(),
            observation_clock: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_for_tests(manifest)
    }

    #[cfg(not(test))]
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        let store = V3ProviderHealthStore::from_manifest(manifest);
        Self {
            store,
            probe_owner: Default::default(),
            turn_limits: Default::default(),
            learned_compat: Default::default(),
            observation_clock: None,
        }
    }

    pub(crate) fn record_provider_key_failure_action_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        action: &V3ProviderFailureAction,
        now_ms: u64,
    ) -> Result<Option<V3ProviderKeyHealthProjection>, String> {
        let rate_limit_observation = action
            .failure_fingerprint
            .as_ref()
            .is_some_and(|fingerprint| fingerprint.http_status == 429);
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::NotProviderHealth
                | V3ProviderRecoveryKind::HealthNeutralTransient
        ) && !rate_limit_observation
        {
            return Ok(None);
        }
        let (Some(auth_alias), Some(model_id)) = (auth_alias, model_id) else {
            return Err(format!(
                "provider health action {} requires complete key identity: provider={provider_id} auth_alias={auth_alias:?} model_id={model_id:?}",
                action.class_code
            ));
        };
        self.store
            .record_provider_failure_action_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                action,
                now_ms,
            )
            .map(Some)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record_provider_failure_record_from_classified_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        classified: &routecodex_v3_error::V3Error02Classified,
        now_ms: u64,
    ) -> Result<V3ProviderFailureRecord, String> {
        let source = &classified.source;
        let provider_http_status = source
            .external_error
            .as_ref()
            .filter(|error| {
                matches!(
                    error.kind,
                    V3ExternalErrorKind::Provider | V3ExternalErrorKind::ProviderApplicationEvent
                )
            })
            .and_then(|error| error.status);
        let observed_http_failure =
            provider_http_status.is_some_and(|status| (400..=599).contains(&status));
        let action = build_v3_provider_failure_action_from_v3_error_02(classified);
        self.defer_provider_health_action(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            Some(&source.message),
            now_ms,
            &action,
            observed_http_failure,
        )
    }

    pub(crate) fn record_provider_failure_record_with_action_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        reason: Option<&str>,
        now_ms: u64,
        action: &V3ProviderFailureAction,
    ) -> Result<V3ProviderFailureRecord, String> {
        self.record_provider_key_failure_action_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            action,
            now_ms,
        )?;
        self.store
            .record_provider_failure_in_session_for_interface(
                failure_session_scope,
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                reason,
                None,
                now_ms,
            )
            .map_err(|error| error.to_string())
    }

    fn record_provider_success_in_failure_scope_for_interface_inner(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> Result<(), String> {
        self.store
            .record_provider_success_in_session_for_interface(
                failure_session_scope,
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                self.observation_now_ms(now_ms),
            )
            .map_err(|error| error.to_string())
    }

    pub(crate) fn record_post_commit_provider_stream_failure_from_source_for_interface(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        source: &V3Error01SourceRaised,
    ) -> Result<(), String> {
        let source_projection = serde_json::to_value(source)
            .map_err(|error| format!("serialize Err01 source raised: {error}"))?;
        let (_, classified) = crate::operation_runner::run_v3_err02_classified_operator(
            source_projection,
            source.clone(),
            None,
        )
        .map_err(|error| error.to_string())?;
        let action = build_v3_provider_failure_action_from_v3_error_02(&classified);
        if matches!(
            action.recovery,
            V3ProviderRecoveryKind::NotProviderHealth
                | V3ProviderRecoveryKind::HealthNeutralTransient
        ) {
            return Ok(());
        }
        let now_ms = v3_relay_provider_policy_now_epoch_ms()?;
        self.record_provider_failure_record_with_action_for_interface(
            failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            Some(&source.message),
            now_ms,
            &action,
        )?;
        Ok(())
    }

    pub(crate) fn store(&self) -> V3ProviderHealthStore {
        self.store.clone()
    }

    pub(crate) fn session_bound_availability(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
    ) -> V3SessionGlobalAvailabilityReader {
        V3SessionGlobalAvailabilityReader {
            health: self.clone(),
            session: V3ProviderSessionAvailabilityReader::new(
                self.store.clone(),
                failure_session_scope.clone(),
            ),
        }
    }
}
