// @chip:circuit-pure
//! Read-only compiled configuration projections stored inside `ConfigManifest`.
//!
//! All fields stay private and omit `Deserialize` and `Default` so callers can
//! only read validated topology produced by `v4_config_publish_circuit`.

use crate::manifest::ConfigError;
use crate::schema::{
    effective_base_url, effective_protocol, extract_provider_meta, normalize_auth_entries,
    resolve_member_ref, RawAccountRotationConfig, RawAuthEntry, RawConcurrencyConfig,
    RawProviderConfig, RawProviderInterface, RawRouteMember, RawServerConfig,
};
use crate::synth_circuit::{
    v4_config_synthesize_default_pool_circuit, RoutePoolsFacts, DEFAULT_POOL_SYNTH_POLICY,
};
use crate::tables::{
    parse_entry_protocol, DefaultPoolSource, EntryProtocol, SelectionStrategy, UpstreamStreamMode,
    DEFAULT_POOL_SYNTH_PLAN,
};
use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use std::collections::{BTreeMap, BTreeSet};
use v4_ontology::sealed::{ProviderId, ServerId};

/// Compiled static auth entry owned by a [`CompiledProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledAuthEntry {
    alias: String,
    env: Option<String>,
    api_key: Option<String>,
    token_file: Option<String>,
    secret_file: Option<String>,
    secret_key: Option<String>,
}

impl CompiledAuthEntry {
    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn env(&self) -> Option<&str> {
        self.env.as_deref()
    }

    pub fn api_key(&self) -> Option<&str> {
        self.api_key.as_deref()
    }

    pub fn token_file(&self) -> Option<&str> {
        self.token_file.as_deref()
    }

    pub fn secret_file(&self) -> Option<&str> {
        self.secret_file.as_deref()
    }

    pub fn secret_key(&self) -> Option<&str> {
        self.secret_key.as_deref()
    }
}

/// Compiled provider interface override (`protocol`, `base_url`, `compat_profile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledInterface {
    protocol: EntryProtocol,
    base_url: String,
    compat_profile: Option<String>,
}

impl CompiledInterface {
    pub fn protocol(&self) -> EntryProtocol {
        self.protocol
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn compat_profile(&self) -> Option<&str> {
        self.compat_profile.as_deref()
    }
}

pub const DEFAULT_ACQUIRE_TIMEOUT_MS: u64 = 60_000;
pub const DEFAULT_STALE_LEASE_MS: u64 = 300_000;
pub const DEFAULT_ROTATION_PERIOD_MS: u64 = 3_600_000;

/// Compiled provider account-rotation sliding window policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledAccountRotation {
    members: Vec<String>,
    period_ms: u64,
    active_size: usize,
}

impl CompiledAccountRotation {
    pub fn members(&self) -> &[String] {
        &self.members
    }

    pub fn period_ms(&self) -> u64 {
        self.period_ms
    }

    pub fn active_size(&self) -> usize {
        self.active_size
    }
}

/// Compiled provider concurrency admission and queue-wait policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledConcurrencyPolicy {
    max_in_flight: Option<u32>,
    acquire_timeout_ms: u64,
    stale_lease_ms: u64,
    wait_until_slot: bool,
    backoff_ladder_ms: Vec<u64>,
}

impl CompiledConcurrencyPolicy {
    pub fn max_in_flight(&self) -> Option<u32> {
        self.max_in_flight
    }

    pub fn acquire_timeout_ms(&self) -> u64 {
        self.acquire_timeout_ms
    }

    pub fn stale_lease_ms(&self) -> u64 {
        self.stale_lease_ms
    }

    pub fn wait_until_slot(&self) -> bool {
        self.wait_until_slot
    }

    pub fn backoff_ladder_ms(&self) -> &[u64] {
        &self.backoff_ladder_ms
    }
}

/// Compiled upstream provider definition with validated identity and static auth entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledProvider {
    id: ProviderId,
    protocol: EntryProtocol,
    base_url: String,
    models: Vec<String>,
    auth_entries: Vec<CompiledAuthEntry>,
    compat_profile: Option<String>,
    interfaces: BTreeMap<String, CompiledInterface>,
    capabilities: Vec<String>,
    headers: Vec<(String, String)>,
    timeout_ms: u64,
    sse_first_frame_timeout_ms: u64,
    concurrency: CompiledConcurrencyPolicy,
    upstream_stream_mode: UpstreamStreamMode,
    model_failover_models: Vec<String>,
    account_rotation: Option<CompiledAccountRotation>,
    model_turn_limits: BTreeMap<String, u64>,
    vision_models: BTreeSet<String>,
    non_vision_models: BTreeSet<String>,
    provider_vision_capable: bool,
}

