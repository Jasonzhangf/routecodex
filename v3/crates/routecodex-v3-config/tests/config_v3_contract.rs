// config_v3_contract integration tests for V3 native authoring and provider directory codec.
use routecodex_v3_config::{
    compile_v3_config_05_manifest, default_v3_config_path, parse_v3_config_02_authoring,
    resolve_v3_http_sse_keepalive_ms, V3ConfigStore, V3HubFixedNode, V3HubHookPhase,
    V3HubHookRequirement, V3ProviderDispositionStepManifest, V3ProviderErrorRetryMode,
    V3RouteTargetKind, V3SelectionStrategy, V3_DEFAULT_HTTP_SSE_KEEPALIVE_MS,
};
use std::fs;

#[test]
fn issue2f2ab62_internal_defaults_compile_with_supported_error_semantics() {
    // The shipped base intentionally has no servers/providers. Supply the existing
    // public consumer fixture, preserving the complete shipped Error authoring.
    let mut authoring = parse_v3_config_02_authoring(FULL_CONFIG).unwrap();
    authoring.error = routecodex_v3_config::internal::v3_internal_user_config_authoring().error;
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();
    assert!(matches!(
        &manifest.error.provider_error_default_path[..],
        [V3ProviderDispositionStepManifest::WaitRetry {
            retry_mode: V3ProviderErrorRetryMode::ReselectBeforeClientProjection,
            max_attempts: 1, backoff_ms: 0, ..
        }, V3ProviderDispositionStepManifest::Cooldown {
            duration_ms: Some(5000), ..
        }, V3ProviderDispositionStepManifest::Project { reason_code, public_code: None }]
            if reason_code == "provider_failure"
    ));
    let health_policy = routecodex_v3_config::internal::v3_internal_health_policy();
    assert_eq!(health_policy.initial_score_milli, 100);
    assert_eq!(health_policy.http_403_streak_threshold, 5);
    assert_eq!(health_policy.auth_quota_streak_threshold, 5);
    assert_eq!(health_policy.auth_quota_cooldown_ms, 3_600_000);
    assert_eq!(health_policy.auth_quota_score_delta_milli, -20);
    assert_eq!(health_policy.recoverable_streak_threshold, 5);
    assert_eq!(health_policy.recoverable_cooldown_ms, 3_600_000);
    assert_eq!(health_policy.tiered_stage1_cooldown_ms, 1_800_000);
    assert_eq!(health_policy.tiered_stage2_cooldown_ms, 3_600_000);
    assert_eq!(health_policy.provider_correlation_key_threshold, 11);
    assert_eq!(
        health_policy.provider_correlation_stage1_cooldown_ms,
        1_800_000
    );
    assert_eq!(
        health_policy.provider_correlation_stage2_cooldown_ms,
        3_600_000
    );
    assert_eq!(health_policy.recoverable_score_delta_milli, -5);
    assert_eq!(health_policy.rate_limit_short_cooldown_ms, 15_000);
    assert_eq!(health_policy.rate_limit_burst_threshold, 10);
    assert_eq!(health_policy.rate_limit_window_ms, 120_000);
    assert_eq!(health_policy.rate_limit_429_score_delta_milli, -30);
    assert_eq!(health_policy.success_recovery_delta_milli, 25);
    assert_eq!(health_policy.score_clamp_milli, [10, 150]);
}

#[test]
fn issue2f2ab62_rejects_retired_client_error_projection_policy() {
    for declaration in [
        "client_error_projection_policy = []",
        "client_error_projection_policy = [{ policy_id = 'retired', match = { reason_code = 'provider_failure' }, projection = { public_code = 'upstream_failure', message_mode = 'code_only' } }]",
    ] {
        let source = format!("version = 3\n[error]\n{declaration}\n");
        let error = parse_v3_config_02_authoring(&source).expect_err("retired policy must be rejected");
        assert!(error.to_string().contains("unknown field `client_error_projection_policy`"), "{error}");
    }
}

#[test]
fn issue2f2ab62_rejects_retired_project_status() {
    let source = "version = 3\n[error]\nprovider_error_default_path = [{ step = 'project', reason_code = 'provider_failure', status = 503 }]";
    let error = parse_v3_config_02_authoring(source).expect_err("retired status must be rejected");
    assert!(
        error.to_string().contains("unknown field `status`"),
        "{error}"
    );
}

#[test]
fn issue2f2ab62_rejects_retired_project_message_mode() {
    let source = "version = 3\n[error]\nprovider_error_default_path = [{ step = 'project', reason_code = 'provider_failure', message_mode = 'code_only' }]";
    let error =
        parse_v3_config_02_authoring(source).expect_err("retired message_mode must be rejected");
    assert!(
        error.to_string().contains("unknown field `message_mode`"),
        "{error}"
    );
}

const FULL_CONFIG: &str = r#"
version = 3

[features]
responses_direct = true
debug_events = true

[debug]
log_console = true
log_file = "/tmp/routecodex-v3.log"
snapshots = true
snapshot_stages = "client-request,provider-request"
snapshot_direct = false
dry_run = true
retention = { raw_requests = 10, raw_responses = 10 }

[error.policies.provider_unavailable]
action = "target_local_reselect"
cooldown_ms = 1000
max_attempts = 3

[servers.primary]
bind = "127.0.0.1"
port = 4444
routing_group = "primary"
endpoints = ["responses"]

[servers.secondary]
bind = "127.0.0.1"
port = 4445
routing_group = "secondary"
endpoints = ["responses"]

[providers.cc]
type = "responses"
base_url = "https://api.anyint.ai/openai/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key1", env = "CC_API_KEY" }] }
responses = { process = "chat", streaming = "always" }
concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
health = { enabled = true, failure_threshold = 3, cooldown_ms = 900000 }
provider_request_cleanup = { historical_fields = ["reasoning.encrypted_content"] }

[[providers.cc.semantic_error_policy]]
policy_id = "cc_200_diagnostic_zero_usage"

[providers.cc.semantic_error_policy.match]
http_status = 200

[providers.cc.semantic_error_policy.match.sse]
finish_reason = "stop"
usage_total_tokens = 0
content_contains_any = ["provider diagnostic text"]

[providers.cc.semantic_error_policy.action]
kind = "periodic_recovery"
reason_code = "provider_diagnostic_zero_usage"
retry_mode = "reselect_before_client_projection"
cooldown_ms = 300000
disable_scope = "provider_model"

[providers.cc.models."gpt-5.5"]
wire_name = "gpt-5.5"
aliases = ["cc-gpt-5.6"]
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true
thinking = "low"
max_tokens = 64000
max_context_tokens = 200000

[providers.asxs]
type = "responses"
base_url = "https://api.asxs.top/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [
  { alias = "crsa", env = "ASXS_CRSA_API_KEY" },
  { alias = "crsb", env = "ASXS_CRSB_API_KEY" }
] }
responses = { process = "chat", streaming = "always" }

[providers.asxs.models."gpt-5.5"]
wire_name = "gpt-5.5"
aliases = ["asxs-gpt-5.6"]
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true

[forwarders."fwd.gpt-5.6"]
model = "gpt-5.6"
aliases = ["gpt-latest"]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "cc", model = "gpt-5.5", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "asxs", model = "gpt-5.5", key = "crsa", priority = 2 }
]

[forwarders."nested.gpt-5.6"]
model = "gpt-5.6"
selection = { strategy = "round_robin" }
targets = [{ kind = "forwarder", id = "fwd.gpt-5.6" }]

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "fwd.gpt-5.6", priority = 1 }]

[route_groups.primary.pools.search]
selection = { strategy = "weighted" }
match = { precedence = 10, entry_protocol = "responses", models = ["gpt-5.6"], required_capabilities = ["tools"], min_input_tokens = 1, max_input_tokens = 200000 }
targets = [
  { kind = "provider_model", provider = "cc", model = "gpt-5.5", weight = 70 },
  { kind = "provider_model", provider = "asxs", model = "gpt-5.5", weight = 30 }
]

[route_groups.secondary.pools.default]
selection = { strategy = "round_robin" }
targets = [
  { kind = "provider_model", provider = "cc", model = "gpt-5.5" },
  { kind = "provider_model", provider = "asxs", model = "gpt-5.5" }
]
"#;

#[test]
fn omitted_server_endpoints_enable_all_hub_v1_entry_protocols() {
    let parsed = parse_v3_config_02_authoring(
        r#"
version = 3
[servers.default]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[route_groups.default.pools.default]
targets = []
"#,
    )
    .expect("minimal config with omitted endpoints must parse");
    assert_eq!(
        parsed.servers["default"].endpoints,
        ["responses", "anthropic", "gemini", "openai_chat"]
    );
}

#[test]
fn provider_priority_schedule_rejects_unknown_provider_in_native_config() {
    let invalid = FULL_CONFIG.replace(
        "routing_group = \"primary\"\nendpoints = [\"responses\"]",
        "routing_group = \"primary\"\nendpoints = [\"responses\"]\n[servers.primary.provider_priority_schedule]\n[[servers.primary.provider_priority_schedule.providers]]\nprovider = \"missing\"\npeak_tier = 1\noff_peak_tier = 1",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(error
        .to_string()
        .contains("provider_priority_schedule references unknown provider missing"));
}

#[test]
fn provider_priority_schedule_rejects_tier_missing_from_native_route_pool() {
    let invalid = FULL_CONFIG.replace(
        "routing_group = \"primary\"\nendpoints = [\"responses\"]",
        "routing_group = \"primary\"\nendpoints = [\"responses\"]\n[servers.primary.provider_priority_schedule]\n[[servers.primary.provider_priority_schedule.providers]]\nprovider = \"cc\"\npeak_tier = 2\noff_peak_tier = 1",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("provider cc peak tier 2 exceeds route pool search tier count 1"),
        "{error}"
    );
}

#[test]
fn provider_priority_schedule_accepts_tiers_present_in_every_native_route_pool() {
    let valid = FULL_CONFIG.replace(
        "routing_group = \"primary\"\nendpoints = [\"responses\"]",
        "routing_group = \"primary\"\nendpoints = [\"responses\"]\n[servers.primary.provider_priority_schedule]\n[[servers.primary.provider_priority_schedule.providers]]\nprovider = \"cc\"\npeak_tier = 1\noff_peak_tier = 1",
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&valid).unwrap())
        .expect("tiers present in every route pool containing cc must compile");
}

#[test]
fn zero_sse_first_frame_timeout_is_rejected_at_config_owner() {
    let invalid = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\" }\nsse_first_frame_timeout_ms = 0",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(error
        .to_string()
        .contains("sse_first_frame_timeout_ms must be non-zero"));
}

#[test]
fn provider_request_timeout_must_cover_sse_first_frame_timeout() {
    let invalid = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\" }\nrequest_timeout_ms = 60000\nsse_first_frame_timeout_ms = 90000",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(error
        .to_string()
        .contains("sse_first_frame_timeout_ms must not exceed request_timeout_ms"));
}

