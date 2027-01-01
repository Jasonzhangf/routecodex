//! Serde deserialization ACL for V2/V3 RouteCodex TOML configs and `provider/*/config.v2.toml`.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. All parsed structures
//! stay `pub(crate)` inside `v4-config` so untrusted TOML never leaks past the
//! `v4_config_publish_circuit` publication gate.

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
    #[serde(default)]
    #[allow(dead_code)]
    pub(crate) version: Option<toml::Value>,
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

/// Normalize direct auth fields (`apiKey`, `env`, `tokenFile`, `secretFile`, `secretKey`)
/// into a single synthetic `alias = "default"` entry when `entries` is empty.
pub(crate) fn normalize_auth_entries(auth: &RawProviderAuth) -> Vec<RawAuthEntry> {
    if !auth.entries.is_empty() {
        return auth.entries.clone();
    }
    let has_any_direct = auth.api_key.is_some()
        || auth.env.is_some()
        || auth.token_file.is_some()
        || auth.secret_file.is_some()
        || auth.secret_key.is_some();
    if !has_any_direct {
        return Vec::new();
    }
    vec![RawAuthEntry {
        alias: "default".to_string(),
        enabled: Some(true),
        env: auth.env.clone(),
        api_key: auth.api_key.clone(),
        token_file: auth.token_file.clone(),
        secret_file: auth.secret_file.clone(),
        secret_key: auth.secret_key.clone(),
    }]
}

/// Resolve `(provider, model)` from explicit fields or `use = "provider.model"` (first `.`).
pub(crate) fn resolve_member_ref(member: &RawRouteMember) -> (String, String) {
    let explicit_provider = member
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let explicit_model = member
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let (Some(p), Some(m)) = (explicit_provider, explicit_model) {
        return (p.to_string(), m.to_string());
    }
    if let Some(use_ref) = member
        .use_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some((p, m)) = use_ref.split_once('/').or_else(|| use_ref.split_once('.')) {
            return (p.trim().to_string(), m.trim().to_string());
        }
        return (use_ref.to_string(), String::new());
    }
    (
        explicit_provider.unwrap_or_default().to_string(),
        explicit_model.unwrap_or_default().to_string(),
    )
}

fn effective_provider_field<'a>(
    raw: &'a RawProviderConfig,
    outer: &'a Option<String>,
    pick: impl Fn(&'a RawProviderInterface) -> &'a Option<String>,
) -> Option<&'a str> {
    outer
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            raw.interfaces
                .values()
                .find_map(|iface| pick(iface).as_deref().map(str::trim).filter(|s| !s.is_empty()))
        })
}

/// Extract outer `protocol` with fallback to the first interface declaring one.
pub(crate) fn effective_protocol(raw: &RawProviderConfig) -> Option<&str> {
    effective_provider_field(raw, &raw.protocol, |iface| &iface.protocol)
}

/// Extract outer `base_url` with fallback to the first interface declaring one.
pub(crate) fn effective_base_url(raw: &RawProviderConfig) -> Option<&str> {
    effective_provider_field(raw, &raw.base_url, |iface| &iface.base_url)
}

const VISION_KEYS: &[&str] = &[
    "supportsVision",
    "supportsImages",
    "multimodal",
    "supportsMultimodal",
];

pub(crate) struct ExtractedProviderMeta {
    pub(crate) models: Vec<String>,
    pub(crate) capabilities: Vec<String>,
    pub(crate) vision_models: BTreeSet<String>,
    pub(crate) non_vision_models: BTreeSet<String>,
    pub(crate) model_turn_limits: BTreeMap<String, u64>,
    pub(crate) provider_vision_capable: bool,
}

fn is_vision_flag_key(key: &str) -> bool {
    VISION_KEYS.iter().any(|candidate| candidate.eq_ignore_ascii_case(key))
}

