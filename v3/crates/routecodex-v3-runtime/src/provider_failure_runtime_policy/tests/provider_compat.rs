use super::*;

fn provider_compat_sibling_manifest(scope: &str) -> V3Config05ManifestPublished {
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
default_model = "test"
auth = { type = "api_key", entries = [{ alias = "key", env = "FIRST_KEY" }] }
[providers.first.models.test]
wire_name = "wire-first"
[providers.first.models.sibling]
wire_name = "wire-sibling"
[providers.second]
type = "responses"
base_url = "http://second.invalid/v1"
default_model = "test"
auth = { type = "api_key", entries = [{ alias = "key", env = "SECOND_KEY" }] }
[providers.second.models.test]
wire_name = "wire-second"
[forwarders.responses]
model = "client-model"
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "test", key = "key", priority = 2 },
  { kind = "provider_model", provider = "first", model = "sibling", key = "key", priority = 1 },
  { kind = "provider_model", provider = "second", model = "test", key = "key", priority = 0 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "responses", priority = 1 }]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("provider-compat sibling authoring"),
    )
    .expect("provider-compat sibling manifest")
}

fn excluded_first_provider() -> BTreeMap<String, u8> {
    let excluded = routecodex_v3_target::V3_MAX_CANDIDATE_ATTEMPTS_PER_REQUEST;
    BTreeMap::from([
        ("first:default:key:test".into(), excluded),
        ("first:default:key:sibling".into(), excluded),
    ])
}

#[tokio::test]
async fn request_local_provider_compat_default_floor_exhausts_without_wait_or_health_mutation() {
    let manifest = target_resolution_manifest("compat_default_floor");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected =
        match resolve_target(&manifest, "compat_default_floor", &BTreeMap::new(), &health) {
            V3RelayProviderTargetResolution::Selected(selected) => selected,
            _ => panic!("valid fixture must select the default-floor provider"),
        };
    let mut failed_candidates =
        BTreeMap::from([(v3_relay_provider_candidate_key(&selected.candidate), 2)]);
    let mut trace = Vec::new();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(
            &crate::execution_control::V3RequestExecutionControl::for_isolated_tests(),
        ),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(
            "compat_default_floor",
            "compat_default_floor",
            "session-compat-default-floor",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut state = V3RelayProviderFailurePolicyState {
        failed_candidates: &mut failed_candidates,
        trace: &mut trace,
        last_external_http: &mut None,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "ProviderReqCompat06ProviderCompat",
        502,
        Some("provider_request_compat_error".to_string()),
        "arguments must be valid JSON".to_string(),
        None,
        &mut state,
    )
    .await
    .expect("request-local compat exhaustion must project without recovery wait");

    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert_eq!(result.event.health_record.failure_count, 0);
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    assert_eq!(result.event.wait_ms, None);
    assert_eq!(
        result.event.action,
        "terminal_request_local_provider_compat_exhausted"
    );
    assert!(result.retry_selected.is_none());
    assert!(result.terminal_projection.is_some());
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
}

#[tokio::test]
async fn relay_provider_compat_failure_keeps_same_provider_sibling_health_neutral() {
    let scope = "relay_provider_compat_sibling";
    let manifest = provider_compat_sibling_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the first model"),
    };
    assert_eq!(selected.candidate.provider_id, "first");
    assert_eq!(selected.candidate.model_id, "test");
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    let mut failed_candidates = BTreeMap::new();
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            scope,
            scope,
            "session-provider-compat-sibling",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "ProviderReqCompat06ProviderCompat",
        400,
        Some("provider_request_compat_error".to_string()),
        "prompt is too long".to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            failed_candidates: &mut failed_candidates,
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("relay compat failure must reselect a different Provider");

    let reselected = result
        .retry_selected
        .expect("compat failure must reselect the different Provider");
    assert_eq!(reselected.candidate.provider_id, "second");
    assert_eq!(reselected.candidate.auth_alias, "key");
    assert_eq!(reselected.candidate.model_id, "test");
    assert!(
        control.dispatched_failed_providers().contains("first"),
        "compat failure excludes the failed Provider for this request"
    );
    let _ = failed_candidates;
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert_eq!(result.event.health_record.failure_count, 0);
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    assert_eq!(result.event.action, "switch_provider");
    assert_eq!(
        result.event.next_provider_key.as_deref(),
        Some("second:default:key:test")
    );
    assert!(
        health
            .store()
            .availability_for_session(
                &context.failure_session_scope,
                "first",
                Some("key"),
                Some("test"),
                v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
            )
            .available
    );
    assert!(
        health
            .store()
            .availability_for_session(
                &context.failure_session_scope,
                "first",
                Some("key"),
                Some("sibling"),
                v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
            )
            .available
    );
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
}

#[tokio::test]
async fn relay_disconnect_with_available_successor_never_switches_or_charges_health() {
    let scope = "relay_terminal_with_successor";
    let manifest = provider_compat_sibling_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let selected = match resolve_target(&manifest, scope, &BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("fixture must select the first model"),
    };
    let target = V3TargetInterpreter::default();
    let captured = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .unwrap();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured),
        failure_session_scope: test_provider_failure_scope(scope, scope, "disconnect").unwrap(),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut trace = Vec::new();
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ClientDisconnect,
        "V3Server16HttpFrame",
        "client_disconnect",
        "client disconnected",
    );
    let result = run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
        &context,
        selected,
        source.source_stage,
        499,
        Some(source.code.clone()),
        source.message.clone(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            failed_candidates: &mut BTreeMap::new(),
            trace: &mut trace,
            last_external_http: &mut None,
        },
        None,
        Some(source),
        None,
        None,
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::ClientDisconnected
    );
    assert!(
        result.decision.exhaustion.default_pool_available
            || result
                .decision
                .exhaustion
                .route_pool_remaining_after_exclusion
                > 0
    );
    assert_eq!(
        result.event.action,
        result.decision.action.observability_label()
    );
    assert_eq!(result.event.health_record.failure_count, 0);
    assert!(result.event.next_provider_key.is_none());
    assert!(result.retry_selected.is_none());
    assert!(!trace.contains(&"V3TargetLocalReselected"));
}