impl CompiledProvider {
    pub fn id(&self) -> &ProviderId {
        &self.id
    }

    pub fn protocol(&self) -> EntryProtocol {
        self.protocol
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn models(&self) -> &[String] {
        &self.models
    }

    pub fn auth_entries(&self) -> &[CompiledAuthEntry] {
        &self.auth_entries
    }

    pub fn compat_profile(&self) -> Option<&str> {
        self.compat_profile.as_deref()
    }

    pub fn interface(&self, name: &str) -> Option<&CompiledInterface> {
        self.interfaces.get(name.trim())
    }

    pub fn interfaces(&self) -> &BTreeMap<String, CompiledInterface> {
        &self.interfaces
    }

    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    pub fn sse_first_frame_timeout_ms(&self) -> u64 {
        self.sse_first_frame_timeout_ms
    }

    pub fn concurrency(&self) -> &CompiledConcurrencyPolicy {
        &self.concurrency
    }

    pub fn upstream_stream_mode(&self) -> UpstreamStreamMode {
        self.upstream_stream_mode
    }

    pub fn model_failover_models(&self) -> &[String] {
        &self.model_failover_models
    }

    pub fn account_rotation(&self) -> Option<&CompiledAccountRotation> {
        self.account_rotation.as_ref()
    }

    pub fn model_turn_limit(&self, model: &str) -> Option<u64> {
        self.model_turn_limits.get(model.trim()).copied()
    }

    pub fn model_turn_limits(&self) -> &BTreeMap<String, u64> {
        &self.model_turn_limits
    }

    pub fn model_supports_vision(&self, model: &str) -> bool {
        let key = model.trim();
        logic::or(
            self.vision_models.contains(key),
            logic::and(
                self.provider_vision_capable,
                logic::not(self.non_vision_models.contains(key)),
            ),
        )
    }
}

/// Compiled route tier member pointing to a validated [`ProviderId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledRouteMember {
    provider_id: ProviderId,
    model: String,
    interface: Option<String>,
    weight: u32,
}

impl CompiledRouteMember {
    pub fn provider_id(&self) -> &ProviderId {
        &self.provider_id
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn interface(&self) -> Option<&str> {
        self.interface.as_deref()
    }

    pub fn weight(&self) -> u32 {
        self.weight
    }
}

/// Compiled server listener definition and route tier pools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledServer {
    id: ServerId,
    enabled: bool,
    bind: String,
    port: u16,
    endpoints: Vec<EntryProtocol>,
    expose_models: Vec<String>,
    turn_route_split: bool,
    residence_timeout_ms: u64,
    pools: BTreeMap<String, Vec<Vec<CompiledRouteMember>>>,
    pool_selections: BTreeMap<String, SelectionStrategy>,
}