#[test]
fn remote_provider_first_byte_timeout_above_60_seconds_is_rejected() {
    let invalid = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\" }\nrequest_timeout_ms = 300000\nsse_first_frame_timeout_ms = 120000",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("60000ms remote first-byte budget"),
        "{error}"
    );
}

#[test]
fn remote_provider_may_keep_a_total_request_budget_above_60_seconds() {
    let valid = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\" }\nrequest_timeout_ms = 300000\nsse_first_frame_timeout_ms = 60000",
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&valid).unwrap())
        .expect("only the first-byte budget is capped; the whole-request budget may stay longer");
}

#[test]
fn declared_local_provider_may_exceed_the_remote_first_byte_budget() {
    let valid = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\" }\nlocal = true\nrequest_timeout_ms = 900000\nsse_first_frame_timeout_ms = 900000",
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&valid).unwrap())
        .expect("a provider declared local may keep a longer first-byte budget");
}

#[test]
fn remote_provider_rejects_local_concurrency_wait_and_backoff_ladder() {
    let invalid_wait = FULL_CONFIG.replace(
        "concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }",
        "concurrency = { max_in_flight = 2, acquire_timeout_ms = 60000, stale_lease_ms = 300000, wait_until_slot = true }",
    );
    let err = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid_wait).unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("requires local = true"), "{err}");

    let invalid_ladder = FULL_CONFIG.replace(
        "concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }",
        "concurrency = { max_in_flight = 2, acquire_timeout_ms = 60000, stale_lease_ms = 300000, backoff_ladder_ms = [15000, 35000] }",
    );
    let err = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid_ladder).unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("requires local = true"), "{err}");
}

#[test]
fn local_provider_validates_concurrency_backoff_ladder_and_accepts_valid_values() {
    let empty_ladder = FULL_CONFIG.replace(
        "concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }",
        "local = true\nconcurrency = { max_in_flight = 4, acquire_timeout_ms = 60000, stale_lease_ms = 300000, wait_until_slot = true, backoff_ladder_ms = [] }",
    );
    let err = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&empty_ladder).unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("must be non-empty"), "{err}");

    let zero_ladder = FULL_CONFIG.replace(
        "concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }",
        "local = true\nconcurrency = { max_in_flight = 4, acquire_timeout_ms = 60000, stale_lease_ms = 300000, wait_until_slot = true, backoff_ladder_ms = [15000, 0] }",
    );
    let err = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&zero_ladder).unwrap())
        .unwrap_err();
    assert!(err.to_string().contains("positive millisecond"), "{err}");

    let valid = FULL_CONFIG.replace(
        "concurrency = { max_in_flight = 8, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }",
        "local = true\nconcurrency = { max_in_flight = 4, acquire_timeout_ms = 60000, stale_lease_ms = 300000, waitUntilSlot = true, backoffLadderMs = [15000, 35000, 69000] }",
    );
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&valid).unwrap())
        .expect("valid local concurrency config");
    let concurrency = manifest.providers["cc"]
        .concurrency
        .as_ref()
        .expect("concurrency present");
    assert!(concurrency.wait_until_slot);
    assert_eq!(
        concurrency.backoff_ladder_ms.as_deref(),
        Some(&[15_000, 35_000, 69_000][..])
    );
}

#[test]
fn http_sse_keepalive_config_defaults_when_canonical_environment_input_is_absent() {
    assert_eq!(
        resolve_v3_http_sse_keepalive_ms(None, None).unwrap(),
        V3_DEFAULT_HTTP_SSE_KEEPALIVE_MS
    );
}

#[test]
fn http_sse_keepalive_config_accepts_the_canonical_explicit_value() {
    assert_eq!(
        resolve_v3_http_sse_keepalive_ms(Some("25"), None).unwrap(),
        25
    );
}

#[test]
fn http_sse_keepalive_config_rejects_empty_malformed_zero_and_legacy_values() {
    for invalid in ["", " ", "abc", "0"] {
        let error = resolve_v3_http_sse_keepalive_ms(Some(invalid), None).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS"),
            "{error}"
        );
    }
    for (primary, legacy) in [(None, Some("25")), (Some("25"), Some("25"))] {
        let error = resolve_v3_http_sse_keepalive_ms(primary, legacy).unwrap_err();
        assert!(error.to_string().contains("not supported"), "{error}");
    }
}

#[test]
fn parses_full_config_v3_without_interpreting_targets() {
    let authoring = parse_v3_config_02_authoring(FULL_CONFIG).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();

    assert_eq!(manifest.version, 3);
    assert_eq!(manifest.features.get("tool_thinking"), Some(&false));
    assert_eq!(manifest.servers.len(), 2);
    assert_eq!(manifest.servers["primary"].port, 4444);
    assert_eq!(manifest.servers["secondary"].port, 4445);
    assert_eq!(manifest.providers.len(), 2);
    assert_eq!(
        manifest.providers["cc"].sse_first_frame_timeout_ms,
        Some(30_000),
        "omitted provider SSE timeout must compile to the documented 30s default"
    );
    assert_eq!(
        manifest.providers["cc"].models["gpt-5.5"].wire_name,
        "gpt-5.5"
    );
    assert_eq!(
        manifest.providers["cc"].models["gpt-5.5"].aliases,
        vec!["cc-gpt-5.6"]
    );
    assert_eq!(manifest.providers["asxs"].auth.entries.len(), 2);
    assert_eq!(
        manifest.providers["cc"]
            .health
            .as_ref()
            .expect("health declaration")
            .failure_threshold,
        3
    );
    assert_eq!(
        manifest.providers["cc"]
            .provider_request_cleanup
            .historical_fields,
        vec!["reasoning.encrypted_content"]
    );

    let forwarder = &manifest.forwarders["fwd.gpt-5.6"];
    assert_eq!(forwarder.selection.strategy, V3SelectionStrategy::Priority);
    assert_eq!(forwarder.targets.len(), 2);
    assert_eq!(forwarder.targets[0].provider.as_deref(), Some("cc"));
    assert_eq!(
        manifest.forwarders["nested.gpt-5.6"].targets[0]
            .id
            .as_deref(),
        Some("fwd.gpt-5.6")
    );
    assert!(manifest.debug.dry_run);
    assert_eq!(
        manifest.debug.snapshot_stages.as_deref(),
        Some("client-request,provider-request")
    );
    assert!(
        !manifest.debug.snapshot_direct,
        "explicit snapshot_direct=false must disable Direct sample persistence"
    );
    assert!(
        !manifest.debug.codex_samples,
        "Config compilation cannot authorize live Codex-sample persistence"
    );
    assert_eq!(
        manifest.error.policies["provider_unavailable"].max_attempts,
        Some(3)
    );
    let provider_error_policy = &manifest.error.provider_error_action_policy[0];
    assert_eq!(
        provider_error_policy.policy_id,
        "cc_200_diagnostic_zero_usage"
    );
    assert_eq!(
        provider_error_policy.scope.provider_id.as_deref(),
        Some("cc")
    );
    assert_eq!(
        provider_error_policy.scope.provider_type.as_deref(),
        Some("responses")
    );
    assert_eq!(provider_error_policy.matcher.http_status, Some(200));
    assert_eq!(
        provider_error_policy.matcher.finish_reason.as_deref(),
        Some("stop")
    );
    assert_eq!(provider_error_policy.matcher.usage_total_tokens, Some(0));
    assert_eq!(
        provider_error_policy.action.kind.as_str(),
        "periodic_recovery"
    );
    assert_eq!(provider_error_policy.action.cooldown_ms, Some(300000));

    let route_target = &manifest.route_groups["primary"].pools["default"].targets[0];
    assert_eq!(route_target.kind, V3RouteTargetKind::Forwarder);
    assert_eq!(route_target.id.as_deref(), Some("fwd.gpt-5.6"));
    assert!(
        route_target.provider.is_none(),
        "config compiler must not interpret a forwarder into a provider"
    );
    let pool_match = manifest.route_groups["primary"].pools["search"]
        .match_rule
        .as_ref()
        .expect("typed pool match declaration");
    assert_eq!(pool_match.models, vec!["gpt-5.6"]);
    assert_eq!(pool_match.required_capabilities, vec!["tools"]);
    assert_eq!(pool_match.precedence, 10);
    assert_eq!(pool_match.entry_protocol.as_deref(), Some("responses"));
}

#[test]
fn model_context_window_defaults_to_200k_when_omitted() {
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap()).unwrap();

    assert_eq!(
        manifest.providers["asxs"].models["gpt-5.5"].max_context_tokens,
        Some(200_000)
    );
    assert_eq!(
        manifest.providers["cc"].models["gpt-5.5"].max_context_tokens,
        Some(200_000)
    );
}

#[test]
fn explicit_codex_samples_authorization_survives_config_v3_parse_and_compile() {
    let source = FULL_CONFIG.replace("[debug]\n", "[debug]\ncodex_samples = true\n");
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap())
        .expect("explicit debug sample authorization must compile");

    assert!(manifest.debug.codex_samples);
}

#[test]
fn web_search_execution_mode_compiles_as_explicit_model_truth() {
    let source = r#"
version = 3

[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"

[providers.native]
type = "responses"
base_url = "http://native.invalid/v1"
default_model = "gpt-native"
auth = { type = "api_key", entries = [{ alias = "key", env = "NATIVE_KEY" }] }
[providers.native.models.gpt-native]
capabilities = ["text", "tools", "web_search"]
web_search_execution_mode = "native_remote_search_tool_mix"

[providers.local]
type = "openai_chat"
base_url = "http://local.invalid/v1"
default_model = "local-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "LOCAL_KEY" }] }
[providers.local.models.local-model]
capabilities = ["text", "tools", "web_search"]
web_search_execution_mode = "native_remote_search_search_only"

[providers.plain]
type = "openai_chat"
base_url = "http://plain.invalid/v1"
default_model = "plain-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "PLAIN_KEY" }] }
[providers.plain.models.plain-model]
capabilities = ["text", "tools", "web_search"]

[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "native", model = "gpt-native", priority = 1 },
  { kind = "provider_model", provider = "local", model = "local-model", priority = 2 },
  { kind = "provider_model", provider = "plain", model = "plain-model", priority = 3 }
]
"#;

    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("explicit web-search execution modes must compile");

    // server.test omits endpoints, so every registered entry protocol is enabled by default.
    assert_eq!(
        manifest.servers["test"].endpoints,
        ["responses", "anthropic", "gemini", "openai_chat"]
    );

    assert_eq!(
        manifest.servers["test"].endpoints,
        ["responses", "anthropic", "gemini", "openai_chat"]
    );

    assert_eq!(
        manifest.providers["native"].models["gpt-native"]
            .web_search_execution_mode
            .as_str(),
        "native_remote_search_tool_mix"
    );
    assert_eq!(
        manifest.providers["local"].models["local-model"]
            .web_search_execution_mode
            .as_str(),
        "native_remote_search_search_only"
    );
    assert_eq!(
        manifest.providers["plain"].models["plain-model"]
            .web_search_execution_mode
            .as_str(),
        "none",
        "web_search capability alone must not infer native or ServerTool execution"
    );
}

