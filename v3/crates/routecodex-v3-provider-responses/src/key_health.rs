use crate::provider_identity::V3ProviderKeyRef;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderSchedulingProjection {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: String,
    pub model_id: String,
    pub priority: i32,
    pub effective_priority: i32,
    pub score_milli: u32,
    pub base_weight: u32,
    pub effective_weight_milli: u64,
    pub available: bool,
    pub blocked_scopes: Vec<String>,
    pub score_generation: u64,
}

pub trait V3ProviderSchedulingReader {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let _ = interface_id;
        self.scheduling_projection(
            key_ref.provider_id,
            key_ref.auth_alias,
            key_ref.model_id,
            priority,
            base_weight,
            now_ms,
        )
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
        self.scheduling_projection_for_interface(
            V3ProviderKeyRef::new(provider_id, auth_alias, model_id),
            "default",
            priority,
            base_weight,
            now_ms,
        )
    }

    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> Option<u64> {
        let _ = (key_ref, interface_id);
        None
    }

    fn scheduling_is_manual_hold_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        now_ms: u64,
    ) -> bool {
        let _ = (key_ref, interface_id, now_ms);
        false
    }

    fn scheduling_has_manual_hold_entry_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
    ) -> bool {
        let _ = (key_ref, interface_id);
        false
    }

    fn in_flight_count(&self, provider_id: &str, auth_alias: &str) -> usize {
        let key = format!("{provider_id}:{auth_alias}");
        crate::in_flight_tracker::V3InFlightTracker::process_shared().in_flight(&key)
    }

    fn local_fifo_or_backoff_blocked(&self, provider_id: &str, auth_alias: &str) -> bool {
        let key = format!("{provider_id}:{auth_alias}");
        crate::in_flight_tracker::V3InFlightTracker::process_shared()
            .is_blocked_by_local_fifo_or_backoff(&key)
    }
}

impl V3ProviderSchedulingProjection {
    pub fn new(
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        score_milli: u32,
        base_weight: u32,
    ) -> Self {
        Self {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: auth_alias.to_string(),
            model_id: model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli,
            base_weight,
            effective_weight_milli: u64::from(base_weight.max(1)),
            available: true,
            blocked_scopes: Vec::new(),
            score_generation: 0,
        }
    }
}
