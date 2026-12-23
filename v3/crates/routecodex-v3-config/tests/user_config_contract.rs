use routecodex_v3_config::{
    parse_v3_config_02_authoring, parse_v3_user_config_02_routing,
    project_v3_user_config_03_authoring, V3UserConfig02RoutingSelectionParsed, V3UserConfigStore,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const INTERNAL_BASE: &str = r#"
version = 3
[providers.cc]
type = "responses"
base_url = "https://cc.invalid/v1"
default_model = "model"
auth = { type = "api_key", entries = [{ alias = "key", env = "CC_KEY" }] }
[providers.cc.models.model]
capabilities = ["text"]
[route_groups.routecodex_v3_4444.pools.default]
targets = [{ kind = "provider_model", provider = "cc", model = "model", priority = 1 }]
[route_groups.routecodex_v3_4444.pools.thinking]
match = { precedence = 10 }
targets = [{ kind = "provider_model", provider = "cc", model = "model", priority = 1 }]
[route_groups.routecodex_v3_4444.pools.coding]
targets = [{ kind = "provider_model", provider = "cc", model = "model", priority = 1 }]
[route_groups.routecodex_v3_4444.pools.longcontext]
targets = [{ kind = "provider_model", provider = "cc", model = "model", priority = 1 }]
"#;

fn user_config(routes: &str) -> String {
    format!("version = 3\n[servers.any-name]\nbind = \"127.0.0.1\"\nport = 12345\n{routes}")
}

fn catalogue() -> BTreeMap<String, BTreeSet<String>> {
    BTreeMap::from([(String::from("cc"), BTreeSet::from([String::from("model")]))])
}

#[test]
fn active_keys_roundtrip_defaults_and_compile_validation() {
    let routes = "[servers.any-name.routes.default]\nselection = { strategy = \"active_queue\" }\nactive_keys = { members = [{ provider = \"cc\", alias = \"key\" }] }\ntiers = [[{ use = \"cc/model\" }]]";
    let parsed = parse_v3_user_config_02_routing(&user_config(routes)).unwrap();
    let policy = parsed.servers["any-name"].routes["default"]
        .active_keys
        .as_ref()
        .unwrap();
    assert_eq!(policy.retries, 3);
    assert_eq!(
        policy.on_failure,
        routecodex_v3_config::V3ActiveKeyFailureAction::Hold
    );
    let serialized = toml::to_string(&parsed).unwrap();
    assert_eq!(
        parse_v3_user_config_02_routing(&serialized).unwrap(),
        parsed
    );
    let path = write_real_config("active-keys", routes);
    let manifest = V3UserConfigStore::new(&path)
        .validate_routing_selection(parsed)
        .unwrap();
    assert_eq!(
        manifest.route_groups["any-name"].pools["default"]
            .active_keys
            .as_ref()
            .unwrap()
            .retries,
        3
    );
    fs::remove_dir_all(path.parent().unwrap()).unwrap();
    for strategy in ["priority", "weighted"] {
        assert!(parse_v3_user_config_02_routing(&user_config(
            &routes.replace("active_queue", strategy)
        ))
        .is_err());
    }
    assert!(parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\nselection = { strategy = \"active_queue\" }\ntiers = [[{ use = \"cc/model\" }]]"
    ))
    .is_err());
    assert!(
        parse_v3_user_config_02_routing(&user_config(&routes.replace(
            "[{ provider = \"cc\", alias = \"key\" }]",
            "[{ provider = \"cc\", alias = \"key\" }, { provider = \"cc\", alias = \"key\" }]"
        )))
        .is_err()
    );
    assert!(
        parse_v3_user_config_02_routing(&user_config(&routes.replace(
            "provider = \"cc\", alias = \"key\"",
            "provider = \"outside\", alias = \"key\""
        )))
        .is_err()
    );
    let empty = routes.replace("[{ provider = \"cc\", alias = \"key\" }]", "[]");
    assert!(parse_v3_user_config_02_routing(&user_config(&empty))
        .unwrap()
        .servers["any-name"]
        .routes["default"]
        .active_keys
        .as_ref()
        .unwrap()
        .members
        .is_empty());
    let mut invalid = project(routes);
    invalid
        .route_groups
        .get_mut("any-name")
        .unwrap()
        .pools
        .retain(|id, _| id == "default");
    invalid
        .route_groups
        .get_mut("any-name")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .active_keys
        .as_mut()
        .unwrap()
        .members[0]
        .alias = "missing".into();
    assert!(routecodex_v3_config::compile_v3_config_05_manifest(invalid)
        .unwrap_err()
        .to_string()
        .contains("unknown auth alias"));
}

