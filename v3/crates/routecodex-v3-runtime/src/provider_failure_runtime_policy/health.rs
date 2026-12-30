use crate::provider_failure_runtime_policy::{
    V3ProviderFailureRuntimeHealth, V3SessionGlobalAvailabilityReader,
};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    V3ProviderHealthListenerScope, V3ProviderHealthStore, V3ProviderSessionAvailabilityReader,
};

impl V3ProviderFailureRuntimeHealth {
    pub fn from_manifest_for_tests(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from(V3ProviderHealthStore::from_manifest_without_persistence(
            manifest,
        ))
    }

    pub fn from_manifest_for_isolated_tests(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_for_tests(manifest)
    }

    pub fn from_manifest_for_listener(
        manifest: &V3Config05ManifestPublished,
        listener: &V3ProviderHealthListenerScope,
    ) -> Self {
        Self::from(V3ProviderHealthStore::from_manifest_for_listener(
            manifest, listener,
        ))
    }

    #[cfg(test)]
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from_manifest_for_tests(manifest)
    }

    #[cfg(not(test))]
    pub(crate) fn from_manifest(manifest: &V3Config05ManifestPublished) -> Self {
        Self::from(V3ProviderHealthStore::from_manifest(manifest))
    }

    pub(crate) fn store(&self) -> V3ProviderHealthStore {
        self.store.clone()
    }

    pub(crate) fn session_bound_availability(
        &self,
        failure_session_scope: &V3ProviderFailureSessionScope,
    ) -> V3SessionGlobalAvailabilityReader {
        V3ProviderSessionAvailabilityReader::new(self.store.clone(), failure_session_scope.clone())
    }
}
