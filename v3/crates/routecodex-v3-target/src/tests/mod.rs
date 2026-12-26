use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::V3ProviderAvailabilityProjection;
use routecodex_v3_virtual_router::RouteClassification;

fn test_route(route: &str, candidates: &[&str]) -> RouteClassification {
    RouteClassification {
        route_name: route.to_string(),
        reasoning: format!("test:{route}"),
        candidates: candidates
            .iter()
            .map(|candidate| (*candidate).to_string())
            .collect(),
        required_capabilities: Vec::new(),
    }
}

fn assert_target_plan_pool_order(route: &V3Router07OpaqueTargetHitOnce, expected: &[&str]) {
    let mut grouped = Vec::new();
    for entry in &route.target_plan {
        if grouped.last() != Some(&entry.pool_id.as_str()) {
            grouped.push(entry.pool_id.as_str());
        }
    }
    assert_eq!(grouped, expected, "unexpected captured route-plan order");
}

use routecodex_v3_virtual_router::{V3RouterRequestFacts, V3VirtualRouter};

struct Availability {
    blocked: BTreeSet<String>,
}

impl V3ProviderAvailabilityReader for Availability {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let label = format!(
            "{provider_id}:{interface_id}:{}:{}",
            auth_alias.unwrap_or(""),
            model_id.unwrap_or("")
        );
        V3ProviderAvailabilityProjection {
            provider_id: provider_id.into(),
            interface_id: interface_id.into(),
            auth_alias: auth_alias.map(Into::into),
            model_id: model_id.map(Into::into),
            available: !self.blocked.contains(&label),
            blocked_scopes: self
                .blocked
                .contains(&label)
                .then_some(label)
                .into_iter()
                .collect(),
        }
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

fn manifest() -> V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.a]
type = "responses"
base_url = "http://a.invalid/v1"
default_model = "m"
compatibility_profile = "chat:minimax"
provider_request_cleanup = { historical_fields = ["reasoning.encrypted_content"] }
auth = { type = "api_key", entries = [{ alias = "ka", env = "KEY_A" }] }
[providers.a.models.m]
capabilities = ["text", "tools", "multimodal"]
[providers.b]
type = "responses"
base_url = "http://b.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "kb", env = "KEY_B" }] }
[providers.b.models.m]
capabilities = ["text", "tools", "multimodal"]
[forwarders.inner]
model = "m"
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "a", model = "m", key = "ka", priority = 1 },
  { kind = "provider_model", provider = "b", model = "m", key = "kb", priority = 2 }
]
[forwarders.outer]
model = "m"
selection = { strategy = "round_robin" }
targets = [{ kind = "forwarder", id = "inner" }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "outer", priority = 1 }]
[route_groups.g.pools.tools]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client"], required_capabilities = ["tools"], min_input_tokens = 1, max_input_tokens = 100 }
targets = [{ kind = "provider_model", provider = "a", model = "m", key = "ka", priority = 1 }]
"#;
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap()
}

fn expanded() -> V3Target09CandidateSetExpanded {
    let manifest = manifest();
    expanded_with(&manifest, &V3TargetInterpreter::default(), 0)
}

fn expanded_with(
    manifest: &V3Config05ManifestPublished,
    target: &V3TargetInterpreter,
    sample: u64,
) -> V3Target09CandidateSetExpanded {
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request(manifest, "s", "/v1/responses")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    target
        .expand_candidates(manifest, target.classify_kind(hit), sample)
        .unwrap()
}

fn weighted_priority_forwarder_manifest() -> V3Config05ManifestPublished {
    let mut manifest = manifest();
    let mut provider_c = manifest.providers.get("b").unwrap().clone();
    provider_c.id = "c".into();
    provider_c.base_url = "http://c.invalid/v1".into();
    provider_c.auth.entries[0].alias = "kc".into();
    provider_c.auth.entries[0].env = Some("KEY_C".into());
    manifest.providers.insert("c".into(), provider_c);

    let forwarder = manifest.forwarders.get_mut("inner").unwrap();
    forwarder.selection.strategy = V3SelectionStrategy::Weighted;
    forwarder.targets = vec![
        V3ForwarderTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("a".into()),
            model: Some("m".into()),
            key: Some("ka".into()),
            interface: None,
            priority: Some(1),
            weight: Some(1),
        },
        V3ForwarderTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("b".into()),
            model: Some("m".into()),
            key: Some("kb".into()),
            interface: None,
            priority: Some(1),
            weight: Some(3),
        },
        V3ForwarderTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("c".into()),
            model: Some("m".into()),
            key: Some("kc".into()),
            interface: None,
            priority: Some(2),
            weight: Some(100),
        },
    ];
    manifest
}

fn provider_priority_schedule_manifest() -> V3Config05ManifestPublished {
    let mut manifest = weighted_priority_forwarder_manifest();
    let default_pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    default_pool.targets = vec![
        V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("a".into()),
            model: Some("m".into()),
            key: Some("ka".into()),
            interface: None,
            priority: Some(100),
            weight: Some(1),
        },
        V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("b".into()),
            model: Some("m".into()),
            key: Some("kb".into()),
            interface: None,
            priority: Some(50),
            weight: Some(1),
        },
        V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("c".into()),
            model: Some("m".into()),
            key: Some("kc".into()),
            interface: None,
            priority: Some(10),
            weight: Some(1),
        },
    ];
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .provider_priority_schedule =
        routecodex_v3_config::V3ProviderPriorityScheduleAuthoringConfig {
            timezone: "Asia/Shanghai".into(),
            peak_periods: vec![routecodex_v3_config::V3DailyTimeWindowAuthoringConfig {
                start: "09:00".into(),
                end: "18:00".into(),
            }],
            providers: vec![
                routecodex_v3_config::V3ProviderPriorityScheduleEntryAuthoringConfig {
                    provider: "a".into(),
                    peak_tier: 3,
                    off_peak_tier: 1,
                },
            ],
        };
    manifest
}

#[test]
fn provider_priority_schedule_switches_tier_without_bypassing_availability() {
    let mut manifest = provider_priority_schedule_manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = false;
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };

    let peak = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_229_200_000,
        )
        .unwrap();
    assert_eq!(peak.candidate.provider_id, "b");

    let off_peak = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_272_400_000,
        )
        .unwrap();
    assert_eq!(off_peak.candidate.provider_id, "a");

    let a_blocked = Availability {
        blocked: BTreeSet::from(["a:default:ka:m".into()]),
    };
    let blocked_off_peak = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &a_blocked,
            1_767_272_400_000,
        )
        .unwrap();
    assert_eq!(blocked_off_peak.candidate.provider_id, "b");
}

#[test]
fn provider_priority_schedule_honors_timezone_and_cross_midnight_window() {
    let mut manifest = provider_priority_schedule_manifest();
    let schedule = &mut manifest
        .servers
        .get_mut("s")
        .unwrap()
        .provider_priority_schedule;
    schedule.timezone = "America/Los_Angeles".into();
    schedule.peak_periods = vec![routecodex_v3_config::V3DailyTimeWindowAuthoringConfig {
        start: "22:00".into(),
        end: "02:00".into(),
    }];

    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };
    // 2026-01-01 22:00 PST: provider a is in the configured peak tier.
    let peak = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_333_600_000,
        )
        .unwrap();
    assert_eq!(peak.candidate.provider_id, "b");

    // 2026-01-01 03:00 PST: the cross-midnight window has ended.
    let off_peak = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_265_200_000,
        )
        .unwrap();
    assert_eq!(off_peak.candidate.provider_id, "a");
}

#[test]
fn provider_priority_schedule_excludes_synthetic_direct_pool() {
    // Direct provider.model targets are a synthetic `direct` pool, not a
    // declared route pool. The declared provider-priority schedule orders tiers
    // inside a real pool only and must leave the direct pin untouched.
    let mut manifest = provider_priority_schedule_manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = false;
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("a.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "direct");
    assert!(hit
        .target_plan
        .iter()
        .all(|entry| entry.pool_id == "direct"));
    assert!(
        !hit.target_plan
            .iter()
            .any(|entry| entry.pool_id.starts_with("implicit:")),
        "the router must not synthesize implicit capability pools"
    );

    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    assert!(
        !expanded.route_pool_tier_priorities.contains_key("direct"),
        "synthetic direct pools must not receive declared route-pool tiers"
    );
    let candidate = expanded
        .candidates
        .iter()
        .find(|candidate| candidate.provider_id == "a")
        .expect("provider a must be expanded from the direct pin");
    assert_eq!(candidate.priority, 1);
    assert_eq!(
        target.provider_priority_schedule_priority(&expanded, candidate, 1_767_229_200_000),
        candidate.priority,
        "schedule must not alter a synthetic direct candidate"
    );
}

fn provider_model_availability_manifest(
    availability: Option<routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig>,
) -> V3Config05ManifestPublished {
    let mut manifest = provider_priority_schedule_manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .provider_priority_schedule
        .providers
        .clear();
    manifest
        .providers
        .get_mut("a")
        .unwrap()
        .models
        .get_mut("m")
        .unwrap()
        .availability = availability;
    manifest
}

fn free_window_availability(
    guard_minutes: u16,
) -> routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig {
    routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig {
        timezone: "Asia/Shanghai".into(),
        guard_minutes,
        periods: vec![routecodex_v3_config::V3DailyTimeWindowAuthoringConfig {
            start: "00:00".into(),
            end: "08:00".into(),
        }],
    }
}

#[test]
fn provider_model_availability_excludes_candidate_outside_window() {
    let manifest = provider_model_availability_manifest(Some(free_window_availability(0)));
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };
    // 10:00 Asia/Shanghai is outside 00:00-08:00, so provider a must not win.
    let selected = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_232_800_000,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "b");
}

#[test]
fn provider_model_availability_guard_shrinks_window_edges() {
    let manifest = provider_model_availability_manifest(Some(free_window_availability(10)));
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };
    // 07:45 Asia/Shanghai is inside the guarded 00:10-07:50 sub-window.
    let guarded = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_224_700_000,
        )
        .unwrap();
    assert_eq!(guarded.candidate.provider_id, "a");
    // 07:55 Asia/Shanghai is inside the declared window but inside the guard,
    // so the model must stay unused there and provider b must win.
    let expired = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_225_300_000,
        )
        .unwrap();
    assert_eq!(expired.candidate.provider_id, "b");
}

#[test]
fn provider_model_availability_outside_window_records_reason_and_keeps_health() {
    let manifest = provider_model_availability_manifest(Some(free_window_availability(0)));
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };
    let expanded = expanded_with(&manifest, &target, 0);
    let selected = target
        .select_available(expanded, &available, 1_767_232_800_000)
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "b");
    assert!(
        selected
            .unavailable_candidates
            .iter()
            .any(|reason| reason.contains(":availability_inactive")),
        "expected an availability_inactive reason, got {:?}",
        selected.unavailable_candidates
    );
}

#[test]
fn provider_model_availability_outside_window_and_cooled_stays_unavailable() {
    // Combination case: a candidate that is both outside its availability
    // window and reported blocked by the health reader must remain unavailable,
    // and its exclusion reason must still name the window.
    let manifest = provider_model_availability_manifest(Some(free_window_availability(0)));
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::from([
            "a:default:ka:m".to_string(),
            "b:default:kb:m".to_string(),
            "c:default:kc:m".to_string(),
        ]),
    };
    let error = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_232_800_000,
        )
        .expect_err("every candidate is either outside its window or cooled");
    let reasons = format!("{error}");
    assert!(
        reasons.contains("availability_inactive") || reasons.contains("provider_key_health"),
        "expected window or health exclusion reasons, got {reasons}"
    );
}

#[test]
fn provider_model_availability_omitted_keeps_model_available_any_time() {
    let manifest = provider_model_availability_manifest(None);
    let target = V3TargetInterpreter::default();
    let available = Availability {
        blocked: BTreeSet::new(),
    };
    let selected = target
        .select_available(
            expanded_with(&manifest, &target, 0),
            &available,
            1_767_232_800_000,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "a");
}

#[test]
fn provider_model_availability_admitted_count_ignores_window_inactive_siblings() {
    // The single-candidate automatic-cooldown exemption must count only
    // candidates admitted by capability and availability. Here provider a is
    // the only candidate admitted at 10:00 Asia/Shanghai (b and c declare
    // windows that exclude that instant), so a cooled provider a must still be
    // exempted: a window-inactive sibling must never inflate the pool size and
    // suppress the exemption.
    let mut manifest = provider_priority_schedule_manifest();
    let window_excluding_ten_am =
        routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig {
            timezone: "Asia/Shanghai".into(),
            guard_minutes: 0,
            periods: vec![routecodex_v3_config::V3DailyTimeWindowAuthoringConfig {
                start: "00:00".into(),
                end: "08:00".into(),
            }],
        };
    for provider in ["b", "c"] {
        manifest
            .providers
            .get_mut(provider)
            .unwrap()
            .models
            .get_mut("m")
            .unwrap()
            .availability = Some(window_excluding_ten_am.clone());
    }
    let target = V3TargetInterpreter::default();
    let expanded = expanded_with(&manifest, &target, 0);
    let now_ms = 1_767_232_800_000;
    assert_eq!(
        V3TargetInterpreter::admitted_candidate_count(&expanded, now_ms),
        1,
        "only provider a is inside its availability window at 10:00 Asia/Shanghai"
    );
    struct OnlyProviderACooled;
    impl V3ProviderSchedulingReader for OnlyProviderACooled {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            let mut projection =
                routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
            if provider_id == "a" {
                projection.available = false;
                projection.blocked_scopes = vec!["provider_key_health_cooldown".to_string()];
            }
            projection
        }
    }
    let selected = target
        .select_available_with_health(expanded, &OnlyProviderACooled, now_ms, 0)
        .expect("a must stay usable as the only admitted candidate");
    assert_eq!(selected.candidate.provider_id, "a");
}

