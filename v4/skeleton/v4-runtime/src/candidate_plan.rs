// @chip:circuit-pure
//! Pure candidate planning, saturation filtering, protocol eligibility, and
//! interface-override resolution for `v4-runtime`.

use std::collections::HashSet;

use pipeline_runtime::operators::{cmp, logic, lut, mux};
use v4_config::{CompiledInterface, CompiledProvider, CompiledServer, ConfigManifest, UpstreamStreamMode};
use v4_ontology::sealed::ProviderId;
use v4_protocol::WireProtocol;
use v4_router::{CandidateSpec, ProviderHealthEvent, ProviderHealthState};
use v4_transport::UpstreamAuthScheme;

#[path = "route_expand.rs"]
mod route_expand;

pub use route_expand::{
    build_models_list_json, classify_route, expand_all_tiers, expand_all_tiers_with_context,
    expand_image_candidates, extract_session_key, ordered_pool_names,
    provider_has_healthy_sibling_key, select_server_for_port, ExpandedCandidate,
};

pub const DEFAULT_RESIDENCE_TIMEOUT_MS: u64 = 180_000;

const STREAM_MODE_RULES: &[(UpstreamStreamMode, bool, bool)] = &[
    (UpstreamStreamMode::Always, true, true),
    (UpstreamStreamMode::Never, false, false),
];

const PROTOCOL_AUTH_SCHEMES: &[(WireProtocol, UpstreamAuthScheme)] = &[
    (WireProtocol::OpenAiChat, UpstreamAuthScheme::Bearer),
    (WireProtocol::OpenAiResponses, UpstreamAuthScheme::Bearer),
    (
        WireProtocol::AnthropicMessages,
        UpstreamAuthScheme::AnthropicApiKey,
    ),
    (WireProtocol::GeminiChat, UpstreamAuthScheme::GeminiApiKey),
];

const DIRECT_STREAM_COMPAT_PROFILES: &[&str] = &[
    "compat:passthrough",
    "default",
    "responses:xingchiapi-agent-message",
];

const CONTENT_POLICY_MARKERS: &[&str] = &[
    "content_policy_violation",
    "content_filter",
    "内容审计",
    "命中风险规则",
];

pub(self) fn any_match<'a, T, I, F>(items: I, pred: F) -> bool
where
    T: 'a,
    I: IntoIterator<Item = &'a T>,
    F: Fn(&T) -> bool,
{
    items
        .into_iter()
        .fold(false, |acc, item| logic::or(acc, pred(item)))
}

pub(self) fn find_first<'a, T, I, F>(items: I, pred: F) -> Option<&'a T>
where
    T: 'a,
    I: IntoIterator<Item = &'a T>,
    F: Fn(&T) -> bool,
{
    items
        .into_iter()
        .fold(None, |acc, item| acc.or_else(|| mux::gate_opt(pred(item), item)))
}

/// Decide whether the upstream request should ask for `stream: true`.
///
/// Gemini uses `:streamGenerateContent` without `?alt=sse`, so it stays non-streaming here.
pub fn should_stream_upstream(
    mode: UpstreamStreamMode,
    want_stream: bool,
    target_proto: WireProtocol,
) -> bool {
    let mode_flag = lut::lookup_unique(STREAM_MODE_RULES, |(candidate, _, _)| {
        cmp::eq(*candidate, mode)
    })
    .map(|(_, val, _)| *val)
    .unwrap_or(want_stream);
    logic::and(cmp::ne(target_proto, WireProtocol::GeminiChat), mode_flag)
}

/// Map a target [`WireProtocol`] to its upstream auth header scheme.
pub fn auth_scheme_for_protocol(target_proto: WireProtocol) -> UpstreamAuthScheme {
    lut::lookup_unique(PROTOCOL_AUTH_SCHEMES, |(proto, _)| {
        cmp::eq(*proto, target_proto)
    })
    .map(|(_, scheme)| *scheme)
    .unwrap_or(UpstreamAuthScheme::Bearer)
}

/// Decide whether Direct incremental SSE passthrough applies to this attempt.
pub fn is_direct_streaming_eligible(
    entry_protocol: WireProtocol,
    target_protocol: WireProtocol,
    want_stream: bool,
    upstream_stream: bool,
    compat_profile: Option<&str>,
) -> bool {
    let compat_ok = compat_profile.is_none_or(|p| {
        any_match(DIRECT_STREAM_COMPAT_PROFILES, |allowed| {
            cmp::eq(*allowed, p.trim())
        })
    });
    logic::and(
        cmp::eq(entry_protocol, target_protocol),
        logic::and(want_stream, logic::and(upstream_stream, compat_ok)),
    )
}

