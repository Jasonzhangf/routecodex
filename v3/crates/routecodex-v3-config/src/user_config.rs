// feature_id: v3.simplified_user_config
// Strict, user-facing config.toml syntax. This module owns only parsing and
// projection into V3Config02AuthoringParsed; Config03-05 remain the unique
// validation, registry, and Manifest compiler chain.

use crate::{
    compile_v3_config_05_manifest, ontology::describe_chip_inspection,
    provider_directory::V3Config02AuthoringResolved, store::build_v3_config_loaded_snapshot,
    store::source_closure_sha256, validation, V3ActiveKeyPolicy, V3Config02AuthoringParsed,
    V3Config05ManifestPublished, V3ConfigError, V3ConfigLoadedSnapshot,
    V3RoutePoolTargetAuthoringConfig, V3RouteTargetKind, V3SelectionPolicy,
};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const STANDARD_ROUTE_POOLS: &[&str] = &[
    "default",
    "main",
    "sub",
    "compact",
    "thinking",
    "coding",
    "longcontext",
    "multimodal",
    "web_search",
    "search",
    "tools",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserRouteDefaultSource {
    ExplicitDefault,
    SynthesizeMainThenSub,
    SynthesizeMainOnly,
    SynthesizeSubOnly,
    MissingDefault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UserRouteDefaultSourceRule {
    require_default: bool,
    require_main: Option<bool>,
    require_sub: Option<bool>,
    source: UserRouteDefaultSource,
}

// @table:decisions object=UserRouteDefaultSource module=user-config
const USER_ROUTE_DEFAULT_SOURCE_RULES: &[UserRouteDefaultSourceRule] = &[
    UserRouteDefaultSourceRule {
        require_default: true,
        require_main: None,
        require_sub: None,
        source: UserRouteDefaultSource::ExplicitDefault,
    },
    UserRouteDefaultSourceRule {
        require_default: false,
        require_main: Some(true),
        require_sub: Some(true),
        source: UserRouteDefaultSource::SynthesizeMainThenSub,
    },
    UserRouteDefaultSourceRule {
        require_default: false,
        require_main: Some(true),
        require_sub: Some(false),
        source: UserRouteDefaultSource::SynthesizeMainOnly,
    },
    UserRouteDefaultSourceRule {
        require_default: false,
        require_main: Some(false),
        require_sub: Some(true),
        source: UserRouteDefaultSource::SynthesizeSubOnly,
    },
    UserRouteDefaultSourceRule {
        require_default: false,
        require_main: Some(false),
        require_sub: Some(false),
        source: UserRouteDefaultSource::MissingDefault,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserPoolFallbackAlias {
    Main,
    Sub,
    None,
}

// @table:decisions object=UserRoutePoolProjection module=user-config
const USER_ROUTE_POOL_PROJECTION_TABLE: &[(&str, UserPoolFallbackAlias)] = &[
    ("thinking", UserPoolFallbackAlias::Main),
    ("coding", UserPoolFallbackAlias::Main),
    ("tools", UserPoolFallbackAlias::Sub),
    ("search", UserPoolFallbackAlias::Sub),
    ("web_search", UserPoolFallbackAlias::Sub),
    ("compact", UserPoolFallbackAlias::None),
    ("multimodal", UserPoolFallbackAlias::None),
    ("longcontext", UserPoolFallbackAlias::None),
];

fn synthesize_default_user_route_pool(
    server_id: &str,
    routes: &BTreeMap<String, V3UserRoutePool>,
) -> Result<V3UserRoutePool, V3ConfigError> {
    let has_default = routes.contains_key("default");
    let has_main = routes.contains_key("main");
    let has_sub = routes.contains_key("sub");
    let source = crate::table_fsm::decide_one(
        USER_ROUTE_DEFAULT_SOURCE_RULES,
        |row| {
            row.require_default == has_default
                && row.require_main.is_none_or(|flag| flag == has_main)
                && row.require_sub.is_none_or(|flag| flag == has_sub)
        },
        |row| row.source,
    )
    .map_err(|_| validation("user route default source decision table missing or ambiguous"))?;

    match source {
        UserRouteDefaultSource::ExplicitDefault => Ok(routes["default"].clone()),
        UserRouteDefaultSource::MissingDefault => Err(validation(format!(
            "user config server {server_id:?} must declare default route pool or main/sub route pools"
        ))),
        UserRouteDefaultSource::SynthesizeMainOnly => {
            let main = routes["main"].clone();
            if main.tiers.is_empty() {
                return Err(validation(format!(
                    "user config pool {server_id}.default must contain at least one tier"
                )));
            }
            Ok(main)
        }
        UserRouteDefaultSource::SynthesizeSubOnly => {
            let sub = routes["sub"].clone();
            if sub.tiers.is_empty() {
                return Err(validation(format!(
                    "user config pool {server_id}.default must contain at least one tier"
                )));
            }
            Ok(sub)
        }
        UserRouteDefaultSource::SynthesizeMainThenSub => {
            let main = &routes["main"];
            let sub = &routes["sub"];
            if main.active_keys.is_some() || sub.active_keys.is_some() {
                return Err(validation(format!(
                    "user config server {server_id:?} declares active_keys on main/sub without an explicit default route pool; declare routes.default explicitly"
                )));
            }
            let mut seen = BTreeSet::<(String, String, Option<String>)>::new();
            let mut tiers = Vec::with_capacity(main.tiers.len() + sub.tiers.len());
            for tier in main.tiers.iter().chain(sub.tiers.iter()) {
                let mut kept = Vec::with_capacity(tier.len());
                for member in tier {
                    let overlaps_wildcard = if member.interface.is_none() {
                        seen.iter()
                            .any(|(p, m, _)| p == &member.provider && m == &member.model)
                    } else {
                        seen.contains(&(member.provider.clone(), member.model.clone(), None))
                    };
                    if !overlaps_wildcard
                        && seen.insert((
                            member.provider.clone(),
                            member.model.clone(),
                            member.interface.clone(),
                        ))
                    {
                        kept.push(member.clone());
                    }
                }
                if !kept.is_empty() {
                    tiers.push(kept);
                }
            }
            if tiers.is_empty() {
                return Err(validation(format!(
                    "user config pool {server_id}.default must contain at least one tier"
                )));
            }
            Ok(V3UserRoutePool {
                selection: main.selection.clone(),
                active_keys: None,
                tiers,
            })
        }
    }
}

fn resolve_projected_user_route_pool<'a>(
    routes: &'a BTreeMap<String, V3UserRoutePool>,
    pool_id: &str,
) -> Option<&'a V3UserRoutePool> {
    if let Some(explicit) = routes.get(pool_id) {
        return Some(explicit);
    }
    let (_, alias) =
        crate::table_fsm::select(USER_ROUTE_POOL_PROJECTION_TABLE, |(id, _)| *id == pool_id)?;
    match alias {
        UserPoolFallbackAlias::Main => routes.get("main"),
        UserPoolFallbackAlias::Sub => routes.get("sub"),
        UserPoolFallbackAlias::None => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3UserConfig01FileSource {
    pub path: std::path::PathBuf,
    pub raw_toml: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct V3UserConfig02RoutingSelectionParsed {
    pub version: u16,
    #[serde(default)]
    pub servers: BTreeMap<String, V3UserServerAuthoringConfig>,
    #[serde(
        default,
        skip_serializing_if = "crate::V3RuntimeAuthoringConfig::is_default"
    )]
    pub runtime: crate::V3RuntimeAuthoringConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct V3UserServerAuthoringConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    #[serde(default = "default_all_entry_protocols")]
    pub endpoints: Vec<String>,
    #[serde(default)]
    pub features: BTreeMap<String, bool>,
    #[serde(default)]
    pub execution: Option<crate::V3ServerExecutionAuthoringConfig>,
    #[serde(default)]
    pub expose_models: Vec<String>,
    #[serde(default = "default_true", alias = "backup_to_default")]
    pub direct_model_backup_to_default: bool,
    #[serde(
        default,
        skip_serializing_if = "crate::V3ProviderPriorityScheduleAuthoringConfig::is_default"
    )]
    pub provider_priority_schedule: crate::V3ProviderPriorityScheduleAuthoringConfig,
    pub routes: BTreeMap<String, V3UserRoutePool>,
}

fn default_true() -> bool {
    true
}

fn default_all_entry_protocols() -> Vec<String> {
    ["responses", "anthropic", "gemini", "openai_chat"]
        .into_iter()
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3UserRoutePool {
    #[serde(default, skip_serializing_if = "V3SelectionPolicy::is_default")]
    pub selection: V3SelectionPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_keys: Option<V3ActiveKeyPolicy>,
    pub tiers: Vec<Vec<V3UserRouteMember>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct V3UserRouteMember {
    #[serde(rename = "use")]
    use_ref: String,
    #[serde(skip)]
    pub provider: String,
    #[serde(skip)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    #[serde(default)]
    pub weight: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct V3UserConfigStore {
    path: PathBuf,
    internal_authoring: V3Config02AuthoringParsed,
}

impl V3UserConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            internal_authoring: crate::internal::v3_internal_user_config_authoring(),
        }
    }

    pub fn with_internal_authoring(
        path: impl Into<PathBuf>,
        internal_authoring: V3Config02AuthoringParsed,
    ) -> Self {
        Self {
            path: path.into(),
            internal_authoring,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn read_routing_selection(
        &self,
    ) -> Result<V3UserConfig02RoutingSelectionParsed, V3ConfigError> {
        let raw_toml = fs::read_to_string(&self.path)?;
        parse_v3_user_config_02_routing(&raw_toml)
    }

    pub fn read_authoring(&self) -> Result<V3Config02AuthoringParsed, V3ConfigError> {
        if !self.internal_authoring.providers.is_empty() {
            return Err(validation(
                "internal user-config authoring must not contain inline providers",
            ));
        }
        let user = self.read_routing_selection()?;
        Ok(self.project_routing_selection_with_sources(user)?.authoring)
    }

    pub fn project_routing_selection(
        &self,
        user: V3UserConfig02RoutingSelectionParsed,
    ) -> Result<V3Config02AuthoringParsed, V3ConfigError> {
        Ok(self.project_routing_selection_with_sources(user)?.authoring)
    }

    fn project_routing_selection_with_sources(
        &self,
        user: V3UserConfig02RoutingSelectionParsed,
    ) -> Result<V3Config02AuthoringResolved, V3ConfigError> {
        if !self.internal_authoring.providers.is_empty() {
            return Err(validation(
                "internal user-config authoring must not contain inline providers",
            ));
        }
        let referenced_models = collect_user_provider_models(&user);
        let config_dir = self.path.parent().ok_or_else(|| {
            validation(format!(
                "user config path {} has no parent directory",
                self.path.display()
            ))
        })?;
        let (providers, provider_sources) =
            crate::provider_config::compile_provider_directory(config_dir, &referenced_models)?;
        for (provider_id, provider) in &providers {
            if !provider.enabled {
                return Err(validation(format!(
                    "user config references disabled provider {provider_id:?}"
                )));
            }
        }
        let catalogue = providers
            .iter()
            .map(|(provider_id, provider)| {
                (
                    provider_id.clone(),
                    provider.models.keys().cloned().collect::<BTreeSet<_>>(),
                )
            })
            .collect();
        let serialized_user = toml::to_string(&user)?;
        let cold_ctx = V3UserConfigProjectColdContext {
            internal_authoring: self.internal_authoring.clone(),
            provider_catalogue: catalogue,
            config_dir: Some(config_dir.to_path_buf()),
        };
        let mut authoring = v3_config_user_project_circuit()
            .run(
                &cold_ctx,
                V3UserConfig01FileSource {
                    path: self.path.clone(),
                    raw_toml: serialized_user,
                },
            )
            .map_err(validation)??;
        authoring.providers = providers;
        Ok(V3Config02AuthoringResolved {
            authoring,
            provider_sources,
        })
    }

    pub fn validate_routing_selection(
        &self,
        user: V3UserConfig02RoutingSelectionParsed,
    ) -> Result<V3Config05ManifestPublished, V3ConfigError> {
        compile_v3_config_05_manifest(self.project_routing_selection(user)?)
    }

    pub fn load_manifest(&self) -> Result<V3Config05ManifestPublished, V3ConfigError> {
        Ok(self.load_snapshot_with_source_identity()?.manifest)
    }

    pub fn load_snapshot_with_source_identity(
        &self,
    ) -> Result<V3ConfigLoadedSnapshot, V3ConfigError> {
        let raw_toml = fs::read_to_string(&self.path)?;
        let canonical_path = fs::canonicalize(&self.path)?;
        let user = parse_v3_user_config_02_routing(&raw_toml)?;
        let resolved = self.project_routing_selection_with_sources(user)?;
        let source_sha256 =
            source_closure_sha256(&canonical_path, &raw_toml, &resolved.provider_sources);
        build_v3_config_loaded_snapshot(canonical_path, source_sha256, resolved.authoring)
    }
}

impl V3UserRouteMember {
    pub fn new(provider: impl Into<String>, model: impl Into<String>, weight: Option<u32>) -> Self {
        let provider = provider.into();
        let model = model.into();
        Self {
            use_ref: format!("{provider}/{model}"),
            provider,
            model,
            interface: None,
            weight,
        }
    }

    pub fn use_ref(&self) -> &str {
        &self.use_ref
    }
}

pub fn generate_v3_user_config_02_routing(
    config: &V3UserConfig02RoutingSelectionParsed,
) -> Result<String, V3ConfigError> {
    let serialized = toml::to_string_pretty(config)?;
    parse_v3_user_config_02_routing(&serialized)?;
    Ok(serialized)
}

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
        if let Some(config_dir) = cold.config_dir.as_deref() {
            if let Some(log_file) = authoring.debug.log_file.as_deref() {
                let log_path = Path::new(log_file);
                if log_path.is_relative() {
                    authoring.debug.log_file =
                        Some(config_dir.join(log_path).display().to_string());
                }
            }
            authoring.debug.projection_drop_log_file = resolve_v3_projection_drop_log_file(
                authoring.debug.projection_drop_log_file.as_deref(),
                authoring.debug.log_file.as_deref(),
                config_dir,
            );
        }
        Ok(authoring)
    });
    Ok(projected)
}

