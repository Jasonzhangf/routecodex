// feature_id: v3.config_mgmt_core
// Config Core 管理面黑盒测试：route 视图 roundtrip、provider 文件写读、
// 原子替换 + 备份 + revision、校验失败不落盘。
use routecodex_v3_config::{compile_v3_config_05_manifest, V3Config02AuthoringParsed};
use routecodex_v3_config_mgmt::provider::{
    delete_provider_directory, provider_config_file_path, provider_file_source_sha256,
    validate_provider_id, validate_provider_write,
};
use routecodex_v3_config_mgmt::{
    apply_route_group_view_to_authoring, list_provider_ids, new_default_pool_view,
    new_forwarder_with_target, read_provider_file, route_groups_from_authoring, upsert_forwarder,
    write_provider_file, ConfigMgmtStore, RevisionStore, V3ConfigMgmtError,
    V2_PROVIDER_CONFIG_FILE_NAME,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_home() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rcc-config-mgmt-test-{}-{}",
        std::process::id(),
        TEST_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("create temp home");
    dir
}

fn base_authoring() -> V3Config02AuthoringParsed {
    let raw = r#"
version = 3

[providers.p1]
enabled = true
type = "openai_chat"
base_url = "http://127.0.0.1:9999/v1"
default_model = "m1"

[providers.p1.auth]
type = "apikey"
entries = [{ alias = "key1", env = "TEST_KEY_P1" }]

[providers.p1.models."m1"]
supports_streaming = true

[providers.p2]
enabled = true
type = "openai_chat"
base_url = "http://127.0.0.1:9998/v1"
default_model = "m2"

[providers.p2.auth]
type = "apikey"
entries = [{ alias = "key1", env = "TEST_KEY_P2" }]

[providers.p2.models."m2"]
supports_streaming = true

[servers.routecodex_v3_4444]
enabled = true
bind = "127.0.0.1"
port = 4444
routing_group = "routecodex_v3_4444"
endpoints = ["openai_chat", "responses", "anthropic"]

[route_groups.routecodex_v3_4444.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "p1", model = "m1", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "p2", model = "m2", priority = 2 },
]
"#;
    routecodex_v3_config::parse_v3_config_02_authoring(raw).expect("parse authoring")
}

fn write_config(home: &Path, raw: &str) -> PathBuf {
    let path = home.join("config.v3.toml");
    fs::write(&path, raw).expect("write config");
    path
}

#[test]
fn route_view_roundtrip_preserves_pool_semantics() {
    let home = temp_home();
    let path = write_config(&home, &toml::to_string(&base_authoring()).unwrap());
    let store = ConfigMgmtStore::new(&path);
    let authoring = store.read_authoring().expect("read authoring");

    let groups = route_groups_from_authoring(&authoring);
    assert_eq!(groups.len(), 1, "one routing group");
    let group = &groups[0];
    assert_eq!(group.ports.len(), 1);
    let port = &group.ports[0];
    assert_eq!(port.port, 4444);
    assert_eq!(port.pools.len(), 1);
    let pool = &port.pools[0];
    assert_eq!(pool.name, "default");
    assert_eq!(pool.tiers.len(), 2, "two priority tiers");
    assert_eq!(pool.tiers[0].priority, 1);
    assert_eq!(pool.tiers[0].members.len(), 1);
    assert_eq!(pool.tiers[0].members[0].provider.as_deref(), Some("p1"));
    assert_eq!(pool.tiers[1].priority, 2);
    assert_eq!(pool.tiers[1].members[0].provider.as_deref(), Some("p2"));

    let mut mutated = authoring.clone();
    apply_route_group_view_to_authoring(&mut mutated, group);
    let reparsed = parse_authoring(&toml::to_string(&mutated).unwrap());
    let repool = reparsed
        .route_groups
        .get("routecodex_v3_4444")
        .unwrap()
        .pools
        .get("default")
        .unwrap();
    assert_eq!(repool.targets.len(), 2, "targets preserved after roundtrip");
    assert_eq!(repool.targets[0].priority, Some(1));
    assert_eq!(repool.targets[1].priority, Some(2));
    assert_eq!(repool.targets[0].provider.as_deref(), Some("p1"));
    assert_eq!(repool.targets[0].key.as_deref(), Some("key1"));
}

