//! Serde deserialization ACL for V2/V3 RouteCodex TOML configs and `provider/*/config.v2.toml`.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. All parsed structures
//! stay `pub(crate)` inside `v4-config` so untrusted TOML never leaks past the
//! `v4_config_publish_circuit` publication gate.

use crate::schema_meta::resolve_member_ref;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn default_true() -> bool {
    true
}

fn default_endpoints() -> Vec<String> {
    vec![
        "openai-chat".to_string(),
        "openai-responses".to_string(),
        "anthropic-messages".to_string(),
        "gemini-chat".to_string(),
    ]
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawConfigToml {
    pub(crate) version: u16,
    #[serde(default)]
    pub(crate) providers: BTreeMap<String, RawProviderConfig>,
    pub(crate) servers: BTreeMap<String, RawServerConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum RawModelsSpec {
    List(Vec<String>),
    Map(BTreeMap<String, Value>),
}

impl RawModelsSpec {
    pub(crate) fn as_list(&self) -> Option<&[String]> {
        match self {
            Self::List(list) => Some(list.as_slice()),
            Self::Map(_) => None,
        }
    }

    pub(crate) fn as_map(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Self::List(_) => None,
            Self::Map(map) => Some(map),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawResponsesConfig {
    #[serde(default)]
    pub(crate) streaming: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawModelFailoverConfig {
    #[serde(default)]
    pub(crate) models: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawAccountRotationConfig {
    #[serde(default)]
    pub(crate) members: Vec<String>,
    #[serde(alias = "periodMs", default)]
    pub(crate) period_ms: Option<u64>,
    #[serde(alias = "activeSize", default)]
    pub(crate) active_size: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawProviderV3Config {
    #[serde(default)]
    pub(crate) model_failover: Option<RawModelFailoverConfig>,
    #[serde(alias = "accountRotation", default)]
    pub(crate) account_rotation: Option<RawAccountRotationConfig>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawConcurrencyConfig {
    #[serde(alias = "maxInFlight", default)]
    pub(crate) max_in_flight: Option<u32>,
    #[serde(alias = "acquireTimeoutMs", default)]
    pub(crate) acquire_timeout_ms: Option<u64>,
    #[serde(alias = "staleLeaseMs", default)]
    pub(crate) stale_lease_ms: Option<u64>,
    #[serde(alias = "waitUntilSlot", default)]
    pub(crate) wait_until_slot: Option<bool>,
    #[serde(alias = "backoffLadderMs", default)]
    pub(crate) backoff_ladder_ms: Vec<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawProviderConfig {
    #[serde(alias = "type", default)]
    pub(crate) protocol: Option<String>,
    #[serde(alias = "baseURL", default)]
    pub(crate) base_url: Option<String>,
    #[serde(default)]
    pub(crate) models: Option<RawModelsSpec>,
    #[serde(alias = "defaultModel", default)]
    pub(crate) default_model: Option<String>,
    #[serde(default)]
    pub(crate) auth: Option<RawProviderAuth>,
    #[serde(alias = "compatibilityProfile", default)]
    pub(crate) compat_profile: Option<String>,
    #[serde(default)]
    pub(crate) interfaces: BTreeMap<String, RawProviderInterface>,
    #[serde(default)]
    pub(crate) capabilities: Option<Value>,
    #[serde(default)]
    pub(crate) headers: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) enabled: Option<bool>,
    #[serde(default)]
    pub(crate) timeout: Option<u64>,
    #[serde(alias = "sseFirstFrameTimeoutMs", default)]
    pub(crate) sse_first_frame_timeout_ms: Option<u64>,
    #[serde(default)]
    pub(crate) concurrency: Option<RawConcurrencyConfig>,
    #[serde(default)]
    pub(crate) responses: Option<RawResponsesConfig>,
    #[serde(default)]
    pub(crate) v3: Option<RawProviderV3Config>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawProviderInterface {
    #[serde(alias = "type", default)]
    pub(crate) protocol: Option<String>,
    #[serde(alias = "baseURL", default)]
    pub(crate) base_url: Option<String>,
    #[serde(alias = "compatibilityProfile", default)]
    pub(crate) compat_profile: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawProviderAuth {
    #[serde(rename = "type", default)]
    pub(crate) auth_type: String,
    #[serde(default)]
    pub(crate) entries: Vec<RawAuthEntry>,
    #[serde(alias = "apiKey", default)]
    pub(crate) api_key: Option<String>,
    #[serde(default)]
    pub(crate) env: Option<String>,
    #[serde(alias = "tokenFile", default)]
    pub(crate) token_file: Option<String>,
    #[serde(alias = "secretFile", default)]
    pub(crate) secret_file: Option<String>,
    #[serde(alias = "secretKey", default)]
    pub(crate) secret_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawAuthEntry {
    #[serde(default)]
    pub(crate) alias: String,
    #[serde(default)]
    pub(crate) enabled: Option<bool>,
    #[serde(default)]
    pub(crate) env: Option<String>,
    #[serde(alias = "apiKey", default)]
    pub(crate) api_key: Option<String>,
    #[serde(alias = "tokenFile", default)]
    pub(crate) token_file: Option<String>,
    #[serde(alias = "secretFile", default)]
    pub(crate) secret_file: Option<String>,
    #[serde(alias = "secretKey", default)]
    pub(crate) secret_key: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawAttemptStoreConfig {
    #[serde(default, alias = "residenceTimeoutMs")]
    pub(crate) residence_timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct RawServerExecutionConfig {
    #[serde(default, alias = "attemptStore")]
    pub(crate) attempt_store: Option<RawAttemptStoreConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawServerConfig {
    #[serde(default = "default_true")]
    pub(crate) enabled: bool,
    pub(crate) bind: String,
    pub(crate) port: u16,
    #[serde(default = "default_endpoints")]
    pub(crate) endpoints: Vec<String>,
    #[serde(default, alias = "exposeModels")]
    pub(crate) expose_models: Vec<String>,
    #[serde(default, alias = "turnRouteSplit")]
    pub(crate) turn_route_split: bool,
    #[serde(default)]
    pub(crate) execution: Option<RawServerExecutionConfig>,
    #[serde(default)]
    pub(crate) routes: BTreeMap<String, RawRoutePool>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawSelectionPolicy {
    #[serde(default)]
    pub(crate) strategy: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawRoutePool {
    #[serde(default)]
    pub(crate) selection: Option<RawSelectionPolicy>,
    pub(crate) tiers: Vec<Vec<RawRouteMember>>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawRouteMember {
    #[serde(rename = "use", default)]
    pub(crate) use_ref: Option<String>,
    #[serde(default)]
    pub(crate) provider: Option<String>,
    #[serde(default)]
    pub(crate) model: Option<String>,
    #[serde(default)]
    pub(crate) interface: Option<String>,
    #[serde(default)]
    pub(crate) weight: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct RawProviderFileV2 {
    #[serde(default, alias = "providerId")]
    pub(crate) provider_id: Option<String>,
    #[serde(rename = "version", default)]
    pub(crate) _version: Option<toml::Value>,
    pub(crate) provider: RawProviderConfig,
}

pub(crate) fn deserialize_raw_toml(raw: &str) -> Result<RawConfigToml, toml::de::Error> {
    toml::from_str(raw)
}

pub(crate) fn deserialize_provider_file_v2(
    raw: &str,
) -> Result<RawProviderFileV2, toml::de::Error> {
    toml::from_str(raw)
}

fn collect_referenced_providers(raw: &RawConfigToml) -> BTreeSet<String> {
    raw.servers
        .values()
        .flat_map(|srv| srv.routes.values())
        .flat_map(|pool| pool.tiers.iter())
        .flat_map(|tier| tier.iter())
        .map(|member| resolve_member_ref(member).0)
        .filter(|id| !id.is_empty())
        .collect()
}

fn parse_external_provider(
    dir_name: &str,
    content: &str,
) -> Result<(String, RawProviderConfig), (String, &'static str, String)> {
    let parsed = deserialize_provider_file_v2(content).map_err(|err| {
        (
            dir_name.to_owned(),
            "CFG_TOML_PARSE_FAILED",
            format!("failed to parse provider `{dir_name}` config.v2.toml: {err}"),
        )
    })?;
    let file_id = parsed
        .provider_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(dir_name);
    if !dir_name.is_empty() && file_id != dir_name {
        return Err((
            dir_name.to_owned(),
            "CFG_PROVIDER_ID_MISMATCH",
            format!("provider directory `{dir_name}` does not match providerId `{file_id}`"),
        ));
    }
    Ok((file_id.to_owned(), parsed.provider))
}

/// Merge external `provider/<id>/config.v2.toml` contents into `raw.providers`.
/// Skips disabled or unreferenced external providers; rejects malformed TOML or ID mismatch.
pub(crate) fn merge_external_providers(
    raw: &mut RawConfigToml,
    external: &[(String, String)],
) -> Result<(), (String, &'static str, String)> {
    let referenced = collect_referenced_providers(raw);
    for (dir_name, content) in external {
        let (file_id, provider) = parse_external_provider(dir_name, content)?;
        let active = provider.enabled != Some(false);
        let needed = referenced.is_empty() || referenced.contains(&file_id);
        if active && needed {
            raw.providers.entry(file_id).or_insert(provider);
        }
    }
    Ok(())
}
