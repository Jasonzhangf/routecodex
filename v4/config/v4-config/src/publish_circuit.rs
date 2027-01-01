// @chip:circuit-pure
//! SESE 4-chip typed circuit publishing a sealed `ConfigManifest` from raw TOML.

use crate::auth_circuit::{validate_provider_auth, V4ConfigAuthColdPolicy};
use crate::manifest::{
    ConfigError, ConfigManifest, ConfigParsed, ConfigRawSource, ConfigResourceRegistry,
    ConfigSchemaValidated,
};
use crate::schema::{deserialize_raw_toml, RawConfigToml, RawRoutePool, RawServerConfig};
use crate::tables::parse_entry_protocol;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, mux};
use std::collections::BTreeSet;
use v4_ontology::l0::{l0_fsm_transition, V4L0FsmTransitionPolicy};
use v4_ontology::sealed::{ProviderId, SealedState, ServerId};
use v4_ontology::states::{
    ConfigManifestAction, ConfigManifestEvent, ConfigManifestState, CONFIG_MANIFEST_TRANSITIONS,
};

/// Cold policy owning the `ConfigManifest` transition table and auth PLA policy.
#[derive(Debug, Clone, Copy)]
pub struct V4ConfigPublishColdPolicy {
    pub transitions: &'static [TransitionRow<
        ConfigManifestState,
        ConfigManifestEvent,
        ConfigManifestAction,
    >],
    pub auth_policy: V4ConfigAuthColdPolicy,
}

impl V4ConfigPublishColdPolicy {
    pub const fn canonical() -> Self {
        Self {
            transitions: CONFIG_MANIFEST_TRANSITIONS,
            auth_policy: V4ConfigAuthColdPolicy::canonical(),
        }
    }
}

impl V4L0FsmTransitionPolicy<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>
    for V4ConfigPublishColdPolicy
{
    fn transitions(
        &self,
    ) -> &'static [TransitionRow<ConfigManifestState, ConfigManifestEvent, ConfigManifestAction>]
    {
        self.transitions
    }
}

fn advance_manifest_state(
    policy: &V4ConfigPublishColdPolicy,
    current: SealedState<ConfigManifestState>,
    event: ConfigManifestEvent,
) -> Result<SealedState<ConfigManifestState>, ConfigError> {
    l0_fsm_transition(policy, current, event)
        .map(|(next_state, _action)| next_state)
        .map_err(|code| ConfigError::new("CFG_FSM_TRANSITION_REJECTED", code))
}

fn validate_default_route_pool(server_name: &str, pool: &RawRoutePool) -> Result<(), ConfigError> {
    mux::select_result(
        logic::not(pool.tiers.is_empty()),
        (),
        ConfigError::new(
            "CFG_ROUTE_EMPTY_TIERS",
            format!("server `{server_name}` default route pool must declare at least one tier"),
        ),
    )?;
    pool.tiers.iter().try_fold((), |(), tier| {
        mux::select_result(
            logic::not(tier.is_empty()),
            (),
            ConfigError::new(
                "CFG_ROUTE_EMPTY_TIER",
                format!("server `{server_name}` default route pool contains an empty tier"),
            ),
        )
    })
}

fn validate_provider_block(
    policy: &V4ConfigAuthColdPolicy,
    provider_name: &str,
    provider: &crate::schema::RawProviderConfig,
) -> Result<(), ConfigError> {
    parse_entry_protocol(&provider.protocol)?;
    mux::select_result(
        logic::not(provider.base_url.trim().is_empty()),
        (),
        ConfigError::new(
            "CFG_EMPTY_BASE_URL",
            format!("provider `{provider_name}` must declare a non-empty base_url"),
        ),
    )?;
    mux::select_result(
        logic::not(provider.models.is_empty()),
        (),
        ConfigError::new(
            "CFG_EMPTY_MODELS",
            format!("provider `{provider_name}` must declare at least one model"),
        ),
    )?;
    provider.models.iter().try_fold((), |(), model| {
        mux::select_result(
            logic::not(model.trim().is_empty()),
            (),
            ConfigError::new(
                "CFG_EMPTY_MODEL_ID",
                format!("provider `{provider_name}` contains an empty model id"),
            ),
        )
    })?;
    let active_entries: Vec<_> = provider
        .auth
        .entries
        .iter()
        .filter(|entry| entry.enabled.unwrap_or(true))
        .cloned()
        .collect();
    validate_provider_auth(policy, provider_name, &provider.auth.auth_type, &active_entries)
}

