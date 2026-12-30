// feature_id: v3.provider_directory_config_compat
use routecodex_v3_config::V3ConfigStore;
use std::fs;
use std::path::{Path, PathBuf};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-directory-{label}-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

fn write_token(root: &Path, provider_id: &str) -> PathBuf {
    let path = root.join("secrets").join(format!("{provider_id}.token"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "test-secret-not-for-projection\n").unwrap();
    path
}

fn write_provider(
    root: &Path,
    provider_id: &str,
    provider_type: &str,
    model: &str,
    token_file: &Path,
    extra: &str,
) -> PathBuf {
    let path = root
        .join("provider")
        .join(provider_id)
        .join("config.v2.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            r#"version = "2.0.0"
providerId = "{provider_id}"

[provider]
id = "{provider_id}"
enabled = true
type = "{provider_type}"
baseURL = "https://{provider_id}.invalid/v1"
defaultModel = "{model}"
compatibilityProfile = "chat:test"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key1", tokenFile = "{}" }}]

[provider.concurrency]
maxInFlight = 3
acquireTimeoutMs = 60000
staleLeaseMs = 300000

[provider.models."{model}"]
wireName = "{model}"
aliases = ["{model}-alias"]
capabilities = ["text", "thinking", "tools"]
supportsStreaming = true
supportsThinking = true
thinking = "medium"
maxTokens = 64000
maxContextTokens = 200000

[provider.v3]
health = {{ enabled = true }}
provider_request_cleanup = {{ historical_fields = ["reasoning.encrypted_content"] }}
features = {{ directory_owned = true }}
{extra}
"#,
            token_file.display()
        ),
    )
    .unwrap();
    path
}

fn directory_root_config(primary_provider: &str, model: &str) -> String {
    format!(
        r#"version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4555
routing_group = "primary"
endpoints = ["responses"]

[forwarders."fwd.model"]
model = "client-model"
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "{primary_provider}", model = "{model}", key = "key1", priority = 1 }}]

[route_groups.primary.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "fwd.model", priority = 1 }}]
"#
    )
}

