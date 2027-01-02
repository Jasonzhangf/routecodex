// @chip:circuit-pure
//! Unit tests for V3/V4 config dialect, external provider loading, and default-pool synthesis.

#[cfg(test)]
mod tests {
    use crate::{
        check_config_file, load_config_manifest, parse_entry_protocol, v4_config_publish_circuit,
        v4_config_synthesize_default_pool_circuit, ConfigRawSource, DefaultPoolSource,
        EntryProtocol, RoutePoolsFacts, SelectionStrategy, UpstreamStreamMode,
        V4ConfigPublishColdPolicy, DEFAULT_POOL_SYNTH_POLICY, UPSTREAM_STREAM_MODES,
    };
    use pipeline_runtime::ontology::CompositeChip;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use v4_ontology::sealed::{ProviderId, ServerId};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::current_dir()
            .expect("cwd")
            .join("../build-control/temp")
            .join(format!("v4-config-dialect-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn protocol_aliases_and_selection_strategies_resolve_via_tables() {
        for alias in ["openai-chat", "openai_chat", "openai", "chat", "OPENAI"] {
            assert_eq!(
                parse_entry_protocol(alias).unwrap(),
                EntryProtocol::OpenAiChat
            );
        }
        for alias in ["openai-responses", "openai_responses", "responses"] {
            assert_eq!(
                parse_entry_protocol(alias).unwrap(),
                EntryProtocol::OpenAiResponses
            );
        }
        for alias in ["anthropic-messages", "anthropic_messages", "anthropic"] {
            assert_eq!(
                parse_entry_protocol(alias).unwrap(),
                EntryProtocol::AnthropicMessages
            );
        }
        for alias in ["gemini-chat", "gemini_chat", "gemini"] {
            assert_eq!(
                parse_entry_protocol(alias).unwrap(),
                EntryProtocol::GeminiChat
            );
        }
        assert_eq!(
            SelectionStrategy::from_label("priority").unwrap(),
            SelectionStrategy::Priority
        );
        assert_eq!(
            SelectionStrategy::from_label("weighted").unwrap(),
            SelectionStrategy::Weighted
        );
        for alias in ["round-robin", "round_robin", "roundrobin", "rr"] {
            assert_eq!(
                SelectionStrategy::from_label(alias).unwrap(),
                SelectionStrategy::RoundRobin
            );
        }
        assert_eq!(
            SelectionStrategy::from_label("bogus").unwrap_err().code(),
            "CFG_UNKNOWN_SELECTION_STRATEGY"
        );
    }

    #[test]
    fn default_pool_synth_circuit_covers_all_combinations() {
        let circuit = v4_config_synthesize_default_pool_circuit();
        let run = |has_default, has_main, has_sub, has_image| {
            circuit
                .run(
                    &DEFAULT_POOL_SYNTH_POLICY,
                    RoutePoolsFacts {
                        has_default,
                        has_main,
                        has_sub,
                        has_image,
                    },
                )
                .expect("synth circuit")
        };
        assert_eq!(run(true, true, true, true), DefaultPoolSource::ExplicitDefault);
        assert_eq!(run(false, true, true, false), DefaultPoolSource::MainThenSub);
        assert_eq!(run(false, true, false, false), DefaultPoolSource::OnlyMain);
        assert_eq!(run(false, false, true, false), DefaultPoolSource::OnlySub);
        assert_eq!(run(false, false, false, true), DefaultPoolSource::OnlyImage);
        assert_eq!(run(false, false, false, false), DefaultPoolSource::MissingDefault);
    }

    #[test]
    fn provider_dir_v3_dialect_use_ref_interfaces_vision_and_synth() {
        let root = temp_dir("provider-dir");
        let p_main = root.join("provider/p_main");
        let p_sub = root.join("provider/p_sub");
        let p_disabled = root.join("provider/p_disabled");
        std::fs::create_dir_all(&p_main).unwrap();
        std::fs::create_dir_all(&p_sub).unwrap();
        std::fs::create_dir_all(&p_disabled).unwrap();

        std::fs::write(
            root.join("config.toml"),
            r#"
version = 3

[runtime]
worker_threads = 2

[servers.main_srv]
enabled = true
bind = "127.0.0.1"
port = 14445

[servers.main_srv.features]
experimental = true

[servers.main_srv.routes.main]
selection = { strategy = "round_robin" }
tiers = [[{ use = "p_main.m1", interface = "alt", weight = 5 }]]

[servers.main_srv.routes.sub]
selection = { strategy = "weighted" }
tiers = [[{ use = "p_sub.m.sub.v2", weight = 2 }]]
"#,
        )
        .unwrap();

        std::fs::write(
            p_main.join("config.v2.toml"),
            r#"
providerId = "p_main"
version = 2

[provider]
type = "openai_chat"
baseURL = "http://127.0.0.1:19001/v1"
compatibilityProfile = "custom_main"
timeout = 45000
headers = { "x-custom" = "yes" }
capabilities = { supportsTools = true, supportsReasoning = false }

[provider.auth]
apiKey = "sk-direct-main"

[provider.interfaces.alt]
type = "responses"
baseURL = "http://127.0.0.1:19002/v1"
compatibilityProfile = "alt_profile"

[provider.models.m1]
supportsVision = true

[provider.models.m_text]
supportsVision = false
"#,
        )
        .unwrap();

        std::fs::write(
            p_sub.join("config.v2.toml"),
            r#"
providerId = "p_sub"
version = 2

[provider]
type = "anthropic"
baseURL = "http://127.0.0.1:19003"
defaultModel = "m.sub.v2"

[provider.models."m.sub.v2"]
multimodal = false
"#,
        )
        .unwrap();

        std::fs::write(
            p_disabled.join("config.v2.toml"),
            r#"
providerId = "p_disabled"
version = 2

[provider]
enabled = false
type = "oauth"
baseURL = "http://127.0.0.1:19999"
"#,
        )
        .unwrap();

        let cfg_path = root.join("config.toml");
        let summary = check_config_file(&cfg_path).expect("check_config_file succeeds");
        assert_eq!(summary.server_count, 1);
        assert_eq!(summary.provider_count, 2);
        assert_eq!(summary.endpoints.len(), 4);

        let manifest = load_config_manifest(&cfg_path).expect("load manifest");
        let srv = manifest.primary_server().expect("primary server");
        assert_eq!(srv.pool_selection("main"), SelectionStrategy::RoundRobin);
        assert_eq!(srv.pool_selection("sub"), SelectionStrategy::Weighted);
        assert_eq!(srv.pool_selection("default"), SelectionStrategy::RoundRobin);
        assert_eq!(srv.pool_names(), vec!["default", "main", "sub"]);
        assert_eq!(srv.default_tiers().len(), 2);
        assert_eq!(srv.default_tiers()[0][0].provider_id().as_str(), "p_main");
        assert_eq!(srv.default_tiers()[0][0].model(), "m1");
        assert_eq!(srv.default_tiers()[0][0].weight(), 5);
        assert_eq!(srv.default_tiers()[0][0].interface(), Some("alt"));
        assert_eq!(srv.default_tiers()[1][0].provider_id().as_str(), "p_sub");
        assert_eq!(srv.default_tiers()[1][0].model(), "m.sub.v2");
        assert_eq!(srv.default_tiers()[1][0].weight(), 2);

        let pm = manifest
            .provider(&ProviderId::parse("p_main").unwrap())
            .expect("p_main");
        assert_eq!(pm.protocol(), EntryProtocol::OpenAiChat);
        assert_eq!(pm.timeout_ms(), 45000);
        assert_eq!(pm.headers(), &[("x-custom".to_string(), "yes".to_string())]);
        assert!(pm.capabilities().contains(&"supportsTools".to_string()));
        assert!(pm.capabilities().contains(&"supportsVision".to_string()));
        assert!(pm.model_supports_vision("m1"));
        assert!(!pm.model_supports_vision("m_text"));
        assert_eq!(pm.auth_entries().len(), 1);
        assert_eq!(pm.auth_entries()[0].alias(), "default");
        assert_eq!(pm.auth_entries()[0].api_key(), Some("sk-direct-main"));

        let alt = pm.interface("alt").expect("alt interface");
        assert_eq!(alt.protocol(), EntryProtocol::OpenAiResponses);
        assert_eq!(alt.base_url(), "http://127.0.0.1:19002/v1");
        assert_eq!(alt.compat_profile(), Some("alt_profile"));

        let ps = manifest
            .provider(&ProviderId::parse("p_sub").unwrap())
            .expect("p_sub");
        assert_eq!(ps.protocol(), EntryProtocol::AnthropicMessages);
        assert!(ps.auth_entries().is_empty());
        assert!(!ps.model_supports_vision("m.sub.v2"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn direct_secret_file_auth_and_oauth_rejection() {
        let valid_direct = r#"
version = 3

[providers.p1]
type = "responses"
baseURL = "http://127.0.0.1:19001/v1"
models = ["m1"]

[providers.p1.auth]
secretFile = "/etc/secrets/store"
secretKey = "k1"

[servers.s1]
bind = "127.0.0.1"
port = 14446

[servers.s1.routes.main]
tiers = [[{ use = "p1.m1" }]]
"#;
        let manifest = v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(valid_direct.to_string()),
            )
            .expect("circuit")
            .expect("direct secretFile+secretKey admitted");
        let p1 = manifest
            .provider(&ProviderId::parse("p1").unwrap())
            .unwrap();
        assert_eq!(p1.auth_entries()[0].secret_file(), Some("/etc/secrets/store"));
        assert_eq!(p1.auth_entries()[0].secret_key(), Some("k1"));

        let oauth_toml = r#"
version = 3

[providers.p1]
type = "responses"
baseURL = "http://127.0.0.1:19001/v1"
models = ["m1"]

[providers.p1.auth]
type = "oauth"
apiKey = "sk-nope"

[servers.s1]
bind = "127.0.0.1"
port = 14446

[servers.s1.routes.main]
tiers = [[{ use = "p1.m1" }]]
"#;
        let err = v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(oauth_toml.to_string()),
            )
            .expect("circuit")
            .expect_err("oauth must remain rejected");
        assert_eq!(err.code(), "CFG_AUTH_OAUTH_UNSUPPORTED");
    }

    #[test]
    fn provider_id_mismatch_is_rejected() {
        let root = temp_dir("mismatch");
        let p_dir = root.join("provider/dir_a");
        std::fs::create_dir_all(&p_dir).unwrap();
        std::fs::write(
            root.join("config.toml"),
            "version = 3\n[servers.s]\nbind = \"127.0.0.1\"\nport = 1\n[servers.s.routes.main]\ntiers = [[{ use = \"dir_b.m1\" }]]\n",
        )
        .unwrap();
        std::fs::write(
            p_dir.join("config.v2.toml"),
            "providerId = \"dir_b\"\n[provider]\ntype = \"openai\"\nbaseURL = \"http://127.0.0.1:9\"\nmodels = [\"m1\"]\n",
        )
        .unwrap();
        let err = load_config_manifest(&root.join("config.toml")).expect_err("mismatch fails");
        assert_eq!(err.code(), "CFG_PROVIDER_ID_MISMATCH");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn server_m6_fields_manifest_lookups_and_upstream_stream_mode() {
        for (idx, (label, mode)) in UPSTREAM_STREAM_MODES.iter().enumerate() {
            assert_eq!(*mode as usize, idx);
            assert_eq!(mode.as_str(), *label);
        }
        assert_eq!(UpstreamStreamMode::from_label("always").unwrap(), UpstreamStreamMode::Always);
        assert_eq!(UpstreamStreamMode::from_label("client").unwrap(), UpstreamStreamMode::Client);
        assert_eq!(UpstreamStreamMode::from_label("auto").unwrap(), UpstreamStreamMode::Client);
        assert_eq!(UpstreamStreamMode::from_label("never").unwrap(), UpstreamStreamMode::Never);
        assert_eq!(
            UpstreamStreamMode::from_label("bogus").unwrap_err().code(),
            "CFG_UNKNOWN_STREAM_MODE"
        );

        let toml = r#"
version = 3

[providers.p_always]
type = "responses"
baseURL = "http://127.0.0.1:19001/v1"
models = ["m1"]
responses = { streaming = "always" }

[providers.p_auto]
type = "responses"
baseURL = "http://127.0.0.1:19002/v1"
models = ["m2"]
responses = { streaming = "auto" }

[providers.p_default]
type = "responses"
baseURL = "http://127.0.0.1:19003/v1"
models = ["m3"]

[providers.p_never]
type = "responses"
baseURL = "http://127.0.0.1:19004/v1"
models = ["m4"]
responses = { streaming = "never" }

[servers.primary]
enabled = true
bind = "127.0.0.1"
port = 14444
expose_models = ["  gpt-5 ", "", "claude-sonnet"]
turn_route_split = true
execution = { attempt_store = { residence_timeout_ms = 9000 } }

[servers.primary.routes.default]
tiers = [[{ use = "p_always.m1" }]]

[servers.disabled_srv]
enabled = false
bind = "127.0.0.1"
port = 0

[servers.disabled_srv.routes.default]
tiers = [[{ use = "p_never.m4" }]]

[servers.secondary]
enabled = true
bind = "127.0.0.1"
port = 17777

[servers.secondary.routes.default]
tiers = [[{ use = "p_default.m3" }]]
"#;
        let manifest = v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_string()),
            )
            .expect("circuit")
            .expect("valid manifest");

        let enabled = manifest.enabled_servers();
        assert_eq!(enabled.len(), 2);
        assert_eq!(enabled[0].id().as_str(), "primary");
        assert_eq!(enabled[1].id().as_str(), "secondary");

        let primary_id = ServerId::parse("primary").unwrap();
        let primary = manifest.server(&primary_id).expect("primary lookup");
        assert_eq!(primary.expose_models(), &["gpt-5", "claude-sonnet"]);
        assert!(primary.turn_route_split());
        assert_eq!(primary.residence_timeout_ms(), 9000);

        let secondary_id = ServerId::parse("secondary").unwrap();
        let secondary = manifest.server(&secondary_id).expect("secondary lookup");
        assert!(secondary.expose_models().is_empty());
        assert!(!secondary.turn_route_split());
        assert_eq!(secondary.residence_timeout_ms(), 0);

        let missing_id = ServerId::parse("missing").unwrap();
        assert!(manifest.server(&missing_id).is_none());

        assert_eq!(
            manifest.provider(&ProviderId::parse("p_always").unwrap()).unwrap().upstream_stream_mode(),
            UpstreamStreamMode::Always
        );
        assert_eq!(
            manifest.provider(&ProviderId::parse("p_auto").unwrap()).unwrap().upstream_stream_mode(),
            UpstreamStreamMode::Client
        );
        assert_eq!(
            manifest.provider(&ProviderId::parse("p_default").unwrap()).unwrap().upstream_stream_mode(),
            UpstreamStreamMode::Client
        );
        assert_eq!(
            manifest.provider(&ProviderId::parse("p_never").unwrap()).unwrap().upstream_stream_mode(),
            UpstreamStreamMode::Never
        );
    }

    #[test]
    fn external_provider_scoped_secret_key_handle_discovery() {
        let root = temp_dir("secret-discovery");
        let p_scoped = root.join("provider/omni");
        let p_exact = root.join("provider/solo");
        let p_unscoped = root.join("provider/plain");
        let p_other_only = root.join("provider/other");
        std::fs::create_dir_all(&p_scoped).unwrap();
        std::fs::create_dir_all(&p_exact).unwrap();
        std::fs::create_dir_all(&p_unscoped).unwrap();
        std::fs::create_dir_all(&p_other_only).unwrap();

        let scoped_file = root.join("scoped.env");
        std::fs::write(
            &scoped_file,
            "# comment line\n\nforeign.k9=never_retain\nomni.k1=dummy1\nomni.k2=dummy2\nsolo=dummy_solo\n",
        )
        .unwrap();
        let exact_file = root.join("exact.env");
        std::fs::write(&exact_file, "solo=dummy_exact\nUNSCOPED=ignored\n").unwrap();
        let unscoped_file = root.join("unscoped.env");
        std::fs::write(&unscoped_file, "foreign.k1=ignored\nALPHA=d1\nexport BETA=d2\n").unwrap();
        let foreign_only_file = root.join("foreign.env");
        std::fs::write(&foreign_only_file, "someone_else.k1=d1\n").unwrap();

        std::fs::write(
            root.join("config.toml"),
            r#"
version = 3
[servers.s1]
bind = "127.0.0.1"
port = 14444
[servers.s1.routes.default]
tiers = [[
  { use = "omni.m1" },
  { use = "solo.m1" },
  { use = "plain.m1" },
  { use = "other.m1" },
]]
"#,
        )
        .unwrap();

        for (dir, id, secret_path) in [
            (&p_scoped, "omni", &scoped_file),
            (&p_exact, "solo", &exact_file),
            (&p_unscoped, "plain", &unscoped_file),
            (&p_other_only, "other", &foreign_only_file),
        ] {
            std::fs::write(
                dir.join("config.v2.toml"),
                format!(
                    "providerId = \"{id}\"\n[provider]\ntype = \"openai\"\nbaseURL = \"http://127.0.0.1:9\"\nmodels = [\"m1\"]\n[provider.auth]\nsecretFile = \"{}\"\n",
                    secret_path.display()
                ),
            )
            .unwrap();
        }

        let manifest = load_config_manifest(&root.join("config.toml")).expect("manifest loads");

        let omni = manifest.provider(&ProviderId::parse("omni").unwrap()).unwrap();
        assert_eq!(omni.auth_entries().len(), 2);
        assert_eq!(omni.auth_entries()[0].alias(), "k1");
        assert_eq!(omni.auth_entries()[0].secret_key(), Some("omni.k1"));
        assert_eq!(omni.auth_entries()[0].secret_file(), Some(scoped_file.to_string_lossy().as_ref()));
        assert_eq!(omni.auth_entries()[1].alias(), "k2");
        assert_eq!(omni.auth_entries()[1].secret_key(), Some("omni.k2"));

        let solo = manifest.provider(&ProviderId::parse("solo").unwrap()).unwrap();
        assert_eq!(solo.auth_entries().len(), 1);
        assert_eq!(solo.auth_entries()[0].alias(), "key1");
        assert_eq!(solo.auth_entries()[0].secret_key(), Some("solo"));

        let plain = manifest.provider(&ProviderId::parse("plain").unwrap()).unwrap();
        assert_eq!(plain.auth_entries().len(), 2);
        assert_eq!(plain.auth_entries()[0].alias(), "ALPHA");
        assert_eq!(plain.auth_entries()[0].secret_key(), Some("ALPHA"));
        assert_eq!(plain.auth_entries()[1].alias(), "BETA");
        assert_eq!(plain.auth_entries()[1].secret_key(), Some("BETA"));

        let other = manifest.provider(&ProviderId::parse("other").unwrap()).unwrap();
        assert_eq!(other.auth_entries().len(), 1);
        assert_eq!(other.auth_entries()[0].alias(), "default");
        assert_eq!(other.auth_entries()[0].secret_key(), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_provider_defaults_wait_until_slot_and_floors_stale_lease_to_timeout() {
        let toml = r#"
version = 2
[providers.loc]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:8100/v1"
local = true
timeout = 900000
models = ["m1"]
[providers.loc.concurrency]
maxInFlight = 4
staleLeaseMs = 300000
[providers.rem]
protocol = "openai-chat"
baseURL = "http://127.0.0.1:9/v1"
timeout = 900000
models = ["m1"]
[providers.rem.concurrency]
maxInFlight = 4
staleLeaseMs = 300000
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15400
endpoints = ["openai-chat"]
[servers.s1.routes.default]
tiers = [[{ provider = "loc", model = "m1" }]]
"#;
        let manifest = v4_config_publish_circuit()
            .run(&V4ConfigPublishColdPolicy::canonical(), ConfigRawSource::new(toml.to_string()))
            .expect("circuit ok")
            .expect("valid config");
        let loc = manifest.provider(&ProviderId::parse("loc").unwrap()).unwrap();
        assert!(loc.is_local());
        assert!(loc.concurrency().wait_until_slot());
        assert_eq!(loc.concurrency().stale_lease_ms(), 900_000);
        let rem = manifest.provider(&ProviderId::parse("rem").unwrap()).unwrap();
        assert!(!rem.is_local());
        assert!(!rem.concurrency().wait_until_slot());
        assert_eq!(rem.concurrency().stale_lease_ms(), 300_000);
    }
}