#[test]
fn context_token_estimate_scale_defaults_to_10000_and_rejects_out_of_range_values() {
    let source = r#"
version = 3

[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"

[providers.default_scale]
type = "responses"
base_url = "http://default.invalid/v1"
default_model = "default-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "DEFAULT_KEY" }] }
[providers.default_scale.models.default-model]
capabilities = ["text"]

[providers.low_scale]
type = "responses"
base_url = "http://low.invalid/v1"
default_model = "low-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "LOW_KEY" }] }
[providers.low_scale.models.low-model]
capabilities = ["text"]
context_token_estimate_scale_bps = 10000

[providers.high_scale]
type = "responses"
base_url = "http://high.invalid/v1"
default_model = "high-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "HIGH_KEY" }] }
[providers.high_scale.models.high-model]
capabilities = ["text"]
context_token_estimate_scale_bps = 100000

[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "default_scale", model = "default-model", priority = 1 },
  { kind = "provider_model", provider = "low_scale", model = "low-model", priority = 2 },
  { kind = "provider_model", provider = "high_scale", model = "high-model", priority = 3 }
]
"#;

    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("valid scale and omitted default must compile");
    assert_eq!(
        manifest.providers["default_scale"].models["default-model"]
            .context_token_estimate_scale_bps,
        10_000
    );
    assert_eq!(
        manifest.providers["low_scale"].models["low-model"].context_token_estimate_scale_bps,
        10000
    );

    let low_only = source.replace(
        "[providers.high_scale]\ntype = \"responses\"\nbase_url = \"http://high.invalid/v1\"\ndefault_model = \"high-model\"\nauth = { type = \"api_key\", entries = [{ alias = \"key\", env = \"HIGH_KEY\" }] }\n[providers.high_scale.models.high-model]\ncapabilities = [\"text\"]\ncontext_token_estimate_scale_bps = 100001\n",
        "",
    );
    let low_only = low_only.replace(
        "context_token_estimate_scale_bps = 10000",
        "context_token_estimate_scale_bps = 9999",
    );
    let low_error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&low_only).unwrap())
        .expect_err("scale below 10000 must fail config compilation");
    assert!(
        low_error
            .to_string()
            .contains("context_token_estimate_scale_bps must be between 10000 and 100000"),
        "unexpected low-scale error: {low_error}"
    );

    let high_only = source.replace(
        "[providers.low_scale]\ntype = \"responses\"\nbase_url = \"http://low.invalid/v1\"\ndefault_model = \"low-model\"\nauth = { type = \"api_key\", entries = [{ alias = \"key\", env = \"LOW_KEY\" }] }\n[providers.low_scale.models.low-model]\ncapabilities = [\"text\"]\ncontext_token_estimate_scale_bps = 9999\n",
        "",
    );
    let high_only = high_only.replace(
        "context_token_estimate_scale_bps = 100000",
        "context_token_estimate_scale_bps = 100001",
    );
    let high_error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&high_only).unwrap())
            .expect_err("scale above 100000 must fail config compilation");
    assert!(
        high_error
            .to_string()
            .contains("context_token_estimate_scale_bps must be between 10000 and 100000"),
        "unexpected high-scale error: {high_error}"
    );
}

#[test]
fn retired_hosted_search_modes_do_not_restrict_shared_model_names() {
    let source = r#"
version = 3

[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"

[providers.alpha]
type = "openai_chat"
base_url = "http://alpha.invalid/v1"
default_model = "shared-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "ALPHA_KEY" }] }
[providers.alpha.models.shared-model]
capabilities = ["text", "tools", "web_search"]
web_search_execution_mode = "native_remote_search_search_only"

[providers.beta]
type = "openai_chat"
base_url = "http://beta.invalid/v1"
default_model = "shared-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "BETA_KEY" }] }
[providers.beta.models.shared-model]
capabilities = ["text", "tools"]
web_search_execution_mode = "native_remote_search_tool_mix"

[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "alpha", model = "shared-model", priority = 1 },
  { kind = "provider_model", provider = "beta", model = "shared-model", priority = 2 }
]
"#;
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("legacy remote search modes must not constrain provider configuration");
    assert!(manifest.providers["alpha"]
        .models
        .contains_key("shared-model"));
    assert!(manifest.providers["beta"]
        .models
        .contains_key("shared-model"));
}

#[test]
fn omitted_snapshot_direct_preserves_config_compatibility() {
    let source = FULL_CONFIG.replace("snapshot_direct = false\n", "");
    let authoring = parse_v3_config_02_authoring(&source).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();

    assert!(
        manifest.debug.snapshot_direct,
        "config authoring that omits snapshot_direct must preserve prior full-capture semantics"
    );
    assert!(
        !manifest.debug.codex_samples,
        "per-start CLI/lifecycle authorization must remain absent after Config compilation"
    );
}

#[test]
fn tool_thinking_compiled_feature_preserves_explicit_global_toggle() {
    let enabled = FULL_CONFIG.replace("[features]\n", "[features]\ntool_thinking = true\n");
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&enabled).unwrap()).unwrap();
    assert_eq!(manifest.features.get("tool_thinking"), Some(&true));
}

#[test]
fn compact_native_hub_v1_authoring_derives_closed_internal_defaults() {
    let compact = FULL_CONFIG.replacen(
        "version = 3\n",
        "version = 3\n\n[pipelines.hub_v1]\nskeleton = \"hub_v1\"\n",
        1,
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&compact).unwrap()).unwrap();

    let hub_v1 = manifest
        .hub_v1
        .as_ref()
        .expect("compact native V3 authoring must derive the closed Hub V1 pipeline");
    assert_eq!(
        hub_v1.hooks.len(),
        V3HubFixedNode::ALL.len() * V3HubHookPhase::ALL.len()
    );
    assert_eq!(hub_v1.entry_protocol_bindings.len(), 4);
    let responses = hub_v1
        .entry_protocol_bindings
        .iter()
        .find(|binding| binding.entry_protocol == "responses")
        .expect("responses binding");
    assert_eq!(responses.execution_mode.as_str(), "direct");
    assert_eq!(
        responses.runtime_owner_symbol.as_deref(),
        Some(
            "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug"
        )
    );
    let anthropic = hub_v1
        .entry_protocol_bindings
        .iter()
        .find(|binding| binding.entry_protocol == "anthropic")
        .expect("anthropic binding");
    assert_eq!(anthropic.execution_mode.as_str(), "direct");
    assert_eq!(
        anthropic.runtime_owner_symbol.as_deref(),
        Some("execute_v3_anthropic_direct_server_outcome")
    );
    assert_eq!(
        anthropic.runtime_owner_path.as_deref(),
        Some("v3/crates/routecodex-v3-server/src/executors.rs")
    );
    let gemini = hub_v1
        .entry_protocol_bindings
        .iter()
        .find(|binding| binding.entry_protocol == "gemini")
        .expect("gemini binding");
    assert_eq!(gemini.execution_mode.as_str(), "direct");
    assert_eq!(
        gemini.runtime_owner_symbol.as_deref(),
        Some("execute_v3_gemini_direct_server_outcome")
    );
    assert_eq!(
        gemini.runtime_owner_path.as_deref(),
        Some("v3/crates/routecodex-v3-server/src/executors.rs")
    );

    let execution = manifest.servers["primary"]
        .execution
        .as_ref()
        .expect("compact native V3 authoring must derive closed server execution policy");
    assert_eq!(execution.allowed_modes, vec!["direct", "relay"]);
    assert_eq!(execution.attempt_store.attempt_max_bytes, 64 * 1024 * 1024);
    assert_eq!(execution.attempt_store.attempt_max_frames, 262_144);
    assert_eq!(execution.attempt_store.request_max_bytes, 64 * 1024 * 1024);
    assert_eq!(execution.attempt_store.process_max_bytes, 512 * 1024 * 1024);
    assert_eq!(execution.attempt_store.residence_timeout_ms, 600_000);
}

#[test]
fn explicit_same_protocol_relay_is_preserved() {
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, HUB_V1_DECLARATION, HUB_V1_SERVER_EXECUTION
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap();
    let hub = manifest.hub_v1.as_ref().expect("hub_v1 declaration");
    for protocol in ["anthropic", "gemini"] {
        let binding = hub
            .entry_protocol_bindings
            .iter()
            .find(|binding| binding.entry_protocol == protocol)
            .expect("explicit Relay binding");
        assert_eq!(binding.execution_mode.as_str(), "relay");
        let expected_owner = match protocol {
            "anthropic" => (
                "execute_v3_anthropic_relay_runtime_with_default_transport",
                "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs",
            ),
            "gemini" => (
                "execute_v3_gemini_relay_runtime_with_default_transport",
                "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs",
            ),
            _ => unreachable!("closed native protocols"),
        };
        assert_eq!(
            binding.runtime_owner_symbol.as_deref(),
            Some(expected_owner.0)
        );
        assert_eq!(
            binding.runtime_owner_path.as_deref(),
            Some(expected_owner.1)
        );
    }
}

#[test]
fn server_execution_attempt_store_compiles_explicit_policy() {
    let explicit_execution = HUB_V1_SERVER_EXECUTION.replacen(
        "allowed_transports = [\"json\", \"sse\"]",
        "allowed_transports = [\"json\", \"sse\"]\nattempt_store = { request_max_attempts = 7, attempt_max_bytes = 1024, attempt_max_frames = 16, request_max_bytes = 2048, process_max_bytes = 4096, residence_timeout_ms = 5000 }",
        1,
    );
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, HUB_V1_DECLARATION, explicit_execution
    );
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap())
        .expect("explicit attempt-store policy must compile");
    let policy = &manifest.servers["primary"]
        .execution
        .as_ref()
        .expect("primary execution policy")
        .attempt_store;

    assert_eq!(policy.attempt_max_bytes, 1024);
    assert_eq!(policy.attempt_max_frames, 16);
    assert_eq!(policy.request_max_bytes, 2048);
    assert_eq!(policy.process_max_bytes, 4096);
    assert_eq!(policy.residence_timeout_ms, 5000);
}

#[test]
fn legacy_request_attempt_count_does_not_limit_or_reject_configuration() {
    let execution = HUB_V1_SERVER_EXECUTION.replacen(
        "allowed_transports = [\"json\", \"sse\"]",
        "allowed_transports = [\"json\", \"sse\"]\nattempt_store = { request_max_attempts = 0 }",
        1,
    );
    let source = format!("{}\n{}\n{}", FULL_CONFIG, HUB_V1_DECLARATION, execution);
    let authoring = parse_v3_config_02_authoring(&source).unwrap();
    assert!(compile_v3_config_05_manifest(authoring).is_ok());
}