impl CompiledServer {
    pub fn id(&self) -> &ServerId {
        &self.id
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn bind(&self) -> &str {
        &self.bind
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn endpoints(&self) -> &[EntryProtocol] {
        &self.endpoints
    }

    pub fn expose_models(&self) -> &[String] {
        &self.expose_models
    }

    pub fn turn_route_split(&self) -> bool {
        self.turn_route_split
    }

    pub fn residence_timeout_ms(&self) -> u64 {
        self.residence_timeout_ms
    }

    pub fn default_tiers(&self) -> &[Vec<CompiledRouteMember>] {
        self.pools.get("default").map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn pool_tiers(&self, name: &str) -> Option<&[Vec<CompiledRouteMember>]> {
        self.pools.get(name).map(Vec::as_slice)
    }

    pub fn pool_selection(&self, pool: &str) -> SelectionStrategy {
        self.pool_selections
            .get(pool)
            .copied()
            .unwrap_or(SelectionStrategy::Priority)
    }

    pub fn pool_names(&self) -> Vec<&str> {
        self.pools.keys().map(String::as_str).collect()
    }
}

pub(crate) fn opt_trimmed(raw: &Option<String>) -> Option<String> {
    raw.as_deref()
        .map(str::trim)
        .filter(|value| logic::not(value.is_empty()))
        .map(str::to_owned)
}

fn compile_auth_entry(entry: &RawAuthEntry) -> CompiledAuthEntry {
    CompiledAuthEntry {
        alias: entry.alias.trim().to_string(),
        env: opt_trimmed(&entry.env),
        api_key: opt_trimmed(&entry.api_key),
        token_file: opt_trimmed(&entry.token_file),
        secret_file: opt_trimmed(&entry.secret_file),
        secret_key: opt_trimmed(&entry.secret_key),
    }
}

fn compile_interface(
    raw: &RawProviderInterface,
    fallback_protocol: EntryProtocol,
    fallback_base_url: &str,
) -> Result<CompiledInterface, ConfigError> {
    let protocol = opt_trimmed(&raw.protocol)
        .map(|label| parse_entry_protocol(&label))
        .transpose()?
        .unwrap_or(fallback_protocol);
    let base_url = opt_trimmed(&raw.base_url).unwrap_or_else(|| fallback_base_url.to_string());
    Ok(CompiledInterface {
        protocol,
        base_url,
        compat_profile: opt_trimmed(&raw.compat_profile),
    })
}

fn compile_route_member(member: &RawRouteMember) -> Result<CompiledRouteMember, ConfigError> {
    let (provider_name, model_name) = resolve_member_ref(member);
    let provider_id = ProviderId::parse(&provider_name).map_err(|code| {
        ConfigError::new(
            "CFG_INVALID_PROVIDER_ID",
            format!("{code}: `{provider_name}`"),
        )
    })?;
    let raw_weight = member.weight.unwrap_or(1);
    let weight = mux::mux2(cmp::gt(raw_weight, 0), raw_weight, 1);
    Ok(CompiledRouteMember {
        provider_id,
        model: model_name,
        interface: opt_trimmed(&member.interface),
        weight,
    })
}

fn compile_concurrency_policy(
    provider_name: &str,
    raw: Option<&RawConcurrencyConfig>,
) -> Result<CompiledConcurrencyPolicy, ConfigError> {
    let default_policy = CompiledConcurrencyPolicy {
        max_in_flight: None,
        acquire_timeout_ms: DEFAULT_ACQUIRE_TIMEOUT_MS,
        stale_lease_ms: DEFAULT_STALE_LEASE_MS,
        wait_until_slot: false,
        backoff_ladder_ms: Vec::new(),
    };
    mux::mux_opt_lazy(
        raw,
        |cfg| {
            let max_is_zero = cmp::eq(cfg.max_in_flight, Some(0));
            let ladder_has_zero = cfg
                .backoff_ladder_ms
                .iter()
                .fold(false, |acc, &ms| logic::or(acc, cmp::eq(ms, 0)));
            let invalid = logic::or(max_is_zero, ladder_has_zero);
            let raw_acquire = cfg.acquire_timeout_ms.unwrap_or(0);
            let raw_stale = cfg.stale_lease_ms.unwrap_or(0);
            let acquire_timeout_ms = mux::mux2(
                cmp::gt(raw_acquire, 0),
                raw_acquire,
                DEFAULT_ACQUIRE_TIMEOUT_MS,
            );
            let stale_lease_ms = mux::mux2(
                cmp::gt(raw_stale, 0),
                raw_stale,
                DEFAULT_STALE_LEASE_MS,
            );
            let compiled = CompiledConcurrencyPolicy {
                max_in_flight: cfg.max_in_flight,
                acquire_timeout_ms,
                stale_lease_ms,
                wait_until_slot: cfg.wait_until_slot.unwrap_or(false),
                backoff_ladder_ms: cfg.backoff_ladder_ms.clone(),
            };
            mux::mux2_owned(
                invalid,
                Err(ConfigError::new(
                    "CFG_INVALID_CONCURRENCY",
                    format!(
                        "provider `{provider_name}` concurrency requires positive maxInFlight and backoffLadderMs values"
                    ),
                )),
                Ok(compiled),
            )
        },
        || Ok(default_policy),
    )
}

fn compile_account_rotation(
    provider_name: &str,
    raw: Option<&RawAccountRotationConfig>,
) -> Result<Option<CompiledAccountRotation>, ConfigError> {
    mux::mux_opt_lazy(
        raw,
        |cfg| {
            let trimmed: Vec<String> = cfg
                .members
                .iter()
                .map(|m| m.trim().to_owned())
                .collect();
            let has_empty = trimmed
                .iter()
                .fold(false, |acc, m| logic::or(acc, m.is_empty()));
            let unique_count = trimmed.iter().cloned().collect::<BTreeSet<_>>().len();
            let has_dup = cmp::ne(unique_count, trimmed.len());
            let bad_period = cmp::eq(cfg.period_ms, Some(0));
            let bad_size = cmp::eq(cfg.active_size, Some(0));
            let invalid = logic::or(
                logic::or(trimmed.is_empty(), has_empty),
                logic::or(has_dup, logic::or(bad_period, bad_size)),
            );
            let period_ms = cfg.period_ms.unwrap_or(DEFAULT_ROTATION_PERIOD_MS);
            let active_size = cfg.active_size.unwrap_or(1);
            let compiled = CompiledAccountRotation {
                members: trimmed,
                period_ms,
                active_size,
            };
            mux::mux2_owned(
                invalid,
                Err(ConfigError::new(
                    "CFG_INVALID_ACCOUNT_ROTATION",
                    format!(
                        "provider `{provider_name}` account_rotation requires unique non-empty members and positive period_ms/active_size"
                    ),
                )),
                Ok(Some(compiled)),
            )
        },
        || Ok(None),
    )
}

fn validate_model_turn_limits(
    provider_name: &str,
    limits: &BTreeMap<String, u64>,
) -> Result<(), ConfigError> {
    let has_zero = limits
        .values()
        .fold(false, |acc, &limit| logic::or(acc, cmp::eq(limit, 0)));
    mux::mux2_owned(
        has_zero,
        Err(ConfigError::new(
            "CFG_INVALID_TURN_LIMIT",
            format!(
                "provider `{provider_name}` exclude_at_estimated_turns must be > 0"
            ),
        )),
        Ok(()),
    )
}

pub(crate) fn compile_provider(
    name: &str,
    raw: &RawProviderConfig,
    compat_profile: Option<String>,
) -> Result<CompiledProvider, ConfigError> {
    let id = ProviderId::parse(name)
        .map_err(|code| ConfigError::new("CFG_INVALID_PROVIDER_ID", format!("{code}: `{name}`")))?;
    let protocol_label = effective_protocol(raw).ok_or_else(|| {
        ConfigError::new(
            "CFG_UNKNOWN_PROTOCOL",
            format!("provider `{name}` must declare a protocol"),
        )
    })?;
    let protocol = parse_entry_protocol(protocol_label)?;
    let base_url = effective_base_url(raw)
        .ok_or_else(|| {
            ConfigError::new(
                "CFG_EMPTY_BASE_URL",
                format!("provider `{name}` must declare a non-empty base_url"),
            )
        })?
        .to_string();
    let meta = extract_provider_meta(raw);
    let auth_entries = raw
        .auth
        .as_ref()
        .map(normalize_auth_entries)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.enabled.unwrap_or(true))
        .map(compile_auth_entry)
        .collect();
    let interfaces = raw
        .interfaces
        .iter()
        .map(|(iface_name, iface)| {
            compile_interface(iface, protocol, &base_url)
                .map(|compiled| (iface_name.trim().to_string(), compiled))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let headers = raw
        .headers
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let upstream_stream_mode = raw
        .responses
        .as_ref()
        .and_then(|resp| opt_trimmed(&resp.streaming))
        .map(|label| UpstreamStreamMode::from_label(&label))
        .transpose()?
        .unwrap_or(UpstreamStreamMode::Client);
    let model_failover_models = raw
        .v3
        .as_ref()
        .and_then(|v3| v3.model_failover.as_ref())
        .map(|mf| {
            mf.models
                .iter()
                .map(|m| m.trim())
                .filter(|m| logic::not(m.is_empty()))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let concurrency = compile_concurrency_policy(name, raw.concurrency.as_ref())?;
    let account_rotation = compile_account_rotation(
        name,
        raw.v3.as_ref().and_then(|v3| v3.account_rotation.as_ref()),
    )?;
    validate_model_turn_limits(name, &meta.model_turn_limits)?;
    Ok(CompiledProvider {
        id,
        protocol,
        base_url,
        models: meta.models,
        auth_entries,
        compat_profile,
        interfaces,
        capabilities: meta.capabilities,
        headers,
        timeout_ms: raw.timeout.unwrap_or(0),
        sse_first_frame_timeout_ms: raw.sse_first_frame_timeout_ms.unwrap_or(0),
        concurrency,
        upstream_stream_mode,
        model_failover_models,
        account_rotation,
        model_turn_limits: meta.model_turn_limits,
        vision_models: meta.vision_models,
        non_vision_models: meta.non_vision_models,
        provider_vision_capable: meta.provider_vision_capable,
    })
}

pub(crate) fn classify_default_pool_source(
    routes: &BTreeMap<String, crate::schema::RawRoutePool>,
) -> Result<DefaultPoolSource, ConfigError> {
    let facts = RoutePoolsFacts {
        has_default: routes.contains_key("default"),
        has_main: routes.contains_key("main"),
        has_sub: routes.contains_key("sub"),
        has_image: routes.contains_key("image"),
    };
    v4_config_synthesize_default_pool_circuit()
        .run(&DEFAULT_POOL_SYNTH_POLICY, facts)
        .map_err(|code| ConfigError::new("CFG_DEFAULT_POOL_SYNTH_ERROR", code))
}

pub(crate) fn compile_server(
    name: &str,
    raw: &RawServerConfig,
) -> Result<CompiledServer, ConfigError> {
    let id = ServerId::parse(name)
        .map_err(|code| ConfigError::new("CFG_INVALID_SERVER_ID", format!("{code}: `{name}`")))?;
    let endpoints = raw
        .endpoints
        .iter()
        .map(|ep| parse_entry_protocol(ep))
        .collect::<Result<Vec<_>, _>>()?;
    let mut pools = raw
        .routes
        .iter()
        .map(|(pool_name, pool)| {
            let tiers = pool
                .tiers
                .iter()
                .map(|tier| {
                    tier.iter()
                        .map(compile_route_member)
                        .collect::<Result<Vec<_>, _>>()
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok((pool_name.clone(), tiers))
        })
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let mut pool_selections = raw
        .routes
        .iter()
        .map(|(pool_name, pool)| {
            let label = pool
                .selection
                .as_ref()
                .and_then(|sel| opt_trimmed(&sel.strategy));
            let strategy = label
                .map(|s| SelectionStrategy::from_label(&s))
                .transpose()?
                .unwrap_or(SelectionStrategy::Priority);
            Ok((pool_name.clone(), strategy))
        })
        .collect::<Result<BTreeMap<_, _>, ConfigError>>()?;
    let source = classify_default_pool_source(&raw.routes)?;
    let (_, plan_keys) = lut::lookup_unique(DEFAULT_POOL_SYNTH_PLAN, |(candidate, _)| {
        cmp::eq(*candidate, source)
    })
    .map_err(|code| ConfigError::new("CFG_DEFAULT_POOL_SYNTH_ERROR", code))?;
    let should_synthesize = logic::and(
        cmp::ne(source, DefaultPoolSource::ExplicitDefault),
        cmp::ne(source, DefaultPoolSource::MissingDefault),
    );
    let synth_tiers: Vec<Vec<CompiledRouteMember>> = plan_keys
        .iter()
        .filter_map(|key| pools.get(*key))
        .flat_map(|tiers| tiers.iter().cloned())
        .collect();
    let synth_selection = plan_keys
        .iter()
        .filter_map(|key| pool_selections.get(*key).copied())
        .next()
        .unwrap_or(SelectionStrategy::Priority);
    let _ = mux::gate_opt(should_synthesize, synth_tiers)
        .map(|tiers| pools.insert("default".to_string(), tiers));
    let _ = mux::gate_opt(should_synthesize, synth_selection)
        .map(|sel| pool_selections.insert("default".to_string(), sel));
    let expose_models = raw
        .expose_models
        .iter()
        .map(|m| m.trim())
        .filter(|m| logic::not(m.is_empty()))
        .map(str::to_owned)
        .collect();
    let residence_timeout_ms = raw
        .execution
        .as_ref()
        .and_then(|exec| exec.attempt_store.as_ref())
        .and_then(|store| store.residence_timeout_ms)
        .unwrap_or(0);
    Ok(CompiledServer {
        id,
        enabled: raw.enabled,
        bind: raw.bind.trim().to_string(),
        port: raw.port,
        endpoints,
        expose_models,
        turn_route_split: raw.turn_route_split,
        residence_timeout_ms,
        pools,
        pool_selections,
    })
}