#[test]
fn provider_model_availability_sibling_in_window_keeps_automatic_cooldown() {
    // Control for the exemption test: once a sibling is genuinely admitted the
    // pool is no longer a singleton, so the cooled candidate stays excluded and
    // the healthy sibling wins.
    let manifest = provider_model_availability_manifest(None);
    let target = V3TargetInterpreter::default();
    let expanded = expanded_with(&manifest, &target, 0);
    let now_ms = 1_767_232_800_000;
    assert_eq!(
        V3TargetInterpreter::admitted_candidate_count(&expanded, now_ms),
        expanded.candidates.len()
    );
    struct ProviderACooled;
    impl V3ProviderSchedulingReader for ProviderACooled {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            let mut projection =
                routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
            if provider_id == "a" {
                projection.available = false;
                projection.blocked_scopes = vec!["provider_key_health_cooldown".to_string()];
            }
            projection
        }
    }
    let cooled = expanded
        .candidates
        .iter()
        .find(|c| c.provider_id == "a")
        .unwrap();
    let (facts, projection, _) = collect_v3_candidate_live_facts(
        Some(&expanded),
        cooled,
        &cooled.occurrences[0],
        &ProviderACooled,
        now_ms,
        true,
        None,
        None,
    );
    assert_eq!(projection.blocked_scopes, ["provider_key_health_cooldown"]);
    assert!(matches!(
        facts.health_block_kind,
        V3HealthBlockKind::RevivableAutoCooldown { .. }
    ));
    let selected = target
        .select_available_with_health(expanded, &ProviderACooled, now_ms, 0)
        .expect("the healthy sibling must remain selectable");
    assert_ne!(selected.candidate.provider_id, "a");
    assert!(
        selected
            .unavailable_candidates
            .iter()
            .any(|reason| reason.ends_with(":health_cooldown")),
        "preserve the public automatic cooldown reason"
    );
}

#[test]
fn candidate_table_reports_account_and_compaction_in_priority_order() {
    let target = V3TargetInterpreter::default();
    let mut expanded = expanded_with(&sticky_pool_manifest(), &target, 0);
    expanded
        .account_rotation_initial_aliases
        .insert("a".into(), "another-key".into());
    let blocked = BTreeSet::from(["b".to_string()]);
    let scope = V3RequestFactScope {
        excluded_provider_ids: &BTreeSet::new(),
        undispatched_skipped_identities: &BTreeSet::new(),
        blocked_compact_providers: &blocked,
        allow_sticky_slot_wait: false,
    };
    let reasons = target
        .select_available_with_health_and_request_scope(
            expanded,
            &AlwaysHealthy,
            0,
            0,
            None,
            &scope,
        )
        .unwrap_err()
        .attempted_candidates;
    assert!(
        reasons
            .iter()
            .any(|r| r.ends_with(":account_rotation_not_current")),
        "{reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|r| r.ends_with(":session_blocked_until_compact")),
        "{reasons:?}"
    );
}

#[test]
fn weighted_forwarder_advances_to_lower_priority_only_after_higher_tier_exhausts() {
    let manifest = weighted_priority_forwarder_manifest();
    let target = V3TargetInterpreter::default();
    let all_available = Availability {
        blocked: BTreeSet::new(),
    };
    let selected = target
        .select_available(expanded_with(&manifest, &target, 4), &all_available, 0)
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "c");

    let one_priority_one_available = Availability {
        blocked: BTreeSet::from(["b:default:kb:m".into()]),
    };
    let selected = target
        .select_available(
            expanded_with(&manifest, &target, 4),
            &one_priority_one_available,
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "c");

    let only_priority_two_available = Availability {
        blocked: BTreeSet::from(["a:default:ka:m".into(), "b:default:kb:m".into()]),
    };
    let selected = target
        .select_available(
            expanded_with(&manifest, &target, 4),
            &only_priority_two_available,
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "c");
}

fn expanded_tools() -> V3Target09CandidateSetExpanded {
    let manifest = manifest();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("client".into()),
                capabilities: BTreeSet::from(["tools".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("tools", &["tools", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap()
}

fn direct_selected_with_backup(
    requested_model: &str,
    blocked: BTreeSet<String>,
    backup_to_default: bool,
) -> Result<V3Target10ConcreteProviderSelected, V3TargetExhaustion> {
    let mut manifest = manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = backup_to_default;
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some(requested_model.into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "direct");
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    target.select_available(expanded, &Availability { blocked }, 0)
}

#[test]
fn direct_provider_model_expands_pinned_provider_but_respects_health_cooldown() {
    let selected = direct_selected_with_backup("a.m", BTreeSet::new(), false).unwrap();
    assert_eq!(selected.candidate.provider_id, "a");
    assert_eq!(selected.candidate.model_id, "m");

    let cooled =
        direct_selected_with_backup("a.m", BTreeSet::from(["a:default:ka:m".into()]), false)
            .expect_err("health cooldown must veto an explicit pin when backup is disabled");
    assert_eq!(
        cooled.attempted_candidates,
        vec!["a:default:ka:m:availability(a:default:ka:m)"],
        "cooldown must be reported as target exhaustion"
    );

    let backed_up =
        direct_selected_with_backup("a.m", BTreeSet::from(["a:default:ka:m".into()]), true).expect(
            "when direct model is cooled, default backup_to_default must fall back to default pool",
        );
    assert_eq!(backed_up.candidate.provider_id, "b");
    assert_eq!(backed_up.occurrence.pool_id, "default");
}

#[test]
fn synthetic_direct_target_preserves_configured_priority_for_health_selection() {
    let manifest = manifest();
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("a.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.target_plan[0].priority, 1);
    assert_eq!(hit.target_plan[0].weight, 1);
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    struct HealthyPriority;
    impl V3ProviderSchedulingReader for HealthyPriority {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            let mut projection =
                routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
            projection.available = priority > 0;
            projection
        }
    }

    let selected = target
        .select_available_with_health(expanded, &HealthyPriority, 0, 0)
        .expect("synthetic direct target priority must keep a healthy candidate available");
    assert_eq!(selected.candidate.provider_id, "a");
    assert_eq!(selected.candidate.priority, 1);
}

#[test]
fn direct_provider_model_never_selects_an_unavailable_candidate_without_a_scope_label() {
    struct UnavailableWithoutScope;
    impl V3ProviderSchedulingReader for UnavailableWithoutScope {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            let mut projection =
                routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
            projection.available = false;
            projection
        }
    }

    let mut manifest = manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = false;
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("a.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();

    let exhausted = target
        .select_available_with_health(expanded, &UnavailableWithoutScope, 0, 0)
        .expect_err("unavailable direct candidate must remain unavailable");
    assert_eq!(
        exhausted.attempted_candidates,
        vec!["a:default:ka:m:health_cooldown"]
    );
}

#[test]
fn direct_provider_model_respects_request_local_exclusion() {
    let mut manifest = manifest();
    manifest
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = false;
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("a.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    struct ExcludedAvailability;
    impl V3ProviderAvailabilityReader for ExcludedAvailability {
        fn availability(
            &self,
            provider_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            _now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            V3ProviderAvailabilityProjection {
                provider_id: provider_id.into(),
                interface_id: "default".into(),
                auth_alias: auth_alias.map(Into::into),
                model_id: model_id.map(Into::into),
                available: false,
                blocked_scopes: vec!["request_local_provider_failure".into()],
            }
        }
    }
    let exhausted = target
        .select_available(expanded, &ExcludedAvailability, 0)
        .unwrap_err();
    assert_eq!(
        exhausted.attempted_candidates,
        vec!["a:default:ka:m:availability(request_local_provider_failure)"]
    );
}

#[test]
fn requested_forwarder_model_filters_default_pool_candidates() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
capabilities = ["text"]
[providers.grok]
type = "responses"
base_url = "http://grok.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key", env = "GROK_KEY" }] }
[providers.grok.models."MiniMax-M3"]
capabilities = ["text"]
[forwarders.fwd_gpt]
model = "gpt-5.5"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
[forwarders.fwd_minimax]
model = "MiniMax-M3"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "grok", model = "MiniMax-M3", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "forwarder", id = "fwd_gpt", priority = 1 },
  { kind = "forwarder", id = "fwd_minimax", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("MiniMax-M3".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "grok");
    assert_eq!(selected.candidate.model_id, "MiniMax-M3");
}

#[test]
fn requested_forwarder_model_can_differ_from_provider_model_id() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.upstream]
type = "responses"
base_url = "http://upstream.invalid/v1"
default_model = "wire-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "UPSTREAM_KEY" }] }
[providers.upstream.models.wire-model]
capabilities = ["text"]
[forwarders.client]
model = "client-model"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "upstream", model = "wire-model", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "client", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("client-model".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect("forwarder.model is the client-visible target identity");

    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].provider_id, "upstream");
    assert_eq!(expanded.candidates[0].model_id, "wire-model");
    // The candidate is addressable by the forwarder model and every target
    // model it wraps.
    assert_eq!(
        expanded.candidates[0].visible_model_ids,
        vec!["client-model", "wire-model"]
    );
}

#[test]
fn unconfigured_provider_concurrency_defaults_to_forty_as_the_hard_maximum() {
    // The declared static `maxInFlight` is only the hard ceiling for the
    // adaptive budget; a provider that omits it gets the documented default of
    // forty, not the retired default of eight.
    let expanded = expanded();
    assert!(
        !expanded.candidates.is_empty(),
        "default manifest must expand at least one candidate"
    );
    for candidate in &expanded.candidates {
        assert_eq!(
            candidate.initial_concurrency_budget, 40,
            "provider {} must default to a static hard maximum of 40",
            candidate.provider_id
        );
    }
}

#[test]
fn requested_forwarder_model_without_matching_target_falls_back_to_route_conditions() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
capabilities = ["text"]
[forwarders.fwd_gpt]
model = "gpt-5.5"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "fwd_gpt", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("MiniMax-M3".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect(
            "no explicit model route condition must fall back to route conditions; \
             the payload model is rewritten to the selected target model name",
        );
    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].provider_id, "default_gpt");
    assert_eq!(expanded.candidates[0].model_id, "gpt-5.5");
}

#[test]
fn non_direct_model_alias_routes_like_auto() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
aliases = ["MiniMax-M3"]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();
    let expand = |client_model: &str| {
        let classified = router
            .classify_request_with_facts(
                &manifest,
                "s",
                "/v1/responses",
                V3RouterRequestFacts {
                    entry_protocol: "responses".into(),
                    client_model: Some(client_model.to_string()),
                    capabilities: BTreeSet::new(),
                    input_tokens: 10,
                    current_turn_input_tokens: 10,
                    estimated_history_turns: None,
                    route_classification: RouteClassification::default(),
                },
            )
            .unwrap();
        let plan = router
            .resolve_route_pool_plan(&manifest, classified)
            .unwrap();
        let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
        let expanded = target
            .expand_candidates(&manifest, target.classify_kind(hit), 0)
            .expect("non-direct model names must not filter the selected pool");
        let candidates = expanded
            .candidates
            .iter()
            .map(|candidate| (candidate.provider_id.clone(), candidate.model_id.clone()))
            .collect::<Vec<_>>();
        (expanded.route.pool_id, candidates)
    };

    let (alias_pool, alias_candidates) = expand("MiniMax-M3");
    let (auto_pool, auto_candidates) = expand("auto");
    assert_eq!(alias_pool, "default");
    assert_eq!(auto_pool, "default");
    assert_eq!(alias_candidates, auto_candidates);
    assert_eq!(
        alias_candidates,
        vec![("default_gpt".to_string(), "gpt-5.5".to_string())]
    );
}