/// Extract models, merged capabilities, and per-model vision support from raw provider config.
pub(crate) fn extract_provider_meta(raw: &RawProviderConfig) -> ExtractedProviderMeta {
    let mut caps = BTreeSet::new();
    let mut provider_vision_capable = false;
    match &raw.capabilities {
        Some(Value::Object(map)) => {
            for (k, v) in map {
                if v.as_bool() == Some(true) {
                    if is_vision_flag_key(k) {
                        provider_vision_capable = true;
                    }
                    caps.insert(k.clone());
                }
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                if let Some(s) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    if is_vision_flag_key(s) {
                        provider_vision_capable = true;
                    }
                    caps.insert(s.to_string());
                }
            }
        }
        _ => {}
    }

    let mut models = Vec::new();
    let mut vision_models = BTreeSet::new();
    let mut non_vision_models = BTreeSet::new();
    let mut model_turn_limits = BTreeMap::new();
    match &raw.models {
        Some(RawModelsSpec::List(list)) => {
            for m in list {
                models.push(m.trim().to_string());
            }
        }
        Some(RawModelsSpec::Map(map)) => {
            for (model_id, spec) in map {
                let id = model_id.trim().to_string();
                models.push(id.clone());
                if let Some(obj) = spec.as_object() {
                    if let Some(limit) = obj
                        .get("exclude_at_estimated_turns")
                        .or_else(|| obj.get("excludeAtEstimatedTurns"))
                        .and_then(Value::as_u64)
                    {
                        model_turn_limits.insert(id.clone(), limit);
                    }
                    let mut saw_true = false;
                    let mut saw_false = false;
                    for key in ["supportsVision", "supportsImages", "multimodal"] {
                        if let Some(val) = obj.get(key).and_then(Value::as_bool) {
                            if val {
                                saw_true = true;
                                caps.insert(key.to_string());
                            } else {
                                saw_false = true;
                            }
                        }
                    }
                    if saw_true {
                        vision_models.insert(id);
                    } else if saw_false {
                        non_vision_models.insert(id);
                    }
                }
            }
        }
        None => {}
    }

    if models.is_empty() {
        if let Some(default_model) = raw
            .default_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            models.push(default_model.to_string());
        }
    }

    ExtractedProviderMeta {
        models,
        capabilities: caps.into_iter().collect(),
        vision_models,
        non_vision_models,
        model_turn_limits,
        provider_vision_capable,
    }
}

/// Expand discovered secret-key handles (`provider_id -> [(alias, full_key_name)]`)
/// into `RawAuthEntry` entries when a provider's auth declares `secretFile` with
/// empty `entries` and no explicit `secretKey`.
pub(crate) fn expand_discovered_secret_keys(
    raw: &mut RawConfigToml,
    discovered: &BTreeMap<String, Vec<(String, String)>>,
) {
    for (provider_id, handles) in discovered {
        if handles.is_empty() {
            continue;
        }
        let Some(provider) = raw.providers.get_mut(provider_id) else {
            continue;
        };
        let Some(auth) = provider.auth.as_mut() else {
            continue;
        };
        let has_explicit_secret_key = auth
            .secret_key
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let secret_file = auth
            .secret_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if !auth.entries.is_empty() || has_explicit_secret_key {
            continue;
        }
        let Some(secret_file) = secret_file.map(str::to_owned) else {
            continue;
        };
        auth.entries = handles
            .iter()
            .map(|(alias, full_key)| RawAuthEntry {
                alias: alias.clone(),
                enabled: Some(true),
                env: None,
                api_key: None,
                token_file: None,
                secret_file: Some(secret_file.clone()),
                secret_key: Some(full_key.clone()),
            })
            .collect();
    }
}

/// Merge external `provider/<id>/config.v2.toml` contents into `raw.providers`.
/// Skips disabled or unreferenced external providers; rejects malformed TOML or ID mismatch.
pub(crate) fn merge_external_providers(
    raw: &mut RawConfigToml,
    external: &[(String, String)],
) -> Result<(), (String, &'static str, String)> {
    let referenced: BTreeSet<String> = raw
        .servers
        .values()
        .flat_map(|srv| srv.routes.values())
        .flat_map(|pool| pool.tiers.iter())
        .flat_map(|tier| tier.iter())
        .map(|member| resolve_member_ref(member).0)
        .filter(|id| !id.is_empty())
        .collect();
    for (dir_name, content) in external {
        let parsed = deserialize_provider_file_v2(content).map_err(|err| {
            (
                dir_name.clone(),
                "CFG_TOML_PARSE_FAILED",
                format!("failed to parse provider `{dir_name}` config.v2.toml: {err}"),
            )
        })?;
        let file_id = parsed
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(dir_name.as_str());
        if !dir_name.is_empty() && file_id != dir_name {
            return Err((
                dir_name.clone(),
                "CFG_PROVIDER_ID_MISMATCH",
                format!(
                    "provider directory `{dir_name}` does not match providerId `{file_id}`"
                ),
            ));
        }
        if parsed.provider.enabled == Some(false) {
            continue;
        }
        if !referenced.is_empty() && !referenced.contains(file_id) {
            continue;
        }
        raw.providers
            .entry(file_id.to_string())
            .or_insert(parsed.provider);
    }
    Ok(())
}