#[test]
fn builtin_classification_pools_do_not_restrict_client_protocol() {
    let authoring = routecodex_v3_config::internal::v3_internal_user_config_authoring();
    let group = &authoring.route_groups["routecodex_v3_4444"];
    for pool_id in ["thinking", "coding", "search"] {
        let rule = group.pools[pool_id].match_rule.as_ref().unwrap();
        assert!(
            rule.entry_protocol.is_none(),
            "{pool_id} must accept every client protocol"
        );
    }
}

fn project(routes: &str) -> routecodex_v3_config::V3Config02AuthoringParsed {
    project_v3_user_config_03_authoring(
        parse_v3_user_config_02_routing(&user_config(routes)).unwrap(),
        parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
        &catalogue(),
    )
    .unwrap()
}

fn write_real_config(label: &str, routes: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-user-config-{label}-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let _ = fs::remove_dir_all(&root);
    let token_path = root.join("secrets").join("cc.token");
    fs::create_dir_all(token_path.parent().unwrap()).unwrap();
    fs::write(&token_path, "test-secret-not-for-projection\n").unwrap();
    write_provider(&root, &token_path);
    let config_path = root.join("config.toml");
    fs::write(&config_path, user_config(routes)).unwrap();
    config_path
}

fn write_provider(root: &Path, token_path: &Path) {
    let provider_path = root.join("provider").join("cc").join("config.v2.toml");
    fs::create_dir_all(provider_path.parent().unwrap()).unwrap();
    fs::write(
        provider_path,
        format!(
            r#"version = "2.0.0"
providerId = "cc"

[provider]
id = "cc"
enabled = true
type = "responses"
baseURL = "https://cc.invalid/v1"
defaultModel = "model"
compatibilityProfile = "chat:test"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key", tokenFile = "{}" }}]

[provider.models."model"]
wireName = "model"
capabilities = ["text"]
supportsStreaming = true
"#,
            token_path.display()
        ),
    )
    .unwrap();
}

#[test]
fn runtime_fd_limit_projects_from_user_config_to_authoring() {
    let raw = format!(
        "{}\n[runtime]\nfd_limit = 65535\n",
        user_config("[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]")
    );
    let parsed = parse_v3_user_config_02_routing(&raw).unwrap();
    assert_eq!(parsed.runtime.fd_limit, Some(65535));
    let projected = project_v3_user_config_03_authoring(
        parsed,
        parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
        &catalogue(),
    )
    .unwrap();
    assert_eq!(projected.runtime.fd_limit, Some(65535));
}

#[test]
fn omitted_runtime_fd_limit_stays_absent() {
    let projected =
        project("[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]");
    assert_eq!(projected.runtime.fd_limit, None);
}

#[test]
fn server_local_standard_routes_parse_without_group_or_port_contract() {
    let parsed = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    ))
    .unwrap();
    assert_eq!(parsed.servers["any-name"].port, 12345);
    assert!(parsed.servers["any-name"].routes.contains_key("default"));
}

#[test]
fn arbitrary_server_and_port_project_to_isolated_runtime_groups() {
    let projected =
        project("[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]");
    assert_eq!(projected.servers["any-name"].port, 12345);
    assert_eq!(projected.servers["any-name"].routing_group, "any-name");
    assert!(projected.route_groups.contains_key("any-name"));
}

