use super::*;
use routecodex_v3_config::*;

fn target(id: &str, priority: i32, weight: u32) -> V3RoutePoolTargetManifest {
    V3RoutePoolTargetManifest {
        kind: V3RouteTargetKind::Forwarder,
        id: Some(id.into()),
        provider: None,
        model: None,
        key: None,
        interface: None,
        priority: Some(priority),
        weight: Some(weight),
    }
}

fn route(route: &str, candidates: &[&str]) -> RouteClassification {
    RouteClassification {
        route_name: route.to_string(),
        reasoning: format!("test:{route}"),
        candidates: candidates
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        required_capabilities: Vec::new(),
    }
}

fn facts(
    protocol: &str,
    model: Option<&str>,
    capabilities: &[&str],
    classification: RouteClassification,
) -> V3RouterRequestFacts {
    V3RouterRequestFacts {
        entry_protocol: protocol.into(),
        client_model: model.map(Into::into),
        capabilities: capabilities
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        input_tokens: 10,
        current_turn_input_tokens: 10,
        estimated_history_turns: None,
        route_classification: classification,
    }
}

fn server(id: &str, port: u16, turn_route_split: bool) -> V3ServerManifest {
    V3ServerManifest {
        id: id.into(),
        enabled: true,
        bind: "127.0.0.1".into(),
        port,
        routing_group: "g".into(),
        endpoints: vec!["responses".into()],
        features: BTreeMap::new(),
        execution: None,
        http_sse_keepalive_ms: 3_000,
        expose_models: Vec::new(),
        direct_model_backup_to_default: true,
        provider_priority_schedule: Default::default(),
        routing_policy: V3ServerRoutingPolicyManifest::default()
            .with_turn_route_split(turn_route_split),
    }
}

fn manifest_with(
    strategy: V3SelectionStrategy,
    turn_route_split: bool,
) -> V3Config05ManifestPublished {
    V3Config05ManifestPublished {
        version: 3,
        scope_fingerprint: Default::default(),
        provider_scope_fingerprint: Default::default(),
        listener_scope_fingerprints: Default::default(),
        hub_v1: None,
        memory_raw_capture: Default::default(),
        servers: BTreeMap::from([("s".into(), server("s", 1, turn_route_split))]),
        providers: BTreeMap::new(),
        forwarders: BTreeMap::new(),
        features: BTreeMap::new(),
        debug: V3DebugManifest {
            log_console: false,
            log_file: None,
            projection_drop_log_file: None,
            snapshots: false,
            codex_samples: false,
            snapshot_stages: None,
            snapshot_direct: true,
            dry_run: false,
            retention: BTreeMap::new(),
            full_codex_sampling: false,
        },
        error: V3ErrorManifest {
            policies: BTreeMap::new(),
            provider_error_default_path: Vec::new(),
            provider_error_action_policy: Vec::new(),
        },
        route_groups: BTreeMap::from([(
            "g".into(),
            V3RouteGroupManifest {
                id: "g".into(),
                compact_route_object: None,
                route_policies: Vec::new(),
                features: BTreeMap::new(),
                pools: BTreeMap::from([
                    (
                        "default".into(),
                        V3RoutePoolManifest {
                            id: "default".into(),
                            active_keys: None,
                            selection: V3SelectionPolicy {
                                strategy: strategy.clone(),
                            },
                            route_object: None,
                            match_rule: None,
                            features: BTreeMap::new(),
                            targets: vec![target("a", 2, 1), target("b", 1, 3)],
                        },
                    ),
                    (
                        "tools".into(),
                        V3RoutePoolManifest {
                            id: "tools".into(),
                            active_keys: None,
                            selection: V3SelectionPolicy { strategy },
                            route_object: None,
                            match_rule: Some(V3RoutePoolMatchManifest {
                                precedence: 10,
                                entry_protocol: Some("responses".into()),
                                models: vec!["client-model".into()],
                                required_capabilities: vec!["tools".into()],
                                min_input_tokens: Some(1),
                                max_input_tokens: Some(100),
                            }),
                            features: BTreeMap::new(),
                            targets: vec![target("c", 1, 1), target("a", 2, 1)],
                        },
                    ),
                ]),
            },
        )]),
    }
}

/// User-config baseline: per-turn route split is shelved and only the explicit
/// default pool is selected for ordinary requests.
fn manifest(strategy: V3SelectionStrategy) -> V3Config05ManifestPublished {
    manifest_with(strategy, false)
}

/// Opt-in legacy split path retained as a compatibility escape hatch.
fn legacy_manifest(strategy: V3SelectionStrategy) -> V3Config05ManifestPublished {
    manifest_with(strategy, true)
}