fn validate_server_block(server_name: &str, server: &RawServerConfig) -> Result<(), ConfigError> {
    mux::select_result(
        logic::or(logic::not(server.enabled), cmp::gt(server.port, 0)),
        (),
        ConfigError::new(
            "CFG_INVALID_PORT",
            format!("server `{server_name}` port must be greater than 0"),
        ),
    )?;
    mux::select_result(
        logic::or(
            logic::not(server.enabled),
            logic::not(server.bind.trim().is_empty()),
        ),
        (),
        ConfigError::new(
            "CFG_EMPTY_BIND",
            format!("server `{server_name}` must declare a non-empty bind address"),
        ),
    )?;
    mux::select_result(
        logic::not(server.endpoints.is_empty()),
        (),
        ConfigError::new(
            "CFG_SERVER_EMPTY_ENDPOINTS",
            format!("server `{server_name}` must declare at least one endpoint protocol"),
        ),
    )?;
    server
        .endpoints
        .iter()
        .try_fold((), |(), ep| parse_entry_protocol(ep).map(|_| ()))?;
    let default_pool = server.routes.get("default").ok_or_else(|| {
        ConfigError::new(
            "CFG_MISSING_DEFAULT_ROUTE",
            format!("server `{server_name}` is missing required `default` route pool"),
        )
    })?;
    validate_default_route_pool(server_name, default_pool)
}

fn check_route_references(raw: &RawConfigToml) -> Result<(), ConfigError> {
    raw.servers.iter().try_fold((), |(), (server_name, server)| {
        server
            .routes
            .iter()
            .try_fold((), |(), (pool_name, pool)| {
                pool.tiers.iter().try_fold((), |(), tier| {
                    tier.iter().try_fold((), |(), member| {
                        mux::select_result(
                            logic::and(
                                raw.providers.contains_key(&member.provider),
                                logic::not(member.model.trim().is_empty()),
                            ),
                            (),
                            ConfigError::new(
                                "CFG_UNKNOWN_ROUTE_PROVIDER",
                                format!(
                                    "server `{server_name}` pool `{pool_name}` references unknown provider `{}` or empty model `{}`",
                                    member.provider, member.model
                                ),
                            ),
                        )?;
                        mux::select_result(
                            member
                                .interface
                                .as_deref()
                                .is_none_or(|iface| logic::not(iface.trim().is_empty())),
                            (),
                            ConfigError::new(
                                "CFG_EMPTY_INTERFACE",
                                format!(
                                    "server `{server_name}` pool `{pool_name}` has empty interface override"
                                ),
                            ),
                        )
                    })
                })
            })
    })
}

fn parse_config_02(
    policy: &V4ConfigPublishColdPolicy,
    source: ConfigRawSource,
) -> Result<Result<ConfigParsed, ConfigError>, String> {
    let outcome = deserialize_raw_toml(source.raw_toml())
        .map_err(|err| ConfigError::new("CFG_TOML_PARSE_FAILED", err.to_string()))
        .and_then(|raw| {
            let initial = SealedState::init();
            advance_manifest_state(policy, initial, ConfigManifestEvent::ParseOk)
                .map(|state| ConfigParsed::new(raw, state))
        });
    Ok(outcome)
}

