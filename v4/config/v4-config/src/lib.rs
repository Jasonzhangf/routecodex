// @chip:circuit-pure
//! RouteCodex V4 declarative configuration tables and SESE publish circuit.

mod auth_circuit;
mod compiled;
mod compiled_server;
#[cfg(test)]
mod dialect_tests;
mod io;
mod manifest;
mod publish_circuit;
mod schema;
mod schema_meta;
mod synth_circuit;
mod tables;

pub use auth_circuit::{
    v4_config_auth_adjudicate_circuit, AuthEntryFacts, V4ConfigAuthColdPolicy, V4L0AuthColdPolicy,
};
pub use compiled::{
    CompiledAccountRotation, CompiledAuthEntry, CompiledConcurrencyPolicy, CompiledInterface,
    CompiledProvider, DEFAULT_ACQUIRE_TIMEOUT_MS, DEFAULT_ROTATION_PERIOD_MS,
    DEFAULT_STALE_LEASE_MS,
};
pub use compiled_server::{CompiledRouteMember, CompiledServer};
pub use io::{check_config_file, load_config_manifest, validate_external_provider_override};
pub use manifest::{
    ConfigCheckSummary, ConfigError, ConfigManifest, ConfigParsed, ConfigRawSource,
    ConfigResourceRegistry, ConfigSchemaValidated,
};
pub use publish_circuit::{v4_config_publish_circuit, V4ConfigPublishColdPolicy};
pub use synth_circuit::{
    v4_config_synthesize_default_pool_circuit, RoutePoolsFacts, V4DefaultPoolSynthColdPolicy,
    DEFAULT_POOL_SYNTH_POLICY,
};
pub use tables::{
    parse_entry_protocol, verdict_to_result, AuthAdmissionVerdict, DefaultPoolSource,
    EntryProtocol, SelectionStrategy, UpstreamStreamMode, AUTH_ADMISSION_PLA,
    AUTH_VERDICT_OUTCOMES, DEFAULT_POOL_SYNTH_PLAN, DEFAULT_POOL_SYNTH_PLA, ENTRY_PROTOCOLS,
    ENTRY_PROTOCOL_ALIASES, SELECTION_STRATEGIES, SELECTION_STRATEGY_ALIASES,
    UPSTREAM_STREAM_MODES, UPSTREAM_STREAM_MODE_ALIASES,
};

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use pipeline_runtime::operators::flag_lut::{FlagRow, ANY, IS, NOT};
    use v4_ontology::states::ConfigManifestState;

    const VALID_MULTI_PROTOCOL_TOML: &str = r#"
version = 2

[providers.openai_main]
protocol = "openai-chat"
base_url = "https://api.example.com/v1"
models = ["gpt-4o-mini"]

[providers.openai_main.auth]
type = "api_key"
entries = [
  { alias = "primary", env = "OPENAI_API_KEY" },
  { alias = "backup", token_file = "/etc/secrets/token" },
  { alias = "vault", secret_file = "/etc/secrets/store", secret_key = "k1" },
]

[servers.local]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-chat", "openai-responses", "anthropic-messages", "gemini-chat"]