fn manifest_with_direct_provider(turn_route_split: bool) -> V3Config05ManifestPublished {
    let mut manifest = manifest_with(V3SelectionStrategy::Priority, turn_route_split);
    manifest.providers.insert(
        "prov".into(),
        V3ProviderManifest {
            account_rotation: None,
            id: "prov".into(),
            enabled: true,
            provider_type: "responses".into(),
            base_url: "http://127.0.0.1:9/v1".into(),
            interfaces: BTreeMap::new(),
            default_model: "model-x".into(),
            auth: V3ProviderAuthManifest {
                auth_type: V3ProviderAuthType::ApiKey,
                selection: V3SelectionPolicy::default(),
                entries: vec![V3ProviderAuthEntryManifest {
                    alias: "key1".into(),
                    priority: None,
                    weight: None,
                    env: Some("PROV_KEY".into()),
                    token_file: None,
                    secret_file: None,
                    secret_key: None,
                    api_key: None,
                    oauth_declaration: None,
                }],
            },
            models: BTreeMap::from([(
                "model-x".into(),
                V3ProviderModelManifest {
                    id: "model-x".into(),
                    wire_name: "model-x-wire".into(),
                    aliases: vec!["mx".into()],
                    capabilities: vec!["text".into()],
                    web_search_execution_mode: V3WebSearchExecutionMode::None,
                    supports_streaming: true,
                    supports_thinking: false,
                    thinking: None,
                    max_tokens: None,
                    max_context_tokens: None,
                    context_token_estimate_scale_bps: 10_000,
                    exclude_at_estimated_turns: None,
                    features: BTreeMap::new(),
                    availability: None,
                },
            )]),
            responses: None,
            concurrency: None,
            health: None,
            provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig::default(),
            reasoning_effort: None,
            compatibility_profile: None,
            headers: BTreeMap::new(),
            features: BTreeMap::new(),
            local: false,
            supply_kind: V3ProviderSupplyKind::QuotaPool,
            cache_stable: true,
            request_timeout_ms: 300_000,
            sse_first_frame_timeout_ms: None,
        },
    );
    manifest
}

fn add_rule_pool(
    manifest: &mut V3Config05ManifestPublished,
    pool_id: &str,
    precedence: i32,
    required_capabilities: &[&str],
    models: &[&str],
    min_input_tokens: Option<u64>,
    max_input_tokens: Option<u64>,
) {
    manifest.route_groups.get_mut("g").unwrap().pools.insert(
        pool_id.into(),
        V3RoutePoolManifest {
            id: pool_id.into(),
            active_keys: None,
            selection: V3SelectionPolicy {
                strategy: V3SelectionStrategy::Priority,
            },
            route_object: None,
            match_rule: Some(V3RoutePoolMatchManifest {
                precedence,
                entry_protocol: Some("responses".into()),
                models: models.iter().map(|value| (*value).to_string()).collect(),
                required_capabilities: required_capabilities
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
                min_input_tokens,
                max_input_tokens,
            }),
            features: BTreeMap::new(),
            targets: vec![target(pool_id, 1, 1)],
        },
    );
}

fn resolve_plan(
    router: &V3VirtualRouter,
    manifest: &V3Config05ManifestPublished,
    endpoint: &str,
    facts: V3RouterRequestFacts,
) -> V3Router06RoutePoolResolved {
    let classified = router
        .classify_request_with_facts(manifest, "s", endpoint, facts)
        .expect("classify request");
    router
        .resolve_route_pool_plan(manifest, classified)
        .expect("resolve route pool plan")
}

fn resolve_and_hit(
    router: &V3VirtualRouter,
    manifest: &V3Config05ManifestPublished,
    endpoint: &str,
    facts: V3RouterRequestFacts,
) -> (Vec<String>, V3Router07OpaqueTargetHitOnce) {
    let plan = resolve_plan(router, manifest, endpoint, facts);
    let tiers = plan.tiers.iter().map(|tier| tier.pool_id.clone()).collect();
    let hit = router
        .hit_opaque_target_plan_once(plan, 0)
        .expect("hit opaque plan");
    (tiers, hit)
}

fn tier_ids(plan: &V3Router06RoutePoolResolved) -> Vec<&str> {
    plan.tiers
        .iter()
        .map(|tier| tier.pool_id.as_str())
        .collect()
}