#[compile_chips(typed)]
pub fn v3_config_user_project_circuit() -> impl CompositeChip<
    V3UserConfigProjectColdContext,
    V3UserConfig01FileSource,
    Result<V3Config02AuthoringParsed, V3ConfigError>,
> {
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

pub fn v3_config_user_project_chain_descriptor() -> serde_json::Value {
    describe_chip_inspection(&v3_config_user_project_circuit().inspect())
}

pub fn parse_v3_user_config_02_routing(
    raw: &str,
) -> Result<V3UserConfig02RoutingSelectionParsed, V3ConfigError> {
    validate_v3_user_config_02_routing(toml::from_str(raw)?)
}

fn validate_v3_user_config_02_routing(
    mut parsed: V3UserConfig02RoutingSelectionParsed,
) -> Result<V3UserConfig02RoutingSelectionParsed, V3ConfigError> {
    if parsed.version != 3 {
        return Err(validation("user config version must be 3"));
    }
    if parsed.servers.is_empty() {
        return Err(validation("user config must declare at least one server"));
    }

    for (server_id, server) in &mut parsed.servers {
        if server_id.trim().is_empty() {
            return Err(validation("user config server id must not be empty"));
        }
        for (pool_id, pool) in &mut server.routes {
            if crate::table_fsm::select(STANDARD_ROUTE_POOLS, |pool| *pool == pool_id.as_str())
                .is_none()
            {
                return Err(validation(format!(
                    "user config server {server_id:?} references non-standard route pool {pool_id:?}"
                )));
            }
            validate_pool(server_id, pool_id, pool)?;
        }
        let _ = synthesize_default_user_route_pool(server_id, &server.routes)?;
    }
    Ok(parsed)
}

pub fn project_v3_user_config_03_authoring(
    user: V3UserConfig02RoutingSelectionParsed,
    internal: V3Config02AuthoringParsed,
    provider_catalogue: &BTreeMap<String, BTreeSet<String>>,
) -> Result<V3Config02AuthoringParsed, V3ConfigError> {
    let user = validate_v3_user_config_02_routing(user)?;
    project_validated_user_config_03_authoring(user, internal, provider_catalogue)
}

fn project_validated_user_config_03_authoring(
    user: V3UserConfig02RoutingSelectionParsed,
    mut internal: V3Config02AuthoringParsed,
    provider_catalogue: &BTreeMap<String, BTreeSet<String>>,
) -> Result<V3Config02AuthoringParsed, V3ConfigError> {
    internal.runtime = user.runtime;
    let template = internal
        .route_groups
        .get("routecodex_v3_4444")
        .cloned()
        .ok_or_else(|| validation("internal route pool template is missing"))?;
    internal.route_groups.clear();
    // internal.toml must not declare servers or bind/port; listeners are
    // user-only runtime configuration that projects into the final authoring.
    debug_assert!(internal.servers.is_empty());
    let mut combined_servers = BTreeMap::new();
    for (server_id, server) in user.servers {
        if server.bind.trim().is_empty() {
            return Err(validation(format!(
                "user config server {server_id} bind is empty"
            )));
        }
        if server.port == 0 {
            return Err(validation(format!(
                "user config server {server_id} port must be non-zero"
            )));
        }
        server
            .provider_priority_schedule
            .validate(&format!(
                "user config server {server_id}.provider_priority_schedule"
            ))
            .map_err(validation)?;
        for entry in &server.provider_priority_schedule.providers {
            if !provider_catalogue.contains_key(&entry.provider) {
                return Err(validation(format!(
                    "user config server {server_id}.provider_priority_schedule references unknown provider {}",
                    entry.provider
                )));
            }
        }
        let default_user_pool = synthesize_default_user_route_pool(&server_id, &server.routes)?;
        let default_targets = compile_pool_targets(
            default_user_pool.clone(),
            provider_catalogue,
            &server.provider_priority_schedule,
        )?;
        let mut group = template.clone();
        for (pool_id, pool) in &mut group.pools {
            if pool_id == "default" {
                pool.selection = default_user_pool.selection.clone();
                pool.active_keys = default_user_pool.active_keys.clone();
                pool.targets = default_targets.clone();
            } else {
                let user_pool = resolve_projected_user_route_pool(&server.routes, pool_id);
                pool.selection = user_pool
                    .map(|pool| pool.selection.clone())
                    .unwrap_or_default();
                pool.active_keys = user_pool.and_then(|pool| pool.active_keys.clone());
                pool.targets = if let Some(user_pool) = user_pool {
                    compile_pool_targets(
                        user_pool.clone(),
                        provider_catalogue,
                        &server.provider_priority_schedule,
                    )?
                } else {
                    Vec::new()
                };
            }
        }
        internal.route_groups.insert(server_id.clone(), group);
        combined_servers.insert(
            server_id.clone(),
            crate::V3ServerAuthoringConfig {
                enabled: server.enabled,
                bind: server.bind,
                port: server.port,
                routing_group: server_id,
                endpoints: server.endpoints,
                features: server.features,
                execution: server.execution,
                expose_models: server.expose_models,
                direct_model_backup_to_default: server.direct_model_backup_to_default,
                provider_priority_schedule: server.provider_priority_schedule,
            },
        );
    }

    internal.servers = combined_servers;

    Ok(internal)
}

fn compile_pool_targets(
    user_pool: V3UserRoutePool,
    provider_catalogue: &BTreeMap<String, BTreeSet<String>>,
    priority_schedule: &crate::V3ProviderPriorityScheduleAuthoringConfig,
) -> Result<Vec<V3RoutePoolTargetAuthoringConfig>, V3ConfigError> {
    let tier_count = i32::try_from(user_pool.tiers.len())
        .map_err(|_| validation("user config contains too many route tiers"))?;
    let tier_count_usize = user_pool.tiers.len();
    let mut targets = Vec::new();
    for (tier_index, tier) in user_pool.tiers.into_iter().enumerate() {
        let priority = tier_count
            - i32::try_from(tier_index)
                .map_err(|_| validation("user config contains too many route tiers"))?;
        let equal_weight = tier.len() > 1 && tier[0].weight.is_none();

        for member in tier {
            let known_models = provider_catalogue.get(&member.provider).ok_or_else(|| {
                validation(format!(
                    "user config references unknown provider/model {}/{}",
                    member.provider, member.model
                ))
            })?;
            if !known_models.contains(&member.model) {
                return Err(validation(format!(
                    "user config references unknown provider/model {}/{}",
                    member.provider, member.model
                )));
            }

            if let Some(entry) = priority_schedule
                .providers
                .iter()
                .find(|entry| entry.provider == member.provider)
            {
                if entry.peak_tier > tier_count_usize || entry.off_peak_tier > tier_count_usize {
                    return Err(validation(format!(
                        "user config provider {} schedule tier exceeds pool tier count {}",
                        entry.provider, tier_count_usize
                    )));
                }
            }

            targets.push(V3RoutePoolTargetAuthoringConfig {
                kind: V3RouteTargetKind::ProviderModel,
                id: None,
                provider: Some(member.provider),
                model: Some(member.model),
                key: None,
                interface: member.interface,
                priority: Some(priority),
                weight: member.weight.or(equal_weight.then_some(1)),
            });
        }
    }
    Ok(targets)
}

fn collect_user_provider_models(
    user: &V3UserConfig02RoutingSelectionParsed,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut referenced = BTreeMap::<String, BTreeSet<String>>::new();
    for server in user.servers.values() {
        for pool in server.routes.values() {
            for tier in &pool.tiers {
                for member in tier {
                    referenced
                        .entry(member.provider.clone())
                        .or_default()
                        .insert(member.model.clone());
                }
            }
        }
    }
    referenced
}

fn validate_pool(
    server_id: &str,
    pool_id: &str,
    pool: &mut V3UserRoutePool,
) -> Result<(), V3ConfigError> {
    if pool_id.trim().is_empty() {
        return Err(validation(format!(
            "user config server {server_id:?} contains an empty pool id"
        )));
    }
    if pool.tiers.is_empty() && pool_id == "default" {
        return Err(validation(format!(
            "user config pool {server_id}.{pool_id} must contain at least one tier"
        )));
    }

    match (&pool.selection.strategy, pool.active_keys.as_ref()) {
        (crate::V3SelectionStrategy::ActiveQueue, None) => {
            return Err(validation(format!(
                "user config pool {server_id}.{pool_id} active_queue requires active_keys"
            )))
        }
        (
            crate::V3SelectionStrategy::Priority | crate::V3SelectionStrategy::Weighted,
            Some(_),
        ) => {
            return Err(validation(format!(
                "user config pool {server_id}.{pool_id} active_keys supports active_queue, round_robin, or sticky selection only"
            )))
        }
        _ => {}
    }

    let mut pool_members = BTreeSet::new();
    for (tier_index, tier) in pool.tiers.iter_mut().enumerate() {
        if tier.is_empty() {
            return Err(validation(format!(
                "user config pool {server_id}.{pool_id} tier {} must not be empty",
                tier_index + 1
            )));
        }
        let has_explicit_weight = tier.iter().any(|member| member.weight.is_some());
        let has_implicit_weight = tier.iter().any(|member| member.weight.is_none());
        if tier.len() > 1 && has_explicit_weight && has_implicit_weight {
            return Err(validation(format!(
                "user config pool {server_id}.{pool_id} tier {} must either set every weight or omit every weight",
                tier_index + 1
            )));
        }

        for member in tier {
            if matches!(member.weight, Some(0)) {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} weights must be positive"
                )));
            }
            let (provider, model) = parse_provider_model_ref(&member.use_ref).map_err(|message| {
                validation(format!(
                    "user config pool {server_id}.{pool_id} has invalid use reference {:?}: {message}",
                    member.use_ref
                ))
            })?;
            member.provider = provider.to_string();
            member.model = model.to_string();
            if member
                .interface
                .as_deref()
                .is_some_and(|value| value.trim().is_empty())
            {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} has empty interface for {}/{}",
                    member.provider, member.model
                )));
            }
            let overlaps_wildcard = if member.interface.is_none() {
                pool_members
                    .iter()
                    .any(|(p, m, _)| p == &member.provider && m == &member.model)
            } else {
                pool_members.contains(&(member.provider.clone(), member.model.clone(), None))
            };
            if overlaps_wildcard
                || !pool_members.insert((
                    member.provider.clone(),
                    member.model.clone(),
                    member.interface.clone(),
                ))
            {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} repeats provider/model {}/{}",
                    member.provider, member.model
                )));
            }
        }
    }

    if let Some(active_keys) = pool.active_keys.as_ref() {
        let mut active_members = BTreeSet::new();
        for member in &active_keys.members {
            if member.provider.trim().is_empty() || member.alias.trim().is_empty() {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} active_keys members require non-empty provider and alias"
                )));
            }
            if !pool_members
                .iter()
                .any(|(provider, _, _)| provider == &member.provider)
            {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} active_keys references provider {} outside this pool",
                    member.provider
                )));
            }
            if !active_members.insert((member.provider.clone(), member.alias.clone())) {
                return Err(validation(format!(
                    "user config pool {server_id}.{pool_id} active_keys repeats provider/alias {}/{}",
                    member.provider, member.alias
                )));
            }
        }
    }
    Ok(())
}

