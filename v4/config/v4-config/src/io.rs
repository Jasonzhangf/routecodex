//! Thin filesystem shell for checking a RouteCodex V4 configuration file.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. Reads raw TOML bytes
//! (and optional sibling `provider/*/config.v2.toml` files) and hands them to
//! the pure `v4_config_publish_circuit`.

use crate::manifest::{ConfigCheckSummary, ConfigError, ConfigManifest, ConfigRawSource};
use crate::publish_circuit::{v4_config_publish_circuit, V4ConfigPublishColdPolicy};
use pipeline_runtime::ontology::CompositeChip;
use std::path::Path;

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
    let policy = V4ConfigPublishColdPolicy::canonical();
    let circuit = v4_config_publish_circuit();
    circuit
        .run(
            &policy,
            ConfigRawSource::with_external_providers(raw_toml, external_providers),
        )
        .map_err(|err| ConfigError::new("CFG_CIRCUIT_ERROR", err))?
}

/// Read `path`, run `v4_config_publish_circuit`, and return a JSON-serializable summary.
pub fn check_config_file(path: &Path) -> Result<ConfigCheckSummary, ConfigError> {
    load_config_manifest(path).map(|manifest| manifest.summary())
}