#[test]
fn omitted_standard_pools_do_not_inherit_default_targets() {
    let projected =
        project("[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]");
    let pools = &projected.route_groups["any-name"].pools;
    assert!(!pools["default"].targets.is_empty());
    for pool_id in ["thinking", "coding", "longcontext"] {
        assert!(
            pools[pool_id].targets.is_empty(),
            "{pool_id} must not inherit default targets"
        );
    }
}

#[test]
fn explicitly_empty_non_default_pool_projects_without_targets() {
    let projected = project(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]\n[servers.any-name.routes.longcontext]\ntiers = []",
    );
    assert!(projected.route_groups["any-name"].pools["longcontext"]
        .targets
        .is_empty());
}

#[test]
fn omitted_and_empty_non_default_pools_compile_in_real_internal_template() {
    for (label, extra_routes) in [
        ("omitted-pools", ""),
        (
            "explicit-empty-tools",
            "\n[servers.any-name.routes.tools]\ntiers = []",
        ),
    ] {
        let routes = format!(
            "[servers.any-name.routes.default]\ntiers = [[{{ use = \"cc/model\" }}]]{extra_routes}"
        );
        let config_path = write_real_config(label, &routes);
        let manifest = V3UserConfigStore::new(&config_path)
            .load_manifest()
            .expect("default-only user config must compile");
        let pools = &manifest.route_groups["any-name"].pools;
        assert!(!pools["default"].targets.is_empty());
        for pool_id in [
            "compact",
            "thinking",
            "coding",
            "longcontext",
            "multimodal",
            "web_search",
            "search",
            "tools",
        ] {
            assert!(
                pools[pool_id].targets.is_empty(),
                "{label}: {pool_id} must stay empty in the published manifest"
            );
        }
        fs::remove_dir_all(config_path.parent().unwrap()).unwrap();
    }
}

#[test]
fn rejects_custom_pool_and_legacy_group_fields() {
    for raw in [
        user_config("[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]\n[servers.any-name.routes.custom]\ntiers = [[{ use = \"cc/model\" }]]"),
        String::from("version = 3\n[route_groups.custom.default]\ntiers = [[{ use = \"cc/model\" }]]"),
        user_config("routing_group = \"custom\"\n[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]"),
    ] {
        assert!(parse_v3_user_config_02_routing(&raw).is_err(), "accepted: {raw}");
    }
}

#[test]
fn rejects_missing_or_empty_default() {
    for routes in [
        "[servers.any-name.routes.thinking]\ntiers = [[{ use = \"cc/model\" }]]",
        "[servers.any-name.routes.default]\ntiers = []",
        "[servers.any-name.routes.default]\ntiers = [[]]",
    ] {
        assert!(parse_v3_user_config_02_routing(&user_config(routes)).is_err());
    }
}

#[test]
fn rejects_empty_inner_tier_and_duplicate_member() {
    for routes in [
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]\n[servers.any-name.routes.thinking]\ntiers = [[]]",
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }], [{ use = \"cc/model\" }]]",
    ] {
        assert!(parse_v3_user_config_02_routing(&user_config(routes)).is_err());
    }
}

#[test]
fn non_empty_non_default_pool_still_validates_references() {
    let parsed = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]\n[servers.any-name.routes.thinking]\ntiers = [[{ use = \"cc/missing\" }]]",
    ))
    .unwrap();
    assert!(project_v3_user_config_03_authoring(
        parsed,
        parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
        &catalogue(),
    )
    .is_err());
}

#[test]
fn programmatic_selection_is_revalidated() {
    let mut parsed = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\", weight = 1 }]]",
    ))
    .unwrap();
    parsed
        .servers
        .get_mut("any-name")
        .unwrap()
        .routes
        .get_mut("default")
        .unwrap()
        .tiers[0][0]
        .weight = Some(0);
    assert!(project_v3_user_config_03_authoring(
        parsed,
        parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
        &catalogue(),
    )
    .is_err());
}