fn parse_provider_model_ref(value: &str) -> Result<(&str, &str), &'static str> {
    if value.trim() != value {
        return Err("leading or trailing whitespace is not allowed");
    }
    let Some((provider, model)) = value.split_once('/') else {
        return Err("expected <provider-id>/<model-id>");
    };
    if provider.is_empty() || model.is_empty() {
        return Err("provider id and model id must both be non-empty");
    }
    Ok((provider, model))
}

/// 解析 stage-3 投影丢弃日志路径：显式配置的相对路径相对 config 目录；未配置时
/// 默认落在已解析 debug log 同目录，没有 debug log 时落在 config 目录。
fn resolve_v3_projection_drop_log_file(
    configured: Option<&str>,
    resolved_log_file: Option<&str>,
    config_dir: &Path,
) -> Option<String> {
    if let Some(configured) = configured {
        let path = Path::new(configured);
        return Some(if path.is_relative() {
            config_dir.join(path).display().to_string()
        } else {
            configured.to_string()
        });
    }
    let parent = resolved_log_file
        .and_then(|log_file| Path::new(log_file).parent())
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(config_dir);
    Some(parent.join("projection-drops.jsonl").display().to_string())
}

#[cfg(test)]
mod tests {
    use super::resolve_v3_projection_drop_log_file;
    use std::path::Path;

