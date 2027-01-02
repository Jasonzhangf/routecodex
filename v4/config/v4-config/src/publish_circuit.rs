// @chip:circuit-pure
//! SESE 4-chip typed circuit publishing a sealed `ConfigManifest` from raw TOML.

use crate::auth_circuit::{validate_provider_auth, V4ConfigAuthColdPolicy};
use crate::compiled::{compile_provider, opt_trimmed};
use crate::compiled_server::{classify_default_pool_source, compile_server};
use crate::manifest::{
    ConfigError, ConfigManifest, ConfigParsed, ConfigRawSource, ConfigResourceRegistry,
    ConfigSchemaValidated,
};
use crate::schema::{
    deserialize_raw_toml, merge_external_providers, RawConfigToml, RawRoutePool, RawServerConfig,
};
use crate::schema_meta::{
    effective_base_url, effective_protocol, expand_discovered_secret_keys, extract_provider_meta,
    normalize_auth_entries, resolve_member_ref,
};
use crate::tables::{
    parse_entry_protocol, DefaultPoolSource, SelectionStrategy, UpstreamStreamMode,
    DEFAULT_POOL_SYNTH_PLAN,
};
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::fsm::TransitionRow;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use std::collections::BTreeSet;
use v4_ontology::l0::{l0_fsm_transition, V4L0FsmTransitionPolicy};
use v4_ontology::sealed::SealedState;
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

fn validate_route_pool_tiers(
    server_name: &str,
    pool_name: &str,
    pool: &RawRoutePool,
) -> Result<(), ConfigError> {
    mux::select_result(
        logic::not(pool.tiers.is_empty()),
        (),
        ConfigError::new(
            "CFG_ROUTE_EMPTY_TIERS",
            format!("server `{server_name}` `{pool_name}` route pool must declare at least one tier"),
        ),
    )?;
    pool.tiers.iter().try_fold((), |(), tier| {
        mux::select_result(
            logic::not(tier.is_empty()),
            (),
            ConfigError::new(
                "CFG_ROUTE_EMPTY_TIER",
                format!("server `{server_name}` `{pool_name}` route pool contains an empty tier"),
            ),
        )
    })
}

fn validate_provider_block(
    policy: &V4ConfigAuthColdPolicy,
    provider_name: &str,
    provider: &crate::schema::RawProviderConfig,
) -> Result<(), ConfigError> {
    let protocol_label = effective_protocol(provider).ok_or_else(|| {
        ConfigError::new(
            "CFG_UNKNOWN_PROTOCOL",
            format!("provider `{provider_name}` must declare a protocol"),
        )
    })?;
    parse_entry_protocol(protocol_label)?;
    provider.interfaces.values().try_fold((), |(), iface| {
        opt_trimmed(&iface.protocol)
            .map(|label| parse_entry_protocol(&label).map(|_| ()))
            .transpose()
            .map(|_| ())
    })?;
    mux::select_result(
        effective_base_url(provider).is_some(),
        (),
        ConfigError::new(
            "CFG_EMPTY_BASE_URL",
            format!("provider `{provider_name}` must declare a non-empty base_url"),
        ),
    )?;
    let meta = extract_provider_meta(provider);
    mux::select_result(
        logic::not(meta.models.is_empty()),
        (),
        ConfigError::new(
            "CFG_EMPTY_MODELS",
            format!("provider `{provider_name}` must declare at least one model"),
        ),
    )?;
    meta.models.iter().try_fold((), |(), model| {
        mux::select_result(
            logic::not(model.trim().is_empty()),
            (),
            ConfigError::new(
                "CFG_EMPTY_MODEL_ID",
                format!("provider `{provider_name}` contains an empty model id"),
            ),
        )
    })?;
    provider
        .responses
        .as_ref()
        .and_then(|resp| opt_trimmed(&resp.streaming))
        .map(|label| UpstreamStreamMode::from_label(&label).map(|_| ()))
        .transpose()?;
    provider
        .auth
        .as_ref()
        .map(|auth| {
            let active_entries: Vec<_> = normalize_auth_entries(auth)
                .into_iter()
                .filter(|entry| entry.enabled.unwrap_or(true))
                .collect();
            validate_provider_auth(policy, provider_name, &auth.auth_type, &active_entries)
        })
        .unwrap_or(Ok(()))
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
    server.routes.iter().try_fold((), |(), (_pool, cfg)| {
        cfg.selection
            .as_ref()
            .and_then(|sel| opt_trimmed(&sel.strategy))
            .map(|label| SelectionStrategy::from_label(&label).map(|_| ()))
            .transpose()
            .map(|_| ())
    })?;
    let source = classify_default_pool_source(&server.routes)?;
    mux::select_result(
        cmp::ne(source, DefaultPoolSource::MissingDefault),
        (),
        ConfigError::new(
            "CFG_MISSING_DEFAULT_ROUTE",
            format!("server `{server_name}` is missing required `default` route pool"),
        ),
    )?;
    let (_, plan_keys) = lut::lookup_unique(DEFAULT_POOL_SYNTH_PLAN, |(candidate, _)| {
        cmp::eq(*candidate, source)
    })
    .map_err(|code| ConfigError::new("CFG_DEFAULT_POOL_SYNTH_ERROR", code))?;
    plan_keys.iter().try_fold((), |(), pool_key| {
        let pool = server.routes.get(*pool_key).ok_or_else(|| {
            ConfigError::new(
                "CFG_MISSING_DEFAULT_ROUTE",
                format!("server `{server_name}` is missing route pool `{pool_key}`"),
            )
        })?;
        validate_route_pool_tiers(server_name, pool_key, pool)
    })
}