#[test]
fn default_route_uses_only_explicit_default_pool_and_preserves_classification() {
    let router = V3VirtualRouter::default();
    let manifest = manifest(V3SelectionStrategy::Priority);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["tools", "vision"],
            route("tools", &["tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);
    assert_eq!(hit.pool_id, "default");
    assert_eq!(hit.route_classification_reason, "test:tools");
    assert!(hit
        .target_plan
        .iter()
        .all(|entry| entry.pool_id == "default"));
}

#[test]
fn default_route_rejects_missing_or_empty_explicit_default_pool() {
    let router = V3VirtualRouter::default();
    for turn_route_split in [false, true] {
        let mut missing = manifest_with(V3SelectionStrategy::Priority, turn_route_split);
        missing
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .remove("default");
        let classified = router
            .classify_request(&missing, "s", "/v1/responses")
            .unwrap();
        assert_eq!(
            router.resolve_route_pool_plan(&missing, classified),
            Err(V3VirtualRouterError::DefaultPoolMissing("g".into()))
        );

        let mut empty = manifest_with(V3SelectionStrategy::Priority, turn_route_split);
        empty
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .get_mut("default")
            .unwrap()
            .targets
            .clear();
        let classified = router
            .classify_request(&empty, "s", "/v1/responses")
            .unwrap();
        assert_eq!(
            router.resolve_route_pool_plan(&empty, classified),
            Err(V3VirtualRouterError::DefaultPoolEmpty("g".into()))
        );
    }
}

#[test]
fn direct_provider_model_short_circuits_and_controls_default_backup() {
    let router = V3VirtualRouter::default();
    let manifest = manifest_with_direct_provider(false);
    for requested in ["prov.model-x", "prov.mx"] {
        let (tiers, hit) = resolve_and_hit(
            &router,
            &manifest,
            "/v1/responses",
            facts(
                "responses",
                Some(requested),
                &["vision"],
                RouteClassification::default(),
            ),
        );
        assert_eq!(tiers, vec!["direct", "default"]);
        assert_eq!(hit.pool_id, "direct");
        assert_eq!(hit.target_plan.len(), 3);
        assert_eq!(
            hit.target_plan[0].direct_provider_model,
            Some(("prov".to_string(), "model-x".to_string()))
        );
        assert!(hit.target_plan[1..]
            .iter()
            .all(|entry| entry.pool_id == "default" && entry.direct_provider_model.is_none()));
        assert_eq!(hit.request_client_model.as_deref(), Some("model-x"));
        assert!(hit.request_capabilities.contains("vision"));
    }

    let mut without_backup = manifest.clone();
    without_backup
        .servers
        .get_mut("s")
        .unwrap()
        .direct_model_backup_to_default = false;
    let (tiers, hit) = resolve_and_hit(
        &router,
        &without_backup,
        "/v1/responses",
        facts(
            "responses",
            Some("prov.model-x"),
            &[],
            RouteClassification::default(),
        ),
    );
    assert_eq!(tiers, vec!["direct"]);
    assert_eq!(hit.target_plan.len(), 1);

    let mut with_candidate_pool = manifest.clone();
    add_rule_pool(
        &mut with_candidate_pool,
        "multimodal",
        0,
        &["multimodal"],
        &[],
        None,
        None,
    );
    let (tiers, hit) = resolve_and_hit(
        &router,
        &with_candidate_pool,
        "/v1/responses",
        facts(
            "responses",
            Some("prov.model-x"),
            &[],
            route("multimodal", &["multimodal", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["direct", "default"]);
    assert_eq!(hit.pool_id, "direct");
}

#[test]
fn direct_unknown_provider_or_model_falls_back_to_default() {
    let router = V3VirtualRouter::default();
    let manifest = manifest_with_direct_provider(false);
    for requested in ["nosuch.model-x", "prov.absent-model"] {
        let (tiers, hit) = resolve_and_hit(
            &router,
            &manifest,
            "/v1/responses",
            facts(
                "responses",
                Some(requested),
                &[],
                RouteClassification::default(),
            ),
        );
        assert_eq!(tiers, vec!["default"], "{requested}");
        assert_eq!(hit.pool_id, "default", "{requested}");
    }
}

#[test]
fn route_policy_pool_action_is_consumed_as_one_explicit_pool() {
    let router = V3VirtualRouter::default();
    let manifest = manifest(V3SelectionStrategy::Priority);
    let classified = router
        .classify_request(&manifest, "s", "/v1/responses")
        .unwrap();
    let classified = V3VirtualRouter::with_route_policy_pool(classified, Some("tools".into()));
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    assert_eq!(tier_ids(&plan), vec!["tools"]);
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "tools");
    assert_eq!(hit.target_plan.len(), 2);
}

#[test]
fn compaction_uses_configured_route_object_pool_and_falls_back_to_default() {
    let router = V3VirtualRouter::default();
    let make_manifest = |targets: Vec<V3RoutePoolTargetManifest>| {
        let mut manifest = manifest(V3SelectionStrategy::Priority);
        let group = manifest.route_groups.get_mut("g").unwrap();
        group.compact_route_object = Some("compact-pool".into());
        group.pools.insert(
            "compact-pool".into(),
            V3RoutePoolManifest {
                id: "compact-pool".into(),
                active_keys: None,
                selection: V3SelectionPolicy {
                    strategy: V3SelectionStrategy::Priority,
                },
                route_object: Some("compact-pool".into()),
                match_rule: None,
                features: BTreeMap::new(),
                targets,
            },
        );
        manifest
    };

    let non_empty = make_manifest(vec![target("compact-target", 1, 1)]);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &non_empty,
        "/v1/responses",
        facts(
            "responses",
            None,
            &[],
            route("compact", &["compact", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["compact-pool"]);
    assert_eq!(hit.target_id.as_deref(), Some("compact-target"));
    assert!(hit.is_compaction);

    let classified = router
        .classify_request(&non_empty, "s", "/v1/responses/compact")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&non_empty, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "compact-pool");
    assert!(hit.is_compaction);

    let empty = make_manifest(vec![]);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &empty,
        "/v1/responses",
        facts(
            "responses",
            None,
            &[],
            route("compact", &["compact", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);
    assert_eq!(hit.pool_id, "default");
    assert!(hit.is_compaction);

    let absent = manifest(V3SelectionStrategy::Priority);
    let classified = router
        .classify_request(&absent, "s", "/v1/responses/compact")
        .unwrap();
    let plan = router.resolve_route_pool_plan(&absent, classified).unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    assert!(hit.is_compaction);
}

#[test]
fn invalid_and_unregistered_routing_facts_fail_explicitly() {
    let router = V3VirtualRouter::default();
    let manifest = manifest(V3SelectionStrategy::Priority);
    assert_eq!(
        router.classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            facts("anthropic", None, &[], RouteClassification::default()),
        ),
        Err(V3VirtualRouterError::InvalidRoutingFacts(
            "/v1/responses".into()
        ))
    );
    let mut unregistered = V3RouterRequestFacts::from_endpoint("/v1/responses");
    unregistered.entry_protocol = "v1_responses".into();
    assert!(matches!(
        router.classify_request_with_facts(&manifest, "s", "/v1/responses", unregistered),
        Err(V3VirtualRouterError::InvalidRoutingFacts(_))
    ));
    assert_eq!(
        router.classify_request(&manifest, "missing", "/v1/responses"),
        Err(V3VirtualRouterError::ServerUnavailable("missing".into()))
    );
}

#[test]
fn endpoint_protocol_covers_model_actions_and_unregistered_paths() {
    let router = V3VirtualRouter::default();
    let manifest = manifest(V3SelectionStrategy::Priority);
    for (endpoint, protocol) in [
        ("/v1/responses", "responses"),
        ("/v1/responses/compact", "responses"),
        ("/v1/messages", "anthropic"),
        ("/v1/chat/completions", "openai_chat"),
        ("/v1beta/models", "gemini"),
        ("/v1beta/models/m/generateContent", "gemini"),
        ("/v1beta/models/m:generateContent", "gemini"),
        ("/v1beta/models/m:streamGenerateContent", "gemini"),
        (" /custom/m:generateContent/ ", "custom_m:generateContent"),
        (
            "/custom/m:streamGenerateContent",
            "custom_m:streamGenerateContent",
        ),
        ("/v1beta/models/m:unknown", "v1beta_models_m:unknown"),
    ] {
        let request = router.classify_request(&manifest, "s", endpoint).unwrap();
        assert_eq!(request.facts.entry_protocol, protocol, "{endpoint}");
    }
}

#[test]
fn weighted_and_round_robin_are_deterministic_and_listener_scoped() {
    let router = V3VirtualRouter::default();
    let weighted = manifest(V3SelectionStrategy::Weighted);
    let plan = router
        .resolve_route_pool_plan(
            &weighted,
            router
                .classify_request(&weighted, "s", "/v1/responses")
                .unwrap(),
        )
        .unwrap();
    assert_eq!(
        router
            .hit_opaque_target_plan_once(plan, 1)
            .unwrap()
            .target_id
            .as_deref(),
        Some("a")
    );

    let mut rr = manifest(V3SelectionStrategy::RoundRobin);
    rr.servers.insert("s2".into(), server("s2", 2, false));
    let plan = |server_id: &str| {
        router
            .resolve_route_pool_plan(
                &rr,
                router
                    .classify_request(&rr, server_id, "/v1/responses")
                    .unwrap(),
            )
            .unwrap()
    };
    assert_eq!(
        router
            .hit_opaque_target_plan_once(plan("s"), 0)
            .unwrap()
            .target_id
            .as_deref(),
        Some("a")
    );
    assert_eq!(
        router
            .hit_opaque_target_plan_once(plan("s2"), 0)
            .unwrap()
            .target_id
            .as_deref(),
        Some("a")
    );
    assert_eq!(
        router
            .hit_opaque_target_plan_once(plan("s"), 0)
            .unwrap()
            .target_id
            .as_deref(),
        Some("b")
    );
}

#[test]
fn weighted_smooth_round_robin_sequence_and_priority_tier_guard() {
    let router = V3VirtualRouter::default();
    let mut weighted = manifest(V3SelectionStrategy::Weighted);
    weighted
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets = vec![target("a", 1, 5), target("b", 1, 1), target("c", 1, 1)];
    let mut first_choices = Vec::new();
    for _request in 0..7 {
        let plan = router
            .resolve_route_pool_plan(
                &weighted,
                router
                    .classify_request(&weighted, "s", "/v1/responses")
                    .unwrap(),
            )
            .unwrap();
        let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
        first_choices.push(hit.target_id.unwrap());
    }
    assert_eq!(first_choices, vec!["a", "a", "b", "a", "c", "a", "a"]);

    let tiered_router = V3VirtualRouter::default();
    let mut tiered = manifest(V3SelectionStrategy::Weighted);
    tiered
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets = vec![
        target("priority-1-a", 1, 1),
        target("priority-1-b", 1, 3),
        target("priority-2-heavy", 2, 100),
    ];
    let mut tiered_choices = Vec::new();
    for _request in 0..8 {
        let plan = tiered_router
            .resolve_route_pool_plan(
                &tiered,
                tiered_router
                    .classify_request(&tiered, "s", "/v1/responses")
                    .unwrap(),
            )
            .unwrap();
        let hit = tiered_router.hit_opaque_target_plan_once(plan, 0).unwrap();
        tiered_choices.push(hit.target_id.unwrap());
    }
    assert!(tiered_choices
        .iter()
        .all(|target_id| target_id == "priority-2-heavy"));
}

#[test]
fn peek_does_not_advance_selection_state() {
    let router = V3VirtualRouter::default();
    let rr = manifest(V3SelectionStrategy::RoundRobin);
    let plan = |router: &V3VirtualRouter| {
        router
            .resolve_route_pool_plan(
                &rr,
                router.classify_request(&rr, "s", "/v1/responses").unwrap(),
            )
            .unwrap()
    };
    let peek_one = router
        .hit_opaque_target_plan_once_peek(plan(&router), 0)
        .unwrap();
    let peek_two = router
        .hit_opaque_target_plan_once_peek(plan(&router), 0)
        .unwrap();
    assert!(router.selection_state.lock().unwrap().cursors.is_empty());
    assert_eq!(peek_one.target_id, peek_two.target_id);
    let live = router
        .hit_opaque_target_plan_once(plan(&router), 0)
        .unwrap();
    assert_eq!(live.target_id, peek_one.target_id);
    let peek_after = router
        .hit_opaque_target_plan_once_peek(plan(&router), 0)
        .unwrap();
    assert_ne!(peek_after.target_id, live.target_id);

    let weighted = manifest(V3SelectionStrategy::Weighted);
    let wplan = |router: &V3VirtualRouter| {
        router
            .resolve_route_pool_plan(
                &weighted,
                router
                    .classify_request(&weighted, "s", "/v1/responses")
                    .unwrap(),
            )
            .unwrap()
    };
    let wpeek_one = router
        .hit_opaque_target_plan_once_peek(wplan(&router), 0)
        .unwrap();
    let wpeek_two = router
        .hit_opaque_target_plan_once_peek(wplan(&router), 0)
        .unwrap();
    assert!(router
        .selection_state
        .lock()
        .unwrap()
        .swrr_current
        .is_empty());
    assert_eq!(wpeek_one.target_id, wpeek_two.target_id);
}

#[test]
fn process_shared_router_persists_selection_state_across_instances() {
    let rr = manifest(V3SelectionStrategy::RoundRobin);
    let mut rr_scoped = rr;
    let group = rr_scoped.route_groups.remove("g").unwrap();
    rr_scoped
        .route_groups
        .insert("g-shared-test-cleanup-20261226".into(), group);
    rr_scoped.servers.get_mut("s").unwrap().routing_group = "g-shared-test-cleanup-20261226".into();
    let hit = |router: &V3VirtualRouter| {
        let plan = router
            .resolve_route_pool_plan(
                &rr_scoped,
                router
                    .classify_request(&rr_scoped, "s", "/v1/responses")
                    .unwrap(),
            )
            .unwrap();
        router
            .hit_opaque_target_plan_once(plan, 0)
            .unwrap()
            .target_id
            .unwrap()
    };
    let first = hit(&V3VirtualRouter::process_shared());
    let second = hit(&V3VirtualRouter::process_shared());
    assert_ne!(first, second);
}

// Legacy compatibility suite for the opt-in `turn_route_split = true` path.
// User config defaults to false, so these tests are intentionally isolated here.

#[test]
fn legacy_matched_pool_keeps_full_tier_before_declared_default_successor() {
    let router = V3VirtualRouter::default();
    let manifest = legacy_manifest(V3SelectionStrategy::Priority);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["tools"],
            route("tools", &["tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["tools", "default"]);
    assert_eq!(hit.pool_id, "tools");
    assert_eq!(
        hit.target_plan
            .iter()
            .map(|entry| entry.target_id.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("a"), Some("c"), Some("a"), Some("b")]
    );
    assert_eq!(
        hit.target_plan
            .iter()
            .map(|entry| entry.pool_id.as_str())
            .collect::<Vec<_>>(),
        vec!["tools", "tools", "default", "default"]
    );
    assert_eq!(hit.hit_count, 1);
}

#[test]
fn legacy_candidate_order_skips_absent_or_empty_pools_and_keeps_default_last() {
    let ordered = [
        "web_search",
        "multimodal",
        "longcontext",
        "coding",
        "thinking",
        "search",
        "tools",
    ];
    for (expected_index, expected) in ordered.iter().enumerate() {
        let router = V3VirtualRouter::default();
        let mut manifest = legacy_manifest(V3SelectionStrategy::Priority);
        for pool_id in ordered {
            add_rule_pool(&mut manifest, pool_id, 0, &[pool_id], &[], None, None);
        }
        for (index, pool_id) in ordered.iter().enumerate() {
            if index >= expected_index {
                continue;
            }
            let group = manifest.route_groups.get_mut("g").unwrap();
            if index % 2 == 0 {
                group.pools.get_mut(*pool_id).unwrap().targets.clear();
            } else {
                group.pools.remove(*pool_id);
            }
        }
        let mut candidates = ordered.to_vec();
        candidates.push("default");
        let (tiers, hit) = resolve_and_hit(
            &router,
            &manifest,
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("client-model".into()),
                capabilities: ordered.iter().map(|value| (*value).to_string()).collect(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification {
                    route_name: (*expected).into(),
                    reasoning: format!("test:{expected}"),
                    candidates: candidates.into_iter().map(String::from).collect(),
                    required_capabilities: Vec::new(),
                },
            },
        );
        assert_eq!(tiers, vec![*expected, "default"]);
        assert_eq!(hit.pool_id, *expected);
    }
}

#[test]
fn legacy_candidate_signals_drive_pools_not_declared_capabilities() {
    let router = V3VirtualRouter::default();
    let mut manifest = legacy_manifest(V3SelectionStrategy::Priority);
    add_rule_pool(&mut manifest, "thinking", 1, &["thinking"], &[], None, None);
    add_rule_pool(&mut manifest, "coding", 2, &["coding"], &[], None, None);
    add_rule_pool(&mut manifest, "tools", 3, &["tools"], &[], None, None);
    add_rule_pool(
        &mut manifest,
        "web_search",
        4,
        &["web_search"],
        &[],
        None,
        None,
    );

    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["thinking", "coding", "tools", "web_search"],
            route("coding", &["coding", "thinking", "tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["coding", "default"]);
    assert_eq!(hit.pool_id, "coding");

    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["thinking", "tools"],
            route("thinking", &["thinking", "tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["thinking", "default"]);
    assert_eq!(hit.pool_id, "thinking");

    // A declared capability without a current-turn candidate cannot select a pool.
    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["tools"],
            route("default", &["default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);
    assert!(hit
        .target_plan
        .iter()
        .all(|entry| entry.pool_id == "default"));

    // Classifier candidates win even when unrelated capabilities are declared.
    let (tiers, _) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["tools", "web_search"],
            route("tools", &["tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["tools", "default"]);

    // Hosted web_search precedes multimodal regardless of precedence numbers.
    let mut ordered = manifest.clone();
    add_rule_pool(
        &mut ordered,
        "multimodal",
        1,
        &["multimodal"],
        &[],
        None,
        None,
    );
    let (tiers, hit) = resolve_and_hit(
        &router,
        &ordered,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["web_search", "multimodal"],
            route("web_search", &["web_search", "multimodal", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["web_search", "default"]);
    assert_eq!(hit.pool_id, "web_search");

    // Longcontext candidate selects its configured pool ahead of multimodal.
    let mut longcontext = manifest.clone();
    add_rule_pool(
        &mut longcontext,
        "multimodal",
        0,
        &["multimodal"],
        &[],
        None,
        None,
    );
    add_rule_pool(
        &mut longcontext,
        "longcontext",
        10,
        &["longcontext"],
        &[],
        None,
        None,
    );
    let mut long_facts = facts(
        "responses",
        Some("client-model"),
        &["multimodal"],
        route("longcontext", &["longcontext", "multimodal", "default"]),
    );
    long_facts.input_tokens = 1_000;
    long_facts.current_turn_input_tokens = 1_000;
    let (tiers, _) = resolve_and_hit(&router, &longcontext, "/v1/responses", long_facts);
    assert_eq!(tiers, vec!["longcontext", "default"]);

    // A capability pool is not a generic fallback for an unrelated route.
    let mut no_tools = manifest.clone();
    let pools = &mut no_tools.route_groups.get_mut("g").unwrap().pools;
    pools.remove("tools");
    pools.remove("thinking");
    let (tiers, hit) = resolve_and_hit(
        &router,
        &no_tools,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["web_search"],
            route("thinking", &["thinking", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);
    assert_eq!(hit.pool_id, "default");
}

#[test]
fn legacy_pool_match_reads_current_turn_tokens_and_entry_protocol() {
    let router = V3VirtualRouter::default();
    let mut bounded = legacy_manifest(V3SelectionStrategy::Priority);
    add_rule_pool(
        &mut bounded,
        "longcontext",
        10,
        &["longcontext"],
        &[],
        Some(1_000),
        Some(3_000),
    );

    let mut rejected = facts(
        "responses",
        Some("client-model"),
        &[],
        route("longcontext", &["longcontext", "default"]),
    );
    rejected.input_tokens = 5_000;
    rejected.current_turn_input_tokens = 1;
    let (tiers, _) = resolve_and_hit(&router, &bounded, "/v1/responses", rejected);
    assert_eq!(tiers, vec!["default"]);

    let mut selected = facts(
        "responses",
        Some("client-model"),
        &[],
        route("longcontext", &["longcontext", "default"]),
    );
    selected.input_tokens = 5_000;
    selected.current_turn_input_tokens = 2_000;
    let (tiers, hit) = resolve_and_hit(&router, &bounded, "/v1/responses", selected);
    assert_eq!(tiers, vec!["longcontext", "default"]);
    assert_eq!(hit.request_input_tokens, 5_000);

    let mut too_long = facts(
        "responses",
        Some("client-model"),
        &[],
        route("longcontext", &["longcontext", "default"]),
    );
    too_long.current_turn_input_tokens = 4_000;
    let (tiers, _) = resolve_and_hit(&router, &bounded, "/v1/responses", too_long);
    assert_eq!(tiers, vec!["default"]);

    // Entry protocol is a pool predicate; absent predicate matches other protocols.
    let mut protocol_scoped = legacy_manifest(V3SelectionStrategy::Priority);
    protocol_scoped
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("tools")
        .unwrap()
        .match_rule
        .as_mut()
        .unwrap()
        .entry_protocol = Some("anthropic".into());
    let (tiers, _) = resolve_and_hit(
        &router,
        &protocol_scoped,
        "/v1/responses",
        facts(
            "responses",
            Some("client-model"),
            &["tools"],
            route("tools", &["tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);

    protocol_scoped
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("tools")
        .unwrap()
        .match_rule
        .as_mut()
        .unwrap()
        .entry_protocol = None;
    let (tiers, _) = resolve_and_hit(
        &router,
        &protocol_scoped,
        "/v1/messages",
        facts(
            "anthropic",
            Some("client-model"),
            &["tools"],
            route("tools", &["tools", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["tools", "default"]);
}

#[test]
fn legacy_equal_best_precedence_is_ambiguous_but_higher_precedence_wins() {
    let router = V3VirtualRouter::default();
    let mut manifest = legacy_manifest(V3SelectionStrategy::Priority);
    let mut duplicate = manifest.route_groups["g"].pools["tools"].clone();
    duplicate.id = "tools-copy".into();
    duplicate.match_rule.as_mut().unwrap().precedence = 20;
    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .insert("tools-copy".into(), duplicate);
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            facts(
                "responses",
                Some("client-model"),
                &["tools"],
                route("tools", &["tools", "default"]),
            ),
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    assert_eq!(tier_ids(&plan)[0], "tools");

    manifest
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("tools-copy")
        .unwrap()
        .match_rule
        .as_mut()
        .unwrap()
        .precedence = 10;
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            facts(
                "responses",
                Some("client-model"),
                &["tools"],
                route("tools", &["tools", "default"]),
            ),
        )
        .unwrap();
    assert_eq!(
        router.resolve_route_pool_plan(&manifest, classified),
        Err(V3VirtualRouterError::AmbiguousPoolMatches {
            group_id: "g".into(),
            pool_ids: vec!["tools".into(), "tools-copy".into()],
        })
    );
}

#[test]
fn legacy_model_match_is_not_an_inbound_route_and_virtual_alias_matches_auto() {
    let router = V3VirtualRouter::default();
    let mut manifest = legacy_manifest(V3SelectionStrategy::Priority);
    add_rule_pool(
        &mut manifest,
        "client_test",
        99,
        &[],
        &["client-test"],
        None,
        None,
    );
    let (tiers, _) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-test"),
            &[],
            route("default", &["default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);

    add_rule_pool(&mut manifest, "thinking", 1, &["thinking"], &[], None, None);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("client-test"),
            &["thinking"],
            route("thinking", &["thinking", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["thinking", "default"]);
    assert_eq!(hit.pool_id, "thinking");

    let mut aliased = legacy_manifest(V3SelectionStrategy::Priority);
    add_rule_pool(
        &mut aliased,
        "thinking_primary",
        5,
        &["thinking"],
        &["virtual-alias"],
        None,
        None,
    );
    add_rule_pool(
        &mut aliased,
        "thinking_secondary",
        10,
        &["thinking"],
        &[],
        None,
        None,
    );
    add_rule_pool(
        &mut aliased,
        "alias_only",
        0,
        &[],
        &["virtual-alias"],
        None,
        None,
    );
    let resolve = |manifest: &V3Config05ManifestPublished, model: &str| {
        let classified = router
            .classify_request_with_facts(
                manifest,
                "s",
                "/v1/responses",
                facts(
                    "responses",
                    Some(model),
                    &[],
                    route("thinking", &["thinking", "default"]),
                ),
            )
            .unwrap();
        tier_ids(
            &router
                .resolve_route_pool_plan(manifest, classified)
                .unwrap(),
        )
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>()
    };
    assert_eq!(
        resolve(&aliased, "auto"),
        resolve(&aliased, "virtual-alias")
    );
    assert_eq!(
        resolve(&aliased, "virtual-alias"),
        vec!["thinking_primary", "default"]
    );

    let mut alias_only = aliased;
    let group = alias_only.route_groups.get_mut("g").unwrap();
    group.pools.remove("thinking_primary");
    group.pools.remove("thinking_secondary");
    assert_eq!(resolve(&alias_only, "auto"), vec!["default"]);
    assert_eq!(resolve(&alias_only, "virtual-alias"), vec!["default"]);
}

#[test]
fn legacy_simplified_signal_aliases_target_main_and_sub_with_explicit_override() {
    let router = V3VirtualRouter::default();
    let mut base = legacy_manifest(V3SelectionStrategy::Priority);
    base.route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .remove("tools");
    for (pool_id, precedence) in [("main", 4), ("sub", 31)] {
        add_rule_pool(&mut base, pool_id, precedence, &[pool_id], &[], None, None);
    }

    for (candidates, expected_pool, expected_target) in [
        (vec!["thinking", "default"], "main", "main"),
        (vec!["coding", "default"], "main", "main"),
        (vec!["tools", "default"], "sub", "sub"),
        (vec!["search", "default"], "sub", "sub"),
        (vec!["web_search", "default"], "sub", "sub"),
        (vec!["longcontext", "coding", "default"], "main", "main"),
    ] {
        let (tiers, hit) = resolve_and_hit(
            &router,
            &base,
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 10,
                current_turn_input_tokens: 10,
                estimated_history_turns: None,
                route_classification: RouteClassification {
                    route_name: candidates[0].into(),
                    reasoning: "legacy-alias".into(),
                    candidates: candidates
                        .iter()
                        .map(|value| (*value).to_string())
                        .collect(),
                    required_capabilities: Vec::new(),
                },
            },
        );
        assert_eq!(tiers, vec![expected_pool, "default"], "{candidates:?}");
        assert_eq!(hit.target_id.as_deref(), Some(expected_target));
    }

    add_rule_pool(&mut base, "thinking", 2, &["thinking"], &[], None, None);
    let (tiers, hit) = resolve_and_hit(
        &router,
        &base,
        "/v1/responses",
        facts(
            "responses",
            None,
            &[],
            route("thinking", &["thinking", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["thinking", "default"]);
    assert_eq!(hit.target_id.as_deref(), Some("thinking"));
}

#[test]
fn legacy_no_implicit_capability_pool_is_synthesized_from_provider_model() {
    let router = V3VirtualRouter::default();
    let mut manifest = manifest_with_direct_provider(true);
    manifest
        .providers
        .get_mut("prov")
        .unwrap()
        .models
        .get_mut("model-x")
        .unwrap()
        .capabilities = vec!["text".into(), "multimodal".into(), "web_search".into()];
    let (tiers, hit) = resolve_and_hit(
        &router,
        &manifest,
        "/v1/responses",
        facts(
            "responses",
            Some("model-x"),
            &["multimodal", "web_search"],
            route("web_search", &["web_search", "multimodal", "default"]),
        ),
    );
    assert_eq!(tiers, vec!["default"]);
    assert_eq!(hit.pool_id, "default");
    assert!(hit
        .target_plan
        .iter()
        .all(|entry| entry.direct_provider_model.is_none()));
}
