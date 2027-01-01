// @chip:circuit-pure
//! Sealed typestate containers and error contract for `ConfigManifest`.
//!
//! Every managed typestate container holds private fields only, omits
//! `Deserialize` and `Default`, and can only be constructed within `v4-config`.

use crate::schema::RawConfigToml;
use serde::Serialize;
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
}

impl ConfigRawSource {
    pub fn new(raw_toml: String) -> Self {
        Self { raw_toml }
    }

    pub(crate) fn raw_toml(&self) -> &str {
        &self.raw_toml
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
    server_ids: Vec<ServerId>,
    provider_ids: Vec<ProviderId>,
    endpoints: Vec<String>,
}

/// Stage 3 typestate: validated identifier registry ready for publication.
#[derive(Debug)]
pub struct ConfigResourceRegistry {
    resources: ManifestResources,
    state: SealedState<ConfigManifestState>,
}

impl ConfigResourceRegistry {
    pub(crate) fn new(
        server_ids: Vec<ServerId>,
        provider_ids: Vec<ProviderId>,
        endpoints: Vec<String>,
        state: SealedState<ConfigManifestState>,
    ) -> Self {
        Self {
            resources: ManifestResources {
                server_ids,
                provider_ids,
                endpoints,
            },
            state,
        }
    }

    pub(crate) fn into_parts(self) -> (ManifestResources, SealedState<ConfigManifestState>) {
        (self.resources, self.state)
    }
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

    pub fn server_count(&self) -> usize {
        self.resources.server_ids.len()
    }

    pub fn provider_count(&self) -> usize {
        self.resources.provider_ids.len()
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