/// Pick the next untried `provider.v3.model_failover.models` fallback for `provider_id`.
pub fn next_failover_model<'a>(
    provider: &'a CompiledProvider,
    provider_id: &ProviderId,
    failed_models: &[(ProviderId, String)],
) -> Option<&'a str> {
    find_first(provider.model_failover_models(), |candidate| {
        logic::not(any_match(failed_models, |(pid, failed)| {
            logic::and(
                cmp::eq(pid, provider_id),
                cmp::eq(failed.as_str(), candidate.as_str()),
            )
        }))
    })
    .map(String::as_str)
}

/// Resolve the server's default residence timeout in milliseconds (`180_000` when unset/0).
pub fn effective_residence_timeout_ms(server: &CompiledServer) -> u64 {
    let raw = server.residence_timeout_ms();
    mux::mux2(cmp::gt(raw, 0), raw, DEFAULT_RESIDENCE_TIMEOUT_MS)
}

/// Return true when an HTTP 403 body signals a request-content policy rejection
/// (so callers should fail over to the next provider without cooling down keys).
pub fn is_content_policy_403(status: u16, body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let hit = any_match(CONTENT_POLICY_MARKERS, |marker| lower.contains(*marker));
    logic::and(cmp::eq(status, 403), hit)
}

/// Return true when an HTTP 400 body signals a session turn-limit rejection
/// so callers fail over health-neutrally to the next provider.
pub fn is_turn_limit_400(status: u16, body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    logic::and(
        cmp::eq(status, 400),
        lower.contains("session_turn_limit_exceeded"),
    )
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

fn is_cand_saturated(c: &CandidateSpec, saturated: &HashSet<(ProviderId, String)>) -> bool {
    saturated.contains(&(c.provider_id.clone(), c.key_alias.clone()))
}

fn is_cand_eligible_unsat(
    c: &CandidateSpec,
    excluded: &[ProviderId],
    saturated: &HashSet<(ProviderId, String)>,
    require_vision: bool,
) -> bool {
    logic::and(
        is_cand_eligible(c, excluded, require_vision),
        logic::not(is_cand_saturated(c, saturated)),
    )
}

/// Select the highest-priority eligible tier preferring unsaturated `(provider, key)` slots.
///
/// Returns `(candidates, effective_vision, all_saturated)`. When unsaturated candidates exist,
/// saturated entries are filtered out and saturated session pins spill over immediately.
pub fn plan_attempt_candidates_with_saturation(
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    saturated: &HashSet<(ProviderId, String)>,
    requires_vision: bool,
    pinned: Option<&(ProviderId, String, String)>,
) -> (Vec<CandidateSpec>, bool, bool) {
    let has_vision_candidate = any_match(tiers.iter().flatten(), |ec| {
        is_cand_eligible(&ec.spec, excluded, true)
    });
    let effective_vision = logic::and(requires_vision, has_vision_candidate);
    let unsat_pinned_tier = pinned.and_then(|(pin_pid, _, pin_key)| {
        find_first(tiers, |tier| {
            any_match(tier, |ec| {
                let key_ok = logic::or(pin_key.is_empty(), cmp::eq(&ec.spec.key_alias, pin_key));
                let pid_ok = cmp::eq(&ec.spec.provider_id, pin_pid);
                logic::and(
                    logic::and(pid_ok, key_ok),
                    is_cand_eligible_unsat(&ec.spec, excluded, saturated, effective_vision),
                )
            })
        })
    });
    let unsat_chosen = unsat_pinned_tier.or_else(|| {
        find_first(tiers, |tier| {
            any_match(tier, |ec| {
                is_cand_eligible_unsat(&ec.spec, excluded, saturated, effective_vision)
            })
        })
    });
    let sat_chosen = find_first(tiers, |tier| {
        any_match(tier, |ec| is_cand_eligible(&ec.spec, excluded, effective_vision))
    });
    let has_unsat = unsat_chosen.is_some();
    let unsat_specs: Vec<CandidateSpec> = unsat_chosen
        .map(|tier| {
            tier.iter()
                .filter(|ec| logic::not(is_cand_saturated(&ec.spec, saturated)))
                .map(|ec| ec.spec.clone())
                .collect()
        })
        .unwrap_or_default();
    let sat_specs: Vec<CandidateSpec> = sat_chosen
        .map(|tier| tier.iter().map(|ec| ec.spec.clone()).collect())
        .unwrap_or_default();
    let all_saturated = logic::and(logic::not(has_unsat), logic::not(sat_specs.is_empty()));
    let specs = mux::mux2_owned(has_unsat, unsat_specs, sat_specs);
    (specs, effective_vision, all_saturated)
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
    let empty = HashSet::new();
    let (specs, eff_vis, _) =
        plan_attempt_candidates_with_saturation(tiers, excluded, &empty, requires_vision, pinned);
    (specs, eff_vis)
}

/// Check whether another eligible non-excluded unsaturated provider remains across all pools.
pub fn has_unsaturated_remaining_after(
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    saturated: &HashSet<(ProviderId, String)>,
    current: &ProviderId,
) -> bool {
    any_match(tiers.iter().flatten(), |ec| {
        logic::and(
            cmp::ne(&ec.spec.provider_id, current),
            logic::and(
                logic::not(excluded.contains(&ec.spec.provider_id)),
                logic::and(
                    is_eligible_health(ec.spec.health),
                    logic::not(is_cand_saturated(&ec.spec, saturated)),
                ),
            ),
        )
    })
}

/// Check whether another eligible non-excluded provider remains across all expanded pools.
pub fn has_remaining_after(
    tiers: &[Vec<ExpandedCandidate>],
    excluded: &[ProviderId],
    current: &ProviderId,
) -> bool {
    let empty = HashSet::new();
    has_unsaturated_remaining_after(tiers, excluded, &empty, current)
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

fn compile_target_from_iface(
    provider_cfg: &CompiledProvider,
    iface: Option<&CompiledInterface>,
    default_timeout_ms: u64,
) -> Result<(WireProtocol, String, Option<String>, u64), String> {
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

/// Resolve effective `(target_protocol, base_url, compat_profile, timeout_ms)` with
/// explicit interface override or automatic matching against `entry_protocol`.
pub fn resolve_effective_target_for_entry(
    provider_cfg: &CompiledProvider,
    iface_name: Option<&str>,
    entry_protocol: WireProtocol,
    default_timeout_ms: u64,
) -> Result<(WireProtocol, String, Option<String>, u64), String> {
    let iface = iface_name
        .and_then(|name| provider_cfg.interface(name))
        .or_else(|| {
            find_first(provider_cfg.interfaces().values(), |cand| {
                cmp::eq(cand.protocol().as_str(), entry_protocol.as_str())
            })
        });
    compile_target_from_iface(provider_cfg, iface, default_timeout_ms)
}

/// Resolve effective `(target_protocol, base_url, compat_profile, timeout_ms)` with interface override.
pub fn resolve_effective_target(
    provider_cfg: &CompiledProvider,
    iface_name: Option<&str>,
    default_timeout_ms: u64,
) -> Result<(WireProtocol, String, Option<String>, u64), String> {
    compile_target_from_iface(
        provider_cfg,
        iface_name.and_then(|name| provider_cfg.interface(name)),
        default_timeout_ms,
    )
}

/// Compute total request deadline covering server residence timeout and any
/// longer explicit provider timeout (e.g. 900s local models) in the route pools.
pub fn effective_request_deadline_ms(
    manifest: &ConfigManifest,
    server: &CompiledServer,
    ordered_pools: &[String],
) -> u64 {
    let base = effective_residence_timeout_ms(server);
    let max_provider = ordered_pools.iter().fold(0u64, |acc, pool_name| {
        server.pool_tiers(pool_name).map_or(acc, |tiers| {
            tiers.iter().flat_map(|tier| tier.iter()).fold(acc, |best, member| {
                manifest
                    .provider(member.provider_id())
                    .map_or(best, |cfg| best.max(cfg.timeout_ms()))
            })
        })
    });
    base.max(max_provider)
}

/// Pick the FSM success event matching the provider's current health state.
pub fn success_health_event(current: ProviderHealthState) -> ProviderHealthEvent {
    mux::mux2(
        cmp::eq(current, ProviderHealthState::HalfOpenProbe),
        ProviderHealthEvent::ProbeSuccess,
        ProviderHealthEvent::RecordSuccess,
    )
}

#[cfg(test)]
#[path = "candidate_plan_tests.rs"]
mod candidate_plan_tests;
