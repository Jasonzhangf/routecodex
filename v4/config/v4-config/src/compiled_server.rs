// @chip:circuit-pure
//! Read-only compiled server and route-pool projections stored inside `ConfigManifest`.

use crate::compiled::opt_trimmed;
use crate::manifest::ConfigError;
use crate::schema::{RawRouteMember, RawRoutePool, RawServerConfig};
use crate::schema_meta::resolve_member_ref;
use crate::synth_circuit::{
    v4_config_synthesize_default_pool_circuit, RoutePoolsFacts, DEFAULT_POOL_SYNTH_POLICY,
};
use crate::tables::{
    parse_entry_protocol, DefaultPoolSource, EntryProtocol, SelectionStrategy,
    DEFAULT_POOL_SYNTH_PLAN,
};
use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use std::collections::BTreeMap;
use v4_ontology::sealed::{ProviderId, ServerId};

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

pub(crate) fn classify_default_pool_source(
    routes: &BTreeMap<String, RawRoutePool>,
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
    mux::gate_opt(should_synthesize, synth_tiers)
        .into_iter()
        .for_each(|tiers| {
            pools.insert("default".to_string(), tiers);
        });
    mux::gate_opt(should_synthesize, synth_selection)
        .into_iter()
        .for_each(|sel| {
            pool_selections.insert("default".to_string(), sel);
        });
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
