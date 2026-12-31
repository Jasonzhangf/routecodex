//! Stateless provider availability projection.
//!
//! Routing only needs static provider enablement; request-local failure
//! exclusion and failover are owned by Runtime.

use routecodex_v3_config::V3Config05ManifestPublished;
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3ProviderAvailabilityProjection {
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
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

#[derive(Debug, Clone, Default)]
pub struct V3ProviderHealthStore {
    disabled_providers: BTreeSet<String>,
}

impl V3ProviderHealthStore {
    pub fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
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
}

impl V3ProviderAvailabilityReader for V3ProviderHealthStore {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        _interface_id: &str,
        _auth_alias: Option<&str>,
        _model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let available = self.is_available(provider_id);
        V3ProviderAvailabilityProjection {
            available,
            blocked_scopes: if available {
                Vec::new()
            } else {
                vec!["provider_disabled".to_string()]
            },
        }
    }
}
