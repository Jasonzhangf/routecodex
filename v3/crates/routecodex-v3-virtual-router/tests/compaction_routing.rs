use routecodex_v3_config::*;
use routecodex_v3_route_classifier::RouteClassification;
use routecodex_v3_virtual_router::{V3RouterRequestFacts, V3VirtualRouter, V3VirtualRouterError};
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn registered_endpoint_never_accepts_the_unregistered_spelling() {
    let mut facts = V3RouterRequestFacts::from_endpoint("/v1/responses");
    facts.entry_protocol = "v1_responses".into();
    assert!(matches!(
        V3VirtualRouter::default().classify_request_with_facts(
            &manifest(),
            "s",
            "/v1/responses",
            facts
        ),
        Err(V3VirtualRouterError::InvalidRoutingFacts(_))
    ));
}

#[test]
fn endpoint_protocol_covers_model_actions_and_unregistered_paths() {
    let router = V3VirtualRouter::default();
    let manifest = manifest();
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

fn target(id: &str) -> V3RoutePoolTargetManifest {
    V3RoutePoolTargetManifest {
        kind: V3RouteTargetKind::Forwarder,
        id: Some(id.into()),
        provider: None,
        model: None,
        key: None,
        interface: None,
        priority: Some(1),
        weight: Some(1),
    }
}

fn manifest() -> V3Config05ManifestPublished {
    V3Config05ManifestPublished {
        version: 3,
        scope_fingerprint: Default::default(),
        provider_scope_fingerprint: Default::default(),
        listener_scope_fingerprints: Default::default(),
        hub_v1: None,
        memory_raw_capture: Default::default(),
        servers: BTreeMap::from([(
            "s".into(),
            V3ServerManifest {
                id: "s".into(),
                enabled: true,
                bind: "127.0.0.1".into(),
                port: 1,
                routing_group: "g".into(),
                endpoints: vec!["responses".into()],
                features: BTreeMap::new(),
                execution: None,
                http_sse_keepalive_ms: 3_000,
                expose_models: Vec::new(),
                direct_model_backup_to_default: true,
                provider_priority_schedule: Default::default(),
                routing_policy: V3ServerRoutingPolicyManifest::default()
                    .with_turn_route_split(true),
            },
        )]),
        providers: BTreeMap::from([(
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
                        wire_name: "model-x".into(),
                        aliases: Vec::new(),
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
                provider_request_cleanup: Default::default(),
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
        )]),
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
                compact_route_object: Some("compact".into()),
                route_policies: Vec::new(),
                features: BTreeMap::new(),
                pools: BTreeMap::from([
                    (
                        "default".into(),
                        V3RoutePoolManifest {
                            id: "default".into(),
                            active_keys: None,
                            selection: V3SelectionPolicy::default(),
                            match_rule: None,
                            route_object: None,
                            features: BTreeMap::new(),
                            targets: vec![target("default-target")],
                        },
                    ),
                    (
                        "compact".into(),
                        V3RoutePoolManifest {
                            id: "compact".into(),
                            active_keys: None,
                            selection: V3SelectionPolicy::default(),
                            match_rule: Some(V3RoutePoolMatchManifest {
                                precedence: 0,
                                entry_protocol: Some("responses".into()),
                                models: Vec::new(),
                                required_capabilities: Vec::new(),
                                min_input_tokens: None,
                                max_input_tokens: None,
                            }),
                            route_object: Some("compact".into()),
                            features: BTreeMap::new(),
                            targets: vec![target("compact-target")],
                        },
                    ),
                ]),
            },
        )]),
    }
}

#[test]
fn compact_pool_precedes_dotted_direct_model() {
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest(),
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: Some("prov.model-x".into()),
                capabilities: BTreeSet::from(["text".into()]),
                input_tokens: 1,
                current_turn_input_tokens: 1,
                estimated_history_turns: None,
                route_classification: RouteClassification {
                    route_name: "compact".into(),
                    reasoning: "compact:registered-ingress".into(),
                    candidates: vec!["compact".into(), "default".into()],
                    required_capabilities: Vec::new(),
                },
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest(), classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "compact");
}

#[test]
fn compact_endpoint_precedes_thinking_route_policy_pool() {
    let manifest = manifest();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses/compact",
            V3RouterRequestFacts::from_endpoint("/v1/responses/compact"),
        )
        .unwrap();
    let classified =
        V3VirtualRouter::with_route_policy_pool(classified, Some("thinking".to_string()));
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    assert_eq!(
        router.hit_opaque_target_plan_once(plan, 0).unwrap().pool_id,
        "compact"
    );
}

#[test]
fn weighted_preview_with_a_different_member_count_preserves_the_live_turn() {
    let router = V3VirtualRouter::default();
    let plan = |names: &[&str]| {
        let mut manifest = manifest();
        let pool = manifest
            .route_groups
            .get_mut("g")
            .unwrap()
            .pools
            .get_mut("default")
            .unwrap();
        pool.selection.strategy = V3SelectionStrategy::Weighted;
        pool.targets = names.iter().map(|name| target(name)).collect();
        let request = router
            .classify_request(&manifest, "s", "/v1/responses")
            .unwrap();
        router.resolve_route_pool_plan(&manifest, request).unwrap()
    };
    let live = || {
        router
            .hit_opaque_target_plan_once(plan(&["a", "b"]), 0)
            .unwrap()
            .target_id
            .unwrap()
    };
    assert_eq!(live(), "a");
    assert_eq!(
        router
            .hit_opaque_target_plan_once_peek(plan(&["a", "b", "c"]), 0)
            .unwrap()
            .target_id
            .as_deref(),
        Some("a")
    );
    assert_eq!(live(), "b");
}