#[test]
fn provider_model_alias_does_not_filter_selected_classification_pool() {
    // A provider-model alias is a client-visible name, not a pool selector or a
    // candidate filter. After the virtual router selects a classification pool
    // (here default), the alias must not remove the provider candidate and must
    // not fabricate a no-candidate error.
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
aliases = ["chat-client"]
capabilities = ["text"]
[route_groups.g.pools.chat_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["chat-client"] }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("chat-client".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("default", &["default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect("the provider-model alias must not filter the selected default pool candidate");
    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].provider_id, "default_gpt");
    assert_eq!(expanded.candidates[0].model_id, "gpt-5.5");
    assert!(expanded.candidates[0]
        .visible_model_ids
        .iter()
        .any(|id| id == "chat-client"));
}

#[test]
fn requested_wire_model_matches_provider_with_distinct_local_id_when_available() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.minimax_anthropic]
type = "responses"
base_url = "http://anthropic.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_A_KEY" }] }
[providers.minimax_anthropic.models."MiniMax-M3"]
capabilities = ["web_search"]
[providers.minimax_openai]
type = "openai_chat"
base_url = "http://openai.invalid/v1"
default_model = "MiniMax-M3-local"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_O_KEY" }] }
[providers.minimax_openai.models."MiniMax-M3-local"]
wire_name = "MiniMax-M3"
capabilities = ["web_search"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "minimax_anthropic", model = "MiniMax-M3", key = "key1", priority = 1 }]
[route_groups.g.pools.web_search]
selection = { strategy = "priority" }
match = { precedence = 20, required_capabilities = ["web_search"] }
targets = [
  { kind = "provider_model", provider = "minimax_anthropic", model = "MiniMax-M3", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "minimax_openai", model = "MiniMax-M3-local", key = "key1", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("MiniMax-M3".into()),
                capabilities: BTreeSet::from(["web_search".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("web_search", &["web_search", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "web_search");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    assert_eq!(
        expanded
            .candidates
            .iter()
            .map(|candidate| candidate.provider_id.as_str())
            .collect::<Vec<_>>(),
        vec!["minimax_openai", "minimax_anthropic"]
    );
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from([format!(
                    "{}:{}:{}:{}",
                    "minimax_anthropic", "default", "key1", "MiniMax-M3"
                )]),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "minimax_openai");
    assert_eq!(selected.candidate.model_id, "MiniMax-M3-local");
}

#[test]
fn non_direct_model_name_uses_classification_default_pool() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
capabilities = ["text"]
[providers.minimax]
type = "responses"
base_url = "http://minimax.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key", env = "MINIMAX_KEY" }] }
[providers.minimax.models."MiniMax-M3"]
capabilities = ["text"]
[forwarders.fwd_gpt]
model = "gpt-5.5"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
[forwarders.fwd_minimax]
model = "MiniMax-M3"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "fwd_gpt", priority = 1 }]
[route_groups.g.pools.minimax]
selection = { strategy = "priority" }
match = { precedence = 10, models = ["MiniMax-M3"] }
targets = [
  { kind = "forwarder", id = "fwd_gpt", priority = 1 },
  { kind = "forwarder", id = "fwd_minimax", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("MiniMax-M3".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    assert_eq!(hit.request_client_model.as_deref(), Some("MiniMax-M3"));
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect("a non-direct model name must not select a match.models pool");
    assert_eq!(
        expanded
            .candidates
            .iter()
            .map(|candidate| candidate.provider_id.as_str())
            .collect::<Vec<_>>(),
        vec!["default_gpt"]
    );
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "default_gpt");
}

#[test]
fn explicit_provider_model_pins_exact_provider_and_model() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.controlled]
type = "openai_chat"
base_url = "http://controlled.invalid/v1"
default_model = "chat-wire-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "CONTROLLED_KEY" }] }
[providers.controlled.models.chat-wire-model]
wire_name = "chat-wire-model"
aliases = ["chat-client-alias"]
capabilities = ["text", "tools"]
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.5"]
capabilities = ["text"]
[route_groups.g.pools.chat_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "openai_chat", models = ["chat-client-alias"] }
targets = [{ kind = "provider_model", provider = "controlled", model = "chat-wire-model", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.5", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/chat/completions",
            V3RouterRequestFacts {
                entry_protocol: "openai_chat".into(),
                client_model: Some("controlled.chat-client-alias".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "direct");
    assert_eq!(hit.request_client_model.as_deref(), Some("chat-wire-model"));
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect("a legal explicit provider.model must expand its exact target");
    assert_eq!(expanded.candidates[0].provider_id, "controlled");
    assert_eq!(expanded.candidates[0].model_id, "chat-wire-model");
    assert_eq!(expanded.candidates[0].wire_model, "chat-wire-model");
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "controlled");
    assert_eq!(selected.candidate.model_id, "chat-wire-model");
}

#[test]
fn nested_forwarder_expands_and_reselects_inside_same_route_hit() {
    let expanded = expanded();
    assert_eq!(expanded.route.hit_count, 1);
    assert_eq!(expanded.candidates.len(), 2);
    assert_eq!(
        expanded.candidates[0].compatibility_profile.as_deref(),
        None
    );
    assert!(expanded.candidates[0]
        .provider_request_cleanup
        .historical_fields
        .is_empty());
    assert_eq!(
        expanded.candidates[1].compatibility_profile.as_deref(),
        Some("chat:minimax")
    );
    assert_eq!(
        expanded.candidates[1]
            .provider_request_cleanup
            .historical_fields,
        vec!["reasoning.encrypted_content"]
    );
    let selected = V3TargetInterpreter::default()
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["a:default:ka:m".into()]),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.route.hit_count, 1);
    assert_eq!(selected.candidate.provider_id, "b");
    assert_eq!(selected.attempts, 1);
}

#[test]
fn selected_pool_tiers_exhaust_before_declared_default_successor() {
    // The request hits one pool. Inside that pool the provider tiers keep the
    // user-confirmed order, then admission continues to the declared default
    // successor only after the selected pool has no eligible candidate.
    let mut manifest = manifest();
    let pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("tools")
        .unwrap();
    pool.targets.push(V3RoutePoolTargetManifest {
        kind: V3RouteTargetKind::ProviderModel,
        id: None,
        provider: Some("b".into()),
        model: Some("m".into()),
        key: Some("kb".into()),
        interface: None,
        priority: Some(2),
        weight: Some(1),
    });
    // The default pool stays reachable only through its own pool: a distinct
    // provider c exists there and must never appear when the tools pool is hit.
    let mut provider_c = manifest.providers.get("b").unwrap().clone();
    provider_c.id = "c".into();
    provider_c.base_url = "http://c.invalid/v1".into();
    provider_c.auth.entries[0].alias = "kc".into();
    provider_c.auth.entries[0].env = Some("KEY_C".into());
    manifest.providers.insert("c".into(), provider_c);
    manifest
        .forwarders
        .get_mut("inner")
        .unwrap()
        .targets
        .push(V3ForwarderTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("c".into()),
            model: Some("m".into()),
            key: Some("kc".into()),
            interface: None,
            priority: Some(3),
            weight: Some(1),
        });

    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("client".into()),
                capabilities: BTreeSet::from(["tools".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("tools", &["tools", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.hit_count, 1);
    assert_eq!(hit.pool_id, "tools");
    assert_target_plan_pool_order(&hit, &["tools", "default"]);

    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    assert!(expanded
        .candidates
        .iter()
        .any(|candidate| candidate.provider_id == "c" && candidate.pool_ids == vec!["default"]));

    let selected = target
        .select_available(
            expanded.clone(),
            &Availability {
                blocked: BTreeSet::from(["b:default:kb:m".into()]),
            },
            0,
        )
        .expect("the lower in-pool tier continues after the higher tier is unavailable");
    assert_eq!(selected.route.hit_count, 1);
    assert_eq!(selected.candidate.provider_id, "a");
    assert_eq!(selected.candidate.auth_alias, "ka");
    assert_eq!(selected.route.pool_id, "tools");
    assert_eq!(selected.candidate.path[0], "pool:tools");
    assert_eq!(selected.attempts, 2, "the lower tier is the next attempt");

    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["a:default:ka:m".into(), "b:default:kb:m".into()]),
            },
            0,
        )
        .expect("the declared default successor serves after the selected pool exhausts");
    assert_eq!(selected.candidate.provider_id, "c");
    assert_eq!(selected.route.pool_id, "default");
}

#[test]
fn route_tier_precedes_default_target_priority_when_both_are_available() {
    let expanded = expanded_tools();
    let selected = V3TargetInterpreter::default()
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected.candidate.path[0], "pool:tools");
}

#[test]
fn streaming_is_not_a_candidate_capability_filter() {
    let expanded = expanded_tools();
    let mut candidate = expanded
        .candidates
        .first()
        .expect("tools route must expand candidates")
        .clone();
    candidate.required_capabilities = vec!["streaming".into()];
    candidate.model_capabilities = vec!["text".into(), "tools".into()];

    assert!(
        V3TargetInterpreter::candidate_admitted(&candidate, 0),
        "stream is a transport intent and must not make an otherwise valid candidate unavailable"
    );
}

#[test]
fn tools_are_route_signals_not_target_capability_filters() {
    let expanded = expanded_tools();
    let mut candidate = expanded
        .candidates
        .first()
        .expect("tools route must expand candidates")
        .clone();
    candidate.required_capabilities = vec!["tools".into()];
    candidate.model_capabilities = vec!["text".into()];

    assert!(
        V3TargetInterpreter::candidate_admitted(&candidate, 0),
        "tools are a request/route/protocol surface, not a provider model hard capability"
    );
}

#[test]
fn declared_capabilities_do_not_restrict_request_admission() {
    let expanded = expanded_tools();
    let mut search_candidate = expanded
        .candidates
        .first()
        .expect("tools route must expand candidates")
        .clone();
    search_candidate.required_capabilities = vec!["web_search".into()];
    search_candidate.model_capabilities = vec!["text".into()];

    assert!(
        V3TargetInterpreter::candidate_admitted(&search_candidate, 0),
        "declared search capability cannot reject a forwardable request"
    );

    let mut vision_candidate = search_candidate.clone();
    vision_candidate.required_capabilities = vec!["vision".into()];
    vision_candidate.model_capabilities = vec!["text".into(), "web_search".into()];

    assert!(
        V3TargetInterpreter::candidate_admitted(&vision_candidate, 0),
        "declared vision capability cannot reject a forwardable request"
    );
}

#[test]
fn no_image_reasoning_request_does_not_make_text_tool_candidate_capability_mismatch() {
    let expanded = expanded_tools();
    let mut candidate = expanded
        .candidates
        .first()
        .expect("tools route must expand candidates")
        .clone();
    candidate.required_capabilities = vec![
        "text".into(),
        "tools".into(),
        "reasoning".into(),
        "thinking".into(),
    ];
    candidate.model_capabilities = vec!["text".into(), "tools".into(), "web_search".into()];

    assert!(
        V3TargetInterpreter::candidate_admitted(&candidate, 0),
        "reasoning/thinking is a soft proxy compatibility request for no-image traffic; only hard execution semantics such as tools and vision should make a candidate unavailable"
    );
}

#[test]
fn health_cooldown_removes_default_floor_candidate_from_selection() {
    let selected = V3TargetInterpreter::default()
        .select_available(
            expanded(),
            &Availability {
                blocked: BTreeSet::from(["b:default:kb:m".into()]),
            },
            0,
        )
        .expect("the non-cooled candidate remains selectable");
    assert_eq!(selected.candidate_count, 1);

    let exhausted = V3TargetInterpreter::default()
        .select_available(
            expanded(),
            &Availability {
                blocked: BTreeSet::from(["a:default:ka:m".into(), "b:default:kb:m".into()]),
            },
            0,
        )
        .expect_err("health cooldown must remove every cooled candidate");
    assert_eq!(exhausted.attempted_candidates.len(), 2);
}

#[test]
fn default_floor_does_not_reselect_request_local_failed_candidate() {
    struct RequestLocalFailureAvailability;
    impl V3ProviderAvailabilityReader for RequestLocalFailureAvailability {
        fn availability(
            &self,
            provider_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            _now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            V3ProviderAvailabilityProjection {
                provider_id: provider_id.into(),
                interface_id: "default".into(),
                auth_alias: auth_alias.map(Into::into),
                model_id: model_id.map(Into::into),
                available: false,
                blocked_scopes: vec!["request_local_provider_failure".into()],
            }
        }
    }

    let exhausted = V3TargetInterpreter::default()
        .select_available(expanded(), &RequestLocalFailureAvailability, 0)
        .expect_err("default floor must not override current-request provider failure exclusion");
    assert_eq!(
        exhausted.attempted_candidates,
        vec![
            "b:default:kb:m:availability(request_local_provider_failure)".to_string(),
            "a:default:ka:m:availability(request_local_provider_failure)".to_string(),
        ]
    );
}

#[test]
fn optional_candidate_preserves_matched_and_default_provenance() {
    let expanded = expanded_tools();
    let first = expanded
        .candidates
        .first()
        .expect("tools route must keep first candidate");
    assert_eq!(first.provider_id, "a");
    // Provider `a` is declared in both captured tiers. Dedupe preserves both
    // pool memberships while keeping the matched tier first.
    assert_eq!(
        first.pool_ids,
        vec!["tools".to_string(), "default".to_string()]
    );
    assert!(
        first.default_pool_member,
        "default provenance must be preserved when the same candidate is captured there"
    );
    assert_target_plan_pool_order(&expanded.route, &["tools", "default"]);
}

#[test]
fn multimodal_route_preserves_declared_priority_without_capability_filtering() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.vision]
type = "responses"
base_url = "http://vision.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "VISION_KEY" }] }
[providers.vision.models.m]
capabilities = ["text", "multimodal"]
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "vision", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "text", model = "m", key = "key", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["multimodal".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("multimodal", &["multimodal", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    assert!(hit
        .target_plan
        .iter()
        .all(|entry| entry.pool_id == "default"));
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();

    let preferred = target
        .select_available(
            expanded.clone(),
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("the highest-priority declared candidate serves the multimodal request");
    assert_eq!(preferred.candidate.provider_id, "text");
    assert_eq!(preferred.route.pool_id, "default");

    let selected = target
        .select_available(
            expanded.clone(),
            &Availability {
                blocked: BTreeSet::from(["vision:default:key:m".into()]),
            },
            0,
        )
        .expect("the same pool keeps a projectable text candidate after vision cools");
    assert_eq!(selected.candidate.provider_id, "text");
    assert_eq!(selected.route.pool_id, "default");
    assert!(selected
        .unavailable_candidates
        .iter()
        .any(|reason| reason == "vision:default:key:m:availability(vision:default:key:m)"));
    assert!(selected.candidate.required_capabilities.is_empty());

    let exhausted = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from([
                    "vision:default:key:m".into(),
                    "text:default:key:m".into(),
                ]),
            },
            0,
        )
        .expect_err("the same pool must exhaust without falling to another pool");
    assert_eq!(
        exhausted.attempted_candidates,
        vec![
            "text:default:key:m:availability(text:default:key:m)".to_string(),
            "vision:default:key:m:availability(vision:default:key:m)".to_string(),
        ]
    );
}

#[test]
fn multimodal_pool_exhaustion_uses_declared_default_pool() {
    // Health exclusion exhausts the matched pool; capability labels do not.
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.vision]
type = "responses"
base_url = "http://vision.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "VISION_KEY" }] }
[providers.vision.models.m]
capabilities = ["text", "multimodal"]
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "vision", model = "m", key = "key", priority = 1 }
]
[route_groups.g.pools.multimodal]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", required_capabilities = ["multimodal"] }
targets = [
  { kind = "provider_model", provider = "text", model = "m", key = "key", priority = 1 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["multimodal".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("multimodal", &["multimodal", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "multimodal");
    assert_target_plan_pool_order(&hit, &["multimodal", "default"]);

    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["text:default:key:m".into()]),
            },
            0,
        )
        .expect("the default successor serves after the matched pool is health-excluded");
    assert_eq!(selected.candidate.provider_id, "vision");
    assert_eq!(selected.route.pool_id, "default");
}