#[test]
fn route_view_roundtrip_preserves_provider_interface() {
    let mut authoring = base_authoring();
    authoring
        .route_groups
        .get_mut("routecodex_v3_4444")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets[0]
        .interface = Some("chat".to_string());

    let groups = route_groups_from_authoring(&authoring);
    assert_eq!(
        groups[0].ports[0].pools[0].tiers[0].members[0]
            .interface
            .as_deref(),
        Some("chat")
    );

    let mut mutated = authoring.clone();
    apply_route_group_view_to_authoring(&mut mutated, &groups[0]);
    assert_eq!(
        mutated
            .route_groups
            .get("routecodex_v3_4444")
            .unwrap()
            .pools
            .get("default")
            .unwrap()
            .targets[0]
            .interface
            .as_deref(),
        Some("chat")
    );
}

fn parse_authoring(raw: &str) -> V3Config02AuthoringParsed {
    routecodex_v3_config::parse_v3_config_02_authoring(raw).expect("parse authoring")
}

#[test]
fn weighted_tier_members_keep_weights() {
    let authoring = parse_authoring(
        r#"
version = 2

[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 8080
routing_group = "g1"
endpoints = ["/v1/chat/completions"]

[route_groups.g1.pools.default]
selection = { strategy = "weighted" }
targets = [
  { kind = "provider_model", provider = "p1", model = "m1", priority = 1, weight = 70 },
  { kind = "provider_model", provider = "p2", model = "m2", priority = 1, weight = 30 },
]
"#,
    );
    let groups = route_groups_from_authoring(&authoring);
    let pool = &groups[0].ports[0].pools[0];
    assert_eq!(
        pool.selection_strategy,
        routecodex_v3_config::V3SelectionStrategy::Weighted
    );
    assert_eq!(pool.tiers.len(), 1, "same priority merges into one tier");
    let members = &pool.tiers[0].members;
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].weight, Some(70));
    assert_eq!(members[1].weight, Some(30));
}

#[test]
fn provider_file_write_then_read_roundtrip() {
    let home = temp_home();
    let config = routecodex_v3_config::parse_v2_provider_config_file(
        r#"version = "2.0.0"
providerId = "test-provider"

[provider]
id = "test-provider"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "model-a"

[provider.auth]
env = "TEST_PROVIDER_KEY"

[provider.models."model-a"]
supportsStreaming = true
"#,
    )
    .expect("test provider config parses");
    let validated = validate_provider_write("test-provider", &config).expect("validate provider");
    let path = write_provider_file(&home, &validated).expect("write provider");
    assert_eq!(
        path.file_name().unwrap().to_str().unwrap(),
        V2_PROVIDER_CONFIG_FILE_NAME
    );

    let ids = list_provider_ids(&home).expect("list provider ids");
    assert_eq!(ids, vec!["test-provider".to_string()]);

    let entry = read_provider_file(&home, "test-provider").expect("read provider");
    assert_eq!(entry.config.provider.id, "test-provider");
    assert_eq!(entry.config.provider.provider_type, "openai_chat");
    assert_eq!(
        entry.config.provider.auth.env.as_deref(),
        Some("TEST_PROVIDER_KEY")
    );
}

