// @chip:circuit-pure
//! Read-only compiled configuration projections stored inside `ConfigManifest`.
//!
//! All fields stay private and omit `Deserialize` and `Default` so callers can
//! only read validated topology produced by `v4_config_publish_circuit`.

use crate::manifest::ConfigError;
use crate::schema::{RawAuthEntry, RawProviderConfig, RawRouteMember, RawServerConfig};
use crate::tables::{parse_entry_protocol, EntryProtocol};
use pipeline_runtime::operators::logic;
use std::collections::BTreeMap;
use v4_ontology::sealed::{ProviderId, ServerId};

/// Compiled static auth entry owned by a [`CompiledProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledAuthEntry {
    alias: String,
    env: Option<String>,
    api_key: Option<String>,
    token_file: Option<String>,
    secret_file: Option<String>,
    secret_key: Option<String>,
}

impl CompiledAuthEntry {
    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn env(&self) -> Option<&str> {
        self.env.as_deref()
    }

    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn token_file(&self) -> Option<&str> {
        self.token_file.as_deref()
    }

    pub fn secret_file(&self) -> Option<&str> {
        self.secret_file.as_deref()
    }

    pub fn secret_key(&self) -> Option<&str> {
        self.secret_key.as_deref()
    }
}

/// Compiled upstream provider definition with validated identity and static auth entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledProvider {
    id: ProviderId,
    protocol: EntryProtocol,
    base_url: String,
    models: Vec<String>,
    auth_entries: Vec<CompiledAuthEntry>,
    compat_profile: Option<String>,
}

impl CompiledProvider {
    pub(crate) fn new(
        id: ProviderId,
        protocol: EntryProtocol,
        base_url: String,
        models: Vec<String>,
        auth_entries: Vec<CompiledAuthEntry>,
        compat_profile: Option<String>,
    ) -> Self {
        Self {
            id,
            protocol,
            base_url,
            models,
            auth_entries,
            compat_profile,
        }
    }

    pub fn id(&self) -> &ProviderId {
        &self.id
    }

    pub fn protocol(&self) -> EntryProtocol {
        self.protocol
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn models(&self) -> &[String] {
        &self.models
    }

    pub fn auth_entries(&self) -> &[CompiledAuthEntry] {
        &self.auth_entries
    }

    pub fn compat_profile(&self) -> Option<&str> {
        self.compat_profile.as_deref()
    }
}

/// Compiled route tier member pointing to a validated [`ProviderId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRouteMember {
    provider_id: ProviderId,
    model: String,
    interface: Option<String>,
}

impl CompiledRouteMember {
    pub fn provider_id(&self) -> &ProviderId {
        &self.provider_id
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn interface(&self) -> Option<&str> {
        self.interface.as_deref()
    }
}

/// Compiled server listener definition and route tier pools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledServer {
    id: ServerId,
    enabled: bool,
    bind: String,
    port: u16,
    endpoints: Vec<EntryProtocol>,
    pools: BTreeMap<String, Vec<Vec<CompiledRouteMember>>>,
}

impl CompiledServer {
    pub fn id(&self) -> &ServerId {
        &self.id
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn bind(&self) -> &str {
        &self.bind
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn endpoints(&self) -> &[EntryProtocol] {
        &self.endpoints
    }

    pub fn default_tiers(&self) -> &[Vec<CompiledRouteMember>] {
        self.pools.get("default").map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn pool_tiers(&self, name: &str) -> Option<&[Vec<CompiledRouteMember>]> {
        self.pools.get(name).map(Vec::as_slice)
    }
}

pub(crate) fn opt_trimmed(raw: &Option<String>) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|value| logic::not(value.is_empty()))
        .map(str::to_owned)
}

fn compile_auth_entry(entry: &RawAuthEntry) -> CompiledAuthEntry {
    CompiledAuthEntry {
        alias: entry.alias.trim().to_string(),
        env: opt_trimmed(&entry.env),
        api_key: opt_trimmed(&entry.api_key),
        token_file: opt_trimmed(&entry.token_file),
        secret_file: opt_trimmed(&entry.secret_file),
        secret_key: opt_trimmed(&entry.secret_key),
    }
}

fn compile_route_member(member: &RawRouteMember) -> Result<CompiledRouteMember, ConfigError> {
    let provider_id = ProviderId::parse(&member.provider).map_err(|code| {
        ConfigError::new(
            "CFG_INVALID_PROVIDER_ID",
            format!("{code}: `{}`", member.provider),
        )
    })?;
    Ok(CompiledRouteMember {
        provider_id,
        model: member.model.trim().to_string(),
        interface: opt_trimmed(&member.interface),
    })
}

pub(crate) fn compile_provider(
    name: &str,
    raw: &RawProviderConfig,
    compat_profile: Option<String>,
) -> Result<CompiledProvider, ConfigError> {
    let id = ProviderId::parse(name)
        .map_err(|code| ConfigError::new("CFG_INVALID_PROVIDER_ID", format!("{code}: `{name}`")))?;
    let protocol = parse_entry_protocol(&raw.protocol)?;
    let models = raw.models.iter().map(|m| m.trim().to_string()).collect();
    let auth_entries = raw
        .auth
        .entries
        .iter()
        .filter(|entry| entry.enabled.unwrap_or(true))
        .map(compile_auth_entry)
        .collect();
    Ok(CompiledProvider::new(
        id,
        protocol,
        raw.base_url.trim().to_string(),
        models,
        auth_entries,
        compat_profile,
    ))
}

pub(crate) fn compile_server(
    name: &str,
    raw: &RawServerConfig,
) -> Result<CompiledServer, ConfigError> {
    let id = ServerId::parse(name)
        .map_err(|code| ConfigError::new("CFG_INVALID_SERVER_ID", format!("{code}: `{name}`")))?;
    let endpoints = raw
        .endpoints
        .iter()
        .map(|ep| parse_entry_protocol(ep))
        .collect::<Result<Vec<_>, _>>()?;
    let pools = raw
        .routes
        .iter()
        .map(|(pool_name, pool)| {
            let tiers = pool
                .tiers
                .iter()
                .map(|tier| {
                    tier.iter()
                        .map(compile_route_member)
                        .collect::<Result<Vec<_>, _>>()
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((pool_name.clone(), tiers))
        })
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    Ok(CompiledServer {
        id,
        enabled: raw.enabled,
        bind: raw.bind.trim().to_string(),
        port: raw.port,
        endpoints,
        pools,
    })
}