#[test]
fn image_bearing_longcontext_request_uses_default_when_multimodal_is_absent() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text", "longcontext"]
max_context_tokens = 1000000
[providers.vision]
type = "responses"
base_url = "http://vision.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "VISION_KEY" }] }
[providers.vision.models.m]
capabilities = ["text", "longcontext", "multimodal", "vision"]
max_context_tokens = 1000000
[forwarders.live_like]
model = "m"
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "text", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "vision", model = "m", key = "key", priority = 2 }
]
[route_groups.g.pools.longcontext]
selection = { strategy = "priority" }
match = { precedence = 1, entry_protocol = "responses", min_input_tokens = 1000 }
targets = [{ kind = "forwarder", id = "live_like", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "live_like", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["multimodal".into(), "vision".into()]),
                input_tokens: 1000,
                current_turn_input_tokens: 1000,
                estimated_history_turns: None,
                route_classification: test_route(
                    "multimodal",
                    &["multimodal", "longcontext", "default"],
                ),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    assert_eq!(expanded.candidates.len(), 2);
    assert!(expanded
        .candidates
        .iter()
        .all(|candidate| candidate.default_pool_member));
}

#[test]
fn cooled_hosted_search_tier_exhausts_to_declared_default_pool() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.search]
type = "responses"
base_url = "http://search.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SEARCH_KEY" }] }
[providers.search.models.m]
capabilities = ["text", "web_search"]
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text"]
[providers.search2]
type = "responses"
base_url = "http://search2.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SEARCH2_KEY" }] }
[providers.search2.models.m]
capabilities = ["text", "web_search"]
[route_groups.g.pools.web_search]
selection = { strategy = "priority" }
match = { precedence = 20, required_capabilities = ["web_search"] }
targets = [
  { kind = "provider_model", provider = "search", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "search2", model = "m", key = "key", priority = 2 }
]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "text", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["web_search".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("web_search", &["web_search", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "web_search");
    assert_target_plan_pool_order(&hit, &["web_search", "default"]);
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded.clone(),
            &Availability {
                blocked: BTreeSet::from(["search:default:key:m".to_string()]),
            },
            0,
        )
        .expect("the next in-pool web_search tier serves after the higher tier cools");
    assert_eq!(selected.candidate.provider_id, "search2");
    assert_eq!(
        selected.route.pool_id, "web_search",
        "the web_search pool remains selected after its higher tier cools"
    );
    assert!(selected
        .unavailable_candidates
        .iter()
        .any(|reason| reason == "search:default:key:m:availability(search:default:key:m)"));

    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from([
                    "search:default:key:m".to_string(),
                    "search2:default:key:m".to_string(),
                ]),
            },
            0,
        )
        .expect("a fully cooled web_search pool continues to its declared default successor");
    assert_eq!(selected.candidate.provider_id, "text");
    assert_eq!(selected.route.pool_id, "default");
}

#[test]
fn all_captured_candidates_cooled_exhausts_without_waiting() {
    // The selected pool and its declared default successor are both cooled.
    // Target must return typed exhaustion immediately so Runtime can defer the
    // accepted request without an admission wait.
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.search]
type = "responses"
base_url = "http://search.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SEARCH_KEY" }] }
[providers.search.models.m]
capabilities = ["text", "web_search"]
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text"]
[route_groups.g.pools.web_search]
selection = { strategy = "priority" }
match = { precedence = 20, required_capabilities = ["web_search"] }
targets = [{ kind = "provider_model", provider = "search", model = "m", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "text", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["web_search".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("web_search", &["web_search", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "web_search");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();

    struct AutomaticCooldown;
    impl V3ProviderAvailabilityReader for AutomaticCooldown {
        fn availability(
            &self,
            provider_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            _now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            V3ProviderAvailabilityProjection {
                provider_id: provider_id.into(),
                interface_id: "default".into(),
                auth_alias: auth_alias.map(Into::into),
                model_id: model_id.map(Into::into),
                available: false,
                blocked_scopes: vec!["provider_key_health_cooldown".into()],
            }
        }
    }

    // Fallback over cooled candidates when all regular candidates are cooled:
    // untried cooled candidates are attempted before exhausting, and once all
    // candidates have been excluded as request_local_provider_failure, selection exhausts.
    let first = target
        .select_available(expanded.clone(), &AutomaticCooldown, 0)
        .expect("cooled primary candidate is tried as fallback");
    assert_eq!(first.candidate.provider_id, "search");
    let empty = BTreeSet::new();
    let empty_identities = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty,
        undispatched_skipped_identities: &empty_identities,
        blocked_compact_providers: &empty,
        allow_sticky_slot_wait: false,
    };
    let cooled = V3AvailabilitySchedulingAdapter::new(&AutomaticCooldown);
    assert_eq!(
        target.observe_dispatch_with_scope(&expanded, &cooled, 0, &scope, None, &first),
        V3DispatchAuthorization::Dispatch
    );
    assert_eq!(
        target.observe_dispatch_with_scope(&expanded, &AlwaysHealthy, 0, &scope, None, &first),
        V3DispatchAuthorization::Reject,
        "normal alternative recovered"
    );
    let normal = target
        .select_available_with_health(expanded.clone(), &AlwaysHealthy, 0, 0)
        .unwrap();
    assert_eq!(
        target.observe_dispatch_with_scope(&expanded, &AlwaysHealthy, 0, &scope, None, &normal),
        V3DispatchAuthorization::AcquireTrial
    );
    assert_eq!(
        target.observe_dispatch_with_scope(&expanded, &cooled, 0, &scope, None, &normal),
        V3DispatchAuthorization::Reject,
        "fresh cooldown needs reselection"
    );
    let failed_provider = BTreeSet::from([first.candidate.provider_id.clone()]);
    let excluded_scope = V3RequestFactScope {
        excluded_provider_ids: &failed_provider,
        ..scope
    };
    assert_eq!(
        target.observe_dispatch_with_scope(&expanded, &cooled, 0, &excluded_scope, None, &first),
        V3DispatchAuthorization::Reject,
        "request exclusion must survive a dispatch refresh"
    );
    struct RequestFailedAfterCooldown {
        failed: std::collections::BTreeSet<String>,
    }
    impl V3ProviderAvailabilityReader for RequestFailedAfterCooldown {
        fn availability(
            &self,
            provider_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
        }

        fn availability_for_interface(
            &self,
            provider_id: &str,
            _interface_id: &str,
            auth_alias: Option<&str>,
            model_id: Option<&str>,
            _now_ms: u64,
        ) -> V3ProviderAvailabilityProjection {
            let scope = if self.failed.contains(provider_id) {
                "request_local_provider_failure"
            } else {
                "provider_key_health_cooldown"
            };
            V3ProviderAvailabilityProjection {
                provider_id: provider_id.into(),
                interface_id: "default".into(),
                auth_alias: auth_alias.map(Into::into),
                model_id: model_id.map(Into::into),
                available: false,
                blocked_scopes: vec![scope.into()],
            }
        }
    }
    let second_reader = RequestFailedAfterCooldown {
        failed: ["search".to_string()].into_iter().collect(),
    };
    let second = target
        .select_available(expanded.clone(), &second_reader, 0)
        .expect("cooled default candidate is tried as fallback");
    assert_eq!(second.candidate.provider_id, "text");
    let both_failed = RequestFailedAfterCooldown {
        failed: ["search".to_string(), "text".to_string()]
            .into_iter()
            .collect(),
    };
    let exhausted = target
        .select_available(expanded, &both_failed, 0)
        .expect_err("exhausts once all cooled candidates have failed in this request");
    assert!(!exhausted.attempted_candidates.is_empty());
}

#[test]
fn missing_web_search_pool_uses_default_without_hosted_capability() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.text]
type = "responses"
base_url = "http://text.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "TEXT_KEY" }] }
[providers.text.models.m]
capabilities = ["text"]
[providers.search]
type = "responses"
base_url = "http://search.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SEARCH_KEY" }] }
[providers.search.models.m]
capabilities = ["text", "web_search"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "text", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "search", model = "m", key = "key", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::from(["web_search".into()]),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("thinking", &["thinking", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["search:default:key:m".to_string()]),
            },
            0,
        )
        .expect("default tier remains available when hosted search is unavailable");

    assert_eq!(selected.candidate.provider_id, "text");
    assert!(!selected
        .candidate
        .required_capabilities
        .iter()
        .any(|capability| capability == "web_search"));
}

#[test]
fn context_admission_estimate_is_advisory_ordering() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.short]
type = "responses"
base_url = "http://short.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SHORT_KEY" }] }
[providers.short.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[providers.long]
type = "responses"
base_url = "http://long.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "LONG_KEY" }] }
[providers.long.models.m]
capabilities = ["text"]
max_context_tokens = 4000
context_token_estimate_scale_bps = 17000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "short", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "long", model = "m", key = "key", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 899,
                current_turn_input_tokens: 899,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(selected.candidate.provider_id, "long");
    assert!(selected.unavailable_candidates.is_empty());

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 950,
                current_turn_input_tokens: 950,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_near_limit = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_near_limit.candidate.provider_id, "long");

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1000,
                current_turn_input_tokens: 1000,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_at_limit = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["long:default:key:m".into()]),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_at_limit.candidate.provider_id, "short");

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1001,
                current_turn_input_tokens: 1001,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_oversized = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_oversized.candidate.provider_id, "long");
    assert!(
        selected_oversized.unavailable_candidates.is_empty(),
        "an eligible over-estimate candidate remains selectable and is not recorded unavailable"
    );

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 2400,
                current_turn_input_tokens: 2400,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    // The estimate over-runs both windows, but the estimate is advisory: the
    // higher-priority candidate stays selectable so the request still reaches a
    // provider that can accept it, and the reason is kept as ordering evidence.
    let selected_scaled = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("an estimate over every declared window must not exhaust the pool");
    assert_eq!(selected_scaled.candidate.provider_id, "long");
    assert!(
        selected_scaled.unavailable_candidates.is_empty(),
        "eligible over-estimate ordering evidence is not recorded as unavailable"
    );

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 4001,
                current_turn_input_tokens: 4001,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_all_over = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("every candidate over the estimate still yields a selectable candidate");
    assert_eq!(selected_all_over.candidate.provider_id, "long");
    assert!(
        selected_all_over.unavailable_candidates.is_empty(),
        "the estimate cannot make every otherwise-eligible candidate unavailable"
    );
}

#[test]
fn context_admission_uses_200k_default_for_unconfigured_candidates() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.implicit]
type = "responses"
base_url = "http://implicit.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "IMPLICIT_KEY" }] }
[providers.implicit.models.m]
capabilities = ["text"]
[providers.long]
type = "responses"
base_url = "http://long.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "LONG_KEY" }] }
[providers.long.models.m]
capabilities = ["text"]
max_context_tokens = 300000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "implicit", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "long", model = "m", key = "key", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    assert_eq!(
        manifest.providers["implicit"].models["m"].max_context_tokens,
        Some(200_000)
    );

    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 200_001,
                current_turn_input_tokens: 200_001,
                estimated_history_turns: None,
                route_classification: test_route("default", &["default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(selected.candidate.provider_id, "long");
    assert!(
        selected.unavailable_candidates.is_empty(),
        "an eligible default-floor over-estimate is ordering evidence, not unavailability"
    );
}

#[test]
fn context_near_limit_preserves_higher_route_tier_over_lower_normal_candidate() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.high]
type = "responses"
base_url = "http://high.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "HIGH_KEY" }] }
[providers.high.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[providers.low]
type = "responses"
base_url = "http://low.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "LOW_KEY" }] }
[providers.low.models.m]
capabilities = ["text"]
max_context_tokens = 100000
[route_groups.g.pools.high]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses" }
targets = [{ kind = "provider_model", provider = "high", model = "m", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "low", model = "m", key = "key", priority = 1000 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 950,
                current_turn_input_tokens: 950,
                estimated_history_turns: None,
                route_classification: test_route("high", &["high", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(
        selected.candidate.provider_id, "high",
        "a near-limit candidate in a higher route tier must not be filtered out by a lower-tier normal candidate"
    );
    assert!(
        selected.unavailable_candidates.is_empty(),
        "an eligible near-limit candidate is ordering evidence, not unavailable"
    );
}

#[test]
fn context_near_limit_preserves_higher_priority_tier_within_same_route_pool() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
turn_route_split = true
[providers.high]
type = "responses"
base_url = "http://high.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "HIGH_KEY" }] }
[providers.high.models.m]
capabilities = ["text", "longcontext"]
max_context_tokens = 1000000
[providers.normal]
type = "responses"
base_url = "http://normal.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "NORMAL_KEY" }] }
[providers.normal.models.m]
capabilities = ["text", "longcontext"]
max_context_tokens = 1048576
[route_groups.g.pools.longcontext]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", min_input_tokens = 1000 }
targets = [
  { kind = "provider_model", provider = "high", model = "m", key = "key", priority = 3 },
  { kind = "provider_model", provider = "normal", model = "m", key = "key", priority = 1 }
]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "normal", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 930_000,
                current_turn_input_tokens: 930_000,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(
        selected.candidate.provider_id, "high",
        "a near-limit candidate in a higher route-pool priority tier must not yield to a lower-tier normal candidate"
    );
    assert!(
        selected.unavailable_candidates.is_empty(),
        "an eligible near-limit candidate is ordering evidence, not unavailable"
    );
}

#[test]
fn context_near_limit_is_demoted_below_normal_candidate_within_same_route_tier() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.near]
type = "responses"
base_url = "http://near.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "NEAR_KEY" }] }
[providers.near.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[providers.normal]
type = "responses"
base_url = "http://normal.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "NORMAL_KEY" }] }
[providers.normal.models.m]
capabilities = ["text"]
max_context_tokens = 100000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "near", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "normal", model = "m", key = "key", priority = 1 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 950,
                current_turn_input_tokens: 950,
                estimated_history_turns: None,
                route_classification: test_route("default", &["default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(selected.candidate.provider_id, "normal");
    assert!(
        selected.unavailable_candidates.is_empty(),
        "an eligible near-limit candidate is ordering evidence, not unavailable"
    );
}

#[test]
fn context_admission_admits_oversized_exact_pin_for_upstream_authority() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.pinned]
type = "responses"
base_url = "http://pinned.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "PINNED_KEY" }] }
[providers.pinned.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "pinned", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("pinned.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 2000,
                current_turn_input_tokens: 2000,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "direct");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("an exact pin stays selectable so the upstream owns the context verdict");
    assert_eq!(selected.candidate.provider_id, "pinned");
    assert!(
        selected.unavailable_candidates.is_empty(),
        "an eligible exact pin stays selectable without being marked unavailable"
    );

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1500,
                current_turn_input_tokens: 1500,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_over_limit = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("an over-estimate candidate remains selectable");
    assert_eq!(selected_over_limit.candidate.provider_id, "pinned");
    assert!(
        selected_over_limit.unavailable_candidates.is_empty(),
        "eligible context overflow stays outside unavailable_candidates"
    );
}

#[test]
fn context_admission_admits_oversized_exact_pin() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.pinned]
type = "responses"
base_url = "http://pinned.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "PINNED_KEY" }] }
[providers.pinned.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "pinned", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("pinned.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 2000,
                current_turn_input_tokens: 2000,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "direct");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("an oversized exact pin stays selectable for the upstream verdict");
    assert_eq!(selected.candidate.provider_id, "pinned");
    assert!(
        selected.unavailable_candidates.is_empty(),
        "eligible context overflow stays outside unavailable_candidates"
    );
}

#[test]
fn context_admission_preserves_default_floor_resilience() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.pinned]
type = "responses"
base_url = "http://pinned.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "PINNED_KEY" }] }
[providers.pinned.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "pinned", model = "m", key = "key", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1500,
                current_turn_input_tokens: 1500,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_floor = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("the default floor candidate stays selectable for the upstream verdict");
    assert_eq!(selected_floor.candidate.provider_id, "pinned");
    assert!(
        selected_floor.unavailable_candidates.is_empty(),
        "eligible context overflow stays outside unavailable_candidates"
    );
}

#[test]
fn forwarder_weighted_and_round_robin_order_are_deterministic() {
    let mut weighted = manifest();
    let inner = weighted.forwarders.get_mut("inner").unwrap();
    inner.selection.strategy = V3SelectionStrategy::Weighted;
    inner.targets[1].priority = Some(1);
    inner.targets[0].weight = Some(1);
    inner.targets[1].weight = Some(3);
    let interpreter = V3TargetInterpreter::default();
    assert_eq!(
        expanded_with(&weighted, &interpreter, 1).candidates[0].provider_id,
        "b"
    );

    let mut round_robin = manifest();
    round_robin
        .forwarders
        .get_mut("inner")
        .unwrap()
        .selection
        .strategy = V3SelectionStrategy::RoundRobin;
    let interpreter = V3TargetInterpreter::default();
    assert_eq!(
        expanded_with(&round_robin, &interpreter, 0).candidates[0].provider_id,
        "a"
    );
    assert_eq!(
        expanded_with(&round_robin, &interpreter, 0).candidates[0].provider_id,
        "b"
    );
}

#[test]
fn malformed_internal_member_does_not_escape_while_a_sibling_remains() {
    let mut malformed = manifest();
    malformed.forwarders.get_mut("inner").unwrap().targets[0].provider = Some("missing".into());
    let expanded = expanded_with(&malformed, &V3TargetInterpreter::default(), 0);
    assert_eq!(expanded.route.hit_count, 1);
    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].provider_id, "b");
}

