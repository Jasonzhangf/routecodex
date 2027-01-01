//! Serde deserialization ACL for the `~/.rcc/config.toml` core static-auth subset.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. All parsed structures
//! stay `pub(crate)` inside `v4-config` so untrusted TOML never leaks past the
//! `v4_config_publish_circuit` publication gate.

use serde::Deserialize;
use std::collections::BTreeMap;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawConfigToml {
    pub(crate) version: u16,
    pub(crate) providers: BTreeMap<String, RawProviderConfig>,
    pub(crate) servers: BTreeMap<String, RawServerConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawProviderConfig {
    pub(crate) protocol: String,
    pub(crate) base_url: String,
    pub(crate) models: Vec<String>,
    #[serde(default)]
    pub(crate) compat_profile: Option<String>,
    pub(crate) auth: RawProviderAuth,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawProviderAuth {
    #[serde(rename = "type")]
    pub(crate) auth_type: String,
    pub(crate) entries: Vec<RawAuthEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawAuthEntry {
    pub(crate) alias: String,
    pub(crate) enabled: Option<bool>,
    pub(crate) env: Option<String>,
    pub(crate) api_key: Option<String>,
    pub(crate) token_file: Option<String>,
    pub(crate) secret_file: Option<String>,
    pub(crate) secret_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawServerConfig {
    #[serde(default = "default_true")]
    pub(crate) enabled: bool,
    pub(crate) bind: String,
    pub(crate) port: u16,
    pub(crate) endpoints: Vec<String>,
    #[serde(default)]
    pub(crate) routes: BTreeMap<String, RawRoutePool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawRoutePool {
    pub(crate) tiers: Vec<Vec<RawRouteMember>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RawRouteMember {
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) interface: Option<String>,
}

pub(crate) fn deserialize_raw_toml(raw: &str) -> Result<RawConfigToml, toml::de::Error> {
    toml::from_str(raw)
}
