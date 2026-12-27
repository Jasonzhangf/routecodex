use routecodex_v3_config::{
    compile_v3_config_05_manifest, parse_v3_config_02_authoring, V3ConfigStore,
    V3_DEFAULT_HTTP_SSE_KEEPALIVE_MS,
};
use std::fs;
use std::path::PathBuf;

const CONFIG: &str = r#"version = 3

[servers.primary]
bind = "127.0.0.1"
port = 5555
routing_group = "primary"
endpoints = ["responses"]

[providers.p]
type = "responses"
base_url = "https://example.com/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key1", env = "TEST_API_KEY" }] }

[providers.p.models."m"]
wire_name = "m-wire"
aliases = ["m-alias"]
capabilities = ["text"]

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "key1", priority = 1 }]

[admin_webui]
enabled = true
bind = "127.0.0.1"
port = 4446
"#;

struct EnvRestore;
impl Drop for EnvRestore {
    fn drop(&mut self) {
        std::env::remove_var("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS");
        std::env::remove_var("ROUTECODEX_V3_ADMIN_BIND");
    }
}

#[test]
fn pure_compile_ignores_environment_but_store_loader_applies_it_and_rechecks_listeners() {
    let _restore = EnvRestore;
    let root: PathBuf =
        std::env::temp_dir().join(format!("rcc-config-env-contract-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("config.v3.toml");
    fs::write(&path, CONFIG).unwrap();

    std::env::set_var("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS", "4321");
    std::env::set_var("ROUTECODEX_V3_ADMIN_BIND", "127.0.0.1:4450");

    let pure =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(CONFIG).unwrap()).unwrap();
    assert_eq!(
        pure.servers["primary"].http_sse_keepalive_ms,
        V3_DEFAULT_HTTP_SSE_KEEPALIVE_MS
    );

    let snapshot = V3ConfigStore::new(&path)
        .load_snapshot_with_source_identity()
        .unwrap();
    assert_eq!(
        snapshot.manifest.servers["primary"].http_sse_keepalive_ms,
        4321
    );
    let admin = snapshot
        .admin_webui
        .expect("env bind must enable admin webui");
    assert_eq!(admin.bind, "127.0.0.1");
    assert_eq!(admin.port, 4450);

    std::env::set_var("ROUTECODEX_V3_ADMIN_BIND", "127.0.0.1:5555");
    let error = V3ConfigStore::new(&path)
        .load_snapshot_with_source_identity()
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("admin_webui shares listen address"),
        "{error}"
    );

    fs::remove_dir_all(root).unwrap();
}