#[test]
fn server_execution_attempt_store_rejects_zero_and_inverted_limits() {
    let invalid_policies = [
        "attempt_store = { attempt_max_bytes = 0 }",
        "attempt_store = { attempt_max_frames = 0 }",
        "attempt_store = { request_max_bytes = 0 }",
        "attempt_store = { process_max_bytes = 0 }",
        "attempt_store = { residence_timeout_ms = 0 }",
        "attempt_store = { attempt_max_bytes = 2048, request_max_bytes = 1024 }",
        "attempt_store = { request_max_bytes = 4096, process_max_bytes = 2048 }",
    ];

    for invalid_policy in invalid_policies {
        let execution = HUB_V1_SERVER_EXECUTION.replacen(
            "allowed_transports = [\"json\", \"sse\"]",
            &format!("allowed_transports = [\"json\", \"sse\"]\n{invalid_policy}"),
            1,
        );
        let raw = format!("{}\n{}\n{}", FULL_CONFIG, HUB_V1_DECLARATION, execution);
        let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap())
            .expect_err("invalid attempt-store policy must fail");
        assert!(
            error.to_string().contains("attempt_store"),
            "unexpected error for {invalid_policy}: {error}"
        );
    }
}

#[test]
fn server_execution_attempt_store_rejects_unknown_fields() {
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG,
        HUB_V1_DECLARATION,
        HUB_V1_SERVER_EXECUTION.replacen(
            "allowed_transports = [\"json\", \"sse\"]",
            "allowed_transports = [\"json\", \"sse\"]\nattempt_store = { unknown_limit = 1 }",
            1,
        )
    );
    let error = parse_v3_config_02_authoring(&raw)
        .expect_err("unknown attempt-store authoring field must fail");
    assert!(error.to_string().contains("unknown field `unknown_limit`"));
}

#[test]
fn rejects_recursive_forwarder_cycle() {
    let invalid = FULL_CONFIG.replace(
        "targets = [{ kind = \"forwarder\", id = \"fwd.gpt-5.6\" }]",
        "targets = [{ kind = \"forwarder\", id = \"nested.gpt-5.6\" }]",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(error.to_string().contains("contains cycle"));
}

#[test]
fn rejects_unknown_auth_alias_and_ambiguous_model_alias() {
    let bad_key = FULL_CONFIG.replace("key = \"key1\"", "key = \"missing\"");
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&bad_key).unwrap()).unwrap_err();
    assert!(error.to_string().contains("unknown auth alias missing"));

    let ambiguous = FULL_CONFIG.replace("aliases = [\"cc-gpt-5.6\"]", "aliases = [\"gpt-5.5\"]");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&ambiguous).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("ambiguous model name gpt-5.5"));
}

#[test]
fn published_manifest_is_declaration_only_and_deterministic() {
    let first =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap()).unwrap();
    let second =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.servers.len(), 2);
}

#[test]
fn memory_raw_capture_is_disabled_by_default_and_validated_when_enabled() {
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap()).unwrap();
    assert!(!manifest.memory_raw_capture.enabled);
    assert_eq!(
        manifest.memory_raw_capture.output_contract,
        "responses.output_text"
    );

    let enabled = format!(
        r#"
{FULL_CONFIG}
[memory_raw_capture]
enabled = true
project_root = "/tmp/routecodex-memory"
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&enabled).unwrap()).unwrap();
    assert!(manifest.memory_raw_capture.enabled);
    assert_eq!(
        manifest.memory_raw_capture.project_root,
        std::path::PathBuf::from("/tmp/routecodex-memory")
    );

    let relative = enabled.replace(
        "project_root = \"/tmp/routecodex-memory\"",
        "project_root = \"./relative\"",
    );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&relative).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("absolute path"));

    let bad_contract = enabled.replace("output_contract", "output_contract_placeholder");
    let bad_contract = bad_contract.replace("output_contract_placeholder = \"placeholder\"\n", "");
    let bad_contract = format!("{bad_contract}\noutput_contract = \"chat.text\"\n");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&bad_contract).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("responses.output_text"));
}

#[test]
fn rejects_duplicate_listener_empty_default_and_no_enabled_server() {
    let duplicate = FULL_CONFIG.replace("port = 4445", "port = 4444");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&duplicate).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("share listen address"));

    let empty_default = FULL_CONFIG.replace(
        "targets = [{ kind = \"forwarder\", id = \"fwd.gpt-5.6\", priority = 1 }]",
        "targets = []",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&empty_default).unwrap())
            .unwrap_err();
    assert!(error.to_string().contains("default pool is empty"));

    let disabled = FULL_CONFIG
        .replace(
            "[servers.primary]\n",
            "[servers.primary]\nenabled = false\n",
        )
        .replace(
            "[servers.secondary]\n",
            "[servers.secondary]\nenabled = false\n",
        );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&disabled).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("at least one enabled server"));
}

#[test]
fn admin_webui_is_compiled_into_registry_not_manifest_and_duplicates_fail() {
    let with_admin = format!(
        r#"
{FULL_CONFIG}
[admin_webui]
enabled = true
bind = "127.0.0.1"
port = 4446
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&with_admin).unwrap()).unwrap();
    assert_eq!(manifest.servers.len(), 2);

    let duplicate = format!(
        r#"
{FULL_CONFIG}
[admin_webui]
enabled = true
bind = "127.0.0.1"
port = 4444
"#
    );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&duplicate).unwrap())
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("admin_webui shares listen address"));
}

#[test]
fn rejects_invalid_auth_handle_shapes_and_unknown_forwarder() {
    let empty_env = FULL_CONFIG.replace("env = \"CC_API_KEY\"", "env = \"\"");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&empty_env).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("secret handle name"));

    let unknown = FULL_CONFIG.replace(
        "id = \"fwd.gpt-5.6\", priority",
        "id = \"missing.forwarder\", priority",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&unknown).unwrap()).unwrap_err();
    assert!(error
        .to_string()
        .contains("unknown forwarder missing.forwarder"));
}

#[test]
fn requires_default_pool_for_every_route_group() {
    let invalid = FULL_CONFIG.replace(
        "[route_groups.secondary.pools.default]",
        "[route_groups.secondary.pools.coding]",
    );
    let authoring = parse_v3_config_02_authoring(&invalid).unwrap();
    let error = compile_v3_config_05_manifest(authoring).unwrap_err();
    assert!(error.to_string().contains("must define default pool"));
}

#[test]
fn route_object_binding_compiles_and_compact_pool_stays_independent() {
    let configured = FULL_CONFIG
        .replace(
            "[route_groups.primary.pools.default]\nselection",
            "[route_groups.primary]\ncompact_route_object = \"compact-default\"\n\n[route_groups.primary.pools.default]\nselection",
        )
        .replace(
            "[route_groups.primary.pools.search]\nselection",
            "[route_groups.primary.pools.compact]\nroute_object = \"compact-default\"\nselection = { strategy = \"priority\" }\nmatch = { precedence = 5, entry_protocol = \"responses\" }\ntargets = [{ kind = \"provider_model\", provider = \"cc\", model = \"gpt-5.5\", priority = 1 }]\n\n[route_groups.primary.pools.search]\nselection",
        )
        .replace(
            "[route_groups.secondary.pools.default]",
            "[[route_groups.primary.route_policies]]\nid = \"compact-purpose\"\nprecedence = 10\ncondition = { kind = \"current_compaction\" }\naction = { select_route_pool = \"compact\" }\n\n[route_groups.secondary.pools.default]",
        );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&configured).unwrap())
            .expect("compact route object must compile to the independent compact pool");
    let group = &manifest.route_groups["primary"];
    assert_eq!(
        group.compact_route_object.as_deref(),
        Some("compact-default")
    );
    assert_eq!(
        group.pools["compact"].route_object.as_deref(),
        Some("compact-default")
    );
    assert_eq!(
        group.route_pool_for_object("compact-default"),
        Some("compact")
    );
    assert_eq!(group.compact_route_pool(), Some("compact"));
    assert_eq!(group.route_policies[0].id, "compact-purpose");
    assert_eq!(group.route_policies[0].action.select_route_pool, "compact");
}

#[test]
fn rejects_unknown_fields_and_secret_literals() {
    let unknown = FULL_CONFIG.replace(
        "routing_group = \"primary\"",
        "routing_group = \"primary\"\nunknown_server_field = true",
    );
    assert!(parse_v3_config_02_authoring(&unknown).is_err());

    let secret = FULL_CONFIG.replace("env = \"CC_API_KEY\"", "env = \"sk-secret-value\"");
    let authoring = parse_v3_config_02_authoring(&secret).unwrap();
    assert!(compile_v3_config_05_manifest(authoring).is_err());
}

#[test]
fn validates_provider_error_policy_manifest_rules() {
    let missing_scope = format!(
        r#"{FULL_CONFIG}

[[error.provider_error_action_policy]]
policy_id = "global_unscoped_text_matcher"

[error.provider_error_action_policy.match]
content_contains_any = ["provider diagnostic text"]

[error.provider_error_action_policy.action]
kind = "recoverable_no_penalty"
reason_code = "provider_diagnostic"
retry_mode = "reselect_before_client_projection"
"#
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&missing_scope).unwrap())
            .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("text matcher requires provider-specific scope"),
        "{error}"
    );

    let missing_cooldown = FULL_CONFIG.replace("cooldown_ms = 300000\n", "");
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&missing_cooldown).unwrap())
            .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("periodic_recovery requires cooldown_ms"),
        "{error}"
    );

    let secret_text = FULL_CONFIG.replace("provider diagnostic text", "sk-secret-value");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&secret_text).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("content matcher"), "{error}");
}

#[test]
fn compiles_manifest_disposition_path_and_rejects_invalid_step_order() {
    let path_config = format!(
        r#"{FULL_CONFIG}

[[error.provider_error_action_policy]]
policy_id = "subscription_invalid_global"

[error.provider_error_action_policy.match]
http_status = 401
provider_code = "missing_token"

[[error.provider_error_action_policy.path]]
step = "wait_retry"
retry_mode = "reselect_before_client_projection"
max_attempts = 3
backoff_ms = 100

[[error.provider_error_action_policy.path]]
step = "cooldown"
scope = "provider_instance"
duration_ms = 3600000
provider_global_failure = true

[[error.provider_error_action_policy.path]]
step = "project"
reason_code = "subscription_invalid_without_token"
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&path_config).unwrap()).unwrap();
    let policy = manifest
        .error
        .provider_error_action_policy
        .iter()
        .find(|policy| policy.policy_id == "subscription_invalid_global")
        .unwrap();
    assert_eq!(policy.path.len(), 3);
    assert!(policy.action.provider_global_failure);

    let ambiguous = path_config.replacen(
        "[[error.provider_error_action_policy.path]]",
        "[error.provider_error_action_policy.action]\nkind = \"periodic_recovery\"\nreason_code = \"ambiguous\"\nretry_mode = \"none\"\ncooldown_ms = 3600000\n\n[[error.provider_error_action_policy.path]]",
        1,
    );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&ambiguous).unwrap())
        .unwrap_err();
    assert!(
        error.to_string().contains("both action and path"),
        "{error}"
    );

    let invalid = path_config.replace(
        "step = \"cooldown\"\nscope = \"provider_instance\"\nduration_ms = 3600000\nprovider_global_failure = true",
        "step = \"project\"\nreason_code = \"early_project\"",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap()).unwrap_err();
    assert!(
        error.to_string().contains("project must be the final step"),
        "{error}"
    );
}

