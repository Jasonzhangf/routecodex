// @chip:circuit-pure
//! Zero-branch publish-manifest pipeline circuit with explicit environment inputs.
//! The marker above enforces zero handwritten branches, not Effect::Pure for every chip.
//! Registry compilation retains required secret-file reads (Effect::Read).
//! (`routecodex.v3.config.publish_manifest`).

use crate::{
    parse_v3_config_02_authoring, publish_v3_config_05_manifest_from_v3_config_04,
    validate_v3_config_03_schema_from_v3_config_02, V3Config01FileSource,
    V3Config02AuthoringParsed, V3Config03SchemaValidated, V3Config04ResourceRegistryBuilt,
    V3Config05ManifestPublished, V3ConfigCompileEnvironment, V3ConfigError,
};
use pipeline_runtime::ontology::CompositeChip;

/// Explicit environment inputs for the otherwise untunable publish circuit.
#[derive(Clone, Debug, Default)]
pub struct V3ConfigPublishManifestColdPolicy {
    environment: V3ConfigCompileEnvironment,
}

impl V3ConfigPublishManifestColdPolicy {
    /// Deterministic absent-environment policy; never captures process state.
    pub const fn canonical() -> Self {
        Self::with_environment(V3ConfigCompileEnvironment::from_values(None, None, None))
    }

    pub const fn with_environment(environment: V3ConfigCompileEnvironment) -> Self {
        Self { environment }
    }
}

fn chip_parse_config_02_authoring(
    _cold: &V3ConfigPublishManifestColdPolicy,
    source: V3Config01FileSource,
) -> Result<Result<V3Config02AuthoringParsed, V3ConfigError>, String> {
    Ok(parse_v3_config_02_authoring(&source.raw_toml))
}

fn chip_validate_config_03_schema(
    _cold: &V3ConfigPublishManifestColdPolicy,
    parsed: Result<V3Config02AuthoringParsed, V3ConfigError>,
) -> Result<Result<V3Config03SchemaValidated, V3ConfigError>, String> {
    Ok(parsed.and_then(validate_v3_config_03_schema_from_v3_config_02))
}

fn chip_build_config_04_resource_registry(
    cold: &V3ConfigPublishManifestColdPolicy,
    validated: Result<V3Config03SchemaValidated, V3ConfigError>,
) -> Result<Result<V3Config04ResourceRegistryBuilt, V3ConfigError>, String> {
    Ok(validated.and_then(|validated| {
        crate::validate::build_resource_registry(validated, &cold.environment)
    }))
}

fn chip_publish_config_05_manifest(
    _cold: &V3ConfigPublishManifestColdPolicy,
    registry: Result<V3Config04ResourceRegistryBuilt, V3ConfigError>,
) -> Result<Result<V3Config05ManifestPublished, V3ConfigError>, String> {
    Ok(registry.and_then(publish_v3_config_05_manifest_from_v3_config_04))
}

#[appsdk_chip_compiler::compile_chips(typed)]
#[rustfmt::skip]
pub fn v3_config_publish_manifest_circuit() -> impl CompositeChip<V3ConfigPublishManifestColdPolicy, V3Config01FileSource, Result<V3Config05ManifestPublished, V3ConfigError>> {
    use pipeline_runtime::ontology::{Chip, Effect, StaticChain};
    StaticChain::bind_chips(
        "routecodex.v3.config.publish_manifest",
        "config-01-file-source",
        "config-05-manifest-published",
        [
            Chip::new(
                "parse_config_02_authoring",
                "config-01-file-source",
                "config-02-authoring-parsed",
                Effect::Pure,
                chip_parse_config_02_authoring,
            ),
            Chip::new(
                "validate_config_03_schema",
                "config-02-authoring-parsed",
                "config-03-schema-validated",
                Effect::Pure,
                chip_validate_config_03_schema,
            ),
            Chip::new(
                "build_config_04_resource_registry",
                "config-03-schema-validated",
                "config-04-resource-registry",
                Effect::Read,
                chip_build_config_04_resource_registry,
            ),
            Chip::new(
                "publish_config_05_manifest",
                "config-04-resource-registry",
                "config-05-manifest-published",
                Effect::Pure,
                chip_publish_config_05_manifest,
            ),
        ],
    )
}
