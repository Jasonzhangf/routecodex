// @chip:circuit-pure
//! Pure candidate expansion, route classification, session key extraction, and
//! interface-override resolution helpers for `v4-runtime`.

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::Value;
use v4_config::{
    CompiledInterface, CompiledProvider, CompiledRouteMember, ConfigManifest, EntryProtocol,
};
use v4_ontology::sealed::ProviderId;
use v4_protocol::WireProtocol;
use v4_router::{
    v4_router_classify_route_circuit, CandidateSpec, HealthStore, ProviderHealthEvent,
    ProviderHealthState, RouteClassifyInput, RouteClassifyOutput, DEFAULT_ROUTE_CLASSIFY_POLICY,
};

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

/// Extract session affinity key from `x-session-id`, `body.user`, or `body.metadata.user_id`.
pub fn extract_session_key(header_session: Option<&str>, req_body: &Value) -> Option<String> {
    non_empty_str(header_session)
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

/// Classify an inbound request into `(primary_pool, fallback_pools, requires_vision)`.
pub fn classify_route(
    manifest: &ConfigManifest,
    entry_protocol: WireProtocol,
    req_body: &Value,
) -> Result<RouteClassifyOutput, String> {
    let available_pools = manifest
        .primary_server()
        .map(|s| s.pool_names().into_iter().map(str::to_owned).collect())
        .unwrap_or_default();
    v4_router_classify_route_circuit()
        .run(
            &DEFAULT_ROUTE_CLASSIFY_POLICY,
            RouteClassifyInput {
                entry_protocol: entry_protocol.as_str(),
                body: req_body.clone(),
                available_pools,
            },
        )
        .map_err(|err| format!("ROUTE_CLASSIFY_FAILED: {err}"))
}

/// Deduplicated ordered list `[primary_pool, ...fallback_pools]`.
pub fn ordered_pool_names(classified: &RouteClassifyOutput) -> Vec<String> {
    std::iter::once(classified.primary_pool.clone())
        .chain(classified.fallback_pools.iter().cloned())
        .fold(Vec::new(), |mut acc, pool| {
            let keep = logic::not(acc.contains(&pool));
            acc.extend(mux::gate_opt(keep, pool));
            acc
        })
}

fn expand_member(
    manifest: &ConfigManifest,
    health: &HealthStore,
    member: &CompiledRouteMember,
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
            let is_non_chat = cmp::eq(eff_proto, EntryProtocol::OpenAiImages);
            let vision = provider.model_supports_vision(model);
            let entries = provider.auth_entries();
            let single = || {
                vec![ExpandedCandidate {
                    spec: CandidateSpec::new(pid.clone(), model.to_owned(), String::new(), hstate)
                        .with_vision(vision),
                    interface: iface.clone(),
                }]
            };
            let expanded = mux::mux2_owned(
                entries.is_empty(),
                single(),
                entries
                    .iter()
                    .map(|entry| ExpandedCandidate {
                        spec: CandidateSpec::new(
                            pid.clone(),
                            model.to_owned(),
                            entry.alias().to_owned(),
                            hstate,
                        )
                        .with_vision(vision),
                        interface: iface.clone(),
                    })
                    .collect(),
            );
            mux::mux2_owned(is_non_chat, Vec::new(), expanded)
        },
        || {
            vec![ExpandedCandidate {
                spec: CandidateSpec::new(pid.clone(), model.to_owned(), String::new(), hstate),
                interface: iface.clone(),
            }]
        },
    )
}

/// Expand all configured route pools and tiers into candidate lists preserving tier priority.
pub fn expand_all_tiers(
    manifest: &ConfigManifest,
    health: &HealthStore,
    pools: &[String],
) -> Vec<Vec<ExpandedCandidate>> {
    manifest
        .primary_server()
        .map(|server| {
            pools
                .iter()
                .flat_map(|pool| server.pool_tiers(pool).unwrap_or(&[]))
                .map(|tier| {
                    tier.iter()
                        .flat_map(|m| expand_member(manifest, health, m))
                        .collect::<Vec<_>>()
                })
                .filter(|expanded| logic::not(expanded.is_empty()))
                .collect()
        })
        .unwrap_or_default()
}

/// Check whether a provider health state permits dispatching new attempts.
pub fn is_eligible_health(state: ProviderHealthState) -> bool {
    logic::or(
        cmp::eq(state, ProviderHealthState::Healthy),
        logic::or(
            cmp::eq(state, ProviderHealthState::Degraded),
            cmp::eq(state, ProviderHealthState::HalfOpenProbe),
        ),
    )
}

fn is_cand_eligible(c: &CandidateSpec, excluded: &[ProviderId], require_vision: bool) -> bool {
    let not_excluded = logic::not(excluded.contains(&c.provider_id));
    let vision_ok = logic::or(logic::not(require_vision), c.supports_vision);
    logic::and(
        not_excluded,
        logic::and(is_eligible_health(c.health), vision_ok),
    )
}

