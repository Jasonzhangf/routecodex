// @chip:circuit-pure
//! Pure route classification, server selection, and candidate tier expansion
//! helpers for `v4-runtime`.

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Value};
use v4_config::{
    CompiledInterface, CompiledProvider, CompiledRouteMember, CompiledServer, ConfigManifest,
    EntryProtocol,
};
use v4_ontology::sealed::ProviderId;
use v4_protocol::WireProtocol;
use v4_router::{
    v4_router_classify_route_circuit, v4_router_turn_window_circuit, CandidateSpec, HealthStore,
    RouteClassifyInput, RouteClassifyOutput, TurnWindowDecision, TurnWindowInput,
    TurnWindowOutcome, DEFAULT_ROUTE_CLASSIFY_POLICY, DEFAULT_TURN_WINDOW_POLICY,
};

use super::{any_match, find_first};

/// Candidate paired with an optional route-level provider interface override name.
pub struct ExpandedCandidate {
    pub spec: CandidateSpec,
    pub interface: Option<String>,
}

fn non_empty_str(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| logic::not(s.is_empty()))
        .map(str::to_owned)
}

/// Extract session affinity key from header, `body.prompt_cache_key`, `body.user`, or `body.metadata.user_id`.
pub fn extract_session_key(header_session: Option<&str>, req_body: &Value) -> Option<String> {
    non_empty_str(header_session)
        .or_else(|| non_empty_str(req_body.get("prompt_cache_key").and_then(Value::as_str)))
        .or_else(|| non_empty_str(req_body.get("user").and_then(Value::as_str)))
        .or_else(|| {
            non_empty_str(
                req_body
                    .get("metadata")
                    .and_then(|m| m.get("user_id"))
                    .and_then(Value::as_str),
            )
        })
}

fn push_unique_pool(mut acc: Vec<String>, pool: String) -> Vec<String> {
    let keep = logic::not(acc.contains(&pool));
    acc.extend(mux::gate_opt(keep, pool));
    acc
}

fn apply_turn_route_split(
    server: &CompiledServer,
    available_pools: &[String],
    classified: RouteClassifyOutput,
) -> RouteClassifyOutput {
    let has_main = any_match(available_pools, |p| cmp::eq(p.as_str(), "main"));
    let has_sub = any_match(available_pools, |p| cmp::eq(p.as_str(), "sub"));
    let preferred = mux::gate_opt(has_main, "main").or_else(|| mux::gate_opt(has_sub, "sub"));
    let should_split = logic::and(
        server.turn_route_split(),
        logic::and(
            cmp::eq(classified.primary_pool.as_str(), "default"),
            preferred.is_some(),
        ),
    );
    let next_primary = preferred
        .map(str::to_owned)
        .unwrap_or_else(|| classified.primary_pool.clone());
    let next_secondary = mux::gate_opt(has_main, "main".to_owned())
        .into_iter()
        .chain(mux::gate_opt(has_sub, "sub".to_owned()))
        .chain(std::iter::once(classified.primary_pool.clone()))
        .chain(classified.secondary_pools.iter().cloned())
        .filter(|pool| cmp::ne(pool.as_str(), next_primary.as_str()))
        .fold(Vec::new(), push_unique_pool);
    mux::mux2_owned(
        should_split,
        RouteClassifyOutput {
            primary_pool: next_primary,
            secondary_pools: next_secondary,
            ..classified.clone()
        },
        classified,
    )
}

/// Classify an inbound request into `(primary_pool, secondary_pools, requires_vision)`.
pub fn classify_route(
    server: &CompiledServer,
    entry_protocol: WireProtocol,
    req_body: &Value,
) -> Result<RouteClassifyOutput, String> {
    let available_pools: Vec<String> = server.pool_names().into_iter().map(str::to_owned).collect();
    v4_router_classify_route_circuit()
        .run(
            &DEFAULT_ROUTE_CLASSIFY_POLICY,
            RouteClassifyInput {
                entry_protocol: entry_protocol.as_str(),
                body: req_body.clone(),
                available_pools: available_pools.clone(),
            },
        )
        .map(|out| apply_turn_route_split(server, &available_pools, out))
        .map_err(|err| format!("ROUTE_CLASSIFY_FAILED: {err}"))
}

/// Deduplicated ordered list `[primary_pool, ...secondary_pools]`.
pub fn ordered_pool_names(classified: &RouteClassifyOutput) -> Vec<String> {
    std::iter::once(classified.primary_pool.clone())
        .chain(classified.secondary_pools.iter().cloned())
        .fold(Vec::new(), push_unique_pool)
}

