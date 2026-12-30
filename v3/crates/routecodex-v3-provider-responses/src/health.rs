//! Stateless provider availability projection.
//!
//! Provider health across requests, cooldowns, recovery trials, persistence and
//! manual blocking were removed. Routing only needs static provider enablement
//! and the request-local failure/failover control owned by Runtime.

use crate::key_health::{V3ProviderSchedulingProjection, V3ProviderSchedulingReader};
use crate::provider_identity::V3ProviderKeyRef;
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{V3ProviderFailureAction, V3ProviderFailureSessionScope};
use serde::Serialize;
use std::collections::BTreeSet;

pub fn provider_correlation_signature(action: &V3ProviderFailureAction) -> String {
    match action.failure_fingerprint.as_ref() {
        Some(fp) => format!(
            "{}:{}:{}:{}",
            fp.http_status, fp.reason_code, fp.provider_code, fp.semantic_signature
        ),
        None => format!("class:{}", action.class_code),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderAvailabilityProjection {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
    pub available: bool,
    pub blocked_scopes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderFailureRecord {
    pub scope_label: String,
    pub provider_key: String,
    pub state: String,
    pub failure_count: u32,
    pub cooldown_until_ms: Option<u64>,
    pub reason: Option<String>,
}

pub trait V3ProviderAvailabilityReader {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let _ = (interface_id, now_ms);
        self.availability(provider_id, auth_alias, model_id, now_ms)
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let _ = now_ms;
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

#[derive(Debug, Clone, Default)]
pub struct V3ProviderAllAvailable;

impl V3ProviderAvailabilityReader for V3ProviderAllAvailable {
    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        V3ProviderAvailabilityProjection {
            provider_id: provider_id.to_string(),
            interface_id: "default".to_string(),
            auth_alias: auth_alias.map(ToOwned::to_owned),
            model_id: model_id.map(ToOwned::to_owned),
            available: true,
            blocked_scopes: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderHealthListenerScope {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
    pub scope_fingerprint: String,
}

#[derive(Debug, Clone, Default)]
pub struct V3ProviderHealthStore {
    disabled_providers: BTreeSet<String>,
}

impl V3ProviderHealthStore {
    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_internal(manifest)
    }

    pub fn from_manifest_for_listener(
        manifest: &V3Config05ManifestPublished,
        _listener: &V3ProviderHealthListenerScope,
    ) -> Self {
        Self::from_manifest_internal(manifest)
    }

    pub fn from_manifest_without_persistence(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_internal(manifest)
    }

    fn from_manifest_internal(manifest: &V3Config05ManifestPublished) -> Self {
        Self {
            disabled_providers: manifest
                .providers
                .values()
                .filter(|provider| !provider.enabled)
                .map(|provider| provider.id.clone())
                .collect(),
        }
    }

    fn is_available(&self, provider_id: &str) -> bool {
        !self.disabled_providers.contains(provider_id)
    }

    fn availability_projection(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
    ) -> V3ProviderAvailabilityProjection {
        let available = self.is_available(provider_id);
        V3ProviderAvailabilityProjection {
            provider_id: provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: auth_alias.map(ToOwned::to_owned),
            model_id: model_id.map(ToOwned::to_owned),
            available,
            blocked_scopes: if available {
                Vec::new()
            } else {
                vec!["provider_disabled".to_string()]
            },
        }
    }

    pub fn scheduling_projection_for_key_with_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        _now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        let available = self.is_available(key_ref.provider_id);
        V3ProviderSchedulingProjection {
            provider_id: key_ref.provider_id.to_string(),
            interface_id: interface_id.to_string(),
            auth_alias: key_ref.auth_alias.to_string(),
            model_id: key_ref.model_id.to_string(),
            priority,
            effective_priority: priority,
            score_milli: 1000,
            base_weight,
            effective_weight_milli: u64::from(base_weight.max(1)).saturating_mul(1000),
            available,
            blocked_scopes: if available {
                Vec::new()
            } else {
                vec!["provider_disabled".to_string()]
            },
            score_generation: 0,
        }
    }

    pub fn availability_for_session(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_session_for_interface(
            failure_session_scope,
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
    }

    pub fn availability_for_session_for_interface(
        &self,
        _failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_projection(provider_id, interface_id, auth_alias, model_id)
    }
}

impl V3ProviderSchedulingReader for V3ProviderHealthStore {
    fn scheduling_projection_for_interface(
        &self,
        key_ref: V3ProviderKeyRef<'_>,
        interface_id: &str,
        priority: i32,
        base_weight: u32,
        now_ms: u64,
    ) -> V3ProviderSchedulingProjection {
        self.scheduling_projection_for_key_with_interface(
            key_ref,
            interface_id,
            priority,
            base_weight,
            now_ms,
        )
    }
}

impl V3ProviderAvailabilityReader for V3ProviderHealthStore {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_projection(provider_id, interface_id, auth_alias, model_id)
    }
}

#[derive(Debug, Clone)]
pub struct V3ProviderAvailabilityRegistry {
    store: V3ProviderHealthStore,
}

impl V3ProviderAvailabilityRegistry {
    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self {
            store: V3ProviderHealthStore::from_manifest(manifest),
        }
    }
}

impl V3ProviderAvailabilityReader for V3ProviderAvailabilityRegistry {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }
}

#[derive(Debug, Clone)]
pub struct V3ProviderSessionAvailabilityReader {
    store: V3ProviderHealthStore,
    failure_session_scope: V3ProviderFailureSessionScope,
}

impl V3ProviderSessionAvailabilityReader {
    pub fn new(
        store: V3ProviderHealthStore,
        failure_session_scope: V3ProviderFailureSessionScope,
    ) -> Self {
        Self {
            store,
            failure_session_scope,
        }
    }
}

impl V3ProviderAvailabilityReader for V3ProviderSessionAvailabilityReader {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_session_for_interface(
            &self.failure_session_scope,
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.store.availability_for_session(
            &self.failure_session_scope,
            provider_id,
            auth_alias,
            model_id,
            now_ms,
        )
    }
}