#[test]
fn non_direct_model_name_keeps_all_default_pool_forwarder_candidates() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.default_gpt]
type = "responses"
base_url = "http://gpt.invalid/v1"
default_model = "gpt-5.6"
auth = { type = "api_key", entries = [{ alias = "key", env = "GPT_KEY" }] }
[providers.default_gpt.models."gpt-5.6"]
capabilities = ["text"]
[providers.minimax]
type = "openai_chat"
base_url = "http://minimax.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key", env = "MINIMAX_KEY" }] }
[providers.minimax.models."MiniMax-M3"]
capabilities = ["text"]
[forwarders.fwd_gpt]
model = "gpt-5.6"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "default_gpt", model = "gpt-5.6", key = "key", priority = 1 }]
[forwarders.fwd_minimax]
model = "MiniMax-M3"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "forwarder", id = "fwd_gpt", priority = 1 },
  { kind = "forwarder", id = "fwd_minimax", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("MiniMax-M3".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    assert_eq!(
        expanded
            .candidates
            .iter()
            .map(|candidate| candidate.provider_id.as_str())
            .collect::<Vec<_>>(),
        vec!["minimax", "default_gpt"],
        "a non-direct model name must not filter the selected default pool"
    );
}

#[test]
fn forwarder_target_model_visible_ids_match_requested_target_model() {
    // A bare model name routes through classification, so the forwarder target
    // model (gpt-5.6-sol) must stay part of the candidate's client-visible
    // identities. No model-name filter may remove the selected pool's
    // candidate.
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.cc_sol]
type = "responses"
base_url = "http://cc-sol.invalid/v1"
default_model = "gpt-5.6-sol"
auth = { type = "api_key", entries = [{ alias = "key1", env = "CC_SOL_KEY" }] }
[providers.cc_sol.models."gpt-5.6-sol"]
capabilities = ["text", "tools"]
[forwarders.fwd_free]
model = "gpt-5.6"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "cc_sol", model = "gpt-5.6-sol", key = "key1", priority = 1 }]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "fwd_free", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("gpt-5.6-sol".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect(
            "a bare model name must not filter the selected default pool's \
             forwarder candidate",
        );
    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].provider_id, "cc_sol");
    assert_eq!(expanded.candidates[0].model_id, "gpt-5.6-sol");
    assert!(expanded.candidates[0]
        .visible_model_ids
        .iter()
        .any(|id| id == "gpt-5.6-sol"));
}

#[test]
fn keyless_provider_target_rotates_auth_entry_start_by_sample() {
    // target 不指明 key：展开 provider 全部 auth entries（key1/key2/key3 同
    // priority 候选）。select_available 选第一个可用 → 固定顺序永远命中 key1；
    // 按每请求 deterministic_sample 旋转展开起点，使多 key 轮流成为首选。
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.multi]
type = "responses"
base_url = "http://multi.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [
  { alias = "key1", env = "M_KEY1" },
  { alias = "key2", env = "M_KEY2" },
  { alias = "key3", env = "M_KEY3" }
] }
[providers.multi.models.m]
capabilities = ["text", "tools"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "m", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let target = V3TargetInterpreter::default();
    let aliases_at = |sample: u64| -> Vec<String> {
        expanded_with(&manifest, &target, sample)
            .candidates
            .iter()
            .map(|candidate| candidate.auth_alias.clone())
            .collect()
    };
    assert_eq!(aliases_at(0), vec!["key1", "key2", "key3"]);
    assert_eq!(aliases_at(1), vec!["key2", "key3", "key1"]);
    assert_eq!(aliases_at(2), vec!["key3", "key1", "key2"]);
    assert_eq!(
        aliases_at(6),
        aliases_at(0),
        "rotation is periodic in entry count"
    );
}

fn multi_interface_manifest() -> V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.multi]
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "MULTI_KEY" }] }
[providers.multi.models.m]
capabilities = ["text"]
supports_streaming = true
[providers.multi.interfaces.responses]
type = "responses"
base_url = "http://multi.invalid/v1"
responses = { process = "chat", streaming = "always", transport = "http" }
[providers.multi.interfaces.chat]
type = "openai_chat"
base_url = "http://multi.invalid/chat/v1"
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "m", key = "key", priority = 1 }]
"#;
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("multi-interface manifest")
}

fn expand_multi_interface_manifest(
    manifest: &V3Config05ManifestPublished,
) -> V3Target09CandidateSetExpanded {
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("default", &["default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    V3TargetInterpreter::default()
        .expand_candidates(
            manifest,
            V3TargetInterpreter::default().classify_kind(hit),
            0,
        )
        .unwrap()
}

#[test]
fn multi_interface_provider_expands_every_enabled_interface() {
    let manifest = multi_interface_manifest();
    let expanded = expand_multi_interface_manifest(&manifest);
    let interfaces: BTreeSet<String> = expanded
        .candidates
        .iter()
        .map(|candidate| candidate.interface_id.clone())
        .collect();
    assert_eq!(
        interfaces,
        BTreeSet::from(["chat".into(), "responses".into()])
    );
    assert!(expanded
        .candidates
        .iter()
        .any(|candidate| candidate.base_url == "http://multi.invalid/chat/v1"));
    assert!(expanded
        .candidates
        .iter()
        .any(|candidate| candidate.base_url == "http://multi.invalid/v1"));
}

#[test]
fn multi_interface_provider_expands_only_pinned_interface() {
    let mut manifest = multi_interface_manifest();
    manifest
        .route_groups
        .get_mut("g")
        .expect("group")
        .pools
        .get_mut("default")
        .expect("pool")
        .targets[0]
        .interface = Some("chat".to_string());
    let expanded = expand_multi_interface_manifest(&manifest);
    assert_eq!(expanded.candidates.len(), 1);
    assert_eq!(expanded.candidates[0].interface_id, "chat");
    assert_eq!(
        expanded.candidates[0].base_url,
        "http://multi.invalid/chat/v1"
    );
}

#[test]
fn multi_interface_missing_or_disabled_pin_is_typed_interface_error() {
    let error = {
        let mut missing = multi_interface_manifest();
        missing
            .route_groups
            .get_mut("g")
            .expect("group")
            .pools
            .get_mut("default")
            .expect("pool")
            .targets[0]
            .interface = Some("missing".to_string());
        let router = V3VirtualRouter::default();
        let classified = router
            .classify_request_with_facts(
                &missing,
                "s",
                "/v1/responses",
                V3RouterRequestFacts {
                    entry_protocol: "responses".into(),
                    client_model: None,
                    capabilities: BTreeSet::new(),
                    input_tokens: 10,
                    current_turn_input_tokens: 10,
                    estimated_history_turns: None,
                    route_classification: test_route("default", &["default"]),
                },
            )
            .unwrap();
        let plan = router
            .resolve_route_pool_plan(&missing, classified)
            .unwrap();
        let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
        V3TargetInterpreter::default()
            .expand_candidates(
                &missing,
                V3TargetInterpreter::default().classify_kind(hit),
                0,
            )
            .expect_err("missing interface pin must be a typed target error")
    };
    assert!(matches!(
        error,
        V3TargetError::InterfaceMissing {
            provider_id,
            interface_id
        } if provider_id == "multi" && interface_id == "missing"
    ));

    let mut disabled = multi_interface_manifest();
    disabled
        .route_groups
        .get_mut("g")
        .expect("group")
        .pools
        .get_mut("default")
        .expect("pool")
        .targets[0]
        .interface = Some("chat".to_string());
    disabled
        .providers
        .get_mut("multi")
        .expect("provider")
        .interfaces
        .get_mut("chat")
        .expect("interface")
        .enabled = false;
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &disabled,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: test_route("default", &["default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&disabled, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let error = V3TargetInterpreter::default()
        .expand_candidates(
            &disabled,
            V3TargetInterpreter::default().classify_kind(hit),
            0,
        )
        .expect_err("disabled interface pin must be a typed target error");
    assert!(matches!(
        error,
        V3TargetError::InterfaceMissing {
            provider_id,
            interface_id
        } if provider_id == "multi" && interface_id == "chat"
    ));
}

/// Two-member sticky pool: `a` (priority 1) and `b` (priority 1, lower weight),
/// so both sit in the same tier and sticky ordering decides between them.
fn sticky_pool_manifest() -> V3Config05ManifestPublished {
    let mut manifest = manifest();
    manifest.providers.insert("b".into(), {
        let mut provider = manifest.providers.get("a").unwrap().clone();
        provider.id = "b".into();
        provider.base_url = "http://b.invalid/v1".into();
        provider.auth.entries[0].alias = "kb".into();
        provider.auth.entries[0].env = Some("KEY_B".into());
        provider
    });
    let pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    pool.selection.strategy = V3SelectionStrategy::Sticky;
    pool.targets = vec![
        V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("a".into()),
            model: Some("m".into()),
            key: Some("ka".into()),
            interface: None,
            priority: Some(1),
            weight: Some(2),
        },
        V3RoutePoolTargetManifest {
            kind: V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("b".into()),
            model: Some("m".into()),
            key: Some("kb".into()),
            interface: None,
            priority: Some(1),
            weight: Some(1),
        },
    ];
    manifest
}

struct AlwaysHealthy;
impl V3ProviderSchedulingReader for AlwaysHealthy {
    fn scheduling_projection(
        &self,
        provider_id: &str,
        auth_alias: &str,
        model_id: &str,
        priority: i32,
        base_weight: u32,
        _now_ms: u64,
    ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
        routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
            provider_id,
            "default",
            auth_alias,
            model_id,
            priority,
            1_000,
            base_weight,
        )
    }
}

#[test]
fn preview_and_live_selection_honor_the_same_successful_route_affinity() {
    let manifest = sticky_pool_manifest();
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    let expanded = expanded_with(&manifest, &target, 0);
    let preview = || {
        target
            .preview_available_with_scheduling(
                expanded.clone(),
                &AlwaysHealthy,
                12,
                "s",
                Some("affinity-test"),
                Some(&state),
            )
            .unwrap()
            .candidate
            .active_key_identity()
    };
    let initial = preview();
    let preferred = expanded
        .candidates
        .iter()
        .map(V3TargetCandidate::active_key_identity)
        .find(|id| *id != initial)
        .unwrap();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    state.record_route_affinity_success("s", "g", "default", "affinity-test", &preferred, 11);
    assert_eq!(preview(), preferred);
    let selected = target
        .select_available_with_health_active(
            expanded,
            &AlwaysHealthy,
            12,
            0,
            &V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("affinity-test"),
                state: &state,
                excluded: &BTreeSet::new(),
            },
        )
        .unwrap();
    assert_eq!(selected.candidate.active_key_identity(), preferred);
}

#[test]
fn sticky_does_not_bind_a_candidate_before_business_success() {
    let mut manifest = sticky_pool_manifest();
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys = Some(routecodex_v3_config::V3ActiveKeyPolicy {
        members: vec![
            routecodex_v3_config::V3ActiveKeyMember {
                provider: "a".into(),
                alias: "ka".into(),
            },
            routecodex_v3_config::V3ActiveKeyMember {
                provider: "b".into(),
                alias: "kb".into(),
            },
        ],
        retries: 3,
        on_failure: routecodex_v3_config::V3ActiveKeyFailureAction::Hold,
    });
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    let excluded = BTreeSet::new();
    let scope = V3ActiveKeySelectionContext {
        listener_id: "successful-binding-srv",
        session_id: Some("successful-binding"),
        state: &state,
        excluded: &excluded,
    };
    let healthy = AlwaysHealthy;

    struct ARequestLocalFailure;
    impl V3ProviderSchedulingReader for ARequestLocalFailure {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            let mut projection =
                routecodex_v3_provider_responses::V3ProviderSchedulingProjection::new(
                    provider_id,
                    "default",
                    auth_alias,
                    model_id,
                    priority,
                    1_000,
                    base_weight,
                );
            if provider_id == "a" {
                projection.available = false;
                projection.blocked_scopes = vec!["request_local_provider_failure".to_string()];
            }
            projection
        }
    }

    let first = target
        .select_available_with_health_active(
            expanded_with(&manifest, &target, 0),
            &healthy,
            0,
            0,
            &scope,
        )
        .unwrap();
    assert_eq!(first.candidate.provider_id, "a");

    let replacement = target
        .select_available_with_health_active(
            expanded_with(&manifest, &target, 0),
            &ARequestLocalFailure,
            0,
            0,
            &scope,
        )
        .unwrap();
    assert_eq!(replacement.candidate.provider_id, "b");
    let mut episode = V3ActiveKeyEpisode::new(replacement.active_selection.unwrap());
    episode.begin_attempt().unwrap();
    assert!(state.accepted_success(&mut episode).unwrap());
    let after_success = target
        .select_available_with_health_active(
            expanded_with(&manifest, &target, 0),
            &healthy,
            0,
            0,
            &scope,
        )
        .unwrap();
    assert_eq!(
        after_success.candidate.provider_id, "b",
        "a successful replacement must become the sticky choice"
    );
}