#[test]
fn provider_path_api_rejects_unsafe_ids_without_touching_disk() {
    let home = temp_home();
    let config = routecodex_v3_config::parse_v2_provider_config_file(
        r#"version = "2.0.0"
providerId = "safe"

[provider]
id = "safe"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m1"

[provider.auth]
apiKey = "sk-test"

[provider.models."m1"]
supportsStreaming = true
"#,
    )
    .expect("test provider config parses");
    let escaped = home.join("escape");
    fs::create_dir_all(&escaped).expect("create escaped provider dir");
    let escaped_file = escaped.join(V2_PROVIDER_CONFIG_FILE_NAME);
    fs::write(&escaped_file, "sentinel").expect("write sentinel");

    for bad_id in ["../escape", "..", ".", "a/b", "/tmp/abs", "a\\b", ""] {
        assert!(
            validate_provider_id(bad_id).is_err(),
            "unsafe id must be rejected: {bad_id:?}"
        );
        assert!(
            provider_config_file_path(&home, bad_id).is_err(),
            "path must reject unsafe id: {bad_id:?}"
        );
        assert!(
            validate_provider_write(bad_id, &config).is_err(),
            "write capability must reject unsafe id: {bad_id:?}"
        );
        assert!(
            read_provider_file(&home, bad_id).is_err(),
            "read must reject unsafe id: {bad_id:?}"
        );
        assert!(
            provider_file_source_sha256(&home, bad_id).is_err(),
            "hash must reject unsafe id: {bad_id:?}"
        );
        assert!(
            delete_provider_directory(&home, bad_id).is_err(),
            "delete must reject unsafe id: {bad_id:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(&escaped_file).expect("sentinel still exists"),
        "sentinel"
    );
}

#[test]
fn commit_with_backup_creates_backup_and_revision() {
    let home = temp_home();
    let path = write_config(&home, &toml::to_string(&base_authoring()).unwrap());
    let store = ConfigMgmtStore::new(&path);
    let authoring = store.read_authoring().expect("read authoring");

    let mut mutated = authoring.clone();
    {
        let mut groups = route_groups_from_authoring(&mutated);
        let mut extra = new_default_pool_view("extra");
        extra.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchAuthoringConfig {
            precedence: Some(10),
            entry_protocol: Some("responses".into()),
            models: Vec::new(),
            required_capabilities: Vec::new(),
            min_input_tokens: None,
            max_input_tokens: None,
        });
        extra.tiers.push(routecodex_v3_config_mgmt::RouteTierView {
            priority: 1,
            members: vec![routecodex_v3_config_mgmt::RouteMemberView {
                kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
                id: None,
                provider: Some("p1".into()),
                model: Some("m1".into()),
                key: Some("key1".into()),
                interface: None,
                priority: 1,
                weight: None,
            }],
        });
        groups[0].ports[0].pools.push(extra);
        apply_route_group_view_to_authoring(&mut mutated, &groups[0]);
    }

    let outcome = store
        .commit_with_backup(&mutated, "route.pool.add", "test-reason")
        .expect("commit");
    let backup = outcome.backup.expect("backup created");
    assert!(backup.exists(), "backup file exists: {}", backup.display());
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .contains("config.v3.toml.bak-"),
        "backup follows naming convention: {}",
        backup.display()
    );

    let revisions = store.revision_store().list().expect("list revisions");
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].seq, 1);
    assert_eq!(revisions[0].action, "route.pool.add");
    assert_eq!(revisions[0].reason, "test-reason");
    assert_eq!(revisions[0].result, "committed");

    let reread = store.read_authoring().expect("reread after commit");
    assert!(
        reread.route_groups["routecodex_v3_4444"]
            .pools
            .contains_key("extra"),
        "new pool visible after commit"
    );
    compile_v3_config_05_manifest(reread.clone()).expect("committed config compiles");
}

#[test]
fn invalid_commit_fails_without_touching_file() {
    let home = temp_home();
    let path = write_config(&home, &toml::to_string(&base_authoring()).unwrap());
    let store = ConfigMgmtStore::new(&path);
    let before = fs::read_to_string(&path).unwrap();

    let mut broken = store.read_authoring().expect("read authoring");
    broken.servers.insert(
        "broken".into(),
        routecodex_v3_config::V3ServerAuthoringConfig {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 0,
            routing_group: "missing-group".into(),
            endpoints: vec![],
            features: Default::default(),
            execution: None,
            expose_models: vec![],
            direct_model_backup_to_default: true,
            provider_priority_schedule: Default::default(),
            turn_route_split: false,
            sticky_policy: Default::default(),
            sticky_long_context_tokens: routecodex_v3_config::DEFAULT_STICKY_LONG_CONTEXT_TOKENS,
            sticky_slot_wait_ms: routecodex_v3_config::DEFAULT_STICKY_SLOT_WAIT_MS,
        },
    );
    broken
        .route_groups
        .get_mut("routecodex_v3_4444")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets
        .push(routecodex_v3_config::V3RoutePoolTargetAuthoringConfig {
            kind: routecodex_v3_config::V3RouteTargetKind::ProviderModel,
            id: None,
            provider: Some("ghost-provider".into()),
            model: Some("m9".into()),
            key: None,
            interface: None,
            priority: Some(9),
            weight: None,
        });
    let result = store.commit_with_backup(&broken, "route.pool.add", "broken");
    assert!(result.is_err(), "invalid config must fail validation");
    let after = fs::read_to_string(&path).unwrap();
    assert_eq!(before, after, "file untouched on failed validation");
    assert_eq!(
        store.revision_store().list().unwrap().len(),
        0,
        "no revision recorded for failed commit"
    );
}

