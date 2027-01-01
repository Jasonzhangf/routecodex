//! Thin filesystem shell for checking a RouteCodex V4 configuration file.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`. Reads raw TOML bytes
//! and hands them to the pure `v4_config_publish_circuit`.

use crate::manifest::{ConfigCheckSummary, ConfigError, ConfigManifest, ConfigRawSource};
use crate::publish_circuit::{v4_config_publish_circuit, V4ConfigPublishColdPolicy};
use pipeline_runtime::ontology::CompositeChip;
use std::path::Path;

/// Read `path`, run `v4_config_publish_circuit`, and return the sealed `ConfigManifest`.
pub fn load_config_manifest(path: &Path) -> Result<ConfigManifest, ConfigError> {
    let raw_toml = std::fs::read_to_string(path).map_err(|err| {
        ConfigError::new(
            "CFG_IO_READ_FAILED",
            format!("failed to read config `{}`: {err}", path.display()),
        )
    })?;
    let policy = V4ConfigPublishColdPolicy::canonical();
    let circuit = v4_config_publish_circuit();
    circuit
        .run(&policy, ConfigRawSource::new(raw_toml))
        .map_err(|err| ConfigError::new("CFG_CIRCUIT_ERROR", err))?
}

/// Read `path`, run `v4_config_publish_circuit`, and return a JSON-serializable summary.
pub fn check_config_file(path: &Path) -> Result<ConfigCheckSummary, ConfigError> {
    load_config_manifest(path).map(|manifest| manifest.summary())
}