    #[test]
    fn projection_drop_log_defaults_beside_resolved_debug_log() {
        assert_eq!(
            resolve_v3_projection_drop_log_file(
                None,
                Some("/var/log/rcc/debug.log"),
                Path::new("/etc/rcc"),
            )
            .as_deref(),
            Some("/var/log/rcc/projection-drops.jsonl")
        );
    }

    #[test]
    fn projection_drop_log_defaults_to_config_dir_without_debug_log() {
        assert_eq!(
            resolve_v3_projection_drop_log_file(None, None, Path::new("/etc/rcc")).as_deref(),
            Some("/etc/rcc/projection-drops.jsonl")
        );
    }

    #[test]
    fn projection_drop_log_resolves_relative_config_and_keeps_absolute() {
        assert_eq!(
            resolve_v3_projection_drop_log_file(
                Some("drops/projection.jsonl"),
                None,
                Path::new("/etc/rcc"),
            )
            .as_deref(),
            Some("/etc/rcc/drops/projection.jsonl")
        );
        assert_eq!(
            resolve_v3_projection_drop_log_file(
                Some("/var/log/rcc/drops.jsonl"),
                None,
                Path::new("/etc/rcc"),
            )
            .as_deref(),
            Some("/var/log/rcc/drops.jsonl")
        );
    }