fn validate_config_03(
    policy: &V4ConfigPublishColdPolicy,
    parsed: Result<ConfigParsed, ConfigError>,
) -> Result<Result<ConfigSchemaValidated, ConfigError>, String> {
    let outcome = parsed.and_then(|stage| {
        let (raw, state) = stage.into_parts();
        mux::select_result(
            cmp::eq(raw.version, 2),
            (),
            ConfigError::new(
                "CFG_UNSUPPORTED_VERSION",
                format!("expected config version 2, got {}", raw.version),
            ),
        )?;
        mux::select_result(
            logic::and(
                logic::not(raw.providers.is_empty()),
                logic::not(raw.servers.is_empty()),
            ),
            (),
            ConfigError::new(
                "CFG_EMPTY_TOPOLOGY",
                "config must declare at least one provider and one server",
            ),
        )?;
        raw.providers.iter().try_fold((), |(), (name, provider)| {
            validate_provider_block(&policy.auth_policy, name, provider)
        })?;
        raw.servers.iter().try_fold((), |(), (name, server)| {
            validate_server_block(name, server)
        })?;
        advance_manifest_state(policy, state, ConfigManifestEvent::SchemaOk)
            .map(|next| ConfigSchemaValidated::new(raw, next))
    });
    Ok(outcome)
}

fn build_config_04(
    policy: &V4ConfigPublishColdPolicy,
    validated: Result<ConfigSchemaValidated, ConfigError>,
) -> Result<Result<ConfigResourceRegistry, ConfigError>, String> {
    let outcome = validated.and_then(|stage| {
        let (raw, state) = stage.into_parts();
        let server_ids = raw
            .servers
            .keys()
            .map(|name| {
                ServerId::parse(name).map_err(|code| {
                    ConfigError::new("CFG_INVALID_SERVER_ID", format!("{code}: `{name}`"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let provider_ids = raw
            .providers
            .keys()
            .map(|name| {
                ProviderId::parse(name).map_err(|code| {
                    ConfigError::new("CFG_INVALID_PROVIDER_ID", format!("{code}: `{name}`"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        check_route_references(&raw)?;
        let endpoints: Vec<String> = raw
            .servers
            .values()
            .flat_map(|server| server.endpoints.iter().map(|ep| ep.trim().to_string()))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        advance_manifest_state(policy, state, ConfigManifestEvent::RegistryOk)
            .map(|next| ConfigResourceRegistry::new(server_ids, provider_ids, endpoints, next))
    });
    Ok(outcome)
}

fn publish_config_05(
    policy: &V4ConfigPublishColdPolicy,
    registry: Result<ConfigResourceRegistry, ConfigError>,
) -> Result<Result<ConfigManifest, ConfigError>, String> {
    let outcome = registry.and_then(|stage| {
        let (resources, state) = stage.into_parts();
        advance_manifest_state(policy, state, ConfigManifestEvent::Publish)
            .map(|next| ConfigManifest::from_registry(resources, next))
    });
    Ok(outcome)
}

/// SESE 4-chip circuit publishing a sealed `ConfigManifest` from raw TOML.
#[appsdk_chip_compiler::compile_chips(typed)]
pub fn v4_config_publish_circuit() -> impl CompositeChip<V4ConfigPublishColdPolicy, ConfigRawSource, Result<ConfigManifest, ConfigError>> {
    StaticChain::bind_chips(
        "routecodex.v4.config.publish",
        "config_raw_source",
        "config_manifest_result",
        [
            Chip::new(
                "routecodex.v4.l0.fsm_transition",
                "config_raw_source",
                "config_parsed",
                Effect::Pure,
                parse_config_02,
            ),
            Chip::new(
                "validate_config_03",
                "config_parsed",
                "config_schema_validated",
                Effect::Pure,
                validate_config_03,
            ),
            Chip::new(
                "build_config_04",
                "config_schema_validated",
                "config_resource_registry",
                Effect::Pure,
                build_config_04,
            ),
            Chip::new(
                "publish_config_05",
                "config_resource_registry",
                "config_manifest_result",
                Effect::Pure,
                publish_config_05,
            ),
        ],
    )
}
