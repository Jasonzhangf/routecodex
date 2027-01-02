// @chip:circuit-pure
//! Pure extraction and normalization over deserialized raw TOML config structs.

use crate::schema::{
    RawAuthEntry, RawConfigToml, RawProviderAuth, RawProviderConfig, RawProviderInterface,
    RawRouteMember,
};
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const VISION_KEYS: &[&str] = &[
    "supportsVision",
    "supportsImages",
    "multimodal",
    "supportsMultimodal",
];

const MODEL_VISION_KEYS: &[&str] = &["supportsVision", "supportsImages", "multimodal"];

pub(crate) struct ExtractedProviderMeta {
    pub(crate) models: Vec<String>,
    pub(crate) capabilities: Vec<String>,
    pub(crate) vision_models: BTreeSet<String>,
    pub(crate) non_vision_models: BTreeSet<String>,
    pub(crate) model_turn_limits: BTreeMap<String, u64>,
    pub(crate) provider_vision_capable: bool,
}

fn is_vision_flag_key(key: &str) -> bool {
    VISION_KEYS
        .iter()
        .fold(false, |acc, candidate| {
            logic::or(acc, candidate.eq_ignore_ascii_case(key))
        })
}

/// Normalize direct auth fields (`apiKey`, `env`, `tokenFile`, `secretFile`, `secretKey`)
/// into a single synthetic `alias = "default"` entry when `entries` is empty.
pub(crate) fn normalize_auth_entries(auth: &RawProviderAuth) -> Vec<RawAuthEntry> {
    let has_entries = logic::not(auth.entries.is_empty());
    let has_any_direct = logic::or(
        logic::or3(
            cmp::is_some(&auth.api_key),
            cmp::is_some(&auth.env),
            cmp::is_some(&auth.token_file),
        ),
        logic::or(cmp::is_some(&auth.secret_file), cmp::is_some(&auth.secret_key)),
    );
    mux::mux2_lazy(
        has_entries,
        auth,
        |a| a.entries.clone(),
        |a| {
            mux::mux2_lazy(
                has_any_direct,
                a,
                |src| {
                    vec![RawAuthEntry {
                        alias: "default".to_string(),
                        enabled: Some(true),
                        env: src.env.clone(),
                        api_key: src.api_key.clone(),
                        token_file: src.token_file.clone(),
                        secret_file: src.secret_file.clone(),
                        secret_key: src.secret_key.clone(),
                    }]
                },
                |_| Vec::new(),
            )
        },
    )
}

/// Resolve `(provider, model)` from explicit fields or `use = "provider.model"` (first `.`).
pub(crate) fn resolve_member_ref(member: &RawRouteMember) -> (String, String) {
    let explicit_provider = member
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()));
    let explicit_model = member
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()));
    let both = explicit_provider.zip(explicit_model);
    let from_use = member
        .use_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
        .map(|use_ref| {
            use_ref
                .split_once('/')
                .or_else(|| use_ref.split_once('.'))
                .map(|(p, m)| (p.trim().to_string(), m.trim().to_string()))
                .unwrap_or_else(|| (use_ref.to_string(), String::new()))
        });
    both.map(|(p, m)| (p.to_string(), m.to_string()))
        .or(from_use)
        .unwrap_or_else(|| {
            (
                explicit_provider.unwrap_or_default().to_string(),
                explicit_model.unwrap_or_default().to_string(),
            )
        })
}

fn effective_provider_field<'a>(
    raw: &'a RawProviderConfig,
    outer: &'a Option<String>,
    pick: impl Fn(&'a RawProviderInterface) -> &'a Option<String>,
) -> Option<&'a str> {
    outer
        .as_deref()
        .map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
        .or_else(|| {
            raw.interfaces
                .values()
                .filter_map(|iface| {
                    pick(iface)
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| logic::not(s.is_empty()))
                })
                .next()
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

fn collect_capabilities(capabilities: Option<&Value>) -> (BTreeSet<String>, bool) {
    let mut caps = BTreeSet::new();
    let mut vision = false;
    capabilities
        .and_then(Value::as_object)
        .into_iter()
        .for_each(|map| {
            map.iter().for_each(|(k, v)| {
                let enabled = cmp::eq(v.as_bool(), Some(true));
                mux::gate_opt(enabled, ()).into_iter().for_each(|()| {
                    vision = logic::or(vision, is_vision_flag_key(k));
                    caps.insert(k.clone());
                });
            });
        });
    capabilities
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|items| {
            items.iter().for_each(|item| {
                item.as_str()
                    .map(str::trim)
                    .filter(|s| logic::not(s.is_empty()))
                    .into_iter()
                    .for_each(|s| {
                        vision = logic::or(vision, is_vision_flag_key(s));
                        caps.insert(s.to_string());
                    });
            });
        });
    (caps, vision)
}