#[test]
fn user_routing_post_replace_revision_failure_is_typed_and_retains_cause() {
    let home = temp_home();
    let provider_dir = home.join("provider").join("p1");
    fs::create_dir_all(&provider_dir).expect("provider dir");
    fs::write(
        provider_dir.join("config.v2.toml"),
        r#"version = "2.0.0"
providerId = "p1"
[provider]
id = "p1"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m1"
[provider.auth]
type = "apikey"
apiKey = "test"
[provider.models."m1"]
supportsStreaming = true
"#,
    )
    .expect("provider file");
    let path = home.join("config.toml");
    fs::write(
        &path,
        r#"version = 3
[servers.main]
bind = "127.0.0.1"
port = 18080
[servers.main.routes.default]
tiers = [[{ use = "p1/m1" }]]
"#,
    )
    .expect("user config");

    let store = ConfigMgmtStore::new(&path);
    let mut selection = store.read_user_routing().expect("read user routing");
    selection.servers.get_mut("main").expect("server main").port = 18081;
    let before = fs::read_to_string(&path).unwrap();

    // 预置坏 revision JSON：append 在 list() 阶段失败，此时配置替换已经落地。
    let revisions = home.join("state").join("config-revisions.json");
    fs::create_dir_all(revisions.parent().unwrap()).expect("state dir");
    fs::write(&revisions, "NOT_VALID_JSON{{{").expect("corrupt revisions");

    let error = store
        .commit_user_routing_with_backup(&selection, "route.update", "test")
        .expect_err("append failure must not be reported as success");

    let V3ConfigMgmtError::RevisionAfterReplace {
        path: target_path,
        cause,
    } = &error
    else {
        panic!("post-replace revision failure must be typed, got {error:?}");
    };
    assert_eq!(target_path, "config.toml");
    assert!(
        cause.contains("revision store"),
        "original cause retained: {cause}"
    );
    let message = error.to_string();
    assert!(
        message.contains("was replaced but the revision entry failed"),
        "explicit partial-commit diagnostic: {message}"
    );
    assert_ne!(
        fs::read_to_string(&path).unwrap(),
        before,
        "config was replaced before the failure"
    );
    assert!(
        store.revision_store().list().is_err(),
        "revision ledger still unrecorded"
    );
}

#[test]
fn forwarder_build_and_upsert() {
    let mut authoring = base_authoring();
    let forwarder = new_forwarder_with_target("glm-5.2", "p1", "m1", Some("key1"), 1, None);
    upsert_forwarder(&mut authoring, "fwd.test", forwarder.clone());
    assert!(authoring.forwarders.contains_key("fwd.test"));
    let fwd = &authoring.forwarders["fwd.test"];
    assert_eq!(fwd.model, "glm-5.2");
    assert_eq!(fwd.targets.len(), 1);
    assert_eq!(fwd.targets[0].provider.as_deref(), Some("p1"));
    compile_v3_config_05_manifest(authoring.clone()).expect("authoring with forwarder compiles");
}

#[test]
fn revision_store_roundtrip_and_monotonic_seq() {
    let home = temp_home();
    let store = RevisionStore::new(home.join("state").join("config-revisions.json"));
    let first = store
        .append("a1", "config.v3.toml", "r1", None, "hash1", "committed")
        .unwrap();
    let second = store
        .append("a2", "config.v3.toml", "r2", None, "hash2", "committed")
        .unwrap();
    assert_eq!(first.seq, 1);
    assert_eq!(second.seq, 2);
    let listed = store.list().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].seq, 1);
    assert_eq!(listed[1].action, "a2");
    assert_eq!(listed[1].source_sha256, "hash2");
}

#[test]
fn user_route_view_commit_preserves_ordered_tiers_and_minimal_file() {
    let home = temp_home();
    let provider_dir = home.join("provider").join("p1");
    fs::create_dir_all(&provider_dir).expect("provider dir");
    fs::write(
        provider_dir.join("config.v2.toml"),
        r#"version = "2.0.0"
providerId = "p1"
[provider]
id = "p1"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m1"
[provider.auth]
type = "apikey"
apiKey = "test"
[provider.models."m1"]
supportsStreaming = true
"#,
    )
    .expect("provider file");
    let path = home.join("config.toml");
    fs::write(
        &path,
        r#"version = 3
[servers.routecodex_v3_4444]
bind = "127.0.0.1"
port = 4444
[servers.routecodex_v3_4444.routes.default]
tiers = [[{ use = "p1/m1" }]]
[servers.responses_v3_7777]
bind = "127.0.0.1"
port = 7777
[servers.responses_v3_7777.routes.default]
tiers = [[{ use = "p1/m1" }]]
"#,
    )
    .expect("user config");

    let store = ConfigMgmtStore::new(&path);
    let mut selection = store.read_user_routing().expect("read user routing");
    let mut groups = routecodex_v3_config_mgmt::user_route_groups_from_selection(&selection);
    groups[0].pools[0].tiers[0].members[0].weight = Some(7);
    routecodex_v3_config_mgmt::apply_user_route_group_view(&mut selection, &groups[0])
        .expect("apply user route view");
    store
        .commit_user_routing_with_backup(&selection, "route.update", "test")
        .expect("commit user routing");

    let saved = fs::read_to_string(&path).expect("saved user config");
    assert!(saved.contains("weight = 7"));
    assert!(saved.contains("servers"));
    assert!(!saved.contains("priority"));
    assert_eq!(store.read_user_routing().unwrap(), selection);
}

