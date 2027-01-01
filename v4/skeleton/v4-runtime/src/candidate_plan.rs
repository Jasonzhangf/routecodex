// @chip:circuit-pure
//! Pure candidate expansion, route classification, session key extraction, and
//! interface-override resolution helpers for `v4-runtime`.

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Value};
use v4_config::{
    CompiledInterface, CompiledProvider, CompiledRouteMember, CompiledServer, ConfigManifest,
    EntryProtocol, UpstreamStreamMode,
};
use v4_ontology::sealed::ProviderId;
use v4_protocol::WireProtocol;
use v4_router::{
    v4_router_classify_route_circuit, v4_router_turn_window_circuit, CandidateSpec, HealthStore,
    ProviderHealthEvent, ProviderHealthState, RouteClassifyInput, RouteClassifyOutput,
    TurnWindowDecision, TurnWindowInput, TurnWindowOutcome, DEFAULT_ROUTE_CLASSIFY_POLICY,
    DEFAULT_TURN_WINDOW_POLICY,
};
use v4_transport::UpstreamAuthScheme;

pub const DEFAULT_RESIDENCE_TIMEOUT_MS: u64 = 180_000;

/// Candidate paired with an optional route-level provider interface override name.
pub struct ExpandedCandidate {
    pub spec: CandidateSpec,
    pub interface: Option<String>,
}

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
    let next_fallbacks = mux::gate_opt(has_main, "main".to_owned())
        .into_iter()
        .chain(mux::gate_opt(has_sub, "sub".to_owned()))
        .chain(std::iter::once(classified.primary_pool.clone()))
        .chain(classified.fallback_pools.iter().cloned())
        .filter(|pool| cmp::ne(pool.as_str(), next_primary.as_str()))
        .fold(Vec::new(), push_unique_pool);
    mux::mux2_owned(
        should_split,
        RouteClassifyOutput {
            primary_pool: next_primary,
            fallback_pools: next_fallbacks,
            ..classified.clone()
        },
        classified,
    )
}

/// Classify an inbound request into `(primary_pool, fallback_pools, requires_vision)`.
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

