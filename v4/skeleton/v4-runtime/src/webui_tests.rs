// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;
    use v4_config::{v4_config_publish_circuit, ConfigRawSource, V4ConfigPublishColdPolicy};
    use pipeline_runtime::ontology::CompositeChip;

    fn sample_manifest() -> ConfigManifest {
        let toml = r#"
version = 2
[providers.alpha]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]
sse_first_frame_timeout_ms = 9000
[providers.alpha.concurrency]
max_in_flight = 4
[providers.alpha.auth]
type = "api_key"
[[providers.alpha.auth.entries]]
alias = "primary"
api_key = "sk-super-secret-do-not-leak"
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15555
endpoints = ["openai-chat"]
expose_models = ["m1"]
[servers.s1.routes.default]
tiers = [[{ provider = "alpha", model = "m1" }]]
"#;
        v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_owned()),
            )
            .expect("circuit ok")
            .expect("manifest valid")
    }

    #[test]
    fn static_asset_table_covers_all_ui_files_and_api_redacts_secrets() {
        let paths: Vec<&str> = WEBUI_STATIC_ASSETS.iter().map(|r| r.0).collect();
        for required in [
            "/_routecodex/ui/",
            "/_routecodex/ui/index.html",
            "/_routecodex/ui/tokens.css",
            "/_routecodex/ui/app.css",
            "/_routecodex/ui/app.js",
        ] {
            assert!(paths.contains(&required), "missing {required}");
        }
        for &(_, body, _) in WEBUI_STATIC_ASSETS {
            assert!(!body.is_empty());
        }

        let manifest = sample_manifest();
        let health = HealthStore::new();
        let slots = SlotStore::new();
        let providers = build_providers_json(&manifest, &health, &slots);
        let serialized = providers.to_string();
        assert!(!serialized.contains("sk-super-secret"), "secret leaked!");
        assert_eq!(providers["providers"][0]["auth_entry_count"], 1);
        assert_eq!(providers["providers"][0]["auth_aliases"][0], "primary");
        assert_eq!(providers["providers"][0]["concurrency"]["max_in_flight"], 4);

        let routes = build_routes_json(&manifest);
        assert_eq!(routes["servers"][0]["port"], 15555);
        let overview = webui_views::build_overview_from_meta(
            &manifest,
            &health,
            &slots,
            &[],
            webui_views::OverviewMeta {
                uptime_secs: 5,
                generation: 8,
                supervisor_pid: 99,
                mode: "live",
            },
        );
        assert_eq!(overview["generation"], 8);
        assert_eq!(overview["provider_count"], 1);
    }

    #[test]
    fn parses_upstream_http_response_and_log_events() {
        let raw_http = "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        let (status, body) = webui_views::parse_upstream_http_response(raw_http).expect("ok");
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(body["ok"], true);
        assert!(webui_views::parse_upstream_http_response("broken").is_err());

        let log = "not json\n{\"msg\":\"skip\"}\n{\"ts\":10,\"target_provider\":\"alpha\",\"target_model\":\"m1\",\"status\":200}";
        let events = webui_views::parse_events_from_log_text(log, 10);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].target_provider, "alpha");
        assert_eq!(events[0].status, 200);
    }
}
