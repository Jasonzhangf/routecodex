// @chip:circuit-pure
//! Sealed typestate containers and error contract for `ConfigManifest`.
//!
//! Every managed typestate container holds private fields only, omits
//! `Deserialize` and `Default`, and can only be constructed within `v4-config`.

use crate::compiled::CompiledProvider;
use crate::compiled_server::CompiledServer;
use crate::schema::RawConfigToml;
use pipeline_runtime::operators::{cmp, lut};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use v4_ontology::sealed::{ProviderId, SealedState, ServerId};
use v4_ontology::states::ConfigManifestState;

/// Structured configuration rejection error carrying a stable code and message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    code: &'static str,
    message: String,
}

impl ConfigError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ConfigError {}

/// Unparsed TOML configuration input handed to `v4_config_publish_circuit`.
#[derive(Debug, Clone)]
pub struct ConfigRawSource {
    raw_toml: String,
    external_providers: Vec<(String, String)>,
    discovered_secret_keys: BTreeMap<String, Vec<(String, String)>>,
}

impl ConfigRawSource {
    pub fn new(raw_toml: String) -> Self {
        Self {
            raw_toml,
            external_providers: Vec::new(),
            discovered_secret_keys: BTreeMap::new(),
        }
    }

    pub fn with_external_providers(
        raw_toml: String,
        external_providers: Vec<(String, String)>,
    ) -> Self {
        Self {
            raw_toml,
            external_providers,
            discovered_secret_keys: BTreeMap::new(),
        }
    }

    pub fn with_discovered_secret_keys(
        mut self,
        discovered_secret_keys: BTreeMap<String, Vec<(String, String)>>,
    ) -> Self {
        self.discovered_secret_keys = discovered_secret_keys;
        self
    }

    pub(crate) fn raw_toml(&self) -> &str {
        &self.raw_toml
    }

    pub(crate) fn external_providers(&self) -> &[(String, String)] {
        &self.external_providers
    }

    pub(crate) fn discovered_secret_keys(&self) -> &BTreeMap<String, Vec<(String, String)>> {
        &self.discovered_secret_keys
    }
}

/// Stage 1 typestate: TOML parsed into the crate-private ACL schema.
#[derive(Debug)]
pub struct ConfigParsed {
    raw: RawConfigToml,
    state: SealedState<ConfigManifestState>,
}

impl ConfigParsed {
    pub(crate) fn new(raw: RawConfigToml, state: SealedState<ConfigManifestState>) -> Self {
        Self { raw, state }
    }

    pub(crate) fn into_parts(self) -> (RawConfigToml, SealedState<ConfigManifestState>) {
        (self.raw, self.state)
    }
}

/// Stage 2 typestate: version, auth entries, protocols, and default route pools validated.
#[derive(Debug)]
pub struct ConfigSchemaValidated {
    raw: RawConfigToml,
    state: SealedState<ConfigManifestState>,
}

impl ConfigSchemaValidated {
    pub(crate) fn new(raw: RawConfigToml, state: SealedState<ConfigManifestState>) -> Self {
        Self { raw, state }
    }

    pub(crate) fn into_parts(self) -> (RawConfigToml, SealedState<ConfigManifestState>) {
        (self.raw, self.state)
    }
}

#[derive(Debug)]
pub(crate) struct ManifestResources {
    servers: Vec<CompiledServer>,
    providers: Vec<CompiledProvider>,
    endpoints: Vec<String>,
}

/// Stage 3 typestate: validated identifier and compiled topology registry ready for publication.
#[derive(Debug)]
pub struct ConfigResourceRegistry {
    resources: ManifestResources,
    state: SealedState<ConfigManifestState>,
}

impl ConfigResourceRegistry {
    pub(crate) fn new(
        servers: Vec<CompiledServer>,
        providers: Vec<CompiledProvider>,
        endpoints: Vec<String>,
        state: SealedState<ConfigManifestState>,
    ) -> Self {
        Self {
            resources: ManifestResources {
                servers,
                providers,
                endpoints,
            },
            state,
        }
    }

    pub(crate) fn into_parts(self) -> (ManifestResources, SealedState<ConfigManifestState>) {
        (self.resources, self.state)
    }
}

fn lookup_by_id<'a, T, Id: PartialEq>(
    items: &'a [T],
    id_of: fn(&T) -> &Id,
    target: &Id,
) -> Option<&'a T> {
    lut::lookup_unique(items, |item| cmp::eq(id_of(item), target)).ok()
}

/// Stage 4 terminal sealed object published by `v4_config_publish_circuit`.
#[derive(Debug)]
pub struct ConfigManifest {
    resources: ManifestResources,
    state: SealedState<ConfigManifestState>,
}

impl ConfigManifest {
    pub(crate) fn from_registry(
        resources: ManifestResources,
        state: SealedState<ConfigManifestState>,
    ) -> Self {
        Self { resources, state }
    }

    pub fn servers(&self) -> &[CompiledServer] {
        &self.resources.servers
    }

    pub fn enabled_servers(&self) -> Vec<&CompiledServer> {
        self.resources
            .servers
            .iter()
            .filter(|server| server.enabled())
            .collect()
    }

    pub fn server(&self, id: &ServerId) -> Option<&CompiledServer> {
        lookup_by_id(&self.resources.servers, CompiledServer::id, id)
    }

    pub fn providers(&self) -> &[CompiledProvider] {
        &self.resources.providers
    }

    pub fn provider(&self, id: &ProviderId) -> Option<&CompiledProvider> {
        lookup_by_id(&self.resources.providers, CompiledProvider::id, id)
    }

    pub fn primary_server(&self) -> Option<&CompiledServer> {
        let primary_id = lut::pla_ordered(
            &self.resources.servers,
            CompiledServer::enabled,
            |server| Ok(server.id().clone()),
        )
        .ok()?;
        lut::lookup_unique(&self.resources.servers, |server| {
            cmp::eq(server.id(), &primary_id)
        })
        .ok()
    }

    pub fn server_count(&self) -> usize {
        self.resources.servers.len()
    }

    pub fn provider_count(&self) -> usize {
        self.resources.providers.len()
    }

    pub fn endpoints(&self) -> &[String] {
        &self.resources.endpoints
    }

    pub fn state(&self) -> ConfigManifestState {
        self.state.state()
    }

    pub fn summary(&self) -> ConfigCheckSummary {
        ConfigCheckSummary {
            status: "ok",
            server_count: self.server_count(),
            provider_count: self.provider_count(),
            endpoints: self.resources.endpoints.clone(),
        }
    }
}

/// Public summary projection returned by `rccv4 config check`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConfigCheckSummary {
    pub status: &'static str,
    pub server_count: usize,
    pub provider_count: usize,
    pub endpoints: Vec<String>,
}