fn resolve_available_model<'a>(
    provider: &'a CompiledProvider,
    pid: &ProviderId,
    model: &'a str,
    health: &HealthStore,
) -> Option<&'a str> {
    let fallback = find_first(provider.model_failover_models(), |candidate| {
        logic::not(health.is_model_unavailable(pid, candidate.as_str()))
    })
    .map(String::as_str);
    mux::mux2_owned(
        health.is_model_unavailable(pid, model),
        fallback,
        Some(model),
    )
}

fn expand_provider_model(
    provider: &CompiledProvider,
    pid: &ProviderId,
    eff_model: &str,
    iface: &Option<String>,
    health: &HealthStore,
    want_images: bool,
    estimated_turns: u64,
    now_ms: u64,
) -> Vec<ExpandedCandidate> {
    let hstate = health.state(pid);
    let vision = provider.model_supports_vision(eff_model);
    let entries = provider.auth_entries();
    let rot = provider.account_rotation();
    let turn_limit = mux::mux2_owned(want_images, None, provider.model_turn_limit(eff_model));
    let window_outcome = v4_router_turn_window_circuit()
        .run(
            &DEFAULT_TURN_WINDOW_POLICY,
            TurnWindowInput {
                estimated_turns,
                turn_limit,
                rotation_members: rot.map(|r| r.members().to_vec()).unwrap_or_default(),
                period_ms: rot.map_or(0, |r| r.period_ms()),
                active_size: rot.map_or(0, |r| r.active_size()),
                now_ms,
            },
        )
        .unwrap_or(TurnWindowOutcome {
            decision: TurnWindowDecision::AllowAllKeys,
            active_members: Vec::new(),
        });
    let is_excluded = cmp::eq(
        window_outcome.decision,
        TurnWindowDecision::ExcludeOverTurnLimit,
    );
    let healthy_entries: Vec<_> = entries
        .iter()
        .filter(|entry| logic::not(health.is_key_cooling_down(pid, entry.alias())))
        .collect();
    let in_window: Vec<_> = healthy_entries
        .iter()
        .copied()
        .filter(|e| any_match(&window_outcome.active_members, |a| cmp::eq(a.as_str(), e.alias())))
        .collect();
    let use_window = logic::and(
        cmp::eq(
            window_outcome.decision,
            TurnWindowDecision::AllowActiveWindow,
        ),
        logic::not(in_window.is_empty()),
    );
    let windowed_entries = mux::mux2_owned(use_window, in_window, healthy_entries);
    let single = mux::mux2_owned(
        health.is_key_cooling_down(pid, ""),
        Vec::new(),
        vec![ExpandedCandidate {
            spec: CandidateSpec::new(pid.clone(), eff_model.to_owned(), String::new(), hstate)
                .with_vision(vision),
            interface: iface.clone(),
        }],
    );
    let candidates = mux::mux2_owned(
        entries.is_empty(),
        single,
        windowed_entries
            .into_iter()
            .map(|entry| ExpandedCandidate {
                spec: CandidateSpec::new(
                    pid.clone(),
                    eff_model.to_owned(),
                    entry.alias().to_owned(),
                    hstate,
                )
                .with_vision(vision),
                interface: iface.clone(),
            })
            .collect(),
    );
    mux::mux2_owned(is_excluded, Vec::new(), candidates)
}

fn expand_member_filtered(
    manifest: &ConfigManifest,
    health: &HealthStore,
    member: &CompiledRouteMember,
    want_images: bool,
    estimated_turns: u64,
    now_ms: u64,
) -> Vec<ExpandedCandidate> {
    let pid = member.provider_id();
    let model = member.model();
    let iface = member.interface().map(str::to_owned);
    let hstate = health.state(pid);
    mux::mux_opt_lazy(
        manifest.provider(pid),
        |provider| {
            let eff_proto = iface
                .as_deref()
                .and_then(|name| provider.interface(name))
                .map_or(provider.protocol(), CompiledInterface::protocol);
            let keep = cmp::eq(cmp::eq(eff_proto, EntryProtocol::OpenAiImages), want_images);
            let resolved = resolve_available_model(provider, pid, model, health);
            let expanded = mux::mux_opt_lazy(
                resolved,
                |eff_model| {
                    expand_provider_model(
                        provider,
                        pid,
                        eff_model,
                        &iface,
                        health,
                        want_images,
                        estimated_turns,
                        now_ms,
                    )
                },
                Vec::new,
            );
            mux::mux2_owned(keep, expanded, Vec::new())
        },
        || {
            let skip = logic::or(want_images, health.is_model_unavailable(pid, model));
            mux::mux2_owned(
                skip,
                Vec::new(),
                vec![ExpandedCandidate {
                    spec: CandidateSpec::new(pid.clone(), model.to_owned(), String::new(), hstate),
                    interface: iface.clone(),
                }],
            )
        },
    )
}