#[tokio::test]
async fn relay_generic_provider_http_400_excludes_provider_and_records_actual_identity_health() {
    let scope = "relay_generic_provider_http_400";
    let manifest = provider_compat_sibling_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the first model"),
    };
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    let mut failed_candidates = BTreeMap::new();
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            scope,
            scope,
            "session-generic-provider-http-400",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        400,
        Some("provider_http_error".to_string()),
        "upstream rejected request".to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            failed_candidates: &mut failed_candidates,
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("generic provider HTTP 400 must follow provider-scoped health handling");

    assert!(control.dispatched_failed_providers().contains("first"));
    let _ = failed_candidates;
    assert_ne!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert_eq!(
        result.event.health_record.state,
        "provider_failure_observed"
    );
    assert_eq!(
        result.event.health_record.failure_count, 1,
        "the actual rejection is counted once"
    );
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    assert!(
        health
            .availability("first", Some("key"), Some("test"), u64::MAX)
            .available
    );
    assert!(
        health
            .store()
            .availability("first", Some("key"), Some("test"), u64::MAX)
            .available,
        "the observation must not cool the identity before its declared gate"
    );
    assert!(
        health
            .store()
            .availability("first", Some("key"), Some("test"), u64::MAX)
            .available,
        "one generic 400 observation must remain below the recoverable threshold"
    );
    assert_eq!(result.event.action, "switch_provider");
    let retry = result
        .retry_selected
        .as_ref()
        .expect("generic provider HTTP 400 must retain the different Provider");
    assert_eq!(retry.candidate.provider_id, "second");
    assert_eq!(retry.candidate.auth_alias, "key");
    assert_eq!(retry.candidate.model_id, "test");
    assert!(
        health
            .availability("first", Some("key"), Some("sibling"), u64::MAX)
            .available
    );
    assert!(result.terminal_projection.is_none());
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
}

#[tokio::test]
async fn relay_upstream_invalid_request_error_keeps_same_provider_sibling_health_neutral() {
    let scope = "relay_upstream_invalid_request_error_sibling";
    let manifest = provider_compat_sibling_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the first model"),
    };
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    let mut failed_candidates = BTreeMap::new();
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            scope,
            scope,
            "session-upstream-invalid-request-error",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderRespInbound01Raw",
        502,
        Some("invalid_request_error".to_string()),
        "DeepSeek chat completion failed with 403: request illegal (code 11140)".to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            failed_candidates: &mut failed_candidates,
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("upstream invalid-request error must be request-local and reselect another Provider");

    let reselected = result
        .retry_selected
        .expect("invalid_request_error must reselect another Provider");
    assert_eq!(reselected.candidate.provider_id, "second");
    assert_eq!(reselected.candidate.auth_alias, "key");
    assert_eq!(reselected.candidate.model_id, "test");
    assert!(
        control.dispatched_failed_providers().contains("first"),
        "invalid_request_error excludes the failed Provider for this request"
    );
    let _ = failed_candidates;
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert_eq!(result.event.health_record.failure_count, 0);
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    assert_eq!(result.event.action, "switch_provider");
    assert_eq!(
        result.event.next_provider_key.as_deref(),
        Some("second:default:key:test")
    );
    assert!(result.terminal_projection.is_none());
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
}

#[tokio::test]
async fn relay_provider_failure_projects_target_expansion_error() {
    let scope = "relay_provider_expansion_failure";
    let mut manifest = global_pool_alive_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select a provider"),
    };
    manifest.providers.clear();
    let mut failed_candidates = BTreeMap::new();
    let mut trace = Vec::new();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(
            &crate::execution_control::V3RequestExecutionControl::for_isolated_tests(),
        ),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(
            scope,
            scope,
            "session-provider-expansion-failure",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        502,
        Some("provider_transport_error".to_string()),
        "transport failed".to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            failed_candidates: &mut failed_candidates,
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("provider-scoped expansion failure must project explicitly");

    assert_eq!(
        result
            .decision
            .exhaustion
            .local_action
            .classified
            .source
            .code,
        "captured_target_plan_expansion_failed"
    );
    assert_eq!(result.event.action, "project_target_resolution_failure");
    assert!(result.retry_selected.is_none());
    let projection = result
        .terminal_projection
        .expect("target expansion failure must project a terminal error");
    assert_eq!(projection.status, 598);
    assert_eq!(
        projection.body["error"]["code"],
        "captured_target_plan_expansion_failed"
    );
    // The attempt stays health-neutral because its own target resolution proved
    // no alternative exists. An ordinary provider failure adds no permanent
    // request-local exclusion before that typed projection.
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert!(
        failed_candidates.is_empty(),
        "an ordinary provider failure must not add a permanent request-local exclusion"
    );
    assert!(
        health
            .availability("first", Some("key1"), Some("gpt-test"), 20_000)
            .available,
        "a terminal target-resolution projection must not mutate provider health"
    );
}