#[test]
fn parsed_roundtrip_keeps_server_local_routes() {
    let parsed = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    ))
    .unwrap();
    let generated = toml::to_string(&parsed).unwrap();
    let reparsed: V3UserConfig02RoutingSelectionParsed =
        parse_v3_user_config_02_routing(&generated).unwrap();
    assert_eq!(parsed, reparsed);
}

#[test]
fn provider_priority_schedule_defaults_to_beijing_and_projects() {
    let projected = project(
        "[servers.any-name.provider_priority_schedule]\npeak_periods = [{ start = \"09:00\", end = \"18:00\" }]\n[[servers.any-name.provider_priority_schedule.providers]]\nprovider = \"cc\"\npeak_tier = 1\noff_peak_tier = 1\n[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    );
    let schedule = &projected.servers["any-name"].provider_priority_schedule;
    assert_eq!(schedule.timezone, "Asia/Shanghai");
    assert_eq!(schedule.providers[0].provider, "cc");
    assert_eq!(schedule.providers[0].peak_tier, 1);
}

#[test]
fn sticky_selection_roundtrips_and_projects_to_pool() {
    let parsed = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\nselection = { strategy = \"sticky\" }\ntiers = [[{ use = \"cc/model\" }]]",
    ))
    .unwrap();
    assert_eq!(
        parsed.servers["any-name"].routes["default"]
            .selection
            .strategy,
        routecodex_v3_config::V3SelectionStrategy::Sticky
    );
    // Default (priority) selection is omitted when serialized, so existing
    // configs round-trip unchanged.
    let default_pool = parse_v3_user_config_02_routing(&user_config(
        "[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    ))
    .unwrap();
    let serialized = toml::to_string(&default_pool).unwrap();
    assert!(
        !serialized.contains("selection"),
        "unexpected: {serialized}"
    );
    // The sticky pool projects into the manifest as a sticky pool selection.
    let projected =
        project("[servers.any-name.routes.default]\nselection = { strategy = \"sticky\" }\ntiers = [[{ use = \"cc/model\" }]]");
    assert_eq!(
        projected.route_groups["any-name"].pools["default"]
            .selection
            .strategy,
        routecodex_v3_config::V3SelectionStrategy::Sticky
    );
}

#[test]
fn provider_priority_schedule_rejects_invalid_timezone_and_pool_tier() {
    let invalid_timezone = user_config(
        "[servers.any-name.provider_priority_schedule]\ntimezone = \"Mars/Olympus\"\npeak_periods = [{ start = \"09:00\", end = \"18:00\" }]\n[[servers.any-name.provider_priority_schedule.providers]]\nprovider = \"cc\"\npeak_tier = 1\noff_peak_tier = 1\n[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    );
    assert!(parse_v3_user_config_02_routing(&invalid_timezone)
        .and_then(|parsed| {
            project_v3_user_config_03_authoring(
                parsed,
                parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
                &catalogue(),
            )
        })
        .is_err());

    let tier_out_of_range = user_config(
        "[servers.any-name.provider_priority_schedule]\npeak_periods = [{ start = \"09:00\", end = \"18:00\" }]\n[[servers.any-name.provider_priority_schedule.providers]]\nprovider = \"cc\"\npeak_tier = 2\noff_peak_tier = 1\n[servers.any-name.routes.default]\ntiers = [[{ use = \"cc/model\" }]]",
    );
    assert!(parse_v3_user_config_02_routing(&tier_out_of_range)
        .and_then(|parsed| {
            project_v3_user_config_03_authoring(
                parsed,
                parse_v3_config_02_authoring(INTERNAL_BASE).unwrap(),
                &catalogue(),
            )
        })
        .is_err());
}

fn write_multi_model_config(label: &str, routes: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-user-config-{label}-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let _ = fs::remove_dir_all(&root);
    let token_path = root.join("secrets").join("cc.token");
    fs::create_dir_all(token_path.parent().unwrap()).unwrap();
    fs::write(&token_path, "test-secret-not-for-projection\n").unwrap();
    let provider_path = root.join("provider").join("cc").join("config.v2.toml");
    fs::create_dir_all(provider_path.parent().unwrap()).unwrap();
    fs::write(
        provider_path,
        format!(
            r#"version = "2.0.0"
providerId = "cc"

[provider]
id = "cc"
enabled = true
type = "responses"
baseURL = "https://cc.invalid/v1"
defaultModel = "m-main"
compatibilityProfile = "chat:test"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key", tokenFile = "{}" }}]

[provider.models."m-main"]
wireName = "m-main"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-main-2"]
wireName = "m-main-2"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-sub"]
wireName = "m-sub"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-shared"]
wireName = "m-shared"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-compact"]
wireName = "m-compact"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-think"]
wireName = "m-think"
capabilities = ["text"]
supportsStreaming = true

[provider.models."m-default"]
wireName = "m-default"
capabilities = ["text"]
supportsStreaming = true
"#,
            token_path.display()
        ),
    )
    .unwrap();
    let config_path = root.join("config.toml");
    fs::write(&config_path, user_config(routes)).unwrap();
    config_path
}

#[test]
fn main_and_sub_synthesize_default_with_main_precedence_and_dedup() {
    let routes = r#"
[servers.any-name.routes.main]
selection = { strategy = "weighted" }
tiers = [
  [
    { use = "cc/m-main", weight = 100 },
    { use = "cc/m-shared", weight = 100 },
  ],
  [
    { use = "cc/m-main-2", interface = "default", weight = 100 },
  ],
]

[servers.any-name.routes.sub]
tiers = [
  [
    { use = "cc/m-shared", weight = 50 },
    { use = "cc/m-main-2", weight = 50 },
  ],
  [
    { use = "cc/m-sub", weight = 100 },
  ],
]
"#;
    let config_path = write_multi_model_config("main-sub-dedup", routes);
    let manifest = V3UserConfigStore::new(&config_path)
        .load_manifest()
        .expect("main+sub config must compile without explicit default");
    let pools = &manifest.route_groups["any-name"].pools;

    assert_eq!(
        pools["main"].selection.strategy,
        routecodex_v3_config::V3SelectionStrategy::Weighted
    );
    let main_models: Vec<&str> = pools["main"]
        .targets
        .iter()
        .map(|t| t.model.as_deref().unwrap())
        .collect();
    assert_eq!(main_models, vec!["m-main", "m-shared", "m-main-2"]);

    let sub_models: Vec<&str> = pools["sub"]
        .targets
        .iter()
        .map(|t| t.model.as_deref().unwrap())
        .collect();
    assert_eq!(sub_models, vec!["m-shared", "m-main-2", "m-sub"]);

    for pool_id in [
        "thinking",
        "coding",
        "tools",
        "search",
        "web_search",
        "compact",
        "multimodal",
        "longcontext",
    ] {
        assert!(
            pools[pool_id].targets.is_empty(),
            "{pool_id} must stay empty when omitted"
        );
    }

    let default_pool = &pools["default"];
    assert_eq!(
        default_pool.selection.strategy,
        routecodex_v3_config::V3SelectionStrategy::Weighted
    );
    let default_summary: Vec<(&str, Option<&str>, i32, Option<u32>)> = default_pool
        .targets
        .iter()
        .map(|t| {
            (
                t.model.as_deref().unwrap(),
                t.interface.as_deref(),
                t.priority.unwrap(),
                t.weight,
            )
        })
        .collect();
    // Both overlapping entries in sub tier 1 (exact m-shared and wildcard m-main-2)
    // are dropped, and the empty sub tier 1 is removed, leaving 3 tiers:
    // main tier 1 (prio 3) -> main tier 2 (prio 2) -> sub tier 2 (prio 1).
    assert_eq!(
        default_summary,
        vec![
            ("m-main", None, 3, Some(100)),
            ("m-shared", None, 3, Some(100)),
            ("m-main-2", Some("default"), 2, Some(100)),
            ("m-sub", None, 1, Some(100)),
        ]
    );
    fs::remove_dir_all(config_path.parent().unwrap()).unwrap();
}

#[test]
fn main_only_and_sub_only_configs_synthesize_default_and_validate_boundaries() {
    let main_only = write_multi_model_config(
        "main-only",
        "[servers.any-name.routes.main]\ntiers = [[{ use = \"cc/m-main\" }]]",
    );
    let manifest = V3UserConfigStore::new(&main_only).load_manifest().unwrap();
    let pools = &manifest.route_groups["any-name"].pools;
    assert_eq!(pools["default"].targets[0].model.as_deref(), Some("m-main"));
    assert_eq!(pools["main"].targets[0].model.as_deref(), Some("m-main"));
    assert!(pools["sub"].targets.is_empty());
    assert!(pools["thinking"].targets.is_empty());
    assert!(pools["coding"].targets.is_empty());
    assert!(pools["tools"].targets.is_empty());
    assert!(pools["compact"].targets.is_empty());
    fs::remove_dir_all(main_only.parent().unwrap()).unwrap();

    let sub_only = write_multi_model_config(
        "sub-only",
        "[servers.any-name.routes.sub]\ntiers = [[{ use = \"cc/m-sub\" }]]",
    );
    let manifest = V3UserConfigStore::new(&sub_only).load_manifest().unwrap();
    let pools = &manifest.route_groups["any-name"].pools;
    assert_eq!(pools["default"].targets[0].model.as_deref(), Some("m-sub"));
    assert_eq!(pools["sub"].targets[0].model.as_deref(), Some("m-sub"));
    assert!(pools["main"].targets.is_empty());
    assert!(pools["tools"].targets.is_empty());
    assert!(pools["search"].targets.is_empty());
    assert!(pools["web_search"].targets.is_empty());
    assert!(pools["thinking"].targets.is_empty());
    fs::remove_dir_all(sub_only.parent().unwrap()).unwrap();

    for invalid_routes in [
        "",
        "[servers.any-name.routes.main]\ntiers = []\n[servers.any-name.routes.sub]\ntiers = []",
        "[servers.any-name.routes.main]\ntiers = []",
        "[servers.any-name.routes.sub]\ntiers = []",
        "[servers.any-name.routes.main]\nselection = { strategy = \"active_queue\" }\nactive_keys = { members = [{ provider = \"cc\", alias = \"key\" }] }\ntiers = [[{ use = \"cc/m-main\" }]]\n[servers.any-name.routes.sub]\ntiers = [[{ use = \"cc/m-sub\" }]]",
    ] {
        assert!(
            parse_v3_user_config_02_routing(&user_config(invalid_routes)).is_err(),
            "expected rejection for routes:\n{invalid_routes}"
        );
    }
}

#[test]
fn explicit_pools_override_main_sub_projection_for_backward_compatibility() {
    let routes = r#"
[servers.any-name.routes.default]
tiers = [[{ use = "cc/m-default" }]]

[servers.any-name.routes.compact]
tiers = [[{ use = "cc/m-compact" }]]

[servers.any-name.routes.thinking]
tiers = [[{ use = "cc/m-think" }]]

[servers.any-name.routes.main]
tiers = [[{ use = "cc/m-main" }]]

[servers.any-name.routes.sub]
tiers = [[{ use = "cc/m-sub" }]]
"#;
    let config_path = write_multi_model_config("explicit-override", routes);
    let manifest = V3UserConfigStore::new(&config_path)
        .load_manifest()
        .unwrap();
    let pools = &manifest.route_groups["any-name"].pools;
    assert_eq!(
        pools["default"].targets[0].model.as_deref(),
        Some("m-default")
    );
    assert_eq!(
        pools["compact"].targets[0].model.as_deref(),
        Some("m-compact")
    );
    assert_eq!(
        pools["thinking"].targets[0].model.as_deref(),
        Some("m-think")
    );
    assert_eq!(pools["main"].targets[0].model.as_deref(), Some("m-main"));
    assert_eq!(pools["sub"].targets[0].model.as_deref(), Some("m-sub"));
    assert!(pools["coding"].targets.is_empty());
    assert!(pools["tools"].targets.is_empty());
    assert!(pools["search"].targets.is_empty());
    assert!(pools["web_search"].targets.is_empty());
    fs::remove_dir_all(config_path.parent().unwrap()).unwrap();
}

#[test]
fn openai_images_endpoint_and_image_route_pool_compile_cleanly() {
    let dir = std::env::temp_dir().join(format!(
        "routecodex-v3-openai-images-cfg-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let provider_dir = dir.join("provider").join("local-image");
    fs::create_dir_all(&provider_dir).unwrap();
    fs::write(
        provider_dir.join("config.v2.toml"),
        r#"
version = "2.0.0"
providerId = "local-image"

[provider]
id = "local-image"
enabled = true
type = "openai_images"
baseURL = "http://127.0.0.1:8101/v1"
local = true
defaultModel = "ideogram-4.6-dev-mlx-8bit"
timeout = 900000

[provider.auth]
apiKey = "test-image-key"

[provider.concurrency]
maxInFlight = 1
acquireTimeoutMs = 600000
staleLeaseMs = 900000
waitUntilSlot = true
backoffLadderMs = [15000, 35000, 69000]

[provider.models."ideogram-4.6-dev-mlx-8bit"]
aliases = ["ideogram-4.6", "ideogram"]
capabilities = ["image_generation", "image_edit"]
supportsStreaming = false
"#,
    )
    .unwrap();
    let llm_dir = dir.join("provider").join("cc");
    fs::create_dir_all(&llm_dir).unwrap();
    fs::write(
        llm_dir.join("config.v2.toml"),
        r#"
version = "2.0.0"
providerId = "cc"

[provider]
id = "cc"
enabled = true
type = "responses"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m-main"

[provider.auth]
apiKey = "test-llm-key"

[provider.models.m-main]
capabilities = ["text"]
"#,
    )
    .unwrap();
    let config_path = dir.join("config.toml");
    fs::write(
        &config_path,
        r#"
version = 3

[servers.default_llm]
enabled = true
bind = "127.0.0.1"
port = 18090

[servers.default_llm.routes.main]
tiers = [[{ use = "cc/m-main" }]]

[servers.shared_port]
enabled = true
bind = "127.0.0.1"
port = 18091
endpoints = ["responses", "anthropic", "gemini", "openai_chat", "openai_images"]

[servers.shared_port.routes.main]
tiers = [[{ use = "cc/m-main" }]]

[servers.shared_port.routes.image]
tiers = [[{ use = "local-image/ideogram-4.6-dev-mlx-8bit" }]]

[servers.image_only]
enabled = true
bind = "127.0.0.1"
port = 18092
endpoints = ["openai_images"]

[servers.image_only.routes.image]
tiers = [[{ use = "local-image/ideogram-4.6-dev-mlx-8bit" }]]
"#,
    )
    .unwrap();
    let manifest = V3UserConfigStore::new(&config_path)
        .load_manifest()
        .unwrap();
    // Default endpoints omit openai_images so existing servers stay isolated.
    assert!(!manifest.servers["default_llm"]
        .endpoints
        .iter()
        .any(|ep| ep == "openai_images"));
    assert!(manifest.servers["shared_port"]
        .endpoints
        .iter()
        .any(|ep| ep == "openai_images"));
    assert_eq!(
        manifest.servers["image_only"].endpoints,
        vec!["openai_images".to_string()]
    );
    let shared_image = &manifest.route_groups["shared_port"].pools["image"];
    assert_eq!(shared_image.targets.len(), 1);
    assert_eq!(
        shared_image
            .match_rule
            .as_ref()
            .unwrap()
            .entry_protocol
            .as_deref(),
        Some("openai_images")
    );
    // Shared port's default pool remains text-only.
    let shared_default = &manifest.route_groups["shared_port"].pools["default"];
    assert_eq!(shared_default.targets[0].provider.as_deref(), Some("cc"));
    let _ = fs::remove_dir_all(&dir);
}