fn check_route_references(raw: &RawConfigToml) -> Result<(), ConfigError> {
    raw.servers.iter().try_fold((), |(), (server_name, server)| {
        server
            .routes
            .iter()
            .try_fold((), |(), (pool_name, pool)| {
                pool.tiers.iter().try_fold((), |(), tier| {
                    tier.iter().try_fold((), |(), member| {
                        let (provider_name, model_name) = resolve_member_ref(member);
                        mux::select_result(
                            logic::and(
                                raw.providers.contains_key(&provider_name),
                                logic::not(model_name.is_empty()),
                            ),
                            (),
                            ConfigError::new(
                                "CFG_UNKNOWN_ROUTE_PROVIDER",
                                format!(
                                    "server `{server_name}` pool `{pool_name}` references unknown provider `{provider_name}` or empty model `{model_name}`"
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
        .and_then(|mut raw| {
            merge_external_providers(&mut raw, source.external_providers())
                .map_err(|(_id, code, msg)| ConfigError::new(code, msg))?;
            expand_discovered_secret_keys(&mut raw, source.discovered_secret_keys());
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
        let supported_version = logic::or(cmp::eq(raw.version, 2), cmp::eq(raw.version, 3));
        mux::select_result(
            supported_version,
            (),
            ConfigError::new(
                "CFG_UNSUPPORTED_VERSION",
                format!("expected config version 2 or 3, got {}", raw.version),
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
        check_route_references(&raw)?;
        let providers = raw
            .providers
            .iter()
            .map(|(name, cfg)| compile_provider(name, cfg, opt_trimmed(&cfg.compat_profile)))
            .collect::<Result<Vec<_>, _>>()?;
        let servers = raw
            .servers
            .iter()
            .map(|(name, cfg)| compile_server(name, cfg))
            .collect::<Result<Vec<_>, _>>()?;
        let endpoints: Vec<String> = raw
            .servers
            .values()
            .flat_map(|server| {
                server
                    .endpoints
                    .iter()
                    .filter_map(|ep| parse_entry_protocol(ep).ok().map(|p| p.as_str().to_string()))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        advance_manifest_state(policy, state, ConfigManifestEvent::RegistryOk)
            .map(|next| ConfigResourceRegistry::new(servers, providers, endpoints, next))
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
