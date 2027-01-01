//! Thin filesystem shell for checking a RouteCodex V4 configuration file.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. Reads raw TOML bytes
//! (and optional sibling `provider/*/config.v2.toml` files) and hands them to
//! the pure `v4_config_publish_circuit`.

use crate::manifest::{ConfigCheckSummary, ConfigError, ConfigManifest, ConfigRawSource};
use crate::publish_circuit::{v4_config_publish_circuit, V4ConfigPublishColdPolicy};
use crate::schema::deserialize_provider_file_v2;
use pipeline_runtime::ontology::CompositeChip;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Read ONLY key names (left side of `=`, skipping blank/`#` lines; never retaining or logging values).
fn read_secret_key_names(raw_path: &str) -> Result<Vec<String>, ConfigError> {
    let trimmed = raw_path.trim();
    let path = match (trimmed.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(trimmed),
    };
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let content = std::fs::read_to_string(&path).map_err(|err| {
        ConfigError::new(
            "CFG_IO_READ_FAILED",
            format!("failed to read secret file `{}`: {err}", path.display()),
        )
    })?;
    let mut keys = Vec::new();
    let mut seen = BTreeSet::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let body = trimmed.strip_prefix("export ").unwrap_or(trimmed).trim();
        let Some((raw_key, _value)) = body.split_once('=') else {
            continue;
        };
        let key = raw_key.trim();
        if !key.is_empty() && seen.insert(key.to_owned()) {
            keys.push(key.to_owned());
        }
    }
    Ok(keys)
}

/// Match discovered key names for `provider_id` into `(alias, full_key_name)` handles:
/// 1. keys starting with `{provider_id}.` (prefix stripped as alias)
/// 2. exact key `{provider_id}` (alias `"key1"`)
/// 3. else unscoped keys (those without `.`)
fn match_scoped_secret_handles(provider_id: &str, key_names: &[String]) -> Vec<(String, String)> {
    let prefix = format!("{provider_id}.");
    let scoped: Vec<(String, String)> = key_names
        .iter()
        .filter_map(|key| {
            key.strip_prefix(&prefix)
                .map(str::trim)
                .filter(|alias| !alias.is_empty())
                .map(|alias| (alias.to_owned(), key.clone()))
        })
        .collect();
    if !scoped.is_empty() {
        return scoped;
    }
    if key_names.iter().any(|key| key == provider_id) {
        return vec![("key1".to_string(), provider_id.to_string())];
    }
    key_names
        .iter()
        .filter(|key| !key.contains('.'))
        .map(|key| (key.clone(), key.clone()))
        .collect()
}

fn discover_external_secret_keys(
    external_providers: &[(String, String)],
) -> Result<BTreeMap<String, Vec<(String, String)>>, ConfigError> {
    let mut discovered = BTreeMap::new();
    for (dir_name, content) in external_providers {
        let Ok(parsed) = deserialize_provider_file_v2(content) else {
            continue;
        };
        if parsed.provider.enabled == Some(false) {
            continue;
        }
        let file_id = parsed
            .provider_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(dir_name.as_str());
        if !dir_name.is_empty() && file_id != dir_name {
            continue;
        }
        let Some(auth) = parsed.provider.auth.as_ref() else {
            continue;
        };
        let has_secret_key = auth
            .secret_key
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let Some(secret_file) = auth
            .secret_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !auth.entries.is_empty() || has_secret_key {
            continue;
        }
        let key_names = read_secret_key_names(secret_file)?;
        let handles = match_scoped_secret_handles(file_id, &key_names);
        if !handles.is_empty() {
            discovered.insert(file_id.to_owned(), handles);
        }
    }
    Ok(discovered)
}

fn read_external_providers(config_path: &Path) -> Result<Vec<(String, String)>, ConfigError> {
    let Some(parent) = config_path.parent() else {
        return Ok(Vec::new());
    };
    let provider_dir = parent.join("provider");
    if !provider_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let rd = std::fs::read_dir(&provider_dir).map_err(|err| {
        ConfigError::new(
            "CFG_IO_READ_FAILED",
            format!("failed to read provider dir `{}`: {err}", provider_dir.display()),
        )
    })?;
    for entry in rd {
        let entry = entry.map_err(|err| {
            ConfigError::new(
                "CFG_IO_READ_FAILED",
                format!("failed to enumerate `{}`: {err}", provider_dir.display()),
            )
        })?;
        let path = entry.path();
        let file = path.join("config.v2.toml");
        if !path.is_dir() || !file.is_file() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        let content = std::fs::read_to_string(&file).map_err(|err| {
            ConfigError::new(
                "CFG_IO_READ_FAILED",
                format!("failed to read provider file `{}`: {err}", file.display()),
            )
        })?;
        entries.push((dir_name, content));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

/// Read `path` (and optional `<config_dir>/provider/*/config.v2.toml`), run
/// `v4_config_publish_circuit`, and return the sealed `ConfigManifest`.
pub fn load_config_manifest(path: &Path) -> Result<ConfigManifest, ConfigError> {
    let raw_toml = std::fs::read_to_string(path).map_err(|err| {
        ConfigError::new(
            "CFG_IO_READ_FAILED",
            format!("failed to read config `{}`: {err}", path.display()),
        )
    })?;
    let external_providers = read_external_providers(path)?;
    let discovered_secret_keys = discover_external_secret_keys(&external_providers)?;
    let policy = V4ConfigPublishColdPolicy::canonical();
    let circuit = v4_config_publish_circuit();
    circuit
        .run(
            &policy,
            ConfigRawSource::with_external_providers(raw_toml, external_providers)
                .with_discovered_secret_keys(discovered_secret_keys),
        )
        .map_err(|err| ConfigError::new("CFG_CIRCUIT_ERROR", err))?
}

/// Read `path`, run `v4_config_publish_circuit`, and return a JSON-serializable summary.
pub fn check_config_file(path: &Path) -> Result<ConfigCheckSummary, ConfigError> {
    load_config_manifest(path).map(|manifest| manifest.summary())
}

/// Dry-run validate a proposed `<config_dir>/provider/<provider_id>/config.v2.toml`
/// merged with `config_path` and sibling provider files without writing to disk.
pub fn validate_external_provider_override(
    config_path: &Path,
    provider_id: &str,
    proposed_toml: &str,
) -> Result<ConfigManifest, ConfigError> {
    let raw_toml = std::fs::read_to_string(config_path).map_err(|err| {
        ConfigError::new(
            "CFG_IO_READ_FAILED",
            format!("failed to read config `{}`: {err}", config_path.display()),
        )
    })?;
    let mut external_providers = read_external_providers(config_path)?;
    if let Some((_, content)) = external_providers
        .iter_mut()
        .find(|(dir_name, _)| dir_name == provider_id)
    {
        *content = proposed_toml.to_owned();
    } else {
        external_providers.push((provider_id.to_owned(), proposed_toml.to_owned()));
        external_providers.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let discovered_secret_keys = discover_external_secret_keys(&external_providers)?;
    let policy = V4ConfigPublishColdPolicy::canonical();
    let circuit = v4_config_publish_circuit();
    circuit
        .run(
            &policy,
            ConfigRawSource::with_external_providers(raw_toml, external_providers)
                .with_discovered_secret_keys(discovered_secret_keys),
        )
        .map_err(|err| ConfigError::new("CFG_CIRCUIT_ERROR", err))?
}