#[test]
fn classified_pool_plan_respects_current_and_unprojected_history_images() {
    let router = V3VirtualRouter::default();
    let mut manifest = manifest();
    let pools = &mut manifest.route_groups.get_mut("g").unwrap().pools;
    for name in ["thinking", "multimodal"] {
        let mut pool = pools["compact"].clone();
        pool.id = name.into();
        pool.route_object = None;
        pool.targets = vec![target(name)];
        pools.insert(name.into(), pool);
    }
    for (image, history, expected) in [
        (false, false, vec!["thinking", "default"]),
        (false, true, vec!["default"]),
        (true, false, vec!["multimodal", "default"]),
        (true, true, vec!["multimodal", "default"]),
    ] {
        let mut facts = V3RouterRequestFacts::from_endpoint("/v1/responses");
        facts.route_classification.candidates = ["absent", "thinking", "multimodal", "default"]
            .map(String::from)
            .to_vec();
        if image {
            facts.capabilities.insert("vision".into());
        }
        let request = router
            .classify_request_with_facts(&manifest, "s", "/v1/responses", facts)
            .unwrap();
        let plan = router
            .resolve_route_pool_plan_with_history_images(&manifest, request, history)
            .unwrap();
        let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
        assert_eq!(
            hit.target_plan
                .iter()
                .map(|target| target.pool_id.as_str())
                .collect::<Vec<_>>(),
            expected,
            "image={image}, history={history}"
        );
    }
}

#[test]
fn compaction_uses_explicit_compact_pool_and_falls_back_to_default_when_empty() {
    let router = V3VirtualRouter::default();

    let explicit = manifest();
    let classified = router
        .classify_request(&explicit, "s", "/v1/responses/compact")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&explicit, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "compact");
    assert_eq!(hit.target_id.as_deref(), Some("compact-target"));

    let mut empty_compact = manifest();
    empty_compact
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .get_mut("compact")
        .unwrap()
        .targets
        .clear();
    let classified = router
        .classify_request(&empty_compact, "s", "/v1/responses/compact")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&empty_compact, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    assert_eq!(hit.target_id.as_deref(), Some("default-target"));

    let mut absent_compact = manifest();
    let group = absent_compact.route_groups.get_mut("g").unwrap();
    group.compact_route_object = None;
    group.pools.remove("compact");
    let classified = router
        .classify_request(&absent_compact, "s", "/v1/responses/compact")
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&absent_compact, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "default");
    assert_eq!(hit.target_id.as_deref(), Some("default-target"));
}

#[test]
fn simplified_main_and_sub_pools_are_selected_directly_with_legacy_override() {
    let router = V3VirtualRouter::default();
    let mut base = manifest();
    let pools = &mut base.route_groups.get_mut("g").unwrap().pools;
    for (pool_id, precedence) in [("main", 4), ("sub", 31)] {
        pools.insert(
            pool_id.into(),
            V3RoutePoolManifest {
                id: pool_id.into(),
                active_keys: None,
                selection: V3SelectionPolicy::default(),
                match_rule: Some(V3RoutePoolMatchManifest {
                    precedence,
                    entry_protocol: None,
                    models: Vec::new(),
                    required_capabilities: vec![pool_id.into()],
                    min_input_tokens: None,
                    max_input_tokens: None,
                }),
                route_object: None,
                features: BTreeMap::new(),
                targets: vec![target(&format!("{pool_id}-target"))],
            },
        );
    }

    for (candidates, expected_pool, expected_target) in [
        (vec!["thinking", "default"], "main", "main-target"),
        (vec!["coding", "default"], "main", "main-target"),
        (vec!["tools", "default"], "sub", "sub-target"),
        (vec!["search", "default"], "sub", "sub-target"),
        (vec!["web_search", "default"], "sub", "sub-target"),
        (
            vec!["longcontext", "coding", "default"],
            "main",
            "main-target",
        ),
    ] {
        let mut facts = V3RouterRequestFacts::from_endpoint("/v1/responses");
        facts.route_classification.route_name = candidates[0].into();
        facts.route_classification.candidates = candidates.into_iter().map(String::from).collect();
        let classified = router
            .classify_request_with_facts(&base, "s", "/v1/responses", facts)
            .unwrap();
        let plan = router.resolve_route_pool_plan(&base, classified).unwrap();
        let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
        assert_eq!(hit.pool_id, expected_pool);
        assert_eq!(hit.target_id.as_deref(), Some(expected_target));
    }

    let mut with_explicit_thinking = base;
    with_explicit_thinking
        .route_groups
        .get_mut("g")
        .unwrap()
        .pools
        .insert(
            "thinking".into(),
            V3RoutePoolManifest {
                id: "thinking".into(),
                active_keys: None,
                selection: V3SelectionPolicy::default(),
                match_rule: Some(V3RoutePoolMatchManifest {
                    precedence: 2,
                    entry_protocol: None,
                    models: Vec::new(),
                    required_capabilities: vec!["thinking".into()],
                    min_input_tokens: None,
                    max_input_tokens: None,
                }),
                route_object: None,
                features: BTreeMap::new(),
                targets: vec![target("thinking-target")],
            },
        );
    let mut facts = V3RouterRequestFacts::from_endpoint("/v1/responses");
    facts.route_classification.route_name = "thinking".into();
    facts.route_classification.candidates = vec!["thinking".into(), "default".into()];
    let classified = router
        .classify_request_with_facts(&with_explicit_thinking, "s", "/v1/responses", facts)
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&with_explicit_thinking, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    assert_eq!(hit.pool_id, "thinking");
    assert_eq!(hit.target_id.as_deref(), Some("thinking-target"));
}
