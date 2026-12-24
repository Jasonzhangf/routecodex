// @chip:circuit-pure
//! Pure zero-branch user-config projection circuit
//! (`routecodex.v3.config.user_project`).

use super::user_config::{
    normalize_user_log_file, project_validated_user_config_03_authoring,
    resolve_v3_projection_drop_log_file, validate_v3_user_config_02_routing,
    V3UserConfig01FileSource, V3UserConfig02RoutingSelectionParsed,
};
use crate::{V3Config02AuthoringParsed, V3ConfigError};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct V3UserConfigProjectColdContext {
    pub internal_authoring: V3Config02AuthoringParsed,
    pub provider_catalogue: BTreeMap<String, BTreeSet<String>>,
    pub config_dir: Option<PathBuf>,
}

struct RawUserRoutingParsedPort(Result<V3UserConfig02RoutingSelectionParsed, V3ConfigError>);
struct ValidatedUserRoutingPort(Result<V3UserConfig02RoutingSelectionParsed, V3ConfigError>);

fn chip_parse_user_routing_toml(
    _cold: &V3UserConfigProjectColdContext,
    source: V3UserConfig01FileSource,
) -> Result<RawUserRoutingParsedPort, String> {
    Ok(RawUserRoutingParsedPort(
        toml::from_str(&source.raw_toml).map_err(V3ConfigError::from),
    ))
}

fn chip_validate_user_routing_pools(
    _cold: &V3UserConfigProjectColdContext,
    RawUserRoutingParsedPort(parsed): RawUserRoutingParsedPort,
) -> Result<ValidatedUserRoutingPort, String> {
    Ok(ValidatedUserRoutingPort(
        parsed.and_then(validate_v3_user_config_02_routing),
    ))
}

fn chip_project_user_authoring_config(
    cold: &V3UserConfigProjectColdContext,
    ValidatedUserRoutingPort(validated): ValidatedUserRoutingPort,
) -> Result<Result<V3Config02AuthoringParsed, V3ConfigError>, String> {
    let projected = validated.and_then(|user| {
        let mut authoring = project_validated_user_config_03_authoring(
            user,
            cold.internal_authoring.clone(),
            &cold.provider_catalogue,
        )?;
        let Some(config_dir) = cold.config_dir.as_deref() else {
            return Ok(authoring);
        };
        authoring.debug.log_file = authoring
            .debug
            .log_file
            .take()
            .map(|log_file| normalize_user_log_file(config_dir, log_file));
        authoring.debug.projection_drop_log_file = resolve_v3_projection_drop_log_file(
            authoring.debug.projection_drop_log_file.as_deref(),
            authoring.debug.log_file.as_deref(),
            config_dir,
        );
        Ok(authoring)
    });
    Ok(projected)
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub fn v3_config_user_project_circuit() -> impl CompositeChip<V3UserConfigProjectColdContext, V3UserConfig01FileSource, Result<V3Config02AuthoringParsed, V3ConfigError>> {
    StaticChain::bind_chips(
        "routecodex.v3.config.user_project",
        "user-config-01-file-source",
        "config-02-authoring-projected",
        [
            Chip::new(
                "parse_user_routing_toml",
                "user-config-01-file-source",
                "user-config-02-raw-parsed",
                Effect::Pure,
                chip_parse_user_routing_toml,
            ),
            Chip::new(
                "validate_user_routing_pools",
                "user-config-02-raw-parsed",
                "user-config-02-validated",
                Effect::Pure,
                chip_validate_user_routing_pools,
            ),
            Chip::new(
                "project_user_authoring_config",
                "user-config-02-validated",
                "config-02-authoring-projected",
                Effect::Pure,
                chip_project_user_authoring_config,
            ),
        ],
    )
}
