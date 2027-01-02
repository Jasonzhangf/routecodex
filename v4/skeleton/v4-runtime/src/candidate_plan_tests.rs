// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::json;
    use v4_config::{
        v4_config_publish_circuit, ConfigManifest, ConfigRawSource, V4ConfigPublishColdPolicy,
    };
    use v4_router::HealthStore;

    fn compile_manifest(toml: &str) -> ConfigManifest {
        v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_owned()),
            )
            .expect("circuit ok")
            .expect("valid manifest")
    }

    #[test]
    fn stream_mode_and_auth_scheme_tables() {
        assert!(should_stream_upstream(UpstreamStreamMode::Always, false, WireProtocol::OpenAiChat));
        assert!(!should_stream_upstream(UpstreamStreamMode::Never, true, WireProtocol::OpenAiResponses));
        assert!(should_stream_upstream(UpstreamStreamMode::Client, true, WireProtocol::AnthropicMessages));
        assert!(!should_stream_upstream(UpstreamStreamMode::Client, false, WireProtocol::OpenAiChat));
        assert!(!should_stream_upstream(UpstreamStreamMode::Always, true, WireProtocol::GeminiChat));

        assert_eq!(auth_scheme_for_protocol(WireProtocol::OpenAiChat), UpstreamAuthScheme::Bearer);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::OpenAiResponses), UpstreamAuthScheme::Bearer);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::AnthropicMessages), UpstreamAuthScheme::AnthropicApiKey);
        assert_eq!(auth_scheme_for_protocol(WireProtocol::GeminiChat), UpstreamAuthScheme::GeminiApiKey);

        assert!(is_direct_streaming_eligible(
            WireProtocol::OpenAiResponses,
            WireProtocol::OpenAiResponses,
            true,
            true,
            None,
        ));
        assert!(!is_direct_streaming_eligible(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiResponses,
            true,
            true,
            None,
        ));
        assert!(!is_direct_streaming_eligible(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiChat,
            true,
            true,
            Some("chat:opencode-zen-tcm"),
        ));
    }

    #[test]
    fn turn_route_split_models_and_image_expansion() {
        let toml = r#"
version = 2
[providers.p_def]
protocol = "openai-chat"
base_url = "https://example.invalid/def/v1"
models = ["m1"]
[providers.p_def.auth]
type = "api_key"
api_key = "k-def"
[providers.p_main]
protocol = "openai-chat"
base_url = "https://example.invalid/main/v1"
models = ["m1"]
[providers.p_main.auth]
type = "api_key"
api_key = "k-main"
[providers.p_img]
protocol = "openai-images"
base_url = "https://example.invalid/img/v1"
models = ["gpt-image-1"]
[providers.p_img.auth]
type = "api_key"
api_key = "k-img"

[servers.split_on]
enabled = true
bind = "127.0.0.1"
port = 15001
endpoints = ["openai-chat", "openai-images"]
expose_models = ["alpha", "beta"]
turn_route_split = true
[servers.split_on.routes.default]
tiers = [[{ provider = "p_def", model = "m1" }]]
[servers.split_on.routes.main]
tiers = [[{ provider = "p_main", model = "m1" }]]
[servers.split_on.routes.image]
tiers = [[{ provider = "p_img", model = "gpt-image-1" }]]

[servers.split_off]
enabled = true
bind = "127.0.0.1"
port = 15002
endpoints = ["openai-chat"]
turn_route_split = false
[servers.split_off.routes.default]
tiers = [[{ provider = "p_def", model = "m1" }]]
[servers.split_off.routes.main]
tiers = [[{ provider = "p_main", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let on_id = v4_ontology::sealed::ServerId::parse("split_on").expect("valid id");
        let off_id = v4_ontology::sealed::ServerId::parse("split_off").expect("valid id");
        let on = manifest.server(&on_id).expect("split_on server");
        let off = manifest.server(&off_id).expect("split_off server");
        let body = json!({ "messages": [{ "role": "user", "content": "hi" }] });
        let out_on = classify_route(on, WireProtocol::OpenAiChat, &body).expect("classify on");
        assert_eq!(out_on.primary_pool, "main");
        assert!(out_on.secondary_pools.contains(&"default".to_owned()));

        let out_off = classify_route(off, WireProtocol::OpenAiChat, &body).expect("classify off");
        assert_eq!(out_off.primary_pool, "default");

        let models = build_models_list_json(on);
        assert_eq!(models["object"], "list");
        assert_eq!(models["data"][0]["id"], "alpha");
        assert_eq!(models["data"][1]["id"], "beta");
        assert_eq!(models["data"][0]["owned_by"], "routecodex-v4");

        let health = HealthStore::new();
        let img_tiers = expand_image_candidates(&manifest, on, &health);
        assert_eq!(img_tiers.len(), 1);
        assert_eq!(img_tiers[0][0].spec.provider_id.as_str(), "p_img");
        let chat_tiers = expand_all_tiers(&manifest, on, &health, &["image".to_owned()]);
        assert!(chat_tiers.is_empty());
    }

    #[test]
    fn saturation_skips_busy_provider_and_reports_all_saturated() {
        let p1 = ProviderId::parse("p1").expect("valid id");
        let p2 = ProviderId::parse("p2").expect("valid id");
        let tiers = vec![
            vec![ExpandedCandidate {
                spec: CandidateSpec::new(p1.clone(), "m1".into(), "k1".into(), ProviderHealthState::Healthy),
                interface: None,
            }],
            vec![ExpandedCandidate {
                spec: CandidateSpec::new(p2.clone(), "m2".into(), "k2".into(), ProviderHealthState::Healthy),
                interface: None,
            }],
        ];
        let mut sat = std::collections::HashSet::new();
        sat.insert((p1.clone(), "k1".to_owned()));
        let pin = (p1.clone(), "m1".to_owned(), "k1".to_owned());

        let (cands, _, all_sat) =
            plan_attempt_candidates_with_saturation(&tiers, &[], &sat, false, Some(&pin));
        assert!(!all_sat);
        assert_eq!(cands.len(), 1);
        assert_eq!(cands[0].provider_id, p2);
        assert!(!has_unsaturated_remaining_after(&tiers, &[], &sat, &p2));
        assert!(has_unsaturated_remaining_after(&tiers, &[], &sat, &p1));

        sat.insert((p2.clone(), "k2".to_owned()));
        let (cands_all, _, all_sat_now) =
            plan_attempt_candidates_with_saturation(&tiers, &[], &sat, false, Some(&pin));
        assert!(all_sat_now);
        assert_eq!(cands_all.len(), 1);
        assert_eq!(cands_all[0].provider_id, p1);
    }

    #[test]
    fn key_cooldown_model_failover_and_port_filter() {
        let toml = r#"
version = 2
[providers.pk]
protocol = "openai-chat"
base_url = "https://example.invalid/pk/v1"
models = ["m1", "m2"]
[providers.pk.v3.model_failover]
models = ["m2"]
[providers.pk.auth]
type = "api_key"
[[providers.pk.auth.entries]]
alias = "k1"
api_key = "sk-1"
[[providers.pk.auth.entries]]
alias = "k2"
api_key = "sk-2"
[servers.on]
enabled = true
bind = "127.0.0.1"
port = 15101
endpoints = ["openai-chat"]
[servers.on.routes.default]
tiers = [[{ provider = "pk", model = "m1" }]]
[servers.off]
enabled = false
bind = "127.0.0.1"
port = 15102
endpoints = ["openai-responses"]
[servers.off.routes.default]
tiers = [[{ provider = "pk", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("pk").expect("pid");
        let prov = manifest.provider(&pid).expect("provider");
        let on_srv = manifest.server(&v4_ontology::sealed::ServerId::parse("on").expect("sid")).expect("on");
        let health = HealthStore::new();

        assert!(provider_has_healthy_sibling_key(prov, &pid, "k1", &health));
        health.mark_key_cooldown(&pid, "k2", 60_000);
        assert!(!provider_has_healthy_sibling_key(prov, &pid, "k1", &health));
        let expanded = expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]);
        assert_eq!((expanded[0].len(), expanded[0][0].spec.key_alias.as_str()), (1, "k1"));
        health.mark_model_unavailable(&pid, "m1", 60_000);
        let fb = expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]);
        assert_eq!(fb[0][0].spec.model, "m2");
        health.mark_model_unavailable(&pid, "m2", 60_000);
        assert!(expand_all_tiers(&manifest, on_srv, &health, &["default".to_owned()]).is_empty());

        assert_eq!(select_server_for_port(&manifest, None).expect("en").len(), 1);
        assert_eq!(select_server_for_port(&manifest, Some(15102)).expect("off")[0].id().as_str(), "off");
        assert!(select_server_for_port(&manifest, Some(15999)).expect_err("miss").contains("CFG_PORT_NOT_FOUND"));
    }

    #[test]
    fn content_policy_403_detector_distinguishes_audit_from_auth() {
        assert!(is_content_policy_403(
            403,
            r#"{"error":{"type":"content_policy_violation","message":"blocked"}}"#
        ));
        assert!(is_content_policy_403(
            403,
            r#"{"error":{"message":"内容审计命中风险规则，请调整输入后重试"}}"#
        ));
        assert!(!is_content_policy_403(403, r#"{"error":{"message":"invalid api key"}}"#));
        assert!(!is_content_policy_403(401, r#"{"error":{"type":"content_policy_violation"}}"#));
    }

    #[test]
    fn multi_interface_provider_matches_entry_protocol_automatically() {
        let toml = r#"
version = 2
[providers.multi]
default_model = "m1"
[providers.multi.interfaces.anthropic]
type = "anthropic"
base_url = "https://example.invalid/ant"
[providers.multi.interfaces.openai]
type = "openai_chat"
base_url = "https://example.invalid/chat/v1"
[providers.multi.interfaces.responses]
type = "responses"
base_url = "https://example.invalid/resp/v1"
[providers.multi.auth]
type = "api_key"
api_key = "sk-m"
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15201
endpoints = ["openai-chat", "openai-responses", "anthropic-messages"]
[servers.s1.routes.default]
tiers = [[{ provider = "multi", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("multi").expect("pid");
        let prov = manifest.provider(&pid).expect("provider");

        let (pr, ur, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::OpenAiResponses, 10_000,
        )
        .expect("responses iface");
        assert_eq!((pr, ur.as_str()), (WireProtocol::OpenAiResponses, "https://example.invalid/resp/v1"));

        let (pa, ua, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::AnthropicMessages, 10_000,
        )
        .expect("anthropic iface");
        assert_eq!((pa, ua.as_str()), (WireProtocol::AnthropicMessages, "https://example.invalid/ant"));

        let (pc, uc, _, _) = resolve_effective_target_for_entry(
            prov, None, WireProtocol::OpenAiChat, 10_000,
        )
        .expect("chat iface");
        assert_eq!((pc, uc.as_str()), (WireProtocol::OpenAiChat, "https://example.invalid/chat/v1"));
    }

    #[test]
    fn turn_limit_exclusion_and_rotation_window_filter_candidates() {
        let toml = r#"
version = 2
[providers.rot]
protocol = "openai-responses"
base_url = "https://example.invalid/rot/v1"
[providers.rot.models.m1]
exclude_at_estimated_turns = 95
[providers.rot.v3.account_rotation]
members = ["k1", "k2", "k3"]
period_ms = 1000
active_size = 1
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
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15301
endpoints = ["openai-responses"]
[servers.s1.routes.default]
tiers = [[{ provider = "rot", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let pid = ProviderId::parse("rot").expect("pid");
        let srv = manifest.server(&v4_ontology::sealed::ServerId::parse("s1").expect("sid")).expect("s1");
        let health = HealthStore::new();
        let pools = vec!["default".to_owned()];

        let w1 = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 10, 1_500);
        assert_eq!(w1[0].len(), 1);
        assert_eq!(w1[0][0].spec.key_alias, "k2");

        health.mark_key_cooldown(&pid, "k2", 60_000);
        let fallback = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 10, 1_500);
        assert_eq!(fallback[0].len(), 2, "falls back to healthy keys outside window");

        let excluded = expand_all_tiers_with_context(&manifest, srv, &health, &pools, 95, 1_500);
        assert!(excluded.is_empty(), "excluded at estimated_turns >= 95");

        assert!(is_turn_limit_400(400, r#"{"error":{"code":"session_turn_limit_exceeded"}}"#));
        assert!(!is_turn_limit_400(403, r#"{"error":{"code":"session_turn_limit_exceeded"}}"#));
    }

    #[test]
    fn effective_request_deadline_honors_longer_local_provider_timeout() {
        let toml = r#"
version = 2
[providers.loc]
protocol = "openai-chat"
base_url = "http://127.0.0.1:8100/v1"
local = true
timeout = 900000
models = ["m1"]
[providers.short]
protocol = "openai-chat"
base_url = "http://127.0.0.1:9/v1"
timeout = 30000
models = ["m1"]
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15302
endpoints = ["openai-responses"]
execution = { attempt_store = { residence_timeout_ms = 180000 } }
[servers.s1.routes.default]
tiers = [[{ provider = "loc", model = "m1" }]]
[servers.s1.routes.fast]
tiers = [[{ provider = "short", model = "m1" }]]
"#;
        let manifest = compile_manifest(toml);
        let srv = manifest.server(&v4_ontology::sealed::ServerId::parse("s1").expect("sid")).expect("s1");
        assert_eq!(effective_request_deadline_ms(&manifest, srv, &["default".to_owned()]), 900_000);
        assert_eq!(effective_request_deadline_ms(&manifest, srv, &["fast".to_owned()]), 180_000);
    }
}