[servers.local.routes.default]
tiers = [
  [{ provider = "openai_main", model = "gpt-4o-mini", interface = "openai-chat" }],
]
"#;

    fn run_publish(raw: &str) -> Result<ConfigManifest, ConfigError> {
        let policy = V4ConfigPublishColdPolicy::canonical();
        v4_config_publish_circuit()
            .run(&policy, ConfigRawSource::new(raw.to_string()))
            .expect("circuit shell succeeded")
    }

    #[test]
    fn valid_multi_protocol_toml_publishes_manifest() {
        let manifest = run_publish(VALID_MULTI_PROTOCOL_TOML).expect("valid config publishes");
        assert_eq!(manifest.server_count(), 1);
        assert_eq!(manifest.provider_count(), 1);
        assert_eq!(manifest.state(), ConfigManifestState::Published);
        assert_eq!(manifest.endpoints().len(), 4);
    }

    #[test]
    fn compiled_manifest_getters_and_protocol_as_str() {
        use v4_ontology::sealed::ProviderId;

        for (idx, (label, proto)) in ENTRY_PROTOCOLS.iter().enumerate() {
            assert_eq!(*proto as usize, idx);
            assert_eq!(proto.as_str(), *label);
        }

        let toml = r#"
version = 2

[providers.openai_main]
protocol = "openai-chat"
base_url = "https://api.example.com/v1"
models = ["gpt-4o-mini"]

[providers.openai_main.auth]
type = "api_key"
entries = [
  { alias = "primary", env = "OPENAI_API_KEY" },
  { alias = "disabled_entry", enabled = false, api_key = "ignored" },
  { alias = "literal", api_key = "sk-test" },
  { alias = "file", token_file = "/etc/secrets/token" },
  { alias = "vault", secret_file = "/etc/secrets/store", secret_key = "k1" },
]

[servers.a_disabled]
enabled = false
bind = "127.0.0.1"
port = 0
endpoints = ["openai-chat"]

[servers.a_disabled.routes.default]
tiers = [[{ provider = "openai_main", model = "gpt-4o-mini" }]]

[servers.b_primary]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-chat", "gemini-chat"]

[servers.b_primary.routes.default]
tiers = [[{ provider = "openai_main", model = "gpt-4o-mini", interface = "openai-chat" }]]

[servers.b_primary.routes.fallback]
tiers = [[{ provider = "openai_main", model = "gpt-4o-mini" }]]
"#;

        let manifest = run_publish(toml).expect("valid config publishes");
        assert_eq!(manifest.servers().len(), 2);
        assert_eq!(manifest.providers().len(), 1);

        let primary = manifest.primary_server().expect("primary enabled server");
        assert_eq!(primary.id().as_str(), "b_primary");
        assert!(primary.enabled());
        assert_eq!(primary.bind(), "127.0.0.1");
        assert_eq!(primary.port(), 14444);
        assert_eq!(primary.endpoints(), &[EntryProtocol::OpenAiChat, EntryProtocol::GeminiChat]);

        let default_tiers = primary.default_tiers();
        assert_eq!(default_tiers.len(), 1);
        assert_eq!(default_tiers[0][0].provider_id().as_str(), "openai_main");
        assert_eq!(default_tiers[0][0].model(), "gpt-4o-mini");
        assert_eq!(default_tiers[0][0].interface(), Some("openai-chat"));
        assert!(primary.pool_tiers("fallback").is_some());
        assert!(primary.pool_tiers("nonexistent").is_none());

        let pid = ProviderId::parse("openai_main").expect("valid provider id");
        let missing = ProviderId::parse("missing_provider").expect("valid provider id");
        assert!(manifest.provider(&missing).is_none());

        let provider = manifest.provider(&pid).expect("provider found");
        assert_eq!(provider.id(), &pid);
        assert_eq!(provider.protocol(), EntryProtocol::OpenAiChat);
        assert_eq!(provider.base_url(), "https://api.example.com/v1");
        assert_eq!(provider.models(), &["gpt-4o-mini".to_string()]);
        assert_eq!(provider.auth_entries().len(), 4);
        assert_eq!(provider.auth_entries()[0].alias(), "primary");
        assert_eq!(provider.auth_entries()[0].env(), Some("OPENAI_API_KEY"));
        assert_eq!(provider.auth_entries()[1].api_key(), Some("sk-test"));
        assert_eq!(provider.auth_entries()[2].token_file(), Some("/etc/secrets/token"));
        assert_eq!(provider.auth_entries()[3].secret_file(), Some("/etc/secrets/store"));
        assert_eq!(provider.auth_entries()[3].secret_key(), Some("k1"));
        assert_eq!(provider.compat_profile(), None);
    }

    #[test]
    fn compat_profile_round_trips_trimmed_from_toml() {
        use v4_ontology::sealed::ProviderId;

        let toml = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\ncompat_profile = \"  deepseek_console  \"",
        );
        let manifest = run_publish(&toml).expect("valid config with compat_profile publishes");
        let pid = ProviderId::parse("openai_main").expect("valid provider id");
        let provider = manifest.provider(&pid).expect("provider found");
        assert_eq!(provider.compat_profile(), Some("deepseek_console"));

        let blank_toml = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\ncompat_profile = \"   \"",
        );
        let blank_manifest = run_publish(&blank_toml).expect("blank compat_profile publishes");
        let blank_provider = blank_manifest.provider(&pid).expect("provider found");
        assert_eq!(blank_provider.compat_profile(), None);
    }

    #[test]
    fn oauth_auth_type_is_rejected_explicitly() {
        let toml = VALID_MULTI_PROTOCOL_TOML.replace(r#"type = "api_key""#, r#"type = "oauth""#);
        let err = run_publish(&toml).expect_err("oauth must be rejected");
        assert!(err.message().contains("oauth"), "unexpected error: {err}");
    }

    #[test]
    fn unknown_protocol_is_rejected() {
        let toml = VALID_MULTI_PROTOCOL_TOML.replace("gemini-chat", "unknown-proto");
        let err = run_publish(&toml).expect_err("unknown protocol must fail");
        assert_eq!(err.code(), "CFG_UNKNOWN_PROTOCOL");
    }

    #[test]
    fn missing_default_route_pool_is_rejected() {
        let toml = VALID_MULTI_PROTOCOL_TOML.replace("[servers.local.routes.default]", "[servers.local.routes.fallback]");
        let err = run_publish(&toml).expect_err("missing default pool must fail");
        assert_eq!(err.code(), "CFG_MISSING_DEFAULT_ROUTE");
    }

    #[test]
    fn empty_tier_is_rejected() {
        let toml = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"[{ provider = "openai_main", model = "gpt-4o-mini", interface = "openai-chat" }],"#,
            "[],",
        );
        let err = run_publish(&toml).expect_err("empty tier must fail");
        assert_eq!(err.code(), "CFG_ROUTE_EMPTY_TIER");
    }

    #[test]
    fn malformed_toml_is_rejected() {
        let err = run_publish("version = [not valid").expect_err("malformed TOML must fail");
        assert_eq!(err.code(), "CFG_TOML_PARSE_FAILED");
    }

    #[test]
    fn changing_flag_row_changes_auth_verdict() {
        let facts = AuthEntryFacts {
            is_oauth_type: false,
            has_static_secret: true,
            has_alias: true,
        };
        let circuit = v4_config_auth_adjudicate_circuit();
        let canonical = V4ConfigAuthColdPolicy::canonical();
        let admitted = circuit
            .run(&canonical, facts)
            .expect("circuit ok")
            .expect("canonical admits static entry");
        assert_eq!(admitted, AuthAdmissionVerdict::AdmitStatic);

        const CUSTOM_TABLE: &[FlagRow<AuthAdmissionVerdict, 3>] = &[
            FlagRow {
                when: [IS, ANY, ANY],
                out: AuthAdmissionVerdict::RejectOAuthUnsupported,
            },
            FlagRow {
                when: [NOT, IS, IS],
                out: AuthAdmissionVerdict::RejectMissingSecret,
            },
            FlagRow {
                when: [NOT, NOT, IS],
                out: AuthAdmissionVerdict::AdmitStatic,
            },
            FlagRow {
                when: [NOT, ANY, NOT],
                out: AuthAdmissionVerdict::RejectMissingAlias,
            },
        ];
        let custom = V4ConfigAuthColdPolicy {
            rules: CUSTOM_TABLE,
        };
        let err = circuit
            .run(&custom, facts)
            .expect("circuit ok")
            .expect_err("modified table must flip verdict to rejection");
        assert_eq!(err.code(), "CFG_AUTH_MISSING_SECRET");
    }

    #[test]
    fn concurrency_policy_parses_camel_and_snake_case_and_fails_closed() {
        use v4_ontology::sealed::ProviderId;

        let camel_toml = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\nsseFirstFrameTimeoutMs = 900000\n[providers.openai_main.concurrency]\nmaxInFlight = 4\nacquireTimeoutMs = 60000\nstaleLeaseMs = 300000\nwaitUntilSlot = true\nbackoffLadderMs = [15000, 35000, 69000]",
        );
        let m = run_publish(&camel_toml).expect("camelCase concurrency publishes");
        let p = m.provider(&ProviderId::parse("openai_main").unwrap()).unwrap();
        assert_eq!(p.sse_first_frame_timeout_ms(), 900_000);
        assert_eq!(p.concurrency().max_in_flight(), Some(4));
        assert_eq!(p.concurrency().acquire_timeout_ms(), 60_000);
        assert_eq!(p.concurrency().stale_lease_ms(), 300_000);
        assert!(p.concurrency().wait_until_slot());
        assert_eq!(p.concurrency().backoff_ladder_ms(), &[15_000, 35_000, 69_000]);

        let snake_toml = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\n[providers.openai_main.concurrency]\nmax_in_flight = 2\nwait_until_slot = false",
        );
        let ms = run_publish(&snake_toml).expect("snake_case concurrency publishes");
        let ps = ms.provider(&ProviderId::parse("openai_main").unwrap()).unwrap();
        assert_eq!(ps.concurrency().max_in_flight(), Some(2));
        assert_eq!(ps.concurrency().acquire_timeout_ms(), DEFAULT_ACQUIRE_TIMEOUT_MS);
        assert!(!ps.concurrency().wait_until_slot());

        let zero_max = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\n[providers.openai_main.concurrency]\nmaxInFlight = 0",
        );
        assert_eq!(run_publish(&zero_max).expect_err("zero maxInFlight").code(), "CFG_INVALID_CONCURRENCY");

        let zero_ladder = VALID_MULTI_PROTOCOL_TOML.replace(
            r#"models = ["gpt-4o-mini"]"#,
            "models = [\"gpt-4o-mini\"]\n[providers.openai_main.concurrency]\nmaxInFlight = 2\nbackoffLadderMs = [100, 0]",
        );
        assert_eq!(run_publish(&zero_ladder).expect_err("zero ladder").code(), "CFG_INVALID_CONCURRENCY");
    }

    #[test]
    fn account_rotation_and_turn_limit_compile_and_fail_closed() {
        use v4_ontology::sealed::ProviderId;

        let toml = r#"
version = 2
[providers.rot]
protocol = "openai-responses"
base_url = "https://example.invalid/v1"
[providers.rot.models.m1]
exclude_at_estimated_turns = 95
[providers.rot.v3.account_rotation]
members = ["k1", "k2", "k3"]
period_ms = 14400000
active_size = 2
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
[servers.main]
enabled = true
bind = "127.0.0.1"
port = 14444
endpoints = ["openai-responses"]
[servers.main.routes.default]
tiers = [[{ provider = "rot", model = "m1" }]]
"#;
        let m = run_publish(toml).expect("valid rotation config");
        let p = m.provider(&ProviderId::parse("rot").unwrap()).unwrap();
        let rot = p.account_rotation().expect("rotation compiled");
        assert_eq!(rot.members(), &["k1", "k2", "k3"]);
        assert_eq!(rot.period_ms(), 14_400_000);
        assert_eq!(rot.active_size(), 2);
        assert_eq!(p.model_turn_limit("m1"), Some(95));
        assert_eq!(p.model_turn_limit("other"), None);

        let dup = toml.replace(r#"["k1", "k2", "k3"]"#, r#"["k1", "k1"]"#);
        assert_eq!(run_publish(&dup).expect_err("dup members").code(), "CFG_INVALID_ACCOUNT_ROTATION");
        let zero_period = toml.replace("period_ms = 14400000", "period_ms = 0");
        assert_eq!(run_publish(&zero_period).expect_err("zero period").code(), "CFG_INVALID_ACCOUNT_ROTATION");
        let zero_size = toml.replace("active_size = 2", "active_size = 0");
        assert_eq!(run_publish(&zero_size).expect_err("zero active_size").code(), "CFG_INVALID_ACCOUNT_ROTATION");
        let zero_turn = toml.replace("exclude_at_estimated_turns = 95", "exclude_at_estimated_turns = 0");
        assert_eq!(run_publish(&zero_turn).expect_err("zero turn limit").code(), "CFG_INVALID_TURN_LIMIT");
    }
}