#[test]
fn active_membership_intersects_declared_targets_and_empty_means_none() {
    let mut manifest = sticky_pool_manifest();
    let policy = routecodex_v3_config::V3ActiveKeyPolicy {
        members: vec![routecodex_v3_config::V3ActiveKeyMember {
            provider: "b".into(),
            alias: "kb".into(),
        }],
        retries: 3,
        on_failure: routecodex_v3_config::V3ActiveKeyFailureAction::Hold,
    };
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys = Some(policy);
    let target = V3TargetInterpreter::default();
    for sample in 0..8 {
        let expanded = expanded_with(&manifest, &target, sample);
        assert_eq!(expanded.candidates.len(), 1);
        assert_eq!(expanded.candidates[0].provider_id, "b");
    }
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys
        .as_mut()
        .unwrap()
        .members
        .clear();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request(&manifest, "s", "/v1/responses")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(
        target.expand_candidates(&manifest, target.classify_kind(hit), 0),
        Err(V3TargetError::CandidateSetEmpty)
    );
}

#[test]
fn active_selection_returns_its_supplying_occurrence_and_observation_is_read_only() {
    let mut manifest = sticky_pool_manifest();
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys = Some(routecodex_v3_config::V3ActiveKeyPolicy {
        members: vec![
            routecodex_v3_config::V3ActiveKeyMember {
                provider: "a".into(),
                alias: "ka".into(),
            },
            routecodex_v3_config::V3ActiveKeyMember {
                provider: "b".into(),
                alias: "kb".into(),
            },
        ],
        retries: 3,
        on_failure: routecodex_v3_config::V3ActiveKeyFailureAction::Hold,
    });
    let target = V3TargetInterpreter::default();
    let expanded = expanded_with(&manifest, &target, 0);
    let state = V3ActiveKeySelectionState::default();
    let excluded = BTreeSet::new();
    let context = V3ActiveKeySelectionContext {
        listener_id: "s",
        session_id: Some("obs"),
        state: &state,
        excluded: &excluded,
    };
    let selected = target
        .select_available_with_health_active(expanded.clone(), &AlwaysHealthy, 0, 0, &context)
        .unwrap();
    assert_eq!(selected.occurrence.pool_id, "default");
    assert_eq!(
        selected.active_selection.as_ref().unwrap().scope.pool_id,
        selected.occurrence.pool_id
    );
    let scope = &selected.active_selection.as_ref().unwrap().scope;
    let live = state.snapshot(scope).unwrap();
    let mut alternate = manifest.clone();
    alternate
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys
        .as_mut()
        .unwrap()
        .members
        .remove(0);
    let projected = target
        .preview_available_with_scheduling(
            expanded_with(&alternate, &target, 0),
            &AlwaysHealthy,
            0,
            "s",
            Some("obs"),
            Some(&state),
        )
        .unwrap();
    assert_eq!(projected.candidate.provider_id, "b");
    assert_eq!(
        state.snapshot(scope).unwrap(),
        live,
        "preview replaced live membership"
    );
    let before = target
        .select_available_with_health_active(expanded.clone(), &AlwaysHealthy, 0, 0, &context)
        .unwrap()
        .candidate
        .auth_alias;
    let control_state = V3ActiveKeySelectionState::default();
    let control_context = V3ActiveKeySelectionContext {
        listener_id: "s",
        session_id: Some("obs"),
        state: &control_state,
        excluded: &excluded,
    };
    for _ in 0..2 {
        target
            .select_available_with_health_active(
                expanded.clone(),
                &AlwaysHealthy,
                0,
                0,
                &control_context,
            )
            .unwrap();
    }
    for _ in 0..5 {
        let _ = target.observe_eligible_occurrences(
            &expanded,
            &AlwaysHealthy,
            0,
            &excluded,
            "s",
            Some(&context),
        );
    }
    let expected = target
        .select_available_with_health_active(
            expanded.clone(),
            &AlwaysHealthy,
            0,
            0,
            &control_context,
        )
        .unwrap()
        .candidate
        .auth_alias;
    let after = target
        .select_available_with_health_active(expanded, &AlwaysHealthy, 0, 0, &context)
        .unwrap()
        .candidate
        .auth_alias;
    assert_ne!(before, expected, "fresh unbound sticky selections rotate; a consecutive choice is not an observation baseline");
    assert_eq!(
        expected, after,
        "observation must not consume queue turns or bind affinity"
    );
}

#[test]
fn active_choice_race_exhausts_instead_of_weighted_legacy_fallback() {
    assert_active_choice_race(false);
}

#[test]
fn active_choice_race_keeps_the_declared_lower_bucket() {
    assert_active_choice_race(true);
}

fn assert_active_choice_race(has_successor: bool) {
    let mut manifest = sticky_pool_manifest();
    let pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    let mut members = vec![routecodex_v3_config::V3ActiveKeyMember {
        provider: "a".into(),
        alias: "ka".into(),
    }];
    if has_successor {
        members.push(routecodex_v3_config::V3ActiveKeyMember {
            provider: "b".into(),
            alias: "kb".into(),
        });
        pool.targets[1].priority = Some(0);
    }
    pool.active_keys = Some(routecodex_v3_config::V3ActiveKeyPolicy {
        members,
        retries: 3,
        on_failure: routecodex_v3_config::V3ActiveKeyFailureAction::Hold,
    });
    pool.selection.strategy = V3SelectionStrategy::ActiveQueue;
    let target = V3TargetInterpreter::default();
    let expanded = expanded_with(&manifest, &target, 0);
    let state = V3ActiveKeySelectionState::default();
    let scope = V3ActiveKeyScope {
        listener_id: "s".into(),
        routing_group_id: "g".into(),
        pool_id: "default".into(),
    };
    let pool = expanded.active_pools.get("default").unwrap();
    state
        .configure(
            scope.clone(),
            pool.policy.clone(),
            pool.strategy.clone(),
            &pool.universe,
        )
        .unwrap();
    let identity = expanded.candidates[0].active_key_identity();
    let mut episode = V3ActiveKeyEpisode::new(
        state
            .choose(
                &scope,
                &BTreeSet::from([identity.clone()]),
                &BTreeSet::new(),
                None,
            )
            .unwrap()
            .unwrap(),
    );
    for _ in 0..3 {
        episode.begin_attempt().unwrap();
        state.record_delivery_failure(&mut episode).unwrap();
    }
    assert!(state.selectable(&scope, &identity));
    struct HoldDuringProjection<'a> {
        state: &'a V3ActiveKeySelectionState,
        episode: std::cell::RefCell<Option<V3ActiveKeyEpisode>>,
        fired: std::cell::Cell<bool>,
    }
    impl V3ProviderSchedulingReader for HoldDuringProjection<'_> {
        fn scheduling_projection(
            &self,
            provider: &str,
            alias: &str,
            model: &str,
            priority: i32,
            weight: u32,
            now: u64,
        ) -> routecodex_v3_provider_responses::V3ProviderSchedulingProjection {
            if let Some(mut episode) = self.episode.borrow_mut().take() {
                episode.begin_attempt().unwrap();
                assert!(
                    self.state
                        .record_delivery_failure(&mut episode)
                        .unwrap()
                        .transitioned
                );
                self.fired.set(true);
            }
            AlwaysHealthy.scheduling_projection(provider, alias, model, priority, weight, now)
        }
    }
    let scheduling = HoldDuringProjection {
        state: &state,
        episode: std::cell::RefCell::new(Some(episode)),
        fired: std::cell::Cell::new(false),
    };
    let excluded = BTreeSet::new();
    let context = V3ActiveKeySelectionContext {
        listener_id: "s",
        session_id: Some("race"),
        state: &state,
        excluded: &excluded,
    };
    let selected =
        target.select_available_with_health_active(expanded, &scheduling, 0, 0, &context);
    assert!(
        scheduling.fired.get(),
        "fourth failure must occur inside observation, not before selection"
    );
    if has_successor {
        let selected =
            selected.expect("a lost active bucket must continue to the declared lower bucket");
        assert_eq!(selected.candidate.provider_id, "b");
        assert_eq!(selected.active_selection.unwrap().identity.provider_id, "b");
    } else {
        assert!(
            selected.is_err(),
            "a now-held bucket must not fall through to an unwitnessed legacy pick: {selected:?}"
        );
    }
}

#[test]
fn p5_ws2_retired_pool_sticky_does_not_bind_sessions() {
    let mut manifest = sticky_pool_manifest();
    let tools = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("tools")
        .unwrap();
    tools.selection.strategy = V3SelectionStrategy::ActiveQueue;
    tools.active_keys = Some(routecodex_v3_config::V3ActiveKeyPolicy {
        members: vec![routecodex_v3_config::V3ActiveKeyMember {
            provider: "a".into(),
            alias: "ka".into(),
        }],
        retries: 3,
        on_failure: routecodex_v3_config::V3ActiveKeyFailureAction::Hold,
    });
    let target = V3TargetInterpreter::default();
    let expanded = expanded_with(&manifest, &target, 0);
    assert!(
        expanded.active_pools.is_empty(),
        "the selected default pool has no active policy"
    );
    let state = V3ActiveKeySelectionState::default();
    let excluded = BTreeSet::new();
    let active = V3ActiveKeySelectionContext {
        listener_id: "s",
        session_id: Some("mixed-pool-legacy-session"),
        state: &state,
        excluded: &excluded,
    };
    let mut seen = BTreeSet::new();
    for sample in 0..8 {
        let expected = target
            .select_available_with_health(expanded.clone(), &AlwaysHealthy, 0, sample)
            .unwrap();
        let actual = target
            .select_available_with_health_active(
                expanded.clone(),
                &AlwaysHealthy,
                0,
                sample,
                &active,
            )
            .unwrap();
        assert_eq!(
            actual.candidate.provider_id, expected.candidate.provider_id,
            "a session must not override ordinary pool sampling"
        );
        assert!(actual.active_selection.is_none());
        seen.insert(actual.candidate.provider_id);
    }
    assert_eq!(seen.len(), 2);
}

#[test]
fn retired_pool_uses_only_request_scoped_candidates() {
    // A client model filter narrows only the current request's candidates.
    let manifest = sticky_pool_manifest();
    let target = V3TargetInterpreter::default();
    let scheduling = AlwaysHealthy;

    let first = target
        .select_available_with_health(expanded_with(&manifest, &target, 0), &scheduling, 0, 0)
        .unwrap();
    assert_eq!(first.candidate.provider_id, "a");

    // Simulate the request-scoped filter: only provider b's candidate remains
    // expandable for this one request, while the pool still declares both.
    let mut narrowed = expanded_with(&manifest, &target, 0);
    narrowed
        .candidates
        .retain(|candidate| candidate.provider_id != "a");
    let narrowed_selection = target
        .select_available_with_health(narrowed, &scheduling, 0, 0)
        .unwrap();
    assert_eq!(
        narrowed_selection.candidate.provider_id, "b",
        "the only eligible member serves the narrow request"
    );

    // A later request samples its own complete candidate set.
    let after = target
        .select_available_with_health(expanded_with(&manifest, &target, 0), &scheduling, 0, 0)
        .unwrap();
    assert_eq!(
        after.candidate.provider_id, "a",
        "a narrow request must not mutate later request candidates"
    );
}

#[test]
fn non_sticky_pool_keeps_weighted_sampling() {
    // Control for the sticky tests: the same manifest without the sticky
    // strategy must keep changing with the deterministic sample.
    let manifest = {
        let mut manifest = sticky_pool_manifest();
        manifest
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .get_mut("default")
            .unwrap()
            .selection
            .strategy = V3SelectionStrategy::Weighted;
        manifest
    };
    let target = V3TargetInterpreter::default();
    let scheduling = AlwaysHealthy;
    let mut seen = BTreeSet::new();
    for sample in [0_u64, 1, 2] {
        let selected = target
            .select_available_with_health(
                expanded_with(&manifest, &target, sample),
                &scheduling,
                0,
                sample,
            )
            .unwrap();
        seen.insert(selected.candidate.provider_id);
    }
    assert_eq!(
        seen.len(),
        2,
        "a non-sticky pool must keep weighted sampling over all members"
    );
}

