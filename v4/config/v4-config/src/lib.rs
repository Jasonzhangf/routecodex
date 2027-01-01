// @chip:circuit-pure
//! RouteCodex V4 declarative configuration tables and SESE publish circuit.

mod auth_circuit;
mod io;
mod manifest;
mod publish_circuit;
mod schema;
mod tables;

pub use auth_circuit::{
    v4_config_auth_adjudicate_circuit, AuthEntryFacts, V4ConfigAuthColdPolicy, V4L0AuthColdPolicy,
};
pub use io::check_config_file;
pub use manifest::{
    ConfigCheckSummary, ConfigError, ConfigManifest, ConfigParsed, ConfigRawSource,
    ConfigResourceRegistry, ConfigSchemaValidated,
};
pub use publish_circuit::{v4_config_publish_circuit, V4ConfigPublishColdPolicy};
pub use tables::{
    parse_entry_protocol, verdict_to_result, AuthAdmissionVerdict, EntryProtocol,
    AUTH_ADMISSION_PLA, AUTH_VERDICT_OUTCOMES, ENTRY_PROTOCOLS,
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
}