#[test]
fn rejects_duplicate_provider_error_policy_ids_across_provider_local_and_global_surfaces() {
    let duplicate = format!(
        r#"{FULL_CONFIG}

[[error.provider_error_action_policy]]
policy_id = "cc_200_diagnostic_zero_usage"

[error.provider_error_action_policy.scope]
provider_id = "cc"

[error.provider_error_action_policy.match]
http_status = 503

[error.provider_error_action_policy.action]
kind = "recoverable_no_penalty"
reason_code = "provider_unavailable"
retry_mode = "reselect_before_client_projection"
"#
    );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&duplicate).unwrap())
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("duplicate provider error action policy cc_200_diagnostic_zero_usage"),
        "{error}"
    );
}

#[test]
fn validates_provider_model_and_forwarder_references() {
    let invalid = FULL_CONFIG.replace(
        "provider = \"cc\", model = \"gpt-5.5\", key = \"key1\"",
        "provider = \"cc\", model = \"alias-only\", key = \"key1\"",
    );
    let authoring = parse_v3_config_02_authoring(&invalid).unwrap();
    let error = compile_v3_config_05_manifest(authoring).unwrap_err();
    assert!(error
        .to_string()
        .contains("does not declare canonical model alias-only"));
}

#[test]
fn responses_websocket_v2_transport_options_are_validated() {
    let missing_endpoint = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\", transport = \"websocket_v2\" }",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&missing_endpoint).unwrap())
            .unwrap_err();
    assert!(error.to_string().contains("websocket_v2_url is required"));

    let contradictory_http = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\", websocket_v2_url = \"wss://provider.invalid/v1/responses\" }",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&contradictory_http).unwrap())
            .unwrap_err();
    assert!(error
        .to_string()
        .contains("HTTP transport cannot declare websocket_v2_url"));

    let websocket = FULL_CONFIG.replace(
        "responses = { process = \"chat\", streaming = \"always\" }",
        "responses = { process = \"chat\", streaming = \"always\", transport = \"websocket_v2\", websocket_v2_url = \"wss://provider.invalid/v1/responses\" }",
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&websocket).unwrap()).unwrap();
    let responses = manifest.providers["cc"].responses.as_ref().unwrap();
    assert_eq!(responses.transport.as_str(), "websocket_v2");
    assert_eq!(
        responses.websocket_v2_url.as_deref(),
        Some("wss://provider.invalid/v1/responses")
    );
}

#[test]
fn p5_ws2_continuation_capability_extensions_are_preserved() {
    for capability in ["remote_continuation", "local_materialization"] {
        let configured = FULL_CONFIG.replace(
            "capabilities = [\"text\", \"reasoning\", \"tools\"]",
            &format!("capabilities = [\"text\", \"reasoning\", \"tools\", \"{capability}\"]"),
        );
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&configured).unwrap())
                .unwrap();
        assert!(manifest.providers["cc"].models["gpt-5.5"]
            .capabilities
            .iter()
            .any(|value| value == capability));
    }
}

#[test]
fn config_store_is_the_single_read_write_interface() {
    let root =
        std::env::temp_dir().join(format!("routecodex-v3-config-store-{}", std::process::id()));
    let path = root.join("config.v3.toml");
    let store = V3ConfigStore::new(&path);
    let authoring = parse_v3_config_02_authoring(FULL_CONFIG).unwrap();
    let plan = store.plan_write(&authoring).unwrap();
    store.commit_write_atomic(plan).unwrap();

    let snapshot = store.load_snapshot().unwrap();
    assert_eq!(snapshot.servers["primary"].port, 4444);
    assert_eq!(store.path(), path);
    assert!(!path
        .with_extension(format!("toml.tmp-{}", std::process::id()))
        .exists());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn config_source_identity_is_stable_sensitive_and_secret_free() {
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-config-source-identity-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let path = root.join("config.v3.toml");
    fs::write(&path, FULL_CONFIG).unwrap();
    let store = V3ConfigStore::new(&path);

    let first = store.load_snapshot_with_source_identity().unwrap();
    let repeated = store.load_snapshot_with_source_identity().unwrap();
    assert_eq!(first.canonical_path, repeated.canonical_path);
    assert_eq!(first.source_sha256, repeated.source_sha256);
    assert_eq!(first.manifest.servers, repeated.manifest.servers);
    assert_eq!(first.manifest.providers, repeated.manifest.providers);

    fs::write(
        &path,
        format!("{FULL_CONFIG}\n# identity-only source change\n"),
    )
    .unwrap();
    let changed = store.load_snapshot_with_source_identity().unwrap();
    assert_ne!(changed.source_sha256, first.source_sha256);
    assert_eq!(changed.manifest.servers, first.manifest.servers);
    assert_eq!(changed.manifest.providers, first.manifest.providers);

    let projection = format!("{first:?}{changed:?}");
    assert!(!projection.contains("sk-secret-value"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_path_is_config_toml() {
    assert_eq!(
        default_v3_config_path("/tmp/home"),
        std::path::PathBuf::from("/tmp/home/.rcc/config.toml")
    );
}

#[test]
fn compiles_hub_v1_declarations_without_request_branch_decisions() {
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, HUB_V1_DECLARATION, HUB_V1_SERVER_EXECUTION
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap();
    let hub = manifest.hub_v1.as_ref().expect("hub_v1 declaration");
    assert_eq!(hub.skeleton, "hub_v1");
    assert_eq!(
        hub.entry_protocols,
        vec!["responses", "anthropic", "gemini", "openai_chat"]
    );
    let bindings = &hub.entry_protocol_bindings;
    assert_eq!(bindings.len(), 4);
    let responses = bindings
        .iter()
        .find(|binding| binding.entry_protocol == "responses")
        .expect("responses binding");
    assert_eq!(
        responses.endpoint_patterns,
        vec!["/v1/responses", "/v1/responses/compact"]
    );
    assert_eq!(responses.execution_mode.as_str(), "direct");
    assert!(responses.implemented);
    assert_eq!(
        responses.runtime_owner_symbol.as_deref(),
        Some(
            "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug"
        )
    );
    let gemini = bindings
        .iter()
        .find(|binding| binding.entry_protocol == "gemini")
        .expect("gemini binding");
    assert_eq!(
        gemini.endpoint_patterns,
        vec!["/v1beta/models/:model/generateContent"]
    );
    assert_eq!(gemini.execution_mode.as_str(), "relay");
    assert!(gemini.implemented);
    assert_eq!(
        gemini.runtime_owner_symbol.as_deref(),
        Some("execute_v3_gemini_relay_runtime_with_default_transport")
    );
    let gemini_lookup = hub
        .entry_protocol_binding_for_endpoint("/v1beta/models/gemini-2.5-pro/generateContent")
        .expect("gemini endpoint binding lookup");
    assert_eq!(gemini_lookup.entry_protocol, "gemini");
    for endpoint in [
        "/v1beta/models/gemini-2.5-pro:generateContent",
        "/v1beta/models/gemini-2.5-pro:streamGenerateContent",
    ] {
        assert_eq!(
            hub.entry_protocol_binding_for_endpoint(endpoint)
                .map(|binding| binding.entry_protocol.as_str()),
            Some("gemini"),
            "standard Gemini action must reach its declared owner: {endpoint}"
        );
    }
    for endpoint in [
        "/v1beta/models/:generateContent",
        "/v1beta/models/a/b:generateContent",
        "/v1beta/models/model:unknownAction",
        "/v1beta/models/model",
    ] {
        assert!(
            hub.entry_protocol_binding_for_endpoint(endpoint).is_none(),
            "an unregistered action must not enter the Gemini owner: {endpoint}"
        );
    }
    assert!(hub
        .entry_protocol_binding_for_endpoint("/v1/unknown")
        .is_none());
    assert_eq!(hub.hooks.len(), 30);
    assert_eq!(hub.resources.len(), 5);
    assert!(hub
        .resources
        .values()
        .all(|resource| !resource.may_enter_provider_body && !resource.may_enter_client_body));
    for node in V3HubFixedNode::ALL {
        for phase in V3HubHookPhase::ALL {
            assert!(hub
                .hooks
                .iter()
                .any(|hook| hook.node == node && hook.phase == phase));
        }
    }
    assert!(!format!("{hub:?}").contains("selected_target"));
    assert!(!format!("{hub:?}").contains("selected_execution_mode"));
}

#[test]
fn rejects_invalid_hub_v1_entry_protocol_bindings_fail_fast() {
    let cases = [
        (
            HUB_V1_DECLARATION.replace("  { entry_protocol = \"gemini\", endpoint_patterns = [\"/v1beta/models/:model/generateContent\"], execution_mode = \"relay\", protocol_profile_owner = \"v3.gemini_relay_runtime_integration\", implemented = true, forbidden_reentry_behavior = \"Gemini endpoint must not fall through to pending or direct runtime.\", runtime_owner_symbol = \"execute_v3_gemini_relay_runtime_with_default_transport\", runtime_owner_path = \"v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs\" },\n", ""),
            "entry protocol binding registry must declare all hub_v1 entry protocols",
        ),
        (
            HUB_V1_DECLARATION.replace("endpoint_patterns = [\"/v1/messages\"]", "endpoint_patterns = []"),
            "entry protocol binding anthropic endpoint_patterns is empty",
        ),
        (
            HUB_V1_DECLARATION.replace("endpoint_patterns = [\"/v1/messages\"]", "endpoint_patterns = [\"/v1/responses\"]"),
            "duplicate endpoint pattern /v1/responses",
        ),
        (
            HUB_V1_DECLARATION.replace("entry_protocol = \"openai_chat\"", "entry_protocol = \"responses\""),
            "duplicate entry protocol binding responses",
        ),
        (
            HUB_V1_DECLARATION.replace("entry_protocol = \"openai_chat\"", "entry_protocol = \"legacy_chat\""),
            "unknown entry protocol binding legacy_chat",
        ),
        (
            HUB_V1_DECLARATION.replace("execution_mode = \"relay\", protocol_profile_owner = \"v3.gemini_relay_runtime_integration\"", "execution_mode = \"pending_not_implemented\", protocol_profile_owner = \"v3.gemini_relay_runtime_integration\""),
            "gemini entry protocol must be direct or relay",
        ),
        (
            HUB_V1_DECLARATION.replace("runtime_owner_symbol = \"execute_v3_anthropic_relay_runtime_with_default_transport\", runtime_owner_path = \"v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs\"", "runtime_owner_path = \"v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs\""),
            "implemented entry protocol binding anthropic must declare runtime owner symbol and path",
        ),
        (
            HUB_V1_DECLARATION.replace("runtime_owner_symbol = \"execute_v3_gemini_relay_runtime_with_default_transport\", runtime_owner_path = \"v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs\"", "runtime_owner_path = \"v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs\""),
            "implemented entry protocol binding gemini must declare runtime owner symbol and path",
        ),
    ];
    for (invalid, expected) in cases {
        let raw = format!("{}\n{}\n{}", FULL_CONFIG, invalid, HUB_V1_SERVER_EXECUTION);
        let error =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
}

#[test]
fn rejects_invalid_hub_v1_declarations_fail_fast() {
    for (invalid, expected) in [
        (
            HUB_V1_DECLARATION.replace("skeleton = \"hub_v1\"", "skeleton = \"hub_v2\""),
            "skeleton must be hub_v1",
        ),
        (
            HUB_V1_DECLARATION.replace(
                "hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented",
                "hub_v1.unknown",
            ),
            "unknown hook",
        ),
        (
            HUB_V1_DECLARATION.replace("  { hook_id = \"hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented\", node = \"V3ServerRespOutbound06ClientFrame\", phase = \"exit\", requirement = \"required\", priority = 0, order = 29, allowed_resources = [], forbidden_resources = [] },\n", ""),
            "missing required exit hook",
        ),
        (
            HUB_V1_DECLARATION.replace(
                "{ hook_id = \"hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented\", node = \"V3ServerRespOutbound06ClientFrame\", phase = \"exit\"",
                "{ hook_id = \"hub_v1.V3ServerRespOutbound06ClientFrame.entry.not_implemented\", node = \"V3ServerRespOutbound06ClientFrame\", phase = \"entry\"",
            ),
            "duplicate hook",
        ),
        (
            HUB_V1_DECLARATION.replace("\"responses\"", "\"unsupported\""),
            "unknown entry protocol",
        ),
    ] {
        let raw = format!("{}\n{}\n{}", FULL_CONFIG, invalid, HUB_V1_SERVER_EXECUTION);
        let err =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap_err();
        assert!(err.to_string().contains(expected), "{err}");
    }
}

#[test]
fn enforces_hook_resource_and_optional_contracts() {
    let implicit_permissions = HUB_V1_DECLARATION.replacen(
        ", allowed_resources = [], forbidden_resources = []",
        ", forbidden_resources = []",
        1,
    );
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, implicit_permissions, HUB_V1_SERVER_EXECUTION
    );
    assert!(parse_v3_config_02_authoring(&raw).is_err());

    let cases = [
        (
            HUB_V1_DECLARATION.replace(
                "allowed_resources = [\"metadata_center\"]",
                "allowed_resources = [\"unknown_resource\"]",
            ),
            "unknown resource",
        ),
        (
            HUB_V1_DECLARATION.replace(
                "allowed_resources = [\"metadata_center\"], forbidden_resources = []",
                "allowed_resources = [\"metadata_center\"], forbidden_resources = [\"metadata_center\"]",
            ),
            "both allows and forbids",
        ),
        (
            HUB_V1_DECLARATION.replace(
                "node = \"V3HubReqInbound02Normalized\", phase = \"entry\", requirement = \"required\", priority",
                "node = \"V3HubReqInbound02Normalized\", phase = \"entry\", requirement = \"required\", enabled = false, priority",
            ),
            "required hook",
        ),
    ];
    for (invalid, expected) in cases {
        let raw = format!("{}\n{}\n{}", FULL_CONFIG, invalid, HUB_V1_SERVER_EXECUTION);
        let error =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }

    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, HUB_V1_DECLARATION, HUB_V1_SERVER_EXECUTION
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap();
    let hooks = &manifest.hub_v1.unwrap().hooks;
    assert!(hooks.windows(2).all(|pair| {
        (pair[0].priority, pair[0].order, pair[0].hook_id.as_str())
            <= (pair[1].priority, pair[1].order, pair[1].hook_id.as_str())
    }));
    let optional = hooks
        .iter()
        .find(|hook| hook.requirement == V3HubHookRequirement::Optional)
        .expect("typed optional hook");
    assert!(!optional.enabled);
}

#[test]
fn provider_response_error_policy_accepts_full_path_and_injects_provider_scope() {
    let raw = FULL_CONFIG.replace(
        "[[providers.cc.semantic_error_policy]]\npolicy_id = \"cc_200_diagnostic_zero_usage\"",
        "[[providers.cc.response_error_policy]]\npolicy_id = \"cc_200_diagnostic_zero_usage\"",
    )
    .replace(
        "[providers.cc.semantic_error_policy.match]",
        "[providers.cc.response_error_policy.match]",
    )
    .replace(
        "[providers.cc.semantic_error_policy.match.sse]",
        "[providers.cc.response_error_policy.match.sse]",
    )
    .replace(
        "[providers.cc.semantic_error_policy.action]\nkind = \"periodic_recovery\"\nreason_code = \"provider_diagnostic_zero_usage\"\nretry_mode = \"reselect_before_client_projection\"\ncooldown_ms = 300000\ndisable_scope = \"provider_model\"",
        "[[providers.cc.response_error_policy.path]]\nstep = \"wait_retry\"\nretry_mode = \"retry_same\"\nmax_attempts = 3\nbackoff_ms = 1000\nbackoff_multiplier = 2\n\n[[providers.cc.response_error_policy.path]]\nstep = \"cooldown\"\nscope = \"provider_model\"\nduration_ms = 300000\n\n[[providers.cc.response_error_policy.path]]\nstep = \"project\"\nreason_code = \"provider_diagnostic_zero_usage\"\npublic_code = \"upstream_overloaded\"",
    );
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap())
        .expect("provider-local full path must compile");
    let policy = &manifest.error.provider_error_action_policy[0];
    assert_eq!(policy.scope.provider_id.as_deref(), Some("cc"));
    assert_eq!(policy.scope.provider_type.as_deref(), Some("responses"));
    assert!(matches!(
        policy.path.first(),
        Some(V3ProviderDispositionStepManifest::WaitRetry {
            retry_mode: V3ProviderErrorRetryMode::RetrySame,
            max_attempts: 3,
            backoff_ms: 1000,
            backoff_multiplier: Some(2),
        })
    ));
    assert!(matches!(
        policy.path.last(),
        Some(V3ProviderDispositionStepManifest::Project {
            public_code: Some(code),
            ..
        }) if code == "upstream_overloaded"
    ));
}

#[test]
fn p5_ws2_validate_preserves_unknown_capability_and_execution_declarations() {
    let unknown_capability = FULL_CONFIG.replace(
        "capabilities = [\"text\", \"reasoning\", \"tools\"]",
        "capabilities = [\"text\", \"unknown_hub_capability\"]",
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&unknown_capability).unwrap())
            .unwrap();
    assert!(manifest
        .providers
        .values()
        .flat_map(|provider| provider.models.values())
        .any(|model| model
            .capabilities
            .iter()
            .any(|value| value == "unknown_hub_capability")));

    let invalid_execution = HUB_V1_SERVER_EXECUTION.replace(
        "allowed_modes = [\"direct\", \"relay\"]",
        "allowed_modes = [\"direct\", \"automatic\"]",
    );
    let raw = format!(
        "{}\n{}\n{}",
        FULL_CONFIG, HUB_V1_DECLARATION, invalid_execution
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&raw).unwrap()).unwrap();
    assert!(manifest
        .servers
        .values()
        .filter_map(|server| server.execution.as_ref())
        .any(|execution| execution.allowed_modes == ["direct", "automatic"]));
}

#[test]
fn rejects_streaming_as_model_or_route_capability() {
    let streaming_model_capability = FULL_CONFIG.replace(
        "capabilities = [\"text\", \"reasoning\", \"tools\"]",
        "capabilities = [\"text\", \"reasoning\", \"tools\", \"streaming\"]",
    );
    let err = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&streaming_model_capability).unwrap(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("streaming is a transport"));

    let streaming_route_capability = FULL_CONFIG.replace(
        "required_capabilities = [\"tools\"]",
        "required_capabilities = [\"tools\", \"streaming\"]",
    );
    let err = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&streaming_route_capability).unwrap(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("streaming is a transport"));
}