#[test]
fn concurrency_saturation_switches_provider_and_restores_after_release() {
    struct ConcurrencyReader {
        in_flight_a: std::sync::atomic::AtomicUsize,
    }
    impl V3ProviderSchedulingReader for ConcurrencyReader {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> V3ProviderSchedulingProjection {
            V3ProviderSchedulingProjection::new(
                provider_id,
                "default",
                auth_alias,
                model_id,
                priority,
                100,
                base_weight,
            )
        }

        fn in_flight_count(&self, provider_id: &str, _auth_alias: &str) -> usize {
            if provider_id == "a" {
                self.in_flight_a.load(std::sync::atomic::Ordering::Relaxed)
            } else {
                0
            }
        }
    }

    let mut manifest = sticky_pool_manifest();
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .selection
        .strategy = V3SelectionStrategy::Priority;
    let pool_targets = &mut manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets;
    pool_targets[0].priority = Some(2);
    pool_targets[1].priority = Some(1);
    for provider_id in ["a", "b"] {
        manifest.providers.get_mut(provider_id).unwrap().concurrency =
            Some(routecodex_v3_config::V3ProviderConcurrencyAuthoringConfig {
                max_in_flight: 3,
                acquire_timeout_ms: 60_000,
                stale_lease_ms: 300_000,
                wait_until_slot: false,
                backoff_ladder_ms: None,
            });
    }

    let target = V3TargetInterpreter::default();
    let reader = ConcurrencyReader {
        in_flight_a: std::sync::atomic::AtomicUsize::new(2),
    };
    let selected_below = target
        .select_available_with_health(expanded_with(&manifest, &target, 0), &reader, 0, 0)
        .expect("a below max_in_flight=3");
    assert_eq!(selected_below.candidate.provider_id, "a");

    reader
        .in_flight_a
        .store(3, std::sync::atomic::Ordering::Relaxed);
    let selected_saturated = target
        .select_available_with_health(expanded_with(&manifest, &target, 0), &reader, 0, 0)
        .expect("b when a is at max_in_flight=3");
    assert_eq!(selected_saturated.candidate.provider_id, "b");

    reader
        .in_flight_a
        .store(2, std::sync::atomic::Ordering::Relaxed);
    let selected_released = target
        .select_available_with_health(expanded_with(&manifest, &target, 0), &reader, 0, 0)
        .expect("a again after release");
    assert_eq!(selected_released.candidate.provider_id, "a");
}

#[test]
fn low_tier_affinity_ttl_refresh_past_30min_does_not_block_immediate_high_tier_failback() {
    struct ToggleHighTier {
        high_available: std::sync::atomic::AtomicBool,
    }
    impl V3ProviderSchedulingReader for ToggleHighTier {
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> V3ProviderSchedulingProjection {
            let mut p = V3ProviderSchedulingProjection::new(
                provider_id,
                "default",
                auth_alias,
                model_id,
                priority,
                100,
                base_weight,
            );
            p.available = provider_id != "a"
                || self
                    .high_available
                    .load(std::sync::atomic::Ordering::Relaxed);
            p
        }
    }

    let mut manifest = sticky_pool_manifest();
    let pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    pool.selection.strategy = V3SelectionStrategy::Priority;
    pool.targets[0].priority = Some(20);
    pool.targets[1].priority = Some(10);

    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let scheduling = ToggleHighTier {
        high_available: std::sync::atomic::AtomicBool::new(true),
    };
    let select_at = |now_ms: u64| {
        target
            .select_available_with_health_active(
                expanded_with(&manifest, &target, 0),
                &scheduling,
                now_ms,
                0,
                &V3ActiveKeySelectionContext {
                    listener_id: "s",
                    session_id: Some("failback-ttl-sess"),
                    state: &state,
                    excluded: &BTreeSet::new(),
                },
            )
            .expect("candidate selected")
            .candidate
            .active_key_identity()
    };

    // High tier healthy -> always selects high tier and records affinity.
    let high_id = select_at(1_000);
    assert_eq!(high_id.provider_id, "a");
    state.record_route_affinity_success("s", "g", "default", "failback-ttl-sess", &high_id, 1_000);

    // High tier unavailable -> degrades immediately to low tier.
    scheduling
        .high_available
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let low_id = select_at(2_000);
    assert_eq!(low_id.provider_id, "b");

    // Low tier succeeds continuously past the 30-minute default affinity TTL
    // with continuous TTL refreshes keeping low_id fresh in the affinity store.
    for step in 1..=9u64 {
        let now_ms = step * 300_000; // up to 45 minutes (2_700_000 > 1_800_000)
        assert_eq!(select_at(now_ms), low_id);
        state.record_route_affinity_success(
            "s",
            "g",
            "default",
            "failback-ttl-sess",
            &low_id,
            now_ms,
        );
    }

    // High tier recovers -> next eligible request fails back immediately
    // despite fresh low-tier session affinity.
    scheduling
        .high_available
        .store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(select_at(2_700_001), high_id);
}

#[test]
fn changing_only_tier_config_changes_priority_routing_without_code_edits() {
    let mut manifest = sticky_pool_manifest();
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .selection
        .strategy = V3SelectionStrategy::Priority;
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());

    let pick = |m: &V3Config05ManifestPublished| {
        target
            .select_available_with_health_active(
                expanded_with(m, &target, 0),
                &AlwaysHealthy,
                1_000,
                0,
                &V3ActiveKeySelectionContext {
                    listener_id: "s",
                    session_id: Some("tier-config-only"),
                    state: &state,
                    excluded: &BTreeSet::new(),
                },
            )
            .expect("candidate")
            .candidate
            .provider_id
    };

    {
        let targets = &mut manifest
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .get_mut("default")
            .unwrap()
            .targets;
        targets[0].priority = Some(20);
        targets[1].priority = Some(10);
    }
    assert_eq!(pick(&manifest), "a");

    {
        let targets = &mut manifest
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .get_mut("default")
            .unwrap()
            .targets;
        targets[0].priority = Some(10);
        targets[1].priority = Some(20);
    }
    assert_eq!(pick(&manifest), "b");
}

#[test]
fn same_tier_sibling_switches_before_lower_tier_on_failure() {
    let mut manifest = sticky_pool_manifest();
    let c_provider = manifest.providers.get("b").unwrap().clone();
    manifest.providers.insert("c".to_string(), c_provider);
    let pool = manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    pool.selection.strategy = V3SelectionStrategy::Priority;
    pool.targets[0].priority = Some(20);
    pool.targets[1].priority = Some(20);
    let mut low_tier = pool.targets[1].clone();
    low_tier.provider = Some("c".to_string());
    low_tier.priority = Some(10);
    pool.targets.push(low_tier);

    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());

    let pick = |excluded_providers: &BTreeSet<String>| {
        let empty_identities = BTreeSet::new();
        let empty_compact = BTreeSet::new();
        let scope = V3RequestFactScope {
            excluded_provider_ids: excluded_providers,
            undispatched_skipped_identities: &empty_identities,
            blocked_compact_providers: &empty_compact,
            allow_sticky_slot_wait: false,
        };
        target
            .select_available_with_health_and_request_scope(
                expanded_with(&manifest, &target, 0),
                &AlwaysHealthy,
                1_000,
                0,
                Some(&V3ActiveKeySelectionContext {
                    listener_id: "s",
                    session_id: Some("tier-sibling-sess"),
                    state: &state,
                    excluded: &empty_identities,
                }),
                &scope,
            )
            .expect("candidate")
            .candidate
            .active_key_identity()
    };

    let first = pick(&BTreeSet::new());
    assert!(first.provider_id == "a" || first.provider_id == "b");
    state.record_route_affinity_success("s", "g", "default", "tier-sibling-sess", &first, 1_000);
    // Repeated healthy selections keep sticky session affinity with zero rotation.
    for _ in 0..4 {
        assert_eq!(pick(&BTreeSet::new()), first);
    }

    // Current Tier-1 provider excluded -> switches to sibling in same Tier 1, NOT Tier-2 `c`.
    let failed_first = BTreeSet::from([first.provider_id.clone()]);
    let second = pick(&failed_first);
    assert_ne!(second.provider_id, first.provider_id);
    assert!(second.provider_id == "a" || second.provider_id == "b");
    assert_ne!(second.provider_id, "c");
}

#[test]
fn sliding_active_window_spreads_five_sessions_even_sticky_and_evicts_to_tail_on_cooldown() {
    let mut members_toml = Vec::new();
    let mut entries_toml = Vec::new();
    for i in 1..=26 {
        let alias = format!("k{i}");
        members_toml.push(format!("\"{alias}\""));
        entries_toml.push(format!("{{ alias = \"{alias}\", env = \"KEY_{i}\" }}"));
    }
    let source = format!(
        r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 4000
routing_group = "g"
endpoints = ["responses"]
[providers.p]
type = "responses"
base_url = "http://p.invalid/v1"
default_model = "m"
auth = {{ type = "api_key", entries = [{entries}] }}
account_rotation = {{ members = [{members}], period_ms = 14400000, active_size = 5 }}
[providers.p.models.m]
wire_name = "m"
capabilities = ["text"]
[route_groups.g.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "p", model = "m", priority = 1 }}]
"#,
        entries = entries_toml.join(", "),
        members = members_toml.join(", "),
    );
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("sliding window authoring"),
    )
    .expect("sliding window manifest");
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.configure_provider_accounts(&manifest.providers);
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let empty_identities = BTreeSet::new();
    let empty_providers = BTreeSet::new();
    let empty_compact = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_providers,
        undispatched_skipped_identities: &empty_identities,
        blocked_compact_providers: &empty_compact,
        allow_sticky_slot_wait: false,
    };

    let pick = |sid: &str, now_ms: u64| {
        target
            .select_available_with_health_and_request_scope(
                expanded_with(&manifest, &target, now_ms),
                &AlwaysHealthy,
                now_ms,
                0,
                Some(&V3ActiveKeySelectionContext {
                    listener_id: "s",
                    session_id: Some(sid),
                    state: &state,
                    excluded: &empty_identities,
                }),
                &scope,
            )
            .expect("active window selection")
    };

    // Five concurrent sessions spread evenly 1-per-key across the initial 5-key window (k1..=k5).
    let expected_window: BTreeSet<String> = (1..=5).map(|i| format!("k{i}")).collect();
    let mut first_turn = Vec::new();
    for i in 1..=5 {
        let sid = format!("sess-{i}");
        let selected = pick(&sid, 1_000);
        assert!(expected_window.contains(&selected.candidate.auth_alias));
        state.record_route_affinity_success(
            "s",
            "g",
            "default",
            &sid,
            &selected.candidate.active_key_identity(),
            1_000,
        );
        first_turn.push((sid, selected.candidate.auth_alias));
    }
    let assigned: BTreeSet<String> = first_turn.iter().map(|(_, alias)| alias.clone()).collect();
    assert_eq!(
        assigned, expected_window,
        "five sessions must fill all five active keys evenly"
    );

    // Second turn: all five sessions remain sticky to their exact key.
    for (sid, alias) in &first_turn {
        assert_eq!(pick(sid, 1_500).candidate.auth_alias, *alias);
    }

    // Cooldown evicts sess-1's key to tail, promotes k6, and invalidates sess-1's sticky binding.
    let evicted_alias = first_turn[0].1.clone();
    assert!(state.evict_provider_account_to_tail("p", &evicted_alias));
    let preview = state
        .preview_provider_accounts(std::iter::once(&"p".to_string()), std::time::Instant::now());
    assert!(preview["p"].contains("k6"));
    assert!(!preview["p"].contains(&evicted_alias));

    for (sid, alias) in &first_turn[1..] {
        assert_eq!(
            pick(sid, 2_000).candidate.auth_alias,
            *alias,
            "unaffected sessions must stay sticky after sibling cooldown eviction"
        );
    }
    assert_eq!(
        pick(&first_turn[0].0, 2_000).candidate.auth_alias,
        "k6",
        "session on evicted key must move to the promoted standby key with zero load"
    );
}

#[test]
fn sliding_active_window_rotates_expired_key_to_tail_on_begin_and_rebinds_session() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 4000
routing_group = "g"
endpoints = ["responses"]
[providers.p]
type = "responses"
base_url = "http://p.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [
  { alias = "k1", env = "K1" },
  { alias = "k2", env = "K2" },
  { alias = "k3", env = "K3" },
  { alias = "k4", env = "K4" },
] }
account_rotation = { members = ["k1", "k2", "k3", "k4"], period_ms = 60000, active_size = 2 }
[providers.p.models.m]
wire_name = "m"
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "p", model = "m", priority = 1 }]
"#;
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("period rotation authoring"),
    )
    .expect("period rotation manifest");
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.configure_provider_accounts(&manifest.providers);
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let empty_identities = BTreeSet::new();
    let empty_providers = BTreeSet::new();
    let empty_compact = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_providers,
        undispatched_skipped_identities: &empty_identities,
        blocked_compact_providers: &empty_compact,
        allow_sticky_slot_wait: false,
    };

    let t0 = std::time::Instant::now();
    let pick = |sid: &str, now_ms: u64| {
        target
            .select_available_with_health_and_request_scope(
                expanded_with(&manifest, &target, now_ms),
                &AlwaysHealthy,
                now_ms,
                0,
                Some(&V3ActiveKeySelectionContext {
                    listener_id: "s",
                    session_id: Some(sid),
                    state: &state,
                    excluded: &empty_identities,
                }),
                &scope,
            )
            .expect("selection")
    };

    let sel1 = pick("s1", 1_000);
    let a1 = sel1.candidate.auth_alias.clone();
    assert!(state.begin_provider_account_dispatch(sel1.account_rotation.as_ref().unwrap(), t0));
    state.record_route_affinity_success(
        "s",
        "g",
        "default",
        "s1",
        &sel1.candidate.active_key_identity(),
        1_000,
    );

    let sel2 = pick("s2", 21_000);
    let a2 = sel2.candidate.auth_alias.clone();
    assert_ne!(a1, a2);
    assert!(state.begin_provider_account_dispatch(
        sel2.account_rotation.as_ref().unwrap(),
        t0 + std::time::Duration::from_secs(20),
    ));
    state.record_route_affinity_success(
        "s",
        "g",
        "default",
        "s2",
        &sel2.candidate.active_key_identity(),
        21_000,
    );

    // At t0 + 60s, a1 has expired while a2 still has 20s left. Begin dispatch for a2 rotates a1 to tail
    // and invalidates s1's affinity while keeping s2 bound to a2.
    let at_expiry = t0 + std::time::Duration::from_secs(60);
    let preview = state.preview_provider_accounts(std::iter::once(&"p".to_string()), at_expiry);
    let a2_rotated_sel = preview["p"].for_alias(&a2).expect("a2 remains active");
    assert!(preview["p"].contains("k3"));
    assert!(!preview["p"].contains(&a1));
    assert!(state.begin_provider_account_dispatch(&a2_rotated_sel, at_expiry));
    assert_eq!(pick("s1", 61_000).candidate.auth_alias, "k3");
    assert_eq!(pick("s2", 61_000).candidate.auth_alias, a2);
}