#[test]
fn native_v3_root_loads_referenced_provider_files() {
    let root = temp_root("loads");
    let token = write_token(&root, "external");
    write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot_with_source_identity()
        .unwrap();
    let provider = &snapshot.manifest.providers["external"];
    assert_eq!(snapshot.manifest.providers.len(), 1);
    assert_eq!(provider.models["gpt-test"].wire_name, "gpt-test");
    assert_eq!(provider.models["gpt-test"].aliases, ["gpt-test-alias"]);
    assert_eq!(provider.compatibility_profile.as_deref(), Some("chat:test"));
    assert!(provider.health.as_ref().unwrap().enabled);
    assert_eq!(
        provider.provider_request_cleanup.historical_fields,
        ["reasoning.encrypted_content"]
    );
    assert_eq!(provider.features.get("directory_owned"), Some(&true));
    let debug = format!("{snapshot:?}");
    assert!(!debug.contains("test-secret-not-for-projection"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_account_rotation_preserves_order_and_can_omit_the_period() {
    let root = temp_root("rotation");
    let token = write_token(&root, "external");
    let path = write_provider(
        &root,
        "external",
        "responses",
        "gpt-test",
        &token,
        r#"account_rotation = { members = ["key2", "key1"] }"#,
    );
    let mut provider: toml::Value = fs::read_to_string(&path).unwrap().parse().unwrap();
    let entries = provider["provider"]["auth"]["entries"]
        .as_array_mut()
        .unwrap();
    let mut second = entries[0].clone();
    second["alias"] = toml::Value::String("key2".into());
    entries.push(second);
    fs::write(path, toml::to_string(&provider).unwrap()).unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();
    let manifest = V3ConfigStore::new(&config_path).load_snapshot().unwrap();
    let rotation = manifest.providers["external"]
        .account_rotation
        .as_ref()
        .unwrap();
    assert_eq!(rotation.members, ["key2", "key1"]);
    assert_eq!(rotation.period_ms, None);
    assert_eq!(rotation.active_size, None);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_account_rotation_accepts_positive_active_size_and_rejects_zero() {
    let root = temp_root("rotation-active-size");
    let token = write_token(&root, "external");
    write_provider(
        &root,
        "external",
        "responses",
        "gpt-test",
        &token,
        r#"account_rotation = { members = ["key1"], active_size = 5 }"#,
    );
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();
    let manifest = V3ConfigStore::new(&config_path).load_snapshot().unwrap();
    let rotation = manifest.providers["external"]
        .account_rotation
        .as_ref()
        .unwrap();
    assert_eq!(rotation.active_size, Some(5));
    write_provider(
        &root,
        "external",
        "responses",
        "gpt-test",
        &token,
        r#"account_rotation = { members = ["key1"], active_size = 0 }"#,
    );
    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .unwrap_err()
        .to_string();
    assert!(error.contains("account_rotation"), "{error}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_account_rotation_rejects_invalid_members_period_and_conflicting_pool_policy() {
    let root = temp_root("rotation-invalid");
    let token = write_token(&root, "external");
    let config_path = root.join("config.v3.toml");
    let default_config = directory_root_config("external", "gpt-test");
    fs::write(&config_path, &default_config).unwrap();
    for declaration in [
        "account_rotation = { members = [] }",
        r#"account_rotation = { members = ["key1", "key1"] }"#,
        r#"account_rotation = { members = ["unknown"] }"#,
        r#"account_rotation = { members = ["key1"], period_ms = 0 }"#,
    ] {
        write_provider(
            &root,
            "external",
            "responses",
            "gpt-test",
            &token,
            declaration,
        );
        let error = V3ConfigStore::new(&config_path)
            .load_snapshot()
            .unwrap_err()
            .to_string();
        assert!(error.contains("account_rotation"), "{declaration}: {error}");
    }
    write_provider(
        &root,
        "external",
        "responses",
        "gpt-test",
        &token,
        r#"account_rotation = { members = ["key1"] }"#,
    );
    let conflict_config = default_config.replace(
        "[route_groups.primary.pools.default]\nselection = { strategy = \"priority\" }",
        r#"[route_groups.primary.pools.default]
selection = { strategy = "active_queue" }
active_keys = { members = [{ provider = "external", alias = "key1" }] }"#,
    );
    fs::write(&config_path, conflict_config).unwrap();
    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("active_keys cannot select provider"),
        "{error}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_model_failover_keeps_standby_models_and_validates_entries() {
    let root = temp_root("model-failover");
    let token = write_token(&root, "external");
    let path = write_provider(
        &root,
        "external",
        "responses",
        "gpt-6.3-astra",
        &token,
        r#"model_failover = { models = ["gpt-6.3-astra", "gpt-6.1-sol"] }"#,
    );
    let mut provider: toml::Value = fs::read_to_string(&path).unwrap().parse().unwrap();
    let models = provider["provider"]["models"].as_table_mut().unwrap();
    let mut standby = models["gpt-6.3-astra"].clone();
    standby["wireName"] = toml::Value::String("gpt-6.1-sol".into());
    standby["aliases"] = toml::Value::Array(vec![toml::Value::String("gpt-6.1-sol-alias".into())]);
    models.insert("gpt-6.1-sol".into(), standby);
    fs::write(&path, toml::to_string(&provider).unwrap()).unwrap();

    let config_path = root.join("config.v3.toml");
    // Only gpt-6.3-astra is referenced by the route; standby gpt-6.1-sol must stay compiled.
    fs::write(
        &config_path,
        directory_root_config("external", "gpt-6.3-astra"),
    )
    .unwrap();
    let manifest = V3ConfigStore::new(&config_path).load_snapshot().unwrap();
    let compiled = &manifest.providers["external"];
    assert_eq!(
        compiled
            .model_failover
            .as_ref()
            .expect("model_failover present")
            .models,
        ["gpt-6.3-astra", "gpt-6.1-sol"]
    );
    assert!(compiled.models.contains_key("gpt-6.3-astra"));
    assert!(compiled.models.contains_key("gpt-6.1-sol"));

    // Invalid declarations must fail validation.
    for bad in [
        "model_failover = { models = [] }",
        r#"model_failover = { models = ["gpt-6.3-astra"] }"#,
        r#"model_failover = { models = ["gpt-6.3-astra", "gpt-6.3-astra"] }"#,
        r#"model_failover = { models = ["gpt-6.3-astra", ""] }"#,
        r#"model_failover = { models = ["gpt-6.3-astra", "missing-model"] }"#,
    ] {
        let mut p: toml::Value = fs::read_to_string(&path).unwrap().parse().unwrap();
        let bad_val: toml::Value = bad.parse().unwrap();
        p["provider"]["v3"]["model_failover"] = bad_val["model_failover"].clone();
        fs::write(&path, toml::to_string(&p).unwrap()).unwrap();
        let error = V3ConfigStore::new(&config_path)
            .load_snapshot()
            .unwrap_err()
            .to_string();
        assert!(error.contains("model_failover"), "{bad}: {error}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provider_directory_responses_omitted_block_preserves_absence() {
    // A Responses provider that omits the whole Responses subconfiguration must
    // take the same-protocol Direct default instead of the force-Relay "chat"
    // policy. Explicit declarations stay untouched (see the neighbors below).
    let root = temp_root("responses-omitted-block");
    let token = write_token(&root, "external");
    write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let manifest = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .expect("omitted Responses block must compile");
    assert!(
        manifest.providers["external"].interfaces["default"]
            .responses
            .is_none(),
        "an omitted Responses block must not invent a process policy"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provider_directory_responses_explicit_process_is_preserved() {
    let root = temp_root("responses-explicit-process");
    let token = write_token(&root, "external");
    write_provider(
        &root,
        "external",
        "responses",
        "gpt-test",
        &token,
        "\n[provider.responses]\nprocess = \"chat\"\nstreaming = \"always\"\n",
    );
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let manifest = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .expect("explicit Responses block must compile");
    let responses = manifest.providers["external"].interfaces["default"]
        .responses
        .as_ref()
        .expect("responses provider must materialize a Responses policy");
    assert_eq!(
        responses.process, "chat",
        "an explicit process declaration must be preserved"
    );

    fs::remove_dir_all(root).unwrap();
}

fn write_multi_interface_provider(root: &Path, provider_id: &str, token_file: &Path) -> PathBuf {
    let path = root
        .join("provider")
        .join(provider_id)
        .join("config.v2.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            r#"version = "2.0.0"
providerId = "{provider_id}"

[provider]
id = "{provider_id}"
enabled = true
defaultModel = "gpt-test"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key1", tokenFile = "{}" }}]

[provider.models."gpt-test"]
wireName = "gpt-test"
capabilities = ["text"]
supportsStreaming = true

[provider.interfaces.responses]
enabled = true
type = "responses"
baseURL = "https://{provider_id}.invalid/v1"
responses = {{ process = "chat", streaming = "always", transport = "http" }}

[provider.interfaces.chat]
enabled = true
type = "openai_chat"
baseURL = "https://{provider_id}.invalid/chat/v1"
compatibilityProfile = "chat:test"
"#,
            token_file.display()
        ),
    )
    .unwrap();
    path
}

#[test]
fn provider_directory_compiles_multi_interface_provider_files() {
    let root = temp_root("multi-interface");
    let token = write_token(&root, "multi");
    write_multi_interface_provider(&root, "multi", &token);
    let config_path = root.join("config.v3.toml");
    fs::write(
        &config_path,
        r#"version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4555
routing_group = "primary"
endpoints = ["responses"]

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "gpt-test", key = "key1", interface = "chat", priority = 1 }]
"#,
    )
    .unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .expect("multi-interface provider file must compile");
    let provider = &snapshot.providers["multi"];
    assert_eq!(provider.interfaces.len(), 2);
    assert_eq!(provider.interfaces["chat"].provider_type, "openai_chat");
    assert_eq!(
        provider.interfaces["chat"].base_url,
        "https://multi.invalid/chat/v1"
    );
    assert_eq!(
        provider.interfaces["chat"].compatibility_profile.as_deref(),
        Some("chat:test")
    );
    assert_eq!(
        provider.interfaces["responses"]
            .responses
            .as_ref()
            .expect("responses contract")
            .process,
        "chat"
    );
    assert_eq!(
        snapshot.route_groups["primary"].pools["default"].targets[0]
            .interface
            .as_deref(),
        Some("chat")
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provider_directory_rejects_scalar_and_interface_dual_truth() {
    let root = temp_root("multi-interface-dual-truth");
    let token = write_token(&root, "multi");
    let provider_path = write_multi_interface_provider(&root, "multi", &token);
    let provider_text = fs::read_to_string(&provider_path).unwrap().replacen(
        "defaultModel = \"gpt-test\"",
        "defaultModel = \"gpt-test\"\ntype = \"responses\"\nbaseURL = \"https://multi.invalid/v1\"",
        1,
    );
    fs::write(&provider_path, provider_text).unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(
        &config_path,
        r#"version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4555
routing_group = "primary"
endpoints = ["responses"]

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "gpt-test", key = "key1", priority = 1 }]
"#,
    )
    .unwrap();

    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .expect_err("scalar and interface provider truth must not coexist");
    assert!(
        error
            .to_string()
            .contains("cannot declare interfaces together with type/baseURL/responses"),
        "unexpected error: {error}"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn off_route_directory_default_model_does_not_block_referenced_route() {
    let root = temp_root("off-route-default");
    let token = write_token(&root, "external");
    let provider_path = write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let provider_text = fs::read_to_string(&provider_path).unwrap().replace(
        "defaultModel = \"gpt-test\"",
        "defaultModel = \"unrouted-model\"",
    );
    fs::write(&provider_path, provider_text).unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot_with_source_identity()
        .expect("the routed model is the canonical runtime model");
    assert!(snapshot.manifest.providers["external"]
        .models
        .contains_key("gpt-test"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn implicit_directory_provider_target_requires_a_canonical_default_model() {
    let root = temp_root("implicit-default-model");
    let token = write_token(&root, "external");
    let provider_path = write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let provider_text = fs::read_to_string(&provider_path).unwrap().replace(
        "defaultModel = \"gpt-test\"",
        "defaultModel = \"unrouted-model\"",
    );
    fs::write(&provider_path, provider_text).unwrap();
    let config_path = root.join("config.v3.toml");
    let config =
        directory_root_config("external", "gpt-test").replace(", model = \"gpt-test\"", "");
    fs::write(&config_path, config).unwrap();

    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .expect_err("implicit provider target must validate its default model");
    assert!(
        error
            .to_string()
            .contains("default_model unrouted-model is not a canonical models key"),
        "unexpected error: {error}"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provider_only_source_change_changes_snapshot_identity_and_manifest() {
    let root = temp_root("identity");
    let token = write_token(&root, "external");
    let provider_path = write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();
    let store = V3ConfigStore::new(&config_path);
    let first = store.load_snapshot_with_source_identity().unwrap();

    let changed = fs::read_to_string(&provider_path)
        .unwrap()
        .replace("maxContextTokens = 200000", "maxContextTokens = 300000");
    fs::write(&provider_path, changed).unwrap();
    let second = store.load_snapshot_with_source_identity().unwrap();

    assert_ne!(first.source_sha256, second.source_sha256);
    assert_eq!(
        second.manifest.providers["external"].models["gpt-test"].max_context_tokens,
        Some(300000)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn direct_route_provider_target_is_discovered_without_forwarder() {
    let root = temp_root("direct-target");
    let token = write_token(&root, "direct-provider");
    write_provider(
        &root,
        "direct-provider",
        "openai",
        "direct-model",
        &token,
        "",
    );
    let config_path = root.join("config.v3.toml");
    fs::write(
        &config_path,
        r#"version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4556
routing_group = "primary"
endpoints = ["responses"]

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "direct-provider", model = "direct-model", key = "key1", priority = 1 }]
"#,
    )
    .unwrap();

    let manifest = V3ConfigStore::new(&config_path).load_snapshot().unwrap();
    assert!(manifest.providers.contains_key("direct-provider"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_referenced_provider_file_fails_before_manifest_publication() {
    let root = temp_root("missing");
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("missing", "gpt-test")).unwrap();

    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("provider/missing/config.v2.toml"),
        "unexpected error: {error}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn partial_inline_and_directory_provider_sources_are_rejected() {
    let root = temp_root("mixed");
    let token = write_token(&root, "external");
    write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let config_path = root.join("config.v3.toml");
    let root_config = format!(
        r#"{}

[providers.inline]
type = "responses"
base_url = "https://inline.invalid/v1"
default_model = "gpt-test"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "INLINE_KEY" }}] }}
responses = {{ process = "chat", streaming = "always" }}

[providers.inline.models."gpt-test"]
wire_name = "gpt-test"
capabilities = ["text"]
supports_streaming = true
"#,
        directory_root_config("external", "gpt-test")
    );
    fs::write(&config_path, root_config).unwrap();

    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .unwrap_err();
    assert!(
        error.to_string().contains("cannot mix inline providers"),
        "unexpected error: {error}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provider_directory_identity_mismatch_is_rejected() {
    let root = temp_root("identity-mismatch");
    let token = write_token(&root, "external");
    let path = write_provider(&root, "external", "responses", "gpt-test", &token, "");
    let raw = fs::read_to_string(&path)
        .unwrap()
        .replace("providerId = \"external\"", "providerId = \"wrong\"");
    fs::write(&path, raw).unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let error = V3ConfigStore::new(&config_path)
        .load_snapshot()
        .unwrap_err();
    assert!(error.to_string().contains("identity mismatch"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn opencode_go_directory_provider_defaults_to_deepseek_console_go_compat_profile() {
    // opencode-go 未显式声明 compatibilityProfile 时，也必须解析到
    // responses:deepseek-console-go 编译默认映射；wire 层按该契约激活
    // 交错工具段 reasoning 注入。显式 provider 声明仍优先于默认映射。
    let root = temp_root("opencode-go-default-profile");
    let token = write_token(&root, "opencode-go");
    let path = root
        .join("provider")
        .join("opencode-go")
        .join("config.v2.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            r#"version = "2.0.0"
providerId = "opencode-go"

[provider]
id = "opencode-go"
enabled = true
type = "responses"
baseURL = "https://opencode.invalid/v1"
defaultModel = "deepseek-v4-flash"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key1", tokenFile = "{}" }}]

[provider.models."deepseek-v4-flash"]
wireName = "deepseek-v4-flash"
capabilities = ["text", "reasoning", "thinking", "tools"]
supportsStreaming = true
supportsThinking = true
"#,
            token.display()
        ),
    )
    .unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(
        &config_path,
        directory_root_config("opencode-go", "deepseek-v4-flash"),
    )
    .unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot_with_source_identity()
        .unwrap();
    let provider = &snapshot.manifest.providers["opencode-go"];
    assert_eq!(
        provider.compatibility_profile.as_deref(),
        Some("responses:deepseek-console-go")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn deepseek_official_directory_provider_defaults_to_official_responses_compat_profile() {
    // DeepSeek 官方 Responses 的 reasoning 回传契约必须由 provider 配置声明承载，
    // 不能按 provider id/模型名在 wire 层猜：目录 provider 未显式声明
    // compatibilityProfile 时解析到 responses:deepseek-official。
    let root = temp_root("deepseek-official-default-profile");
    let token = write_token(&root, "deepseek-official");
    let path = root
        .join("provider")
        .join("deepseek_official")
        .join("config.v2.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            r#"version = "2.0.0"
providerId = "deepseek_official"

[provider]
id = "deepseek_official"
enabled = true
type = "responses"
baseURL = "https://api.deepseek.invalid"
defaultModel = "deepseek-flash"

[provider.auth]
type = "apikey"
entries = [{{ alias = "key1", tokenFile = "{}" }}]

[provider.models."deepseek-flash"]
wireName = "deepseek-flash"
capabilities = ["text", "reasoning", "thinking", "tools"]
supportsStreaming = true
supportsThinking = true
"#,
            token.display()
        ),
    )
    .unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(
        &config_path,
        directory_root_config("deepseek_official", "deepseek-flash"),
    )
    .unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot_with_source_identity()
        .unwrap();
    let provider = &snapshot.manifest.providers["deepseek_official"];
    assert_eq!(
        provider.compatibility_profile.as_deref(),
        Some("responses:deepseek-official")
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_provider_omits_disabled_auth_entries_from_compiled_manifest() {
    let root = temp_root("auth-entry-enabled");
    let token = write_token(&root, "external");
    let path = root
        .join("provider")
        .join("external")
        .join("config.v2.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            r#"version = "2.0.0"
providerId = "external"

[provider]
id = "external"
enabled = true
type = "responses"
baseURL = "https://external.invalid/v1"
defaultModel = "gpt-test"

[provider.auth]
type = "apikey"
entries = [
  {{ alias = "disabled_key", tokenFile = "{0}", enabled = false }},
  {{ alias = "key1", tokenFile = "{0}", enabled = true }},
  {{ alias = "key2", tokenFile = "{0}" }},
]

[provider.models."gpt-test"]
wireName = "gpt-test"
capabilities = ["text"]
supportsStreaming = true
"#,
            token.display()
        ),
    )
    .unwrap();
    let config_path = root.join("config.v3.toml");
    fs::write(&config_path, directory_root_config("external", "gpt-test")).unwrap();

    let snapshot = V3ConfigStore::new(&config_path)
        .load_snapshot_with_source_identity()
        .unwrap();
    let provider = &snapshot.manifest.providers["external"];
    let aliases: Vec<&str> = provider
        .auth
        .entries
        .iter()
        .map(|entry| entry.alias.as_str())
        .collect();
    assert_eq!(aliases, vec!["key1", "key2"]);
    fs::remove_dir_all(root).unwrap();
}