    #[test]
    fn route_member_projects_optional_interface() {
        use super::{
            compile_pool_targets, generate_v3_user_config_02_routing,
            parse_v3_user_config_02_routing,
        };
        use std::collections::BTreeMap;
        let raw = r#"
version = 3
[servers.srv_a]
bind = "127.0.0.1"
port = 14444
endpoints = ["responses"]
[servers.srv_a.routes.default]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", weight = 100 },
  ],
]
[servers.srv_a.routes.thinking]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "responses", weight = 100 },
    { use = "goaichat/minimax-m4", weight = 100 },
  ],
]
"#;
        let parsed = parse_v3_user_config_02_routing(raw).expect("parse user config");
        let tier = &parsed.servers["srv_a"].routes["thinking"].tiers[0];
        assert_eq!(tier[0].interface.as_deref(), Some("responses"));
        assert_eq!(tier[1].interface, None);

        let roundtrip = generate_v3_user_config_02_routing(&parsed).expect("roundtrip");
        let reparsed = parse_v3_user_config_02_routing(&roundtrip).expect("reparse");
        assert_eq!(
            reparsed.servers["srv_a"].routes["thinking"].tiers[0][0]
                .interface
                .as_deref(),
            Some("responses")
        );

        let mut catalogue = BTreeMap::new();
        catalogue.insert(
            "goaichat".to_string(),
            ["deepseek-v4.1-flash-1214", "minimax-m4"]
                .into_iter()
                .map(str::to_string)
                .collect(),
        );
        let projected = compile_pool_targets(
            parsed.servers["srv_a"].routes["thinking"].clone(),
            &catalogue,
            &crate::V3ProviderPriorityScheduleAuthoringConfig::default(),
        )
        .expect("project pool");
        assert_eq!(projected[0].interface.as_deref(), Some("responses"));
        assert_eq!(projected[1].interface, None);
    }

    #[test]
    fn route_pool_allows_distinct_interfaces_and_rejects_duplicate_or_wildcard_overlap() {
        use super::parse_v3_user_config_02_routing;
        let ok_raw = r#"
version = 3
[servers.srv_a]
bind = "127.0.0.1"
port = 14444
endpoints = ["responses"]
[servers.srv_a.routes.default]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "responses", weight = 100 },
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "anthropic", weight = 100 },
  ],
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "openai", weight = 100 },
  ],
]
"#;
        let parsed = parse_v3_user_config_02_routing(ok_raw).expect("distinct interfaces allowed");
        assert_eq!(parsed.servers["srv_a"].routes["default"].tiers.len(), 2);

        let dup_raw = r#"
version = 3
[servers.srv_a]
bind = "127.0.0.1"
port = 14444
endpoints = ["responses"]
[servers.srv_a.routes.default]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "responses", weight = 100 },
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "responses", weight = 100 },
  ],
]
"#;
        assert!(
            parse_v3_user_config_02_routing(dup_raw).is_err(),
            "duplicate interface must fail"
        );

        let overlap_raw = r#"
version = 3
[servers.srv_a]
bind = "127.0.0.1"
port = 14444
endpoints = ["responses"]
[servers.srv_a.routes.default]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "goaichat/deepseek-v4.1-flash-1214", weight = 100 },
    { use = "goaichat/deepseek-v4.1-flash-1214", interface = "responses", weight = 100 },
  ],
]
"#;
        assert!(
            parse_v3_user_config_02_routing(overlap_raw).is_err(),
            "wildcard + explicit interface overlap must fail"
        );
    }
}