#[test]
fn rejects_invalid_pool_match_and_capability_combinations() {
    let empty_match = FULL_CONFIG.replace(
        "match = { precedence = 10, entry_protocol = \"responses\", models = [\"gpt-5.6\"], required_capabilities = [\"tools\"], min_input_tokens = 1, max_input_tokens = 200000 }",
        "match = { precedence = 10 }",
    );
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&empty_match).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("pool match has no criteria"));

    let reversed_range = FULL_CONFIG.replace("min_input_tokens = 1", "min_input_tokens = 300000");
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&reversed_range).unwrap())
            .unwrap_err();
    assert!(error.to_string().contains("token range is invalid"));

    let legacy_continuation_label = FULL_CONFIG.replace(
        "capabilities = [\"text\", \"reasoning\", \"tools\"]",
        "capabilities = [\"text\", \"remote_continuation\"]",
    );
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&legacy_continuation_label).unwrap(),
    )
    .unwrap();
    assert_eq!(
        manifest.providers["cc"].models["gpt-5.5"].capabilities,
        ["text", "remote_continuation"]
    );
}

#[test]
fn rejects_longcontext_pool_without_min_input_tokens() {
    let longcontext_without_threshold = FULL_CONFIG
        .replace(
            "[route_groups.primary.pools.search]",
            "[route_groups.primary.pools.longcontext]",
        )
        .replace("min_input_tokens = 1, ", "");
    let error = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&longcontext_without_threshold).unwrap(),
    )
    .unwrap_err();
    assert!(error
        .to_string()
        .contains("longcontext pool must declare min_input_tokens"));
}

#[test]
fn non_default_pool_without_targets_requires_match() {
    let mut empty_pool = parse_v3_config_02_authoring(FULL_CONFIG).unwrap();
    let search = empty_pool
        .route_groups
        .get_mut("primary")
        .unwrap()
        .pools
        .get_mut("search")
        .unwrap();
    search.targets.clear();
    let manifest = compile_v3_config_05_manifest(empty_pool).unwrap();
    assert!(manifest.route_groups["primary"].pools["search"]
        .targets
        .is_empty());

    let mut missing_match = parse_v3_config_02_authoring(FULL_CONFIG).unwrap();
    let search = missing_match
        .route_groups
        .get_mut("primary")
        .unwrap()
        .pools
        .get_mut("search")
        .unwrap();
    search.targets.clear();
    search.match_rule = None;
    let error = compile_v3_config_05_manifest(missing_match).unwrap_err();
    assert!(error
        .to_string()
        .contains("non-default pool search must declare match"));
}

#[test]
fn enforces_default_and_non_default_pool_match_contracts() {
    let default_match = FULL_CONFIG.replace(
        "[route_groups.primary.pools.default]\nselection = { strategy = \"priority\" }",
        "[route_groups.primary.pools.default]\nselection = { strategy = \"priority\" }\nmatch = { precedence = 1, entry_protocol = \"responses\" }",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&default_match).unwrap())
            .unwrap_err();
    assert!(error
        .to_string()
        .contains("default pool cannot declare match"));

    let missing_match = FULL_CONFIG.replace(
        "match = { precedence = 10, entry_protocol = \"responses\", models = [\"gpt-5.6\"], required_capabilities = [\"tools\"], min_input_tokens = 1, max_input_tokens = 200000 }\n",
        "",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&missing_match).unwrap())
            .unwrap_err();
    assert!(error
        .to_string()
        .contains("non-default pool search must declare match"));
}