/// Return `true` when `provider` has another enabled auth entry besides `failed_alias`
/// that is not currently cooling down in `health`.
pub fn provider_has_healthy_sibling_key(
    provider: &CompiledProvider,
    pid: &ProviderId,
    failed_alias: &str,
    health: &HealthStore,
) -> bool {
    any_match(provider.auth_entries(), |entry| {
        logic::and(
            cmp::ne(entry.alias(), failed_alias),
            logic::not(health.is_key_cooling_down(pid, entry.alias())),
        )
    })
}

/// Select all enabled servers, or the single server matching `only_port`
/// (searching disabled entries as well and failing closed when absent).
pub fn select_server_for_port<'a>(
    manifest: &'a ConfigManifest,
    only_port: Option<u16>,
) -> Result<Vec<&'a CompiledServer>, String> {
    mux::mux_opt_lazy(
        only_port,
        |port| {
            find_first(manifest.servers(), |srv| cmp::eq(srv.port(), port))
                .map(|srv| vec![srv])
                .ok_or_else(|| format!("CFG_PORT_NOT_FOUND: no server configured for port {port}"))
        },
        || {
            let enabled = manifest.enabled_servers();
            mux::mux2_owned(
                enabled.is_empty(),
                Err("CFG_NO_ENABLED_SERVER: no enabled server in manifest".to_owned()),
                Ok(enabled),
            )
        },
    )
}

fn expand_tier_list(
    manifest: &ConfigManifest,
    health: &HealthStore,
    tiers: &[Vec<CompiledRouteMember>],
    want_images: bool,
    estimated_turns: u64,
    now_ms: u64,
) -> Vec<Vec<ExpandedCandidate>> {
    tiers
        .iter()
        .map(|tier| {
            tier.iter()
                .flat_map(|m| {
                    expand_member_filtered(manifest, health, m, want_images, estimated_turns, now_ms)
                })
                .collect::<Vec<_>>()
        })
        .filter(|expanded| logic::not(expanded.is_empty()))
        .collect()
}

/// Expand all configured route pools and tiers into candidate lists preserving tier priority,
/// applying per-model `exclude_at_estimated_turns` and `account_rotation` windows.
pub fn expand_all_tiers_with_context(
    manifest: &ConfigManifest,
    server: &CompiledServer,
    health: &HealthStore,
    pools: &[String],
    estimated_turns: u64,
    now_ms: u64,
) -> Vec<Vec<ExpandedCandidate>> {
    pools
        .iter()
        .flat_map(|pool| {
            expand_tier_list(
                manifest,
                health,
                server.pool_tiers(pool).unwrap_or(&[]),
                false,
                estimated_turns,
                now_ms,
            )
        })
        .collect()
}

/// Expand all configured route pools and tiers into candidate lists preserving tier priority.
pub fn expand_all_tiers(
    manifest: &ConfigManifest,
    server: &CompiledServer,
    health: &HealthStore,
    pools: &[String],
) -> Vec<Vec<ExpandedCandidate>> {
    expand_all_tiers_with_context(manifest, server, health, pools, 0, 0)
}

/// Expand the configured `image` pool members whose effective protocol is `OpenAiImages`.
pub fn expand_image_candidates(
    manifest: &ConfigManifest,
    server: &CompiledServer,
    health: &HealthStore,
) -> Vec<Vec<ExpandedCandidate>> {
    expand_tier_list(
        manifest,
        health,
        server.pool_tiers("image").unwrap_or(&[]),
        true,
        0,
        0,
    )
}

/// Build OpenAI-compatible `GET /v1/models` payload from `server.expose_models()`.
pub fn build_models_list_json(server: &CompiledServer) -> Value {
    let data: Vec<Value> = server
        .expose_models()
        .iter()
        .map(|model_id| {
            json!({
                "id": model_id,
                "object": "model",
                "owned_by": "routecodex-v4",
            })
        })
        .collect();
    json!({
        "object": "list",
        "data": data,
    })
}