#[test]
fn user_routing_commit_preserves_runtime_fd_limit() {
    let home = temp_home();
    let provider_dir = home.join("provider").join("p1");
    fs::create_dir_all(&provider_dir).expect("provider dir");
    fs::write(
        provider_dir.join("config.v2.toml"),
        r#"version = "2.0.0"
providerId = "p1"
[provider]
id = "p1"
enabled = true
type = "openai_chat"
baseURL = "http://127.0.0.1:9999/v1"
defaultModel = "m1"
[provider.auth]
type = "apikey"
apiKey = "test"
[provider.models."m1"]
supportsStreaming = true
"#,
    )
    .expect("provider file");
    let path = home.join("config.toml");
    fs::write(
        &path,
        r#"version = 3

[runtime]
fd_limit = 8192

[servers.routecodex_v3_4444]
bind = "127.0.0.1"
port = 4444
[servers.routecodex_v3_4444.routes.default]
tiers = [[{ use = "p1/m1" }]]
"#,
    )
    .expect("user config");

    let store = ConfigMgmtStore::new(&path);
    let selection = store.read_user_routing().expect("read user routing");
    assert_eq!(selection.runtime.fd_limit, Some(8192));
    store
        .commit_user_routing_with_backup(&selection, "runtime.recommit", "test")
        .expect("commit user routing");

    let saved = fs::read_to_string(&path).expect("saved user config");
    assert!(saved.contains("fd_limit = 8192"));
    assert_eq!(
        store.read_user_routing().unwrap().runtime.fd_limit,
        Some(8192)
    );
}

#[test]
fn structurally_invalid_revision_ledger_is_rejected_and_left_untouched() {
    // JSON 可解析但结构错误的账本（缺 `revisions` 键 / 该键不是数组）必须显式失败。
    // 若退化成空账本，append 会从 seq 1 覆写该文件，静默丢掉已有账。
    for corrupt in [
        r#"{"schema_version":1}"#,
        r#"{"schema_version":1,"revisions":"not-an-array"}"#,
    ] {
        let home = temp_home();
        let ledger = home.join("state").join("config-revisions.json");
        fs::create_dir_all(ledger.parent().unwrap()).expect("state dir");
        fs::write(&ledger, corrupt).expect("seed corrupt ledger");
        let before = fs::read(&ledger).expect("ledger bytes before");

        let store = RevisionStore::new(ledger.clone());
        let error = store
            .append("a1", "config.v3.toml", "r1", None, "hash1", "committed")
            .expect_err("structurally invalid ledger must not be treated as empty");
        let V3ConfigMgmtError::Revision(message) = &error else {
            panic!("expected Revision error for {corrupt}, got {error:?}");
        };
        assert!(
            message.contains("revisions") && message.contains("array"),
            "diagnostic names the missing array: {message}"
        );

        let after = fs::read(&ledger).expect("ledger bytes after");
        assert_eq!(
            before, after,
            "corrupt ledger bytes must be byte-identical after the rejected append"
        );
        assert!(
            store.list().is_err(),
            "list must also refuse the structurally invalid ledger"
        );
    }
}

#[test]
fn absent_revision_ledger_starts_at_seq_one() {
    let home = temp_home();
    let ledger = home.join("state").join("config-revisions.json");
    assert!(!ledger.exists(), "ledger starts absent");

    let store = RevisionStore::new(ledger.clone());
    let first = store
        .append("a1", "config.v3.toml", "r1", None, "hash1", "committed")
        .expect("first append on absent ledger");
    assert_eq!(first.seq, 1, "absent ledger starts at seq 1");
    assert!(ledger.exists(), "first append creates the ledger");
}