#[test]
fn rejects_missing_precedence_and_unknown_entry_protocol() {
    let missing_precedence = FULL_CONFIG.replace("precedence = 10, ", "");
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&missing_precedence).unwrap())
            .unwrap_err();
    assert!(error.to_string().contains("must declare precedence"));

    let unknown_protocol = FULL_CONFIG.replace(
        "entry_protocol = \"responses\"",
        "entry_protocol = \"unknown\"",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&unknown_protocol).unwrap())
            .unwrap_err();
    assert!(error
        .to_string()
        .contains("pool match entry_protocol contains unknown value unknown"));
}

#[test]
fn rejects_ambiguous_cross_provider_alias_invalid_health_and_unknown_endpoint() {
    let ambiguous = FULL_CONFIG.replace("aliases = [\"gpt-latest\"]", "aliases = [\"cc-gpt-5.6\"]");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(&ambiguous).unwrap())
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("ambiguous client alias cc-gpt-5.6"));

    let invalid_health = FULL_CONFIG.replace("failure_threshold = 3", "failure_threshold = 0");
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid_health).unwrap())
            .unwrap_err();
    assert!(error.to_string().contains("health failure_threshold"));

    for (probe_interval, expected) in [
        ("0", "health probe_interval_ms must be positive"),
        ("1800001", "health probe_interval_ms must not exceed"),
    ] {
        let invalid_probe = FULL_CONFIG.replace(
            "health = { enabled = true, failure_threshold = 3, cooldown_ms = 900000 }",
            &format!(
                "health = {{ enabled = true, failure_threshold = 3, cooldown_ms = 900000, probe_interval_ms = {probe_interval} }}"
            ),
        );
        let error =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid_probe).unwrap())
                .unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }

    let unknown_endpoint = FULL_CONFIG.replace(
        "endpoints = [\"responses\"]",
        "endpoints = [\"responses\", \"unknown_protocol\"]",
    );
    let error =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&unknown_endpoint).unwrap())
            .unwrap_err();
    assert!(error
        .to_string()
        .contains("unknown endpoint unknown_protocol"));
}

#[test]
fn rejects_invalid_provider_request_cleanup_selectors() {
    for (replacement, expected) in [
        (
            "provider_request_cleanup = { historical_fields = [\"\"] }",
            "empty selector",
        ),
        (
            "provider_request_cleanup = { historical_fields = [\"reasoning..encrypted_content\"] }",
            "empty path segment",
        ),
        (
            "provider_request_cleanup = { historical_fields = [\"reasoning.encrypted_content\", \" reasoning.encrypted_content \"] }",
            "is duplicated",
        ),
        (
            "provider_request_cleanup = { historical_fields = [\"reasoning.encrypted_content[]\"] }",
            "unsupported selector characters",
        ),
    ] {
        let invalid = FULL_CONFIG.replace(
            "provider_request_cleanup = { historical_fields = [\"reasoning.encrypted_content\"] }",
            replacement,
        );
        let error =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&invalid).unwrap())
                .unwrap_err();
        assert!(
            error.to_string().contains(expected),
            "expected {expected}, got {error}"
        );
    }
}

const HUB_V1_DECLARATION: &str = r#"
[pipelines.hub_v1]
skeleton = "hub_v1"
entry_protocols = ["responses", "anthropic", "gemini", "openai_chat"]
hook_set_id = "hub_v1.default"
entry_protocol_bindings = [
  { entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" },
  { entry_protocol = "anthropic", endpoint_patterns = ["/v1/messages"], execution_mode = "relay", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Anthropic Messages endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_anthropic_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/anthropic_relay_runtime.rs" },
  { entry_protocol = "openai_chat", endpoint_patterns = ["/v1/chat/completions"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "OpenAI Chat endpoint must not fall through to Responses Direct or pending runtime.", runtime_owner_symbol = "execute_v3_openai_chat_direct_server_outcome", runtime_owner_path = "v3/crates/routecodex-v3-server/src/executors.rs" },
  { entry_protocol = "gemini", endpoint_patterns = ["/v1beta/models/:model/generateContent"], execution_mode = "relay", protocol_profile_owner = "v3.gemini_relay_runtime_integration", implemented = true, forbidden_reentry_behavior = "Gemini endpoint must not fall through to pending or direct runtime.", runtime_owner_symbol = "execute_v3_gemini_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/gemini_relay_runtime.rs" },
]
resources = { metadata_center = { kind = "control", scope = "request" }, error_chain = { kind = "error", scope = "request" }, debug_artifact = { kind = "debug", scope = "debug" }, snapshot_buffer = { kind = "snapshot", scope = "debug" }, provider_health = { kind = "provider_health", scope = "provider" } }
hooks = [
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.entry.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "entry", requirement = "required", priority = 0, order = 0, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound01ClientRaw.exit.not_implemented", node = "V3HubReqInbound01ClientRaw", phase = "exit", requirement = "required", priority = 0, order = 1, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.entry.not_implemented", node = "V3HubReqInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 2, allowed_resources = ["metadata_center"], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqInbound02Normalized.exit.not_implemented", node = "V3HubReqInbound02Normalized", phase = "exit", requirement = "optional", enabled = false, priority = 0, order = 3, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.entry.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "entry", requirement = "required", priority = 0, order = 4, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqChatProcess04Governed.exit.not_implemented", node = "V3HubReqChatProcess04Governed", phase = "exit", requirement = "required", priority = 0, order = 5, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.entry.not_implemented", node = "V3HubReqExecution05Planned", phase = "entry", requirement = "required", priority = 0, order = 6, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqExecution05Planned.exit.not_implemented", node = "V3HubReqExecution05Planned", phase = "exit", requirement = "required", priority = 0, order = 7, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.entry.not_implemented", node = "V3HubReqTarget06Resolved", phase = "entry", requirement = "required", priority = 0, order = 8, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqTarget06Resolved.exit.not_implemented", node = "V3HubReqTarget06Resolved", phase = "exit", requirement = "required", priority = 0, order = 9, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.entry.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "entry", requirement = "required", priority = 0, order = 10, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubReqOutbound07ProviderSemantic.exit.not_implemented", node = "V3HubReqOutbound07ProviderSemantic", phase = "exit", requirement = "required", priority = 0, order = 11, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.entry.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 12, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderReqCompat06ProviderCompat.exit.not_implemented", node = "ProviderReqCompat06ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 13, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.entry.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "entry", requirement = "required", priority = 0, order = 14, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound08WirePayload.exit.not_implemented", node = "V3ProviderReqOutbound08WirePayload", phase = "exit", requirement = "required", priority = 0, order = 15, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.entry.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "entry", requirement = "required", priority = 0, order = 16, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderReqOutbound09TransportRequest.exit.not_implemented", node = "V3ProviderReqOutbound09TransportRequest", phase = "exit", requirement = "required", priority = 0, order = 17, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.entry.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "entry", requirement = "required", priority = 0, order = 18, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ProviderRespInbound01Raw.exit.not_implemented", node = "V3ProviderRespInbound01Raw", phase = "exit", requirement = "required", priority = 0, order = 19, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.entry.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "entry", requirement = "required", priority = 0, order = 20, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.ProviderRespCompat02ProviderCompat.exit.not_implemented", node = "ProviderRespCompat02ProviderCompat", phase = "exit", requirement = "required", priority = 0, order = 21, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.entry.not_implemented", node = "V3HubRespInbound02Normalized", phase = "entry", requirement = "required", priority = 0, order = 22, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespInbound02Normalized.exit.not_implemented", node = "V3HubRespInbound02Normalized", phase = "exit", requirement = "required", priority = 0, order = 23, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.entry.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "entry", requirement = "required", priority = 0, order = 24, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespChatProcess03Governed.exit.not_implemented", node = "V3HubRespChatProcess03Governed", phase = "exit", requirement = "required", priority = 0, order = 25, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.entry.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "entry", requirement = "required", priority = 0, order = 26, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3HubRespOutbound05ClientSemantic.exit.not_implemented", node = "V3HubRespOutbound05ClientSemantic", phase = "exit", requirement = "required", priority = 0, order = 27, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.entry.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "entry", requirement = "required", priority = 0, order = 28, allowed_resources = [], forbidden_resources = [] },
  { hook_id = "hub_v1.V3ServerRespOutbound06ClientFrame.exit.not_implemented", node = "V3ServerRespOutbound06ClientFrame", phase = "exit", requirement = "required", priority = 0, order = 29, allowed_resources = [], forbidden_resources = [] },
]
"#;

const HUB_V1_SERVER_EXECUTION: &str = r#"
[servers.primary.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[servers.secondary.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
"#;

#[test]
fn path_only_provider_error_policy_compiles_project_step_fields_into_action() {
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
[providers.first]
type = "responses"
base_url = "http://first.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "FIRST_KEY" }] }
[providers.first.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools"]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 1 }
]
[[error.provider_error_action_policy]]
policy_id = "path_only"
scope = { provider_type = "responses", model_id = "gpt-test" }
match = { http_status = 429 }

[[error.provider_error_action_policy.path]]
step = "project"
reason_code = "path_rate_limit"
public_code = "E_PATH_RATE_LIMIT"
"#
    .replace("__SCOPE__", "path_only_policy");
    let authoring = parse_v3_config_02_authoring(&source).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();
    let policy = manifest
        .error
        .provider_error_action_policy
        .iter()
        .find(|policy| policy.policy_id == "path_only")
        .expect("path-only policy must compile");
    assert_eq!(policy.action.reason_code, "path_rate_limit");
    let project = policy
        .path
        .iter()
        .find_map(|step| match step {
            routecodex_v3_config::V3ProviderDispositionStepManifest::Project {
                reason_code,
                public_code,
            } => Some((reason_code.as_str(), public_code.as_deref())),
            _ => None,
        })
        .expect("path must carry the project step");
    assert_eq!(project, ("path_rate_limit", Some("E_PATH_RATE_LIMIT")));
}

#[test]
fn v3_native_inline_opencode_go_defaults_to_deepseek_console_go_compat_profile() {
    // v3-native inline provider 与 v2 provider-directory 路径共享同一份
    // compatibility profile 默认映射：opencode-go 未显式声明
    // compatibilityProfile 时也必须解析到 responses:deepseek-console-go，
    // wire 层按该契约激活交错工具段 reasoning 注入。
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4556
routing_group = "primary"
endpoints = ["responses"]

[providers.opencode-go]
type = "responses"
base_url = "https://opencode.invalid/v1"
default_model = "deepseek-v4-flash"
auth = { type = "api_key", entries = [{ alias = "key1", env = "OPENCODE_GO_KEY" }] }
responses = { process = "chat", streaming = "always" }

[providers.opencode-go.models."deepseek-v4-flash"]
wire_name = "deepseek-v4-flash"
capabilities = ["text", "reasoning", "tools"]
supports_streaming = true
supports_thinking = true

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "opencode-go", model = "deepseek-v4-flash", priority = 1 }]
"#;

    let authoring = parse_v3_config_02_authoring(source).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();
    assert_eq!(
        manifest.providers["opencode-go"]
            .compatibility_profile
            .as_deref(),
        Some("responses:deepseek-console-go")
    );
}

#[test]
fn v3_native_inline_other_provider_ids_do_not_inherit_v2_directory_defaults() {
    // v3-native inline 路径的 compatibility profile 默认只允许已登记给
    // v3-native 的条目（opencode-go -> responses:deepseek-console-go）；
    // v2 provider-directory 表里的 cc/lmstudio/minimax 等默认不得静默注入
    // 到 v3-native 配置（否则 [providers.cc] 这种既有配置会在未声明时
    // 被改写成 responses:cc 的 wire 行为）。
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4557
routing_group = "primary"
endpoints = ["responses"]

[providers.cc]
type = "responses"
base_url = "https://cc.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "CC_KEY" }] }

[providers.cc.models.gpt-test]
capabilities = ["text"]
supports_streaming = true

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "cc", model = "gpt-test", priority = 1 }]
"#;

    let authoring = parse_v3_config_02_authoring(source).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();
    assert_eq!(
        manifest.providers["cc"].compatibility_profile.as_deref(),
        None,
        "v3-native provider cc must stay passthrough unless it declares a profile explicitly"
    );
}