fn any_match<'a, T, I, F>(items: I, pred: F) -> bool
where
    T: 'a,
    I: IntoIterator<Item = &'a T>,
    F: Fn(&T) -> bool,
{
    items
        .into_iter()
        .fold(false, |acc, item| logic::or(acc, pred(item)))
}

fn find_first<'a, T, I, F>(items: I, pred: F) -> Option<&'a T>
where
    T: 'a,
    I: IntoIterator<Item = &'a T>,
    F: Fn(&T) -> bool,
{
    items
        .into_iter()
        .fold(None, |acc, item| acc.or_else(|| mux::gate_opt(pred(item), item)))
}

/// Select the highest-priority eligible tier and effective vision requirement.
///
/// Drops `requires_vision` cleanly when no vision-capable candidate remains in any pool.
pub fn plan_attempt_candidates(
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    requires_vision: bool,
    pinned: Option<&(ProviderId, String, String)>,
) -> (Vec<CandidateSpec>, bool) {
    let has_vision_candidate = any_match(
        tiers.iter().flatten(),
        |ec| is_cand_eligible(&ec.spec, excluded, true),
    );
    let effective_vision = logic::and(requires_vision, has_vision_candidate);
    let pinned_tier = pinned.and_then(|(pin_pid, _, pin_key)| {
        find_first(tiers, |tier| {
            any_match(tier, |ec| {
                let key_ok = logic::or(pin_key.is_empty(), cmp::eq(&ec.spec.key_alias, pin_key));
                let pid_ok = cmp::eq(&ec.spec.provider_id, pin_pid);
                logic::and(
                    logic::and(pid_ok, key_ok),
                    is_cand_eligible(&ec.spec, excluded, effective_vision),
                )
            })
        })
    });
    let chosen = pinned_tier.or_else(|| {
        find_first(tiers, |tier| {
            any_match(tier, |ec| is_cand_eligible(&ec.spec, excluded, effective_vision))
        })
    });
    let specs = chosen
        .map(|tier| tier.iter().map(|ec| ec.spec.clone()).collect())
        .unwrap_or_default();
    (specs, effective_vision)
}

/// Check whether another eligible non-excluded provider remains across all expanded pools.
pub fn has_remaining_after(
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    current: &ProviderId,
) -> bool {
    any_match(tiers.iter().flatten(), |ec| {
        logic::and(
            cmp::ne(&ec.spec.provider_id, current),
            logic::and(
                logic::not(excluded.contains(&ec.spec.provider_id)),
                is_eligible_health(ec.spec.health),
            ),
        )
    })
}

/// Look up the route-level interface override name for a selected dispatch target.
pub fn find_interface_override<'a>(
    tiers: &'a [Vec<ExpandedCandidate>],
    provider_id: &ProviderId,
    key_alias: &str,
    model: &str,
) -> Option<&'a str> {
    find_first(tiers.iter().flatten(), |ec| {
        logic::and(
            cmp::eq(&ec.spec.provider_id, provider_id),
            logic::and(
                cmp::eq(ec.spec.key_alias.as_str(), key_alias),
                cmp::eq(ec.spec.model.as_str(), model),
            ),
        )
    })
    .and_then(|ec| ec.interface.as_deref())
}

/// Resolve effective `(target_protocol, base_url, compat_profile, timeout_ms)` with interface override.
pub fn resolve_effective_target(
    provider_cfg: &CompiledProvider,
    iface_name: Option<&str>,
    default_timeout_ms: u64,
) -> Result<(WireProtocol, String, Option<String>, u64), String> {
    let iface = iface_name.and_then(|name| provider_cfg.interface(name));
    let proto_label = iface.map_or(provider_cfg.protocol().as_str(), |i| {
        i.protocol().as_str()
    });
    let base_url = iface
        .map_or(provider_cfg.base_url(), CompiledInterface::base_url)
        .to_owned();
    let compat = iface
        .and_then(CompiledInterface::compat_profile)
        .or_else(|| provider_cfg.compat_profile())
        .map(str::to_owned);
    let raw_timeout = provider_cfg.timeout_ms();
    let timeout_ms = mux::mux2(cmp::gt(raw_timeout, 0), raw_timeout, default_timeout_ms);
    let target_protocol = WireProtocol::from_label(proto_label).map_err(str::to_owned)?;
    Ok((target_protocol, base_url, compat, timeout_ms))
}

/// Pick the FSM success event matching the provider's current health state.
pub fn success_health_event(current: ProviderHealthState) -> ProviderHealthEvent {
    mux::mux2(
        cmp::eq(current, ProviderHealthState::HalfOpenProbe),
        ProviderHealthEvent::ProbeSuccess,
        ProviderHealthEvent::RecordSuccess,
    )
}