fn collect_model_entry(
    model_id: &str,
    spec: &Value,
    caps: &mut BTreeSet<String>,
    vision_models: &mut BTreeSet<String>,
    non_vision_models: &mut BTreeSet<String>,
    model_turn_limits: &mut BTreeMap<String, u64>,
) {
    let id = model_id.trim().to_string();
    spec.as_object().into_iter().for_each(|obj| {
        obj.get("exclude_at_estimated_turns")
            .or_else(|| obj.get("excludeAtEstimatedTurns"))
            .and_then(Value::as_u64)
            .into_iter()
            .for_each(|limit| {
                model_turn_limits.insert(id.clone(), limit);
            });
        let (saw_true, saw_false) = MODEL_VISION_KEYS.iter().fold(
            (false, false),
            |(st, sf), key| {
                obj.get(*key).and_then(Value::as_bool).map_or((st, sf), |val| {
                    mux::gate_opt(val, ()).into_iter().for_each(|()| {
                        caps.insert((*key).to_string());
                    });
                    (logic::or(st, val), logic::or(sf, logic::not(val)))
                })
            },
        );
        mux::gate_opt(saw_true, ()).into_iter().for_each(|()| {
            vision_models.insert(id.clone());
        });
        mux::gate_opt(logic::and(logic::not(saw_true), saw_false), ())
            .into_iter()
            .for_each(|()| {
                non_vision_models.insert(id.clone());
            });
    });
}

/// Extract models, merged capabilities, and per-model vision support from raw provider config.
pub(crate) fn extract_provider_meta(raw: &RawProviderConfig) -> ExtractedProviderMeta {
    let (mut caps, provider_vision_capable) = collect_capabilities(raw.capabilities.as_ref());
    let mut models = Vec::new();
    let mut vision_models = BTreeSet::new();
    let mut non_vision_models = BTreeSet::new();
    let mut model_turn_limits = BTreeMap::new();

    raw.models.as_ref().into_iter().for_each(|spec| {
        spec.as_array().into_iter().for_each(|list| {
            models.extend(
                list.iter()
                    .filter_map(Value::as_str)
                    .map(|m| m.trim().to_string()),
            );
        });
        spec.as_object().into_iter().for_each(|map| {
            map.iter().for_each(|(model_id, entry)| {
                models.push(model_id.trim().to_string());
                collect_model_entry(
                    model_id,
                    entry,
                    &mut caps,
                    &mut vision_models,
                    &mut non_vision_models,
                    &mut model_turn_limits,
                );
            });
        });
    });

    mux::gate_opt(models.is_empty(), ())
        .into_iter()
        .for_each(|()| {
            raw.default_model
                .as_deref()
                .map(str::trim)
                .filter(|s| logic::not(s.is_empty()))
                .into_iter()
                .for_each(|default_model| {
                    models.push(default_model.to_string());
                });
        });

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
    discovered.iter().for_each(|(provider_id, handles)| {
        mux::gate_opt(logic::not(handles.is_empty()), ())
            .and_then(|()| raw.providers.get_mut(provider_id))
            .and_then(|provider| provider.auth.as_mut())
            .into_iter()
            .for_each(|auth| {
                let has_explicit_secret_key = auth
                    .secret_key
                    .as_deref()
                    .is_some_and(|s| logic::not(s.trim().is_empty()));
                let eligible = logic::and(
                    auth.entries.is_empty(),
                    logic::not(has_explicit_secret_key),
                );
                let secret_file = mux::gate_opt(eligible, ())
                    .and_then(|()| auth.secret_file.as_deref())
                    .map(str::trim)
                    .filter(|s| logic::not(s.is_empty()))
                    .map(str::to_owned);
                secret_file.into_iter().for_each(|sf| {
                    auth.entries = handles
                        .iter()
                        .map(|(alias, full_key)| RawAuthEntry {
                            alias: alias.clone(),
                            enabled: Some(true),
                            env: None,
                            api_key: None,
                            token_file: None,
                            secret_file: Some(sf.clone()),
                            secret_key: Some(full_key.clone()),
                        })
                        .collect();
                });
            });
    });
}