/// Deduplicated ordered list `[primary_pool, ...fallback_pools]`.
pub fn ordered_pool_names(classified: &RouteClassifyOutput) -> Vec<String> {
    std::iter::once(classified.primary_pool.clone())
        .chain(classified.fallback_pools.iter().cloned())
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
                    let vision = provider.model_supports_vision(eff_model);
                    let entries = provider.auth_entries();
                    let rot = provider.account_rotation();
                    let turn_limit = mux::mux2_owned(
                        want_images,
                        None,
                        provider.model_turn_limit(eff_model),
                    );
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
                    let is_excluded = cmp::eq(window_outcome.decision, TurnWindowDecision::ExcludeOverTurnLimit);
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
                        cmp::eq(window_outcome.decision, TurnWindowDecision::AllowActiveWindow),
                        logic::not(in_window.is_empty()),
                    );
                    let windowed_entries = mux::mux2_owned(use_window, in_window, healthy_entries);
                    let single = || {
                        mux::mux2_owned(
                            health.is_key_cooling_down(pid, ""),
                            Vec::new(),
                            vec![ExpandedCandidate {
                                spec: CandidateSpec::new(
                                    pid.clone(),
                                    eff_model.to_owned(),
                                    String::new(),
                                    hstate,
                                )
                                .with_vision(vision),
                                interface: iface.clone(),
                            }],
                        )
                    };
                    let candidates = mux::mux2_owned(
                        entries.is_empty(),
                        single(),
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

const DIRECT_STREAM_COMPAT_PROFILES: &[&str] = &[
    "compat:passthrough",
    "default",
    "responses:xingchiapi-agent-message",
];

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

const CONTENT_POLICY_MARKERS: &[&str] = &[
    "content_policy_violation",
    "content_filter",
    "内容审计",
    "命中风险规则",
];

/// Return true when an HTTP 403 body signals a request-content policy rejection
/// (so callers should fail over to the next provider without cooling down keys).
pub fn is_content_policy_403(status: u16, body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    let hit = any_match(CONTENT_POLICY_MARKERS, |marker| {
        lower.contains(*marker)
    });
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

/// Pick the FSM success event matching the provider's current health state.
pub fn success_health_event(current: ProviderHealthState) -> ProviderHealthEvent {
    mux::mux2(
        cmp::eq(current, ProviderHealthState::HalfOpenProbe),
        ProviderHealthEvent::ProbeSuccess,
        ProviderHealthEvent::RecordSuccess,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use v4_config::{v4_config_publish_circuit, ConfigRawSource, V4ConfigPublishColdPolicy};

    fn compile_manifest(toml: &str) -> ConfigManifest {
        v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_owned()),
            )
            .expect("circuit ok")
            .expect("valid manifest")
    }

    #[test]
    fn stream_mode_and_auth_scheme_tables() {
        assert!(should_stream_upstream(UpstreamStreamMode::Always, false, WireProtocol::OpenAiChat));
        assert!(!should_stream_upstream(UpstreamStreamMode::Never, true, WireProtocol::OpenAiResponses));
        assert!(should_stream_upstream(UpstreamStreamMode::Client, true, WireProtocol::AnthropicMessages));
        assert!(!should_stream_upstream(UpstreamStreamMode::Client, false, WireProtocol::OpenAiChat));
        assert!(!should_stream_upstream(UpstreamStreamMode::Always, true, WireProtocol::GeminiChat));

        assert_eq!(auth_scheme_for_protocol(WireProtocol::OpenAiChat), UpstreamAuthScheme::Bearer);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::OpenAiResponses), UpstreamAuthScheme::Bearer);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::AnthropicMessages), UpstreamAuthScheme::AnthropicApiKey);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::GeminiChat), UpstreamAuthScheme::GeminiApiKey);

        assert!(is_direct_streaming_eligible(
            WireProtocol::OpenAiResponses,
            WireProtocol::OpenAiResponses,
            true,
            true,
            None,
        ));
        assert!(!is_direct_streaming_eligible(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiResponses,
            true,
            true,
            None,
        ));
        assert!(!is_direct_streaming_eligible(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiChat,
            true,
            true,
            Some("chat:opencode-zen-tcm"),
        ));
    }

    #[test]
    fn turn_route_split_models_and_image_expansion() {
        let toml = r#"
version = 2
[providers.p_def]
protocol = "openai-chat"
base_url = "https://example.invalid/def/v1"
models = ["m1"]
[providers.p_def.auth]
type = "api_key"
api_key = "k-def"
[providers.p_main]
protocol = "openai-chat"
base_url = "https://example.invalid/main/v1"
models = ["m1"]
[providers.p_main.auth]
type = "api_key"
api_key = "k-main"
[providers.p_img]
protocol = "openai-images"
base_url = "https://example.invalid/img/v1"
models = ["gpt-image-1"]
[providers.p_img.auth]
type = "api_key"
api_key = "k-img"

[servers.split_on]
enabled = true
bind = "127.0.0.1"
port = 15001
endpoints = ["openai-chat", "openai-images"]
expose_models = ["alpha", "beta"]
turn_route_split = true
[servers.split_on.routes.default]
tiers = [[{ provider = "p_def", model = "m1" }]]
[servers.split_on.routes.main]
tiers = [[{ provider = "p_main", model = "m1" }]]
[servers.split_on.routes.image]
tiers = [[{ provider = "p_img", model = "gpt-image-1" }]]

[servers.split_off]
enabled = true
bind = "127.0.0.1"
port = 15002
endpoints = ["openai-chat"]
turn_route_split = false
[servers.split_off.routes.default]
tiers = [[{ provider = "p_def", model = "m1" }]]
[servers.split_off.routes.main]
tiers = [[{ provider = "p_main", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let on_id = v4_ontology::sealed::ServerId::parse("split_on").expect("valid id");
        let off_id = v4_ontology::sealed::ServerId::parse("split_off").expect("valid id");
        let on = manifest.server(&on_id).expect("split_on server");
        let off = manifest.server(&off_id).expect("split_off server");
        let body = json!({ "messages": [{ "role": "user", "content": "hi" }] });
        let out_on = classify_route(on, WireProtocol::OpenAiChat, &body).expect("classify on");
        assert_eq!(out_on.primary_pool, "main");
        assert!(out_on.fallback_pools.contains(&"default".to_owned()));

        let out_off = classify_route(off, WireProtocol::OpenAiChat, &body).expect("classify off");
        assert_eq!(out_off.primary_pool, "default");

        let models = build_models_list_json(on);
        assert_eq!(models["object"], "list");
        assert_eq!(models["data"][0]["id"], "alpha");
        assert_eq!(models["data"][1]["id"], "beta");
        assert_eq!(models["data"][0]["owned_by"], "routecodex-v4");

        let health = HealthStore::new();
        let img_tiers = expand_image_candidates(&manifest, on, &health);
        assert_eq!(img_tiers.len(), 1);
        assert_eq!(img_tiers[0][0].spec.provider_id.as_str(), "p_img");
        let chat_tiers = expand_all_tiers(&manifest, on, &health, &["image".to_owned()]);
        assert!(chat_tiers.is_empty());
    }

    #[test]
    fn key_cooldown_model_failover_and_port_filter() {
        let toml = r#"
version = 2
[providers.pk]
protocol = "openai-chat"
base_url = "https://example.invalid/pk/v1"
models = ["m1", "m2"]
[providers.pk.v3.model_failover]
models = ["m2"]
[providers.pk.auth]
type = "api_key"
[[providers.pk.auth.entries]]
alias = "k1"
api_key = "sk-1"
[[providers.pk.auth.entries]]
alias = "k2"
api_key = "sk-2"
[servers.on]
enabled = true
bind = "127.0.0.1"
port = 15101
endpoints = ["openai-chat"]
[servers.on.routes.default]
tiers = [[{ provider = "pk", model = "m1" }]]
[servers.off]
enabled = false
bind = "127.0.0.1"
port = 15102
endpoints = ["openai-responses"]
[servers.off.routes.default]
tiers = [[{ provider = "pk", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("pk").expect("pid");
        let prov = manifest.provider(&pid).expect("provider");
        let on_srv = manifest.server(&v4_ontology::sealed::ServerId::parse("on").expect("sid")).expect("on");
        let health = HealthStore::new();

        assert!(provider_has_healthy_sibling_key(prov, &pid, "k1", &health));
        health.mark_key_cooldown(&pid, "k2", 60_000);
        assert!(!provider_has_healthy_sibling_key(prov, &pid, "k1", &health));
        let expanded = expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]);
        assert_eq!((expanded[0].len(), expanded[0][0].spec.key_alias.as_str()), (1, "k1"));
        health.mark_model_unavailable(&pid, "m1", 60_000);
        let fb = expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]);
        assert_eq!(fb[0][0].spec.model, "m2");
        health.mark_model_unavailable(&pid, "m2", 60_000);
        assert!(expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]).is_empty());

        assert_eq!(select_server_for_port(&manifest, None).expect("en").len(), 1);
        assert_eq!(select_server_for_port(&manifest, Some(15102)).expect("off")[0].id().as_str(), "off");
        assert!(select_server_for_port(&manifest, Some(15999)).expect_err("miss").contains("CFG_PORT_NOT_FOUND"));
    }

    #[test]
    fn content_policy_403_detector_distinguishes_audit_from_auth() {
        assert!(is_content_policy_403(
            403,
            r#"{"error":{"type":"content_policy_violation","message":"blocked"}}"#
        ));
        assert!(is_content_policy_403(
            403,
            r#"{"error":{"message":"内容审计命中风险规则，请调整输入后重试"}}"#
        ));
        assert!(!is_content_policy_403(403, r#"{"error":{"message":"invalid api key"}}"#));
        assert!(!is_content_policy_403(401, r#"{"error":{"type":"content_policy_violation"}}"#));
    }

    #[test]
    fn multi_interface_provider_matches_entry_protocol_automatically() {
        let toml = r#"
version = 2
[providers.multi]
default_model = "m1"
[providers.multi.interfaces.anthropic]
type = "anthropic"
base_url = "https://example.invalid/ant"
[providers.multi.interfaces.openai]
type = "openai_chat"
base_url = "https://example.invalid/chat/v1"
[providers.multi.interfaces.responses]
type = "responses"
base_url = "https://example.invalid/resp/v1"
[providers.multi.auth]
type = "api_key"
api_key = "sk-m"
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15201
endpoints = ["openai-chat", "openai-responses", "anthropic-messages"]
[servers.s1.routes.default]
tiers = [[{ provider = "multi", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("multi").expect("pid");
        let prov = manifest.provider(&pid).expect("provider");

        let (pr, ur, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::OpenAiResponses, 10_000,
        )
        .expect("responses iface");
        assert_eq!((pr, ur.as_str()), (WireProtocol::OpenAiResponses, "https://example.invalid/resp/v1"));

        let (pa, ua, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::AnthropicMessages, 10_000,
        )
        .expect("anthropic iface");
        assert_eq!((pa, ua.as_str()), (WireProtocol::AnthropicMessages, "https://example.invalid/ant"));

        let (pc, uc, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::OpenAiChat, 10_000,
        )
        .expect("chat iface");
        assert_eq!((pc, uc.as_str()), (WireProtocol::OpenAiChat, "https://example.invalid/chat/v1"));
    }

    #[test]
    fn turn_limit_exclusion_and_rotation_window_filter_candidates() {
        let toml = r#"
version = 2
[providers.rot]
protocol = "openai-responses"
base_url = "https://example.invalid/rot/v1"
[providers.rot.models.m1]
exclude_at_estimated_turns = 95
[providers.rot.v3.account_rotation]
members = ["k1", "k2", "k3"]
period_ms = 1000
active_size = 1
[providers.rot.auth]
type = "api_key"
[[providers.rot.auth.entries]]
alias = "k1"
api_key = "sk-1"
[[providers.rot.auth.entries]]
alias = "k2"
api_key = "sk-2"
[[providers.rot.auth.entries]]
alias = "k3"
api_key = "sk-3"
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15301
endpoints = ["openai-responses"]
[servers.s1.routes.default]
tiers = [[{ provider = "rot", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("rot").expect("pid");
        let srv = manifest.server(&v4_ontology::sealed::ServerId::parse("s1").expect("sid")).expect("s1");
        let health = HealthStore::new();
        let pools = vec!["default".to_owned()];

        let w1 = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 10, 1_500);
        assert_eq!(w1[0].len(), 1);
        assert_eq!(w1[0][0].spec.key_alias, "k2");

        health.mark_key_cooldown(&pid, "k2", 60_000);
        let fallback = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 10, 1_500);
        assert_eq!(fallback[0].len(), 2, "falls back to healthy keys outside window");

        let excluded = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 95, 1_500);
        assert!(excluded.is_empty(), "excluded at estimated_turns >= 95");

        assert!(is_turn_limit_400(400, r#"{"error":{"code":"session_turn_limit_exceeded"}}"#));
        assert!(!is_turn_limit_400(403, r#"{"error":{"code":"session_turn_limit_exceeded"}}"#));
    }
}