#[test]
fn direct_provider_model_clears_configured_reasoning_effort_while_auto_keeps_it() {
    let mut manifest = manifest();
    manifest.providers.get_mut("a").unwrap().reasoning_effort =
        Some(routecodex_v3_config::V3ReasoningEffort::Low);
    manifest.providers.get_mut("b").unwrap().reasoning_effort =
        Some(routecodex_v3_config::V3ReasoningEffort::Low);
    let router = V3VirtualRouter::default();
    let target = V3TargetInterpreter::default();

    // Non-auto explicit provider.model must ignore configured reasoning_effort.
    let direct_classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("a.m".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let direct_plan = router
        .resolve_route_pool_plan(&manifest, direct_classified)
        .unwrap();
    let direct_hit = router.hit_opaque_target_plan_once(direct_plan, 0).unwrap();
    let direct_expanded = target
        .expand_candidates(&manifest, target.classify_kind(direct_hit), 0)
        .unwrap();
    let direct_selected = target
        .select_available(
            direct_expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(direct_selected.candidate.provider_id, "a");
    assert_eq!(direct_selected.candidate.reasoning_effort, None);

    // Auto / pool routing must retain configured reasoning_effort.
    let auto_classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("auto".into()),
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let auto_plan = router
        .resolve_route_pool_plan(&manifest, auto_classified)
        .unwrap();
    let auto_hit = router.hit_opaque_target_plan_once(auto_plan, 0).unwrap();
    let auto_expanded = target
        .expand_candidates(&manifest, target.classify_kind(auto_hit), 0)
        .unwrap();
    let auto_selected = target
        .select_available(
            auto_expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(auto_selected.candidate.provider_id, "b");
    assert_eq!(
        auto_selected.candidate.reasoning_effort,
        Some(routecodex_v3_config::V3ReasoningEffort::Low)
    );
}

fn sticky_policy_test_manifest(
    sticky_policy: &str,
    long_ctx_tokens: u64,
    slot_wait_ms: u64,
    tier1_cache_stable: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let source = format!(
        r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 4000
routing_group = "g"
endpoints = ["responses"]
sticky_policy = "{sticky_policy}"
sticky_long_context_tokens = {long_ctx_tokens}
sticky_slot_wait_ms = {slot_wait_ms}
[providers.tier0]
type = "responses"
base_url = "http://tier0.invalid/v1"
default_model = "m"
cache_stable = true
auth = {{ type = "api_key", entries = [{{ alias = "k0", env = "T0_KEY" }}] }}
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 60000, stale_lease_ms = 120000 }}
[providers.tier0.models.m]
wire_name = "m"
capabilities = ["text"]
[providers.tier1]
type = "responses"
base_url = "http://tier1.invalid/v1"
default_model = "m"
cache_stable = {tier1_cache_stable}
auth = {{ type = "api_key", entries = [{{ alias = "k1", env = "T1_KEY" }}] }}
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 60000, stale_lease_ms = 120000 }}
[providers.tier1.models.m]
wire_name = "m"
capabilities = ["text"]
[route_groups.g.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "tier0", model = "m", priority = 10 }},
  {{ kind = "provider_model", provider = "tier1", model = "m", priority = 1 }},
]
"#
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn sticky_expand(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    target: &V3TargetInterpreter,
    input_tokens: u64,
    is_compaction: bool,
) -> V3Target09CandidateSetExpanded {
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("auto".into()),
                capabilities: BTreeSet::new(),
                input_tokens,
                current_turn_input_tokens: input_tokens,
                estimated_history_turns: None,
                route_classification: RouteClassification::default(),
            },
        )
        .unwrap();
    let mut plan = router
        .resolve_route_pool_plan(manifest, classified)
        .unwrap();
    plan.is_compaction = is_compaction;
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    target
        .expand_candidates(manifest, target.classify_kind(hit), 0)
        .unwrap()
}

#[test]
fn cache_lock_pins_lower_tier_even_for_short_context_and_releases_on_failure() {
    let manifest = sticky_policy_test_manifest("cache_lock", 24_000, 4_000, true);
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let tier1_id = V3ActiveKeyIdentity {
        provider_id: "tier1".into(),
        interface_id: "default".into(),
        auth_alias: "k1".into(),
        model_id: "m".into(),
    };
    state.record_route_affinity_success("s", "g", "default", "sess-lock", &tier1_id, 1_000);
    let empty_p = BTreeSet::new();
    let empty_i = BTreeSet::new();
    let empty_c = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_p,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: true,
    };
    let selected = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 1_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-lock"),
                state: &state,
                excluded: &empty_i,
            }),
            &scope,
        )
        .unwrap();
    assert_eq!(selected.candidate.provider_id, "tier1");

    // When bound tier1 fails/excluded, cache_lock releases immediately to tier0.
    let excl = BTreeSet::from(["tier1".to_string()]);
    let fail_scope = V3RequestFactScope {
        excluded_provider_ids: &excl,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: true,
    };
    let switched = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 1_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-lock"),
                state: &state,
                excluded: &empty_i,
            }),
            &fail_scope,
        )
        .unwrap();
    assert_eq!(switched.candidate.provider_id, "tier0");
}

#[test]
fn quota_sticky_long_context_stays_on_stable_lower_tier_while_short_context_fails_back() {
    let manifest = sticky_policy_test_manifest("quota_sticky", 24_000, 4_000, true);
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let tier1_id = V3ActiveKeyIdentity {
        provider_id: "tier1".into(),
        interface_id: "default".into(),
        auth_alias: "k1".into(),
        model_id: "m".into(),
    };
    state.record_route_affinity_success("s", "g", "default", "sess-qs", &tier1_id, 1_000);
    let empty_p = BTreeSet::new();
    let empty_i = BTreeSet::new();
    let empty_c = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_p,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: true,
    };
    let ctx = V3ActiveKeySelectionContext {
        listener_id: "s",
        session_id: Some("sess-qs"),
        state: &state,
        excluded: &empty_i,
    };
    // Long context keeps stable tier1.
    let long_pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 30_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&ctx),
            &scope,
        )
        .unwrap();
    assert_eq!(long_pick.candidate.provider_id, "tier1");
    // Short context fails back to tier0.
    let short_pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 4_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&ctx),
            &scope,
        )
        .unwrap();
    assert_eq!(short_pick.candidate.provider_id, "tier0");
    // Compaction fails back to tier0 even at high token count.
    let compact_pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 50_000, true),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&ctx),
            &scope,
        )
        .unwrap();
    assert_eq!(compact_pick.candidate.provider_id, "tier0");
}

#[test]
fn quota_sticky_unstable_aggregator_never_locks_even_at_long_context() {
    let manifest = sticky_policy_test_manifest("quota_sticky", 24_000, 4_000, false);
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let tier1_id = V3ActiveKeyIdentity {
        provider_id: "tier1".into(),
        interface_id: "default".into(),
        auth_alias: "k1".into(),
        model_id: "m".into(),
    };
    state.record_route_affinity_success("s", "g", "default", "sess-unstable", &tier1_id, 1_000);
    let empty_p = BTreeSet::new();
    let empty_i = BTreeSet::new();
    let empty_c = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_p,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: true,
    };
    let pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 100_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-unstable"),
                state: &state,
                excluded: &empty_i,
            }),
            &scope,
        )
        .unwrap();
    assert_eq!(pick.candidate.provider_id, "tier0");
}

#[test]
fn quota_sticky_account_rotation_soft_drains_long_context_bound_session_while_new_session_uses_new_window(
) {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 4000
routing_group = "g"
endpoints = ["responses"]
sticky_policy = "quota_sticky"
sticky_long_context_tokens = 24000
[providers.p]
type = "responses"
base_url = "http://p.invalid/v1"
default_model = "m"
cache_stable = true
auth = { type = "api_key", entries = [{ alias = "k1", env = "K1" }, { alias = "k2", env = "K2" }] }
account_rotation = { members = ["k1", "k2"], period_ms = 1000, active_size = 1 }
[providers.p.models.m]
wire_name = "m"
capabilities = ["text"]
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "p", model = "m", priority = 1 }]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.configure_provider_accounts(&manifest.providers);
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let empty_p = BTreeSet::new();
    let empty_i = BTreeSet::new();
    let empty_c = BTreeSet::new();
    let scope = V3RequestFactScope {
        excluded_provider_ids: &empty_p,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: false,
    };
    let old_key = V3ActiveKeyIdentity {
        provider_id: "p".into(),
        interface_id: "default".into(),
        auth_alias: "k1".into(),
        model_id: "m".into(),
    };
    // Determine which key is currently active in the rotation window and bind the opposite key.
    let active_now = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 1_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-new"),
                state: &state,
                excluded: &empty_i,
            }),
            &scope,
        )
        .unwrap();
    let stale_alias = if active_now.candidate.auth_alias == "k1" {
        "k2"
    } else {
        "k1"
    };
    let stale_id = V3ActiveKeyIdentity {
        auth_alias: stale_alias.into(),
        ..old_key
    };
    state.record_route_affinity_success("s", "g", "default", "sess-warm", &stale_id, 1_000);
    // Warm long-context session stays on stale rotated-out key (soft drain).
    let warm_pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 40_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-warm"),
                state: &state,
                excluded: &empty_i,
            }),
            &scope,
        )
        .unwrap();
    assert_eq!(warm_pick.candidate.auth_alias, stale_alias);
    // Short-context session moves to active window key.
    let short_pick = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 1_000, false),
            &AlwaysHealthy,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-warm"),
                state: &state,
                excluded: &empty_i,
            }),
            &scope,
        )
        .unwrap();
    assert_eq!(
        short_pick.candidate.auth_alias,
        active_now.candidate.auth_alias
    );
}

#[test]
fn quota_sticky_long_context_saturated_bound_target_requests_bounded_slot_wait() {
    struct SaturatedTier1;
    impl V3ProviderSchedulingReader for SaturatedTier1 {
        fn in_flight_count(&self, provider_id: &str, _auth_alias: &str) -> usize {
            usize::from(provider_id == "tier1")
        }
        fn scheduling_projection(
            &self,
            provider_id: &str,
            auth_alias: &str,
            model_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> V3ProviderSchedulingProjection {
            V3ProviderSchedulingProjection::new(
                provider_id,
                "default",
                auth_alias,
                model_id,
                priority,
                1_000,
                base_weight,
            )
        }
        fn scheduling_projection_for_interface(
            &self,
            key: routecodex_v3_provider_responses::V3ProviderKeyRef<'_>,
            interface_id: &str,
            priority: i32,
            base_weight: u32,
            _now_ms: u64,
        ) -> V3ProviderSchedulingProjection {
            V3ProviderSchedulingProjection::new(
                key.provider_id,
                interface_id,
                key.auth_alias,
                key.model_id,
                priority,
                1_000,
                base_weight,
            )
        }
    }
    let manifest = sticky_policy_test_manifest("quota_sticky", 24_000, 4_000, true);
    let target = V3TargetInterpreter::default();
    let state = V3ActiveKeySelectionState::default();
    state.enable_route_affinity(V3RouteAffinityConfig::default());
    let tier1_id = V3ActiveKeyIdentity {
        provider_id: "tier1".into(),
        interface_id: "default".into(),
        auth_alias: "k1".into(),
        model_id: "m".into(),
    };
    state.record_route_affinity_success("s", "g", "default", "sess-sat", &tier1_id, 1_000);
    let empty_p = BTreeSet::new();
    let empty_i = BTreeSet::new();
    let empty_c = BTreeSet::new();
    let wait_scope = V3RequestFactScope {
        excluded_provider_ids: &empty_p,
        undispatched_skipped_identities: &empty_i,
        blocked_compact_providers: &empty_c,
        allow_sticky_slot_wait: true,
    };
    let err = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 40_000, false),
            &SaturatedTier1,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-sat"),
                state: &state,
                excluded: &empty_i,
            }),
            &wait_scope,
        )
        .unwrap_err();
    assert_eq!(
        err.sticky_slot_wait,
        Some(V3StickySlotWaitHint {
            queue_key: "tier1:k1".into(),
            wait_ms: 4_000,
        })
    );
    // Once wait expires (allow_sticky_slot_wait = false), cleanly falls back to tier0.
    let spill_scope = V3RequestFactScope {
        allow_sticky_slot_wait: false,
        ..wait_scope
    };
    let spilled = target
        .select_available_with_health_and_request_scope(
            sticky_expand(&manifest, &target, 40_000, false),
            &SaturatedTier1,
            2_000,
            0,
            Some(&V3ActiveKeySelectionContext {
                listener_id: "s",
                session_id: Some("sess-sat"),
                state: &state,
                excluded: &empty_i,
            }),
            &spill_scope,
        )
        .unwrap();
    assert_eq!(spilled.candidate.provider_id, "tier0");
}