#[test]
fn inline_provider_compiles_multi_interface_manifest() {
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4558
routing_group = "primary"
endpoints = ["responses"]

[providers.multi]
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MULTI_KEY" }] }

[providers.multi.models.gpt-test]
capabilities = ["text"]
supports_streaming = true

[providers.multi.interfaces.responses]
enabled = true
type = "responses"
base_url = "https://multi.invalid/v1"
responses = { process = "chat", streaming = "always", transport = "http" }

[providers.multi.interfaces.chat]
enabled = true
type = "openai_chat"
base_url = "https://multi.invalid/chat/v1"
compatibility_profile = "chat:test"

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "gpt-test", interface = "chat", priority = 1 }]
"#;

    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("multi-interface inline provider must compile");
    assert_eq!(manifest.providers["multi"].interfaces.len(), 2);
    assert_eq!(
        manifest.providers["multi"].interfaces["chat"].provider_type,
        "openai_chat"
    );
    assert_eq!(
        manifest.providers["multi"].interfaces["responses"]
            .responses
            .as_ref()
            .expect("responses contract")
            .process,
        "chat"
    );
    assert_eq!(
        manifest.route_groups["primary"].pools["default"].targets[0]
            .interface
            .as_deref(),
        Some("chat")
    );
}

#[test]
fn multi_interface_route_target_expands_priority_baselines() {
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4558
routing_group = "primary"
endpoints = ["responses"]

[providers.multi]
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MULTI_KEY" }] }

[providers.multi.models.gpt-test]
capabilities = ["text"]
supports_streaming = true

[[providers.multi.semantic_error_policy]]
policy_id = "multi_diagnostic"
[providers.multi.semantic_error_policy.match]
http_status = 200
content_contains_any = ["diagnostic"]
[providers.multi.semantic_error_policy.action]
kind = "periodic_recovery"
reason_code = "provider_diagnostic"
retry_mode = "reselect_before_client_projection"
cooldown_ms = 300000
disable_scope = "provider_model"

[providers.multi.interfaces.responses]
enabled = true
type = "responses"
base_url = "https://multi.invalid/v1"
responses = { process = "chat", streaming = "always", transport = "http" }

[providers.multi.interfaces.chat]
enabled = true
type = "openai_chat"
base_url = "https://multi.invalid/chat/v1"

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "gpt-test", key = "key1", priority = 7 }]
"#;

    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("multi-interface route target must compile");
    let mut interfaces = manifest
        .provider_priority_baselines()
        .into_iter()
        .map(|baseline| {
            assert_eq!(baseline.provider_id, "multi");
            assert_eq!(baseline.auth_alias, "key1");
            assert_eq!(baseline.model_id, "gpt-test");
            assert_eq!(baseline.priority, 7);
            baseline.interface_id
        })
        .collect::<Vec<_>>();
    interfaces.sort();
    assert_eq!(interfaces, vec!["chat", "responses"]);

    let provider_policy = manifest
        .error
        .provider_error_action_policy
        .iter()
        .find(|policy| policy.policy_id == "multi_diagnostic")
        .expect("provider semantic policy must compile");
    assert_eq!(
        provider_policy.scope.provider_type, None,
        "a provider-wide policy for multiple interfaces must not pin the default interface protocol"
    );
}

#[test]
fn legacy_single_interface_normalizes_to_default_interface() {
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4559
routing_group = "primary"
endpoints = ["responses"]

[providers.legacy]
type = "responses"
base_url = "https://legacy.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "LEGACY_KEY" }] }
responses = { process = "chat", streaming = "always" }

[providers.legacy.models.gpt-test]
capabilities = ["text"]
supports_streaming = true

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "legacy", model = "gpt-test", priority = 1 }]
"#;

    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect("legacy provider must compile");
    let default_interface = &manifest.providers["legacy"].interfaces["default"];
    assert_eq!(default_interface.provider_type, "responses");
    assert_eq!(default_interface.base_url, "https://legacy.invalid/v1");
    assert_eq!(
        default_interface
            .responses
            .as_ref()
            .expect("legacy responses")
            .process,
        "chat"
    );
}

#[test]
fn inline_provider_rejects_scalar_and_interface_dual_truth() {
    let source = r#"
version = 3

[servers.primary]
bind = "127.0.0.1"
port = 4560
routing_group = "primary"
endpoints = ["responses"]

[providers.multi]
type = "responses"
base_url = "https://multi.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MULTI_KEY" }] }

[providers.multi.models.gpt-test]
capabilities = ["text"]
supports_streaming = true

[providers.multi.interfaces.chat]
type = "openai_chat"
base_url = "https://multi.invalid/chat/v1"

[route_groups.primary.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "multi", model = "gpt-test", priority = 1 }]
"#;

    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap())
        .expect_err("scalar and interface provider truth must not coexist");
    assert!(
        error
            .to_string()
            .contains("cannot declare interfaces together with type/baseURL/responses"),
        "unexpected error: {error}"
    );
}

#[test]
fn provider_error_policy_rejects_failure_threshold_combined_with_until_restart() {
    let source = format!(
        "{FULL_CONFIG}\n\n[error]\nprovider_error_default_path = [\n  {{ step = \"wait_retry\", retry_mode = \"reselect_before_client_projection\", max_attempts = 1, backoff_ms = 0 }},\n  {{ step = \"cooldown\", scope = \"provider_model\", until_restart = true, provider_global_failure = false, failure_threshold = 3 }},\n  {{ step = \"project\", reason_code = \"provider_failure\" }},\n]\n"
    );
    let authoring = parse_v3_config_02_authoring(&source).unwrap();
    let error = compile_v3_config_05_manifest(authoring)
        .expect_err("until_restart=true must reject failure_threshold");
    assert!(
        error
            .to_string()
            .contains("failure_threshold cannot be combined with until_restart=true"),
        "unexpected error: {error}"
    );
}

#[test]
fn a1_pure_publish_circuit_does_not_read_process_environment() {
    use pipeline_runtime::ontology::CompositeChip;
    use routecodex_v3_config::{
        v3_config_publish_manifest_circuit, V3Config01FileSource, V3ConfigPublishManifestColdPolicy,
    };
    if std::env::var_os("A1_PURE_ENV_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a1_pure_publish_circuit_does_not_read_process_environment",
                "--nocapture",
            ])
            .env("A1_PURE_ENV_CHILD", "1")
            .env("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS", "25")
            .env_remove("RCC_HTTP_SSE_KEEPALIVE_MS")
            .env("ROUTECODEX_V3_ADMIN_BIND", "127.0.0.1:4444")
            .status()
            .unwrap();
        assert!(status.success(), "pure circuit child failed: {status}");
        return;
    }
    let manifest = v3_config_publish_manifest_circuit()
        .run(
            &V3ConfigPublishManifestColdPolicy::canonical(),
            V3Config01FileSource {
                path: "<a1-pure>".into(),
                raw_toml: FULL_CONFIG.into(),
            },
        )
        .unwrap()
        .expect("canonical pure input must ignore colliding process admin bind");
    assert_eq!(
        manifest.servers["primary"].http_sse_keepalive_ms,
        V3_DEFAULT_HTTP_SSE_KEEPALIVE_MS
    );
}

#[test]
fn a1_explicit_environment_snapshot_and_public_compile_shell() {
    use pipeline_runtime::ontology::CompositeChip;
    use routecodex_v3_config::{
        v3_config_publish_manifest_circuit, V3Config01FileSource, V3ConfigCompileEnvironment,
        V3ConfigPublishManifestColdPolicy,
    };
    if std::env::var_os("A1_SNAPSHOT_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "a1_explicit_environment_snapshot_and_public_compile_shell",
                "--nocapture",
            ])
            .env("A1_SNAPSHOT_CHILD", "1")
            .env("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS", "25")
            .env_remove("RCC_HTTP_SSE_KEEPALIVE_MS")
            .env("ROUTECODEX_V3_ADMIN_BIND", "127.0.0.1:4888")
            .status()
            .unwrap();
        assert!(status.success(), "snapshot child failed: {status}");
        return;
    }
    let snapshot = V3ConfigCompileEnvironment::capture();
    let cold = V3ConfigPublishManifestColdPolicy::with_environment(snapshot);
    let run = || {
        v3_config_publish_manifest_circuit()
            .run(
                &cold,
                V3Config01FileSource {
                    path: "<a1-snapshot>".into(),
                    raw_toml: FULL_CONFIG.into(),
                },
            )
            .unwrap()
            .unwrap()
    };
    let before = run();
    assert_eq!(before.servers["primary"].http_sse_keepalive_ms, 25);
    let public =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap()).unwrap();
    assert_eq!(public.servers["primary"].http_sse_keepalive_ms, 25);
    // This process is isolated: do not race any other integration tests.
    std::env::set_var("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS", "invalid");
    std::env::set_var("ROUTECODEX_V3_ADMIN_BIND", "127.0.0.1:4444");
    assert_eq!(run(), before);
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap())
        .unwrap_err();
    assert!(error.to_string().contains("positive integer"), "{error}");
    std::env::set_var("ROUTECODEX_HTTP_SSE_KEEPALIVE_MS", "50");
    let error = compile_v3_config_05_manifest(parse_v3_config_02_authoring(FULL_CONFIG).unwrap())
        .unwrap_err();
    assert!(
        error.to_string().contains("shares listen address"),
        "{error}"
    );
    let different = V3ConfigPublishManifestColdPolicy::with_environment(
        V3ConfigCompileEnvironment::from_values(Some("50".into()), None, None),
    );
    let changed = v3_config_publish_manifest_circuit()
        .run(
            &different,
            V3Config01FileSource {
                path: "<a1-other>".into(),
                raw_toml: FULL_CONFIG.into(),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(changed.servers["primary"].http_sse_keepalive_ms, 50);
}
