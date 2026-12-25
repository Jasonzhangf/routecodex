use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::{
    build_v3_error_01_source_raised, build_v3_error_01_source_raised_external,
    V3Error05ExecutionAction, V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink,
    V3ProviderHealthScope,
};
use routecodex_v3_provider_responses::V3ProviderRecoveryKind;
use serde_json::json;

#[test]
fn ordinary_health_policy_is_declared_and_conflicts_do_not_grant_a_decision() {
    let manifest = target_resolution_manifest("health_table_mutation");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let V3RelayProviderTargetResolution::Selected(selected) =
        resolve_target(&manifest, "health_table_mutation", &health)
    else {
        panic!("expected primary target selection");
    };
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_error",
        "upstream 502",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(502),
            code: Some("HTTP_502".to_string()),
            provider_id: Some("primary".to_string()),
            upstream_request_id: None,
            message: Some("upstream 502".to_string()),
        },
    );
    let decision = routecodex_v3_error::V3ErrorHandlingCenter::decide_provider(
        routecodex_v3_error::V3ErrorHandlingCenterInput {
            source,
            action_scope: routecodex_v3_error::V3ErrorActionScope::ProviderKeyModel {
                provider_id: "primary".to_string(),
                auth_alias: "key1".to_string(),
                model_id: "gpt-test".to_string(),
            },
            candidates_remaining: 1,
            source_status: Some(502),
        },
        false,
    );
    let input = V3SharedProviderFailureHealthInput {
        provider_health: &health,
        recovery_control: None,
        selected: &selected,
        candidate_key: "primary:default:key1:gpt-test",
        source_kind: &V3ErrorSourceKind::ProviderFailure,
        provider_http_status: Some(502),
        source_stage: "V3ProviderRespInbound01Raw",
        error_type: Some("provider_http_error"),
        body_read_failure: None,
        is_response_processing_failure: false,
        has_matched_cooldown_policy: false,
        session_turn_limit_rejected: false,
        cancel_recovery_trial: false,
        decision: &decision,
        reason: Some("upstream 502"),
        error_signature: None,
        failure_now_ms: 1_000,
    };

    // Seed a 403 failure so we also prove conflict rejection executes zero health writes.
    let scope = test_provider_failure_scope("health_table_mutation", "health_table_mutation", "s1")
        .expect("scope");
    let err_403 = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_error",
        "forbidden",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(403),
            code: Some("HTTP_403".to_string()),
            provider_id: Some("primary".to_string()),
            upstream_request_id: None,
            message: Some("forbidden".to_string()),
        },
    );
    health
        .record_provider_failure_record_from_source_for_interface(
            &scope,
            "primary",
            "default",
            Some("key1"),
            Some("gpt-test"),
            &err_403,
            900,
        )
        .expect("seed 403");
    let gen_before = health.store().availability_generation();

    // 1. Default table records ordinary 502 failure (`record = None, request_local = false`).
    let baseline = settle_v3_provider_failure_health_precheck_with_rules(
        &input,
        PROVIDER_HEALTH_DECISION_TABLE,
    )
    .expect("baseline decision");
    assert!(baseline.record.is_none());
    assert!(!baseline.request_local);

    // 2. Mutate ONLY the Ordinary rank-71 row to KeepNeutral("mutated_neutral") -> behavior changes.
    let mut mutated = PROVIDER_HEALTH_DECISION_TABLE.to_vec();
    let row = mutated
        .iter_mut()
        .find(|r| {
            r.rank == 71
                && r.key == ProviderHealthRuleKey::Ordinary
                && r.reselect_health_affecting == Some(true)
                && r.trial_failed == Some(false)
        })
        .expect("ordinary rank-71 row");
    row.effect = ProviderHealthEffect::KeepNeutral("mutated_neutral");
    let mutated_out = settle_v3_provider_failure_health_precheck_with_rules(&input, &mutated)
        .expect("mutated decision");
    assert_eq!(
        mutated_out.record.as_ref().map(|r| r.state.as_str()),
        Some("mutated_neutral")
    );

    // 3. Conflicting duplicate rule at rank 71 -> rejected with Err and ZERO store write.
    let mut conflicting = PROVIDER_HEALTH_DECISION_TABLE.to_vec();
    conflicting.push(ProviderHealthDecisionRule::new(
        71,
        ProviderHealthRuleKey::Ordinary,
        Some(true),
        Some(false),
        true,
        false,
        true,
        ProviderHealthEffect::KeepNeutral("conflict"),
    ));
    let conflict_err = settle_v3_provider_failure_health_precheck_with_rules(&input, &conflicting);
    assert!(conflict_err.is_err());
    assert_eq!(health.store().availability_generation(), gen_before);
}

#[test]
fn real_403_takes_precedence_over_compat_labels_but_not_local_processing() {
    for (http, processing, unreadable, expected) in [
        (None, false, false, true),
        (Some(400), false, false, true),
        (Some(401), false, false, false),
        (Some(402), false, false, false),
        (Some(403), false, false, false),
        (Some(429), false, false, false),
        (Some(403), true, false, true),
        (Some(403), false, true, true),
    ] {
        assert_eq!(
            is_health_neutral_request_compat_failure(
                "ProviderReqCompat06ProviderCompat",
                Some("invalid_request_error"),
                http,
                false,
                processing,
                unreadable,
            ),
            expected,
            "{http:?} processing={processing} unreadable={unreadable}"
        );
    }
}

#[test]
fn late_compact_preserves_newer_conversation_turn_limit_rejections() {
    let manifest =
        global_pool_alive_manifest_with_rescue_timeout("conversation-turn-limit", Some(5_000));
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let control = crate::execution_control::V3RequestExecutionControl::from_manifest(
        &manifest,
        "conversation-turn-limit",
    )
    .unwrap();
    let scope = V3ProviderFailureSessionScope::new("listener", "default", "conversation").unwrap();
    let other = V3ProviderFailureSessionScope::new("listener", "default", "another").unwrap();
    let receipt = crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
    health.record_session_turn_limit(&scope, "old");
    health.record_session_turn_limit(&scope, "new");
    health.record_session_turn_limit(&other, "old");
    let generation = control
        .retain_compaction_generation(health.compaction_turn_limit_generation(&scope))
        .unwrap();
    health.record_session_turn_limit(&scope, "new");
    let handoff_generation = control
        .clone()
        .retain_compaction_generation(health.compaction_turn_limit_generation(&scope))
        .unwrap();
    assert_eq!(handoff_generation, generation);
    health.clear_turn_limits_after_compaction(&scope, handoff_generation, &receipt);
    assert!(!health.provider_blocked_until_compact(&scope, "old"));
    assert!(health.provider_blocked_until_compact(&scope, "new"));
    assert!(health.provider_blocked_until_compact(&other, "old"));
}

#[path = "tests/terminal_projection.rs"]
mod terminal_projection;
#[tokio::test]
async fn unmatched_transient_error_releases_transient_admission_before_terminal_wait() {
    let scope = "unmatched_transient_terminal";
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
"#
    .replace("__SCOPE__", scope);
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("unmatched-transient authoring"),
    )
    .expect("unmatched-transient manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let selected = match resolve_target(&manifest, scope, &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    let mut trace = Vec::new();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(
            scope,
            scope,
            "session-unmatched-transient",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderRespInbound01Raw",
        200,
        Some("wrapped_provider_error".to_string()),
        "transient SSE body without a configured response policy".to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("unmatched transient must project through the policy");

    assert_eq!(result.event.action, "terminal_route_and_default_exhausted");
    assert!(result.retry_selected.is_none());
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
    let projection = result
        .terminal_projection
        .expect("unmatched transient exhaustion must be terminal");
    assert_eq!(projection.status, 502);
    assert_eq!(projection.body["error"]["code"], "network_error");
}

/// Client disconnect happens at the transport boundary: this transport *is* the
/// provider boundary and answers with the typed disconnect. The counter is test
/// bookkeeping only — it never creates a bypass path around the real boundary.
struct ClientDisconnectTransport {
    sends: std::sync::atomic::AtomicUsize,
}

impl ClientDisconnectTransport {
    fn new() -> Self {
        Self {
            sends: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn sends(&self) -> usize {
        self.sends.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl routecodex_v3_provider_responses::ResponsesTransport for ClientDisconnectTransport {
    async fn send(
        &self,
        request: routecodex_v3_provider_responses::V3Transport13ResponsesHttpRequest,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderResp14Raw, V3ProviderError> {
        assert_eq!(request.provider_id(), "controlled");
        assert_eq!(request.body()["model"].as_str(), Some("chat-wire-model"));
        self.sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(V3ProviderError::ClientDisconnect {
            request_id: request.request_id().to_string(),
            provider_id: request.provider_id().to_string(),
        })
    }
}

#[tokio::test(start_paused = true)]
async fn client_disconnect_is_typed_terminal_and_does_not_mutate_health_or_action_gate() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 1
routing_group = "controlled"
endpoints = ["openai_chat"]
[servers.controlled.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.controlled]
type = "openai_chat"
base_url = "http://controlled.invalid/v1"
default_model = "chat-wire-model"
auth = { type = "api_key", entries = [{ alias = "controlled", env = "CONTROLLED_KEY" }] }
[providers.controlled.models.chat-wire-model]
wire_name = "chat-wire-model"
supports_streaming = true
capabilities = ["text", "tools", "web_search"]
[route_groups.controlled.pools.chat_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "openai_chat", models = ["chat-client-alias"] }
targets = [{ kind = "provider_model", provider = "controlled", model = "chat-wire-model", key = "controlled", priority = 1 }]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "controlled", model = "chat-wire-model", key = "controlled", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let store = health.store();
    let transport = ClientDisconnectTransport::new();
    let generation_before = store.availability_generation();
    let failure_scope =
        V3ProviderFailureSessionScope::new("controlled", "controlled", "bug0014-typed-disconnect")
            .unwrap();

    for index in 0..3 {
        let sends_before = transport.sends();
        let output = crate::execute_v3_openai_chat_relay_runtime_with_provider_health(
            &manifest,
            crate::V3OpenAiChatRelayRuntimeInput {
                server_id: "controlled".into(),
                failure_session_scope: failure_scope.clone(),
                request_id: format!("req-client-disconnect-{index}"),
                payload: json!({
                    "model":"chat-client-alias",
                    "messages":[{"role":"user","content":"disconnect"}],
                    "stream":false
                }),
            },
            &transport,
            health.clone(),
        )
        .await
        .expect("client disconnect has a typed terminal projection");
        assert_eq!(output.status, 499);
        assert_eq!(
            transport.sends() - sends_before,
            1,
            "a client disconnect is delivered once at the transport boundary; extra sends would mean the request retried or rotated providers"
        );
        assert!(
            output.provider_failure_attempts.is_empty(),
            "client disconnect must not enter the provider failure candidate set: {:?}",
            output.provider_failure_attempts
        );
        let source = output
            .diagnostic_source
            .as_ref()
            .expect("typed terminal source");
        assert_eq!(source.source_kind, V3ErrorSourceKind::ClientDisconnect);
        assert_eq!(source.code, "client_disconnect");
        assert_eq!(
            store.availability_generation(),
            generation_before,
            "client disconnect must not publish a provider health or cooldown change"
        );
    }

    let availability = store.availability_for_interface(
        "controlled",
        "default",
        Some("controlled"),
        Some("chat-wire-model"),
        u64::MAX,
    );
    assert!(availability.available);
    assert!(availability.blocked_scopes.is_empty());
}

mod classified_global;

#[path = "tests/no_first_failure.rs"]
mod no_first_failure;

#[path = "tests/cooldown_exhaustion.rs"]
mod cooldown_exhaustion;

#[path = "tests/provider_compat.rs"]
mod provider_compat;

mod auth_key_policy;

mod matched_policy_fingerprint;

#[path = "tests/probe_recovery.rs"]
mod probe_recovery;

#[path = "tests/relay_error_operator_fault.rs"]
mod relay_error_operator_fault;

// 归一化优先级基线：隔离自适应分数阻断，让用例专测阈值语义。
#[test]
fn late_failure_of_already_cooled_identity_does_not_shadow_recovery_owner() {
    let manifest = target_resolution_manifest("late-cooled-observation");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_provider_failure_scope(
        "late-cooled-observation",
        "late-cooled-observation",
        "late-inflight",
    )
    .unwrap();
    let action = routecodex_v3_error::V3ProviderFailureAction::recoverable(
        "first qualified observation committed cooldown",
    );
    for offset in 0..5 {
        health
            .store
            .record_provider_failure_action("primary", "key1", "gpt-test", &action, 100 + offset)
            .unwrap();
    }
    for offset in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &action,
                1_800_105 + offset,
            )
            .unwrap();
    }
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_transport_error",
        "late in-flight transport failure",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Transport,
            status: None,
            code: Some("provider_transport_error".to_string()),
            provider_id: Some("primary".to_string()),
            upstream_request_id: None,
            message: Some("late in-flight transport failure".to_string()),
        },
    );
    let record = health
        .record_provider_failure_record_from_source_with_policy_for_interface(
            Some(&manifest),
            &scope,
            "primary",
            "default",
            Some("responses"),
            Some("key1"),
            Some("gpt-test"),
            &source,
            502,
            1_800_110,
        )
        .unwrap();
    assert_eq!(record.state, "cooldown");
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        health
            .store
            .acquire_provider_business_recovery_trial_for_interface(
                "primary",
                "default",
                Some("key1"),
                Some("gpt-test"),
                5_400_110,
            )
            .unwrap()
    else {
        panic!("expected business recovery trial at minimum expiry");
    };
    assert!(health
        .store
        .complete_provider_business_recovery_success_with_permit(&permit, 5_400_110)
        .unwrap());
    assert!(
        health
            .session_bound_availability(&scope)
            .availability_for_interface(
                "primary",
                "default",
                Some("key1"),
                Some("gpt-test"),
                5_400_111
            )
            .available,
        "qualified recovery must not remain hidden behind a late precool entry"
    );
}

fn normalize_global_pool_priorities(manifest: &mut V3Config05ManifestPublished) {
    for target in manifest
        .route_groups
        .values_mut()
        .flat_map(|group| group.pools.values_mut())
        .flat_map(|pool| pool.targets.iter_mut())
    {
        target.priority = Some(100);
    }
}

fn test_provider_failure_scope(
    server_id: &str,
    routing_group: &str,
    session_id: &str,
) -> Result<V3ProviderFailureSessionScope, String> {
    V3ProviderFailureSessionScope::new(server_id, routing_group, session_id)
}

fn target_resolution_manifest(scope: &str) -> V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
[providers.primary]
type = "responses"
base_url = "http://primary.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "PRIMARY_KEY" }] }
[providers.primary.models.gpt-test]
wire_name = "gpt-test"
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "primary", model = "gpt-test", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "primary", model = "gpt-test", key = "key1", priority = 1 }
]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("target-resolution authoring"),
    )
    .expect("target-resolution manifest")
}

fn mixed_occurrence_plan() -> (V3Config05ManifestPublished, V3Target09CandidateSetExpanded) {
    use routecodex_v3_config::{
        V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
    };
    let mut manifest = global_pool_alive_manifest("mixed-occurrence-recovery");
    let pools = &mut manifest
        .route_groups
        .get_mut("mixed-occurrence-recovery")
        .unwrap()
        .pools;
    pools
        .get_mut("client_responses")
        .unwrap()
        .targets
        .retain(|target| target.provider.as_deref() == Some("second"));
    let default = pools.get_mut("default").unwrap();
    default
        .targets
        .retain(|target| target.provider.as_deref() == Some("first"));
    default.selection.strategy = V3SelectionStrategy::ActiveQueue;
    default.active_keys = Some(V3ActiveKeyPolicy {
        members: vec![V3ActiveKeyMember {
            provider: "first".into(),
            alias: "key1".into(),
        }],
        retries: 3,
        on_failure: V3ActiveKeyFailureAction::Hold,
    });
    let target = V3TargetInterpreter::default();
    let mut hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        "mixed-occurrence-recovery",
        "responses",
        "/v1/responses",
        &json!({"model":"client-responses","input":"hello"}),
        0,
    )
    .unwrap();
    // Keep the captured primary-to-default plan explicit: model-name routing
    // is covered by the public fixture; this regression owns Error recovery.
    let mut primary = hit.target_plan[0].clone();
    primary.pool_id = "client_responses".into();
    primary.tier_index = 0;
    hit.target_plan[0].tier_index = 1;
    hit.target_plan.insert(0, primary);
    hit.pool_id = "client_responses".into();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    (manifest, expanded)
}

#[test]
fn active_dispatch_does_not_reject_revival_for_a_request_excluded_healthy_provider() {
    let (manifest, expanded) = mixed_occurrence_plan();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let keys = routecodex_v3_target::V3ActiveKeySelectionState::default();
    keys.configure_provider_accounts(&manifest.providers);
    let scope = test_provider_failure_scope(
        "mixed-occurrence-recovery",
        "mixed-occurrence-recovery",
        "session",
    )
    .unwrap();
    let active = V3ActiveKeySelectionContext {
        listener_id: scope.server_id(),
        session_id: Some("session"),
        state: &keys,
        excluded: &BTreeSet::new(),
    };
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure("second");
    let first = expanded
        .candidates
        .iter()
        .find(|c| c.provider_id == "first")
        .unwrap();
    let auto_cooldown_action =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("automatic cooldown");
    for _ in 0..10 {
        health
            .store()
            .record_provider_failure_action(
                "first",
                &first.auth_alias,
                &first.model_id,
                &auto_cooldown_action,
                100,
            )
            .unwrap();
    }
    let selected = select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded.clone(),
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        Some(&control),
        101,
        0,
        Some(&active),
    )
    .expect("Target authorizes first while the healthy second provider is excluded");
    assert_eq!(selected.candidate.provider_id, "first");
    assert!(selected.selected_via_auto_cooldown_revival);
    let mut episode =
        routecodex_v3_target::V3ActiveKeyEpisode::new(selected.active_selection.clone().unwrap());
    assert!(
        prepare_selected_dispatch(
            &selected,
            Some(&expanded),
            Some(&keys),
            Some(&mut episode),
            &control,
            &health,
            &scope,
            102,
            false,
        )
        .unwrap(),
        "dispatch must not count the excluded healthy identity as an alternative"
    );
    assert!(control.undispatched_skipped_identities().is_empty());
    assert!(control.is_provider_excluded("second"));
    assert!(keys.accepted_success(&mut episode).unwrap());
}

#[tokio::test]
async fn legacy_failure_never_prefers_an_unwitnessed_active_successor() {
    let (manifest, expanded) = mixed_occurrence_plan();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let target = V3TargetInterpreter::default();
    let keys = routecodex_v3_target::V3ActiveKeySelectionState::default();
    keys.configure_provider_accounts(&manifest.providers);
    let excluded = BTreeSet::new();
    let active = V3ActiveKeySelectionContext {
        listener_id: "mixed-occurrence-recovery",
        session_id: Some("session"),
        state: &keys,
        excluded: &excluded,
    };
    let scope = test_provider_failure_scope(
        "mixed-occurrence-recovery",
        "mixed-occurrence-recovery",
        "session",
    )
    .unwrap();
    let selected = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        None,
        1,
        0,
        Some(&active),
    )
    .unwrap();
    assert!(
        selected.active_selection.is_none(),
        "selected={selected:?}; expanded={expanded:?}"
    );
    let observe_control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    observe_control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    let observed = observe_v3_target_successors(
        &expanded,
        &health.session_bound_availability(&scope),
        &health,
        Some(&observe_control),
        &scope,
        Some(&keys),
        v3_relay_provider_policy_now_epoch_ms().unwrap(),
    );
    assert!(
        !observed.is_empty(),
        "active successor observation: expanded={expanded:?}"
    );
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&expanded),
        failure_session_scope: test_provider_failure_scope(
            "mixed-occurrence-recovery",
            "mixed-occurrence-recovery",
            "session",
        )
        .unwrap(),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut trace = Vec::new();
    let mut witness = None;
    let mut state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut witness,
    };
    let result = run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
        &context,
        selected.clone(),
        "V3ProviderReqOutbound09TransportRequest",
        429,
        Some("provider_http_429".into()),
        "controlled failure".into(),
        None,
        &mut state,
        None,
        None,
        Some(429),
        None,
        Some(&keys),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::Reselect,
        "the eligible active default must remain a recovery successor: {:?}",
        result.event
    );
    assert!(
        result
            .retry_selected
            .as_ref()
            .is_none_or(|next| next.active_selection.is_some()),
        "an observed active successor must return through Target choice before preferred dispatch"
    );
    let excluded_providers = control.dispatched_failed_providers();
    let excluded = expanded
        .candidates
        .iter()
        .filter(|candidate| excluded_providers.contains(&candidate.provider_id))
        .map(V3TargetCandidate::active_key_identity)
        .collect();
    let active = V3ActiveKeySelectionContext {
        listener_id: scope.server_id(),
        session_id: Some("session"),
        state: &keys,
        excluded: &excluded,
    };
    let successor = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        Some(&control),
        1,
        0,
        Some(&active),
    )
    .unwrap();
    assert_eq!(successor.occurrence.pool_id, "default");
    assert!(refresh_selected_dispatch(
        &successor,
        Some(&expanded),
        Some(&keys),
        Some(&control),
        &health,
        &scope,
        None,
        1,
        false
    )
    .is_ok());
    let mut untagged = successor.clone();
    untagged.active_selection = None;
    assert!(
        refresh_selected_dispatch(
            &untagged,
            Some(&expanded),
            Some(&keys),
            Some(&control),
            &health,
            &scope,
            None,
            1,
            false
        )
        .is_err(),
        "None must not bypass an active occurrence's dispatch guard"
    );
    let mut episode =
        routecodex_v3_target::V3ActiveKeyEpisode::new(successor.active_selection.unwrap());
    for _ in 0..4 {
        episode.begin_attempt().unwrap();
        keys.record_delivery_failure(&mut episode).unwrap();
    }
    let observed = observe_v3_target_successors(
        &expanded,
        &health.session_bound_availability(&scope),
        &health,
        Some(&control),
        &scope,
        Some(&keys),
        1,
    );
    assert!(
        observed.is_empty(),
        "held-only default cannot count as a health successor"
    );
    let mut trace = Vec::new();
    let mut witness = None;
    let mut held_state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut witness,
    };
    let held = run_v3_relay_provider_failure_policy_with_response_source_and_active_keys(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        429,
        Some("provider_http_429".into()),
        "controlled final failure".into(),
        None,
        &mut held_state,
        None,
        None,
        Some(429),
        None,
        Some(&keys),
        false,
    )
    .await
    .unwrap();
    assert_eq!(held.event.health_record.state, "last_candidate_terminal");
    assert_eq!(held.event.health_record.failure_count, 0);
}

#[test]
fn active_dispatch_observes_health_changes_after_selection_without_spending_a_send() {
    use routecodex_v3_config::{
        V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
    };
    use routecodex_v3_target::{V3ActiveKeyEpisode, V3ActiveKeyScope, V3ActiveKeySelectionState};
    let manifest = target_resolution_manifest("active-dispatch-health");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let V3RelayProviderTargetResolution::Selected(mut selected) =
        resolve_target(&manifest, "active-dispatch-health", &health)
    else {
        panic!("healthy target");
    };
    let candidate = &selected.candidate;
    let scope = V3ActiveKeyScope {
        listener_id: "active-dispatch-health".into(),
        routing_group_id: "active-dispatch-health".into(),
        pool_id: "default".into(),
    };
    let keys = V3ActiveKeySelectionState::default();
    let identity = candidate.active_key_identity();
    keys.configure(
        scope.clone(),
        V3ActiveKeyPolicy {
            members: vec![V3ActiveKeyMember {
                provider: identity.provider_id.clone(),
                alias: identity.auth_alias.clone(),
            }],
            retries: 3,
            on_failure: V3ActiveKeyFailureAction::Hold,
        },
        V3SelectionStrategy::ActiveQueue,
        std::slice::from_ref(&identity),
    )
    .unwrap();
    let selection = keys
        .choose(
            &scope,
            &BTreeSet::from([identity]),
            &BTreeSet::new(),
            Some("session"),
        )
        .unwrap()
        .unwrap();
    let session = test_provider_failure_scope(
        "active-dispatch-health",
        "active-dispatch-health",
        "session",
    )
    .unwrap();
    selected.active_selection = Some(selection.clone());
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let mut healthy = V3ActiveKeyEpisode::new(selection.clone());
    assert!(prepare_selected_dispatch(
        &selected,
        None,
        Some(&keys),
        Some(&mut healthy),
        &control,
        &health,
        &session,
        1,
        false,
    )
    .unwrap());
    healthy.cancel();
    let changed_action =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("health changed after planning");
    for _ in 0..10 {
        health
            .store()
            .record_provider_failure_action(
                &candidate.provider_id,
                &candidate.auth_alias,
                &candidate.model_id,
                &changed_action,
                2,
            )
            .unwrap();
    }
    let mut episode = V3ActiveKeyEpisode::new(selection);
    assert!(!prepare_selected_dispatch(
        &selected,
        None,
        Some(&keys),
        Some(&mut episode),
        &control,
        &health,
        &session,
        3,
        false,
    )
    .unwrap());
    assert!(
        !keys.accepted_success(&mut episode).unwrap(),
        "a newly unavailable identity must not spend an actual send or accept success"
    );
}

#[test]
fn hold_during_recovery_acquisition_releases_trial_without_consuming_a_dispatch() {
    use routecodex_v3_config::{
        V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
    };
    use routecodex_v3_target::{V3ActiveKeyEpisode, V3ActiveKeyScope, V3ActiveKeySelectionState};
    let manifest =
        global_pool_alive_manifest_with_rescue_timeout("post-acquire-selection", Some(60_000));
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let V3RelayProviderTargetResolution::Selected(mut selected) =
        resolve_target(&manifest, "post-acquire-selection", &health)
    else {
        panic!("healthy target")
    };
    let identity = selected.candidate.active_key_identity();
    let scope = V3ActiveKeyScope {
        listener_id: "post-acquire-selection".into(),
        routing_group_id: "post-acquire-selection".into(),
        pool_id: "default".into(),
    };
    let keys = V3ActiveKeySelectionState::default();
    keys.configure(
        scope.clone(),
        V3ActiveKeyPolicy {
            members: vec![V3ActiveKeyMember {
                provider: identity.provider_id.clone(),
                alias: identity.auth_alias.clone(),
            }],
            retries: 3,
            on_failure: V3ActiveKeyFailureAction::Hold,
        },
        V3SelectionStrategy::ActiveQueue,
        std::slice::from_ref(&identity),
    )
    .unwrap();
    let selection = keys
        .choose(
            &scope,
            &BTreeSet::from([identity.clone()]),
            &BTreeSet::new(),
            None,
        )
        .unwrap()
        .unwrap();
    selected.active_selection = Some(selection.clone());
    let mut unsent = V3ActiveKeyEpisode::new(selection.clone());
    let control = crate::execution_control::V3RequestExecutionControl::from_manifest(
        &manifest,
        "post-acquire-selection",
    )
    .unwrap();
    health
        .store()
        .add_cooldown_entry_for_interface(
            routecodex_v3_provider_responses::V3ProviderIdentityRef::new(
                &identity.provider_id,
                Some(&identity.auth_alias),
                Some(&identity.model_id),
            ),
            &identity.interface_id,
            "probe",
            1000,
            1000,
        )
        .unwrap();
    assert!(control
        .acquire_business_recovery_trial(
            &health.store(),
            &identity.provider_id,
            &identity.interface_id,
            &identity.auth_alias,
            &identity.model_id,
            2000
        )
        .unwrap());
    for _ in 0..4 {
        let mut sibling = V3ActiveKeyEpisode::new(selection.clone());
        sibling.begin_attempt().unwrap();
        keys.record_delivery_failure(&mut sibling).unwrap();
    }
    assert!(
        !begin_v3_active_dispatch(&selected, Some(&keys), Some(&mut unsent), &control, 2000)
            .unwrap(),
        "hold after acquisition must reject the unsent generation"
    );
    assert!(!keys.accepted_success(&mut unsent).unwrap());
    let other = crate::execution_control::V3RequestExecutionControl::from_manifest(
        &manifest,
        "post-acquire-selection",
    )
    .unwrap();
    assert!(
        other
            .acquire_business_recovery_trial(
                &health.store(),
                &identity.provider_id,
                &identity.interface_id,
                &identity.auth_alias,
                &identity.model_id,
                2000
            )
            .unwrap(),
        "no-send rejection must release its trial without deferring cadence"
    );
}

fn codec_failure_manifest(scope: &str) -> V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
[providers.primary]
type = "responses"
base_url = "http://primary.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "PRIMARY_KEY" }] }
[providers.primary.models.gpt-test]
wire_name = "gpt-test"
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "primary", model = "gpt-test", key = "key1", priority = 1 }
]
[error]
provider_error_default_path = [
  { step = "wait_retry", retry_mode = "retry_same", max_attempts = 3, backoff_ms = 0 },
  { step = "cooldown", scope = "provider_model", duration_ms = 900000, provider_global_failure = false },
  { step = "project", reason_code = "provider_failure" },
]
[[error.provider_error_action_policy]]
policy_id = "provider_response_event_codec_failure_reselect"
match = { provider_code = "provider_response_event_codec_failure" }
path = [
  { step = "wait_retry", retry_mode = "reselect_before_client_projection", max_attempts = 2, backoff_ms = 1000 },
  { step = "project", reason_code = "provider_response_event_codec_failure" },
]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("codec-failure authoring"),
    )
    .expect("codec-failure manifest")
}

#[test]
fn cancelled_business_recovery_trial_releases_single_flight_ownership() {
    let manifest = global_pool_alive_manifest("cancelled_recovery_trial");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let now_ms = v3_relay_provider_policy_now_epoch_ms().unwrap();
    let pending_action =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("pending business trial");
    let stage1_seed_ms = now_ms.saturating_sub(
        routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms
            + routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
            + 1,
    );
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "first",
                "key1",
                "gpt-test",
                &pending_action,
                stage1_seed_ms,
            )
            .expect("provider stage 1 cooldown setup");
    }
    let seed_now_ms = now_ms.saturating_sub(
        routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms,
    );
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "first",
                "key1",
                "gpt-test",
                &pending_action,
                seed_now_ms,
            )
            .expect("provider stage 2 cooldown setup");
    }
    let first_control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    assert!(first_control
        .acquire_business_recovery_trial(
            &health.store,
            "first",
            "default",
            "key1",
            "gpt-test",
            now_ms
        )
        .expect("initial trial acquisition"));
    let contender = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    assert!(
        !contender
            .acquire_business_recovery_trial(
                &health.store,
                "first",
                "default",
                "key1",
                "gpt-test",
                now_ms
            )
            .expect("second contender blocked while trial active"),
        "active business trial must hold single-flight ownership"
    );
    drop(first_control);
    assert!(
        contender
            .acquire_business_recovery_trial(
                &health.store,
                "first",
                "default",
                "key1",
                "gpt-test",
                now_ms
            )
            .expect("trial reacquisition after cancellation"),
        "dropping the cancelled trial control must release single-flight ownership"
    );
}

fn global_pool_alive_manifest(scope: &str) -> V3Config05ManifestPublished {
    global_pool_alive_manifest_with_rescue_timeout(scope, None)
}

fn global_pool_alive_manifest_with_rescue_timeout(
    scope: &str,
    residence_timeout_ms: Option<u64>,
) -> V3Config05ManifestPublished {
    global_pool_alive_manifest_with_provider_names(scope, residence_timeout_ms, "first", "second")
}

fn global_pool_alive_manifest_with_provider_names(
    scope: &str,
    residence_timeout_ms: Option<u64>,
    first_provider: &str,
    second_provider: &str,
) -> V3Config05ManifestPublished {
    let execution = match residence_timeout_ms {
        Some(residence_timeout_ms) => format!(
            r#"
[servers.__SCOPE__.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.__SCOPE__.execution.attempt_store]
residence_timeout_ms = {residence_timeout_ms}
"#
        ),
        None => String::new(),
    };
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
__EXECUTION__
[providers.__FIRST_PROVIDER__]
type = "responses"
base_url = "http://first.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "FIRST_KEY" }] }
[providers.__FIRST_PROVIDER__.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools", "reasoning"]
[providers.__SECOND_PROVIDER__]
type = "responses"
base_url = "http://second.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "SECOND_KEY" }] }
[providers.__SECOND_PROVIDER__.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "__FIRST_PROVIDER__", model = "gpt-test", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "__SECOND_PROVIDER__", model = "gpt-test", key = "key1", priority = 2 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "__FIRST_PROVIDER__", model = "gpt-test", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "__SECOND_PROVIDER__", model = "gpt-test", key = "key1", priority = 2 }
]
"#
    .replace("__EXECUTION__", &execution)
    .replace("__SCOPE__", scope)
    .replace("__FIRST_PROVIDER__", first_provider)
    .replace("__SECOND_PROVIDER__", second_provider);
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("global-pool-alive authoring"),
    )
    .expect("global-pool-alive manifest")
}

fn resolve_target(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    health: &V3ProviderFailureRuntimeHealth,
) -> V3RelayProviderTargetResolution {
    let failure_session_scope =
        test_provider_failure_scope(server_id, server_id, "target-resolution-session")
            .expect("target resolution session scope");
    resolve_target_for_scope(manifest, server_id, health, &failure_session_scope, 1)
}

fn resolve_target_for_scope(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    health: &V3ProviderFailureRuntimeHealth,
    failure_session_scope: &V3ProviderFailureSessionScope,
    now_ms: u64,
) -> V3RelayProviderTargetResolution {
    resolve_v3_relay_target_outcome(V3RelayProviderTargetResolutionInput {
        manifest,
        server_id,
        failure_session_scope,
        entry_kind: "responses",
        endpoint_path: "/v1/responses",
        body: &json!({"model":"client-responses","input":"hello"}),
        provider_health: health,
        now_ms,
        deterministic_sample: 0,
    })
}

#[test]
fn recovered_primary_failback_is_not_starved_by_backup_successes() {
    let manifest = global_pool_alive_manifest("failback_liveness");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failure = V3ProviderFailureAction::recoverable("transport");

    let selected = resolve_target(&manifest, "failback_liveness", &health);
    let V3RelayProviderTargetResolution::Selected(selected) = selected else {
        panic!("healthy primary must be selected");
    };
    assert_eq!(selected.candidate.provider_id, "second");

    for now_ms in 101..106 {
        health
            .store
            .record_provider_failure_action("second", "key1", "gpt-test", &failure, now_ms)
            .expect("primary stage 1 failure");
    }
    for now_ms in 1_800_106..1_800_111 {
        health
            .store
            .record_provider_failure_action("second", "key1", "gpt-test", &failure, now_ms)
            .expect("primary stage 2 failure");
    }
    let selected = resolve_target(&manifest, "failback_liveness", &health);
    let V3RelayProviderTargetResolution::Selected(selected) = selected else {
        panic!("backup must be selected while primary is blocked");
    };
    assert_eq!(selected.candidate.provider_id, "first");

    for now_ms in 1_800_115..1_800_165 {
        health
            .store
            .record_provider_key_success("first", "key1", "gpt-test", now_ms)
            .expect("stable backup success");
    }
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        health
            .store
            .acquire_provider_business_recovery_trial_for_interface(
                "second",
                "default",
                Some("key1"),
                Some("gpt-test"),
                5_400_111,
            )
            .expect("business trial acquisition")
    else {
        panic!("blocked primary business trial permit");
    };
    assert!(health
        .store
        .complete_provider_business_recovery_success_with_permit(&permit, 5_400_111)
        .expect("semantic business trial recovery"));

    let selected = resolve_target_for_scope(
        &manifest,
        "failback_liveness",
        &health,
        &test_provider_failure_scope(
            "failback_liveness",
            "failback_liveness",
            "target-resolution-session",
        )
        .expect("target resolution session scope"),
        5_400_112,
    );
    let V3RelayProviderTargetResolution::Selected(selected) = selected else {
        panic!("recovered primary must be selected");
    };
    assert_eq!(selected.candidate.provider_id, "second");
}

#[tokio::test]
async fn runtime_policy_maps_account_and_recoverable_http_classes_to_global_health() {
    let mut manifest = global_pool_alive_manifest("global_status_policy");
    normalize_global_pool_priorities(&mut manifest);
    // Confirmed account/auth failures and HTTP 403 share the 5-consecutive threshold.
    let cases = [
        (401, "invalid_api_key", 5),
        (402, "payment_required", 5),
        (403, "permission_error", 5),
        (403, "insufficient_quota", 5),
        (429, "insufficient_quota", 5),
        (429, "provider_http_error", 10),
        (500, "provider_http_error", 5),
        (502, "provider_http_error", 5),
        (599, "provider_http_error", 5),
    ];
    for (status, code, threshold) in cases {
        let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
        let scope = test_provider_failure_scope(
            "global_status_policy",
            "global_status_policy",
            "runtime-policy-status",
        )
        .expect("failure session scope");
        for attempt in 1..=threshold {
            let now_ms = 10_000 + attempt as u64;
            let source = build_v3_error_01_source_raised_external(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderRespInbound01Raw",
                code,
                "upstream status",
                V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: Some(status),
                    code: Some(code.to_string()),
                    provider_id: Some("first".to_string()),
                    upstream_request_id: None,
                    message: Some("upstream status".to_string()),
                },
            );
            let record = health
                .record_provider_failure_record_from_source(
                    &scope,
                    "first",
                    Some("key1"),
                    Some("gpt-test"),
                    &source,
                    now_ms,
                )
                .expect("real typed provider failure must record");
            assert_eq!(record.failure_count, attempt as u32);
            assert_eq!(
                record.state,
                if threshold == 1 || attempt == threshold {
                    "cooldown"
                } else {
                    "provider_failure_observed"
                }
            );
            assert_eq!(
                record.cooldown_until_ms.is_some(),
                threshold == 1 || attempt == threshold,
                "status {status} must use its declared threshold"
            );
        }
        assert_eq!(
            health
                .store()
                .availability_for_session(&scope, "first", Some("key1"), Some("gpt-test"), 10_010)
                .available,
            false,
            "status {status} must leave the exact identity unavailable at threshold"
        );
        assert!(
            health
                .store()
                .availability_for_session(&scope, "second", Some("key1"), Some("gpt-test"), 10_010)
                .available,
            "status {status} cooldown must remain exact to the failed identity"
        );
    }

    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = test_provider_failure_scope(
        "global_status_policy",
        "global_status_policy",
        "runtime-policy-negative",
    )
    .expect("failure session scope");
    // Generic provider rejection counts once and remains below the threshold.
    let rejection_source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderReqOutbound09TransportRequest",
        "provider_http_error",
        "request rejected",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(400),
            code: Some("provider_http_error".to_string()),
            provider_id: Some("first".to_string()),
            upstream_request_id: None,
            message: Some("request rejected".to_string()),
        },
    );
    for attempt in 0..2 {
        let now_ms = 20_000 + attempt as u64;
        let record = health
            .record_provider_failure_record_from_source_with_policy_for_interface(
                Some(&manifest),
                &scope,
                "first",
                "default",
                Some("responses"),
                Some("key1"),
                Some("gpt-test"),
                &rejection_source,
                400,
                now_ms,
            )
            .expect("ordinary provider policy failure must remain distinct from a Source01 fault");
        assert_eq!(
            record.failure_count,
            attempt + 1,
            "generic rejection counts once; attempt={attempt}"
        );
        assert_eq!(record.state, "provider_failure_observed");
        let available = health
            .store()
            .availability_for_session(&scope, "first", Some("key1"), Some("gpt-test"), now_ms)
            .available;
        assert!(
            available,
            "generic rejection must stay available before its observation; attempt={attempt}"
        );
    }
    assert!(
        health
            .store()
            .availability_for_session(&scope, "first", Some("key1"), Some("gpt-test"), 20_010)
            .available,
        "one generic 400 observation must remain below the recoverable threshold"
    );
}

#[test]
fn target_resolution_exhausts_until_a_provider_is_trial_ready() {
    let scope = "global_pool_alive";
    let manifest = global_pool_alive_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(scope, scope, "session-all-cooldown")
        .expect("failure session scope");
    let now = 2_000_000;
    let seed_action = routecodex_v3_error::V3ProviderFailureAction::recoverable(
        "seed exact global cooldown for target selection",
    );
    for provider_id in ["first", "second"] {
        for _ in 0..10 {
            health
                .store
                .record_provider_failure_action(provider_id, "key1", "gpt-test", &seed_action, now)
                .expect("target selection must use the real global cooldown owner");
        }
    }

    let pending = resolve_target_for_scope(&manifest, scope, &health, &session, now + 10);
    let V3RelayProviderTargetResolution::Selected(revived) = pending else {
        panic!("when all providers are in revivable auto-cooldown, Target must revive one");
    };
    assert!(revived.selected_via_auto_cooldown_revival);
    let ready = resolve_target_for_scope(&manifest, scope, &health, &session, now + 60 * 60_000);
    let V3RelayProviderTargetResolution::Selected(selected) = ready else {
        panic!("once both deadlines pass, Target can select a Provider for a trial");
    };
    assert!(
        ["first", "second"].contains(&selected.candidate.provider_id.as_str()),
        "unexpected selected candidate: {}",
        selected.candidate.provider_id
    );
}

#[test]
fn session_cooldown_is_not_labeled_as_global_probe_pending() {
    let scope = "session_transient_bypass";
    let manifest = global_pool_alive_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session =
        test_provider_failure_scope(scope, scope, "session-only").expect("failure session scope");
    let policy = routecodex_v3_provider_responses::V3ProviderFailurePolicy {
        failure_threshold: 1,
        cooldown_scope: routecodex_v3_provider_responses::V3ProviderFailureCooldownScope::Session,
        ..Default::default()
    };
    health
        .store()
        .record_provider_failure_in_session_with_policy_for_interface(
            &session,
            "first",
            "default",
            Some("key1"),
            Some("gpt-test"),
            Some("session cooldown"),
            None,
            2_000_000,
            Some(policy),
        )
        .expect("session cooldown should be recorded");

    let session_availability = health.session_bound_availability(&session);
    let reader = V3SessionGlobalSchedulingReader {
        session: &session_availability,
        global: &health,
        reserved_control: None,
    };
    let scheduling = V3ProviderSchedulingReader::scheduling_projection(
        &reader, "first", "key1", "gpt-test", 1, 1, 2_000_001,
    );
    assert!(!scheduling.available);
    assert!(!scheduling
        .blocked_scopes
        .iter()
        .any(|scope| scope == "provider_cooldown_probe_pending"));
    let projection = health.store().availability_for_session(
        &session,
        "first",
        Some("key1"),
        Some("gpt-test"),
        2_000_001,
    );
    assert!(!projection.available);
    assert!(projection
        .blocked_scopes
        .iter()
        .any(|scope| scope.starts_with("provider_failure_session:")));
}

#[test]
fn exhaustion_rescue_identity_is_model_scoped() {
    let mut identities = BTreeSet::new();
    assert!(identities.insert(("opencode-go-zen", "key1", "mimo-v2.5-free",)));
    assert!(identities.insert(("opencode-go-zen", "key1", "hy3-free")));
    assert!(!identities.insert(("opencode-go-zen", "key1", "mimo-v2.5-free",)));
}

fn assert_resolution_failure(
    resolution: V3RelayProviderTargetResolution,
    expected_stage: &str,
    expected_code: &str,
) {
    let V3RelayProviderTargetResolution::Failed(failure) = resolution else {
        panic!("expected independent target-resolution source failure");
    };
    let source = failure.source;
    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert_eq!(source.source_stage, expected_stage);
    assert_eq!(source.code, expected_code);
}

#[test]
fn classifier_failure_preserves_its_own_error01_stage_and_code() {
    let manifest = target_resolution_manifest("resolution_classifier");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);

    assert_resolution_failure(
        resolve_target(&manifest, "missing-server", &health),
        "V3Router05RequestClassified",
        "target_resolution_classification_failed",
    );
}

#[test]
fn route_plan_failure_preserves_its_own_error01_stage_and_code() {
    let mut manifest = target_resolution_manifest("resolution_plan");
    manifest
        .route_groups
        .get_mut("resolution_plan")
        .expect("route group")
        .pools
        .remove("default");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);

    assert_resolution_failure(
        resolve_target(&manifest, "resolution_plan", &health),
        "V3Router06RoutePoolResolved",
        "target_resolution_route_plan_failed",
    );
}

#[test]
fn candidate_expansion_failure_preserves_its_own_error01_stage_and_code() {
    let mut manifest = target_resolution_manifest("resolution_expand");
    manifest.providers.remove("primary");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);

    assert_resolution_failure(
        resolve_target(&manifest, "resolution_expand", &health),
        "V3Target09CandidateSetExpanded",
        "target_resolution_candidate_expansion_failed",
    );
}

#[test]
fn unavailable_candidate_is_exhaustion_not_runtime_failure() {
    let manifest = target_resolution_manifest("resolution_exhausted");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = test_provider_failure_scope(
        "resolution_exhausted",
        "resolution_exhausted",
        "target-resolution-session",
    )
    .expect("target resolution session scope");
    let expanded = build_v3_relay_target_candidates(&V3RelayProviderTargetResolutionInput {
        manifest: &manifest,
        server_id: "resolution_exhausted",
        failure_session_scope: &scope,
        entry_kind: "responses",
        endpoint_path: "/v1/responses",
        body: &json!({"model":"client-responses","input":"hello"}),
        provider_health: &health,
        now_ms: 1,
        deterministic_sample: 0,
    })
    .unwrap_or_else(|_| panic!("expanded"));
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure("primary");

    let Err(exhausted) = select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded,
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        Some(&control),
        1,
        0,
        None,
    ) else {
        panic!("unavailable selected candidates must produce typed exhaustion");
    };
    assert!(!exhausted.attempted_candidates.is_empty());
}

#[test]
fn post_commit_response_stream_failure_updates_global_key_health_after_ten() {
    let manifest = target_resolution_manifest("post_commit_sse_counted");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(
        "post_commit_sse_counted",
        "post_commit_sse_counted",
        "counted-session",
    )
    .expect("counted session scope");
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_response_sse_stream",
        "Responses SSE event must be a JSON object",
    );

    for _ in 0..10 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-commit response stream failure must update key health");
    }

    let projection =
        routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
            &health,
            "primary",
            "key1",
            "gpt-test",
            1,
            1,
            v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
        );
    assert_eq!(projection.score_milli, 50);
    assert!(!projection.available);
}

#[test]
fn post_commit_transient_stream_failures_count_toward_global_cooldown() {
    // 统一错误模型回归：瞬态型 post-commit 流失败（无状态码）不允许
    // health-neutral 旁路；同一身份连续十次进入全局冷却。
    let manifest = target_resolution_manifest("post_commit_transient_counted");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(
        "post_commit_transient_counted",
        "post_commit_transient_counted",
        "transient-session",
    )
    .expect("transient session scope");
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider.sse_decode",
        "Responses SSE event was not decodable JSON",
    );

    for _ in 0..10 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-commit transient stream failure must update key health");
    }

    let fresh_session = test_provider_failure_scope(
        "post_commit_transient_counted",
        "post_commit_transient_counted",
        "fresh-observer-session",
    )
    .expect("fresh session scope");
    let projection =
        routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
            &health,
            "primary",
            "key1",
            "gpt-test",
            1,
            1,
            v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
        );
    assert_eq!(projection.score_milli, 50);
    assert!(
        !projection.available,
        "ten transient post-commit failures must cool the key down globally"
    );
    let fresh_projection = health.store().availability_for_session(
        &fresh_session,
        "primary",
        Some("key1"),
        Some("gpt-test"),
        v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
    );
    assert!(
        !fresh_projection.available,
        "global cooldown must be visible to a fresh session"
    );
}

#[test]
fn incomplete_key_identity_fails_before_provider_cooldown_write() {
    let manifest = target_resolution_manifest("incomplete_key_identity");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let action = V3ProviderFailureAction {
        class_code: "provider_auth_failure".to_string(),
        failure_fingerprint: None,
        recovery: V3ProviderRecoveryKind::IrrecoverableGlobalCooldown,
        scope: V3ProviderHealthScope::GlobalProviderKey,
    };
    let scope = test_provider_failure_scope(
        "incomplete_key_identity",
        "incomplete_key_identity",
        "scope",
    )
    .expect("failure session scope");

    let result = health.record_provider_key_failure_action(
        "primary",
        None,
        None,
        &action,
        v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
    );
    assert!(result.is_err());
    assert!(
        health
            .store()
            .availability_for_session(&scope, "primary", None, None, u64::MAX)
            .available
    );
}

#[test]
fn post_commit_sse_failures_cool_provider_and_block_fresh_session() {
    let manifest = target_resolution_manifest("post_commit_sse_transient");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failed_session = test_provider_failure_scope(
        "post_commit_sse_transient",
        "post_commit_sse_transient",
        "failed-session",
    )
    .expect("failed session scope");
    let fresh_session = test_provider_failure_scope(
        "post_commit_sse_transient",
        "post_commit_sse_transient",
        "fresh-session",
    )
    .expect("fresh session scope");
    let before =
        routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
            &health, "primary", "key1", "gpt-test", 1, 1, 2_000_000,
        );

    let stage1_now_ms = v3_relay_provider_policy_now_epoch_ms()
        .expect("current epoch")
        .saturating_sub(
            routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
                + 5_000,
        );
    let stage1_action = V3ProviderFailureAction::recoverable("stage 1 preseed");
    for _ in 0..5 {
        health
            .store()
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &stage1_action,
                stage1_now_ms,
            )
            .expect("stage 1 setup");
    }
    for _ in 0..5 {
        health
            .record_post_commit_provider_stream_failure(
                &failed_session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                "provider_response_sse_inter_event_timeout",
                "controlled post-commit SSE EOF",
            )
            .expect("post-commit SSE observation must close cleanly");
    }

    let now_ms = v3_relay_provider_policy_now_epoch_ms().expect("current epoch");
    assert!(
        !health
            .store()
            .availability_for_session(
                &fresh_session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                now_ms,
            )
            .available
    );
    assert!(!health
        .store()
        .provider_cooldown_probe_keys_due(u64::MAX)
        .expect("provider cooldown probe query")
        .is_empty());
    let after = routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
        &health, "primary", "key1", "gpt-test", 1, 1, 2_000_000,
    );
    assert!(!after.available);
    assert_eq!(after.effective_priority, before.effective_priority);
}

#[tokio::test]
async fn target_resolution_failure_projects_itself_instead_of_prior_provider_429() {
    let mut manifest = target_resolution_manifest("resolution_policy");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, "resolution_policy", &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select a provider"),
    };
    manifest.providers.remove("primary");
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(
            "resolution_policy",
            "resolution_policy",
            "session-resolution-policy",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut None,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        429,
        Some("provider_transport_error".to_string()),
        "prior provider returned 429".to_string(),
        None,
        &mut state,
    )
    .await
    .expect("ordinary provider policy failure must remain distinct from a Source01 fault");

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
    assert_eq!(
        result
            .decision
            .exhaustion
            .local_action
            .classified
            .source
            .source_stage,
        "V3Target09CandidateSetExpanded"
    );
    let projection = result
        .terminal_projection
        .expect("non-provider target-resolution failure is terminal");
    assert_eq!(projection.status, 598);
    assert_ne!(projection.status, 429);
    assert_eq!(
        projection.body["error"]["code"],
        "captured_target_plan_expansion_failed"
    );
    assert!(!projection
        .body
        .to_string()
        .contains("prior provider returned 429"));
}

#[tokio::test]
async fn captured_relay_protocol_admission_does_not_truncate_failure_reselection() {
    let mut manifest = global_pool_alive_manifest("relay_protocol_filter");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, "relay_protocol_filter", &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("fixture must select the first provider"),
    };
    let selected_key = v3_relay_provider_candidate_key(&selected.candidate);
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    manifest.providers.clear();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            "relay_protocol_filter",
            "relay_protocol_filter",
            "session-relay-protocol-filter",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };

    let observed = match observe_failure_target_plan(
        Some(&context.manifest),
        context.captured_target_09,
        false,
        &context.failure_session_scope,
        context.provider_health,
        &health.session_bound_availability(&context.failure_session_scope),
        context.recovery_control,
        &selected,
        None,
        1,
        context.deterministic_sample,
    ) {
        Ok(Ok(observed)) => observed,
        _ => panic!("captured target plan must observe a successor"),
    };
    let Some(reselected) = observed.retry_alternative else {
        panic!("provider failure must reselect from the full captured route pool");
    };
    assert_ne!(
        v3_relay_provider_candidate_key(&reselected.candidate),
        selected_key
    );
}

#[test]
fn openai_chat_image_url_request_selects_multimodal_pool() {
    let scope = "chat_image_multimodal";
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["openai_chat", "responses"]
[providers.multimodal]
type = "anthropic"
base_url = "http://multimodal.invalid/v1"
default_model = "mini-m3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MM_KEY" }] }
[providers.multimodal.models.mini-m3]
wire_name = "mini-m3"
capabilities = ["text", "tools", "multimodal", "vision"]
[providers.text]
type = "openai_chat"
base_url = "http://text.invalid/v1"
default_model = "ds-flash"
auth = { type = "api_key", entries = [{ alias = "key1", env = "TXT_KEY" }] }
[providers.text.models.ds-flash]
wire_name = "ds-flash"
capabilities = ["text", "tools"]
[route_groups.__SCOPE__.pools.multimodal]
selection = { strategy = "priority" }
match = { precedence = 0, required_capabilities = ["multimodal"] }
targets = [
  { kind = "provider_model", provider = "multimodal", model = "mini-m3", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "text", model = "ds-flash", key = "key1", priority = 1 }
]
"#
    .replace("__SCOPE__", scope);
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("chat image multimodal authoring"),
    )
    .expect("chat image multimodal manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failure_session_scope = V3ProviderFailureSessionScope::new(scope, scope, "image-session")
        .expect("image session scope");
    let body = json!({
        "model": "ds-flash",
        "messages": [{
            "role": "user",
            "content": [
                {"type": "text", "text": "what is this?"},
                {"type": "image_url", "image_url": {"url": "https://example.com/cat.jpg"}}
            ]
        }]
    });
    let resolution = resolve_v3_relay_target_outcome(V3RelayProviderTargetResolutionInput {
        manifest: &manifest,
        server_id: scope,
        failure_session_scope: &failure_session_scope,
        entry_kind: "openai_chat",
        endpoint_path: "/v1/chat/completions",
        body: &body,
        provider_health: &health,
        now_ms: 1,
        deterministic_sample: 0,
    });
    match resolution {
        V3RelayProviderTargetResolution::Selected(selected) => {
            assert_eq!(
                selected.candidate.provider_id, "multimodal",
                "openai_chat image_url request must select the multimodal pool target"
            );
        }
        _other => panic!("openai_chat image_url request must resolve to a target"),
    }
}

fn transport_thrash_manifest(scope: &str) -> V3Config05ManifestPublished {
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
auth = { type = "api_key", entries = [{ alias = "key1", env = "FIRST_KEY1" }, { alias = "key2", env = "FIRST_KEY2" }] }
[providers.first.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools", "reasoning"]
[providers.second]
type = "responses"
base_url = "http://second.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "SECOND_KEY" }] }
[providers.second.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 3 },
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key2", priority = 2 },
  { kind = "provider_model", provider = "second", model = "gpt-test", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 3 },
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key2", priority = 2 },
  { kind = "provider_model", provider = "second", model = "gpt-test", key = "key1", priority = 1 }
]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("transport-thrash authoring"),
    )
    .expect("transport-thrash manifest")
}

#[tokio::test]
async fn transport_error_switches_provider_family() {
    let manifest = transport_thrash_manifest("transport_thrash");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let selected = match resolve_target(&manifest, "transport_thrash", &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the first provider"),
    };
    assert!(
        ["first", "second"].contains(&selected.candidate.provider_id.as_str()),
        "unexpected selected candidate: {}",
        selected.candidate.provider_id
    );
    assert_eq!(selected.candidate.auth_alias, "key1");
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(&manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            "transport_thrash",
            "transport_thrash",
            "session-transport-thrash",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut None,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        502,
        Some("provider_transport_error".to_string()),
        "error sending request for url".to_string(),
        None,
        &mut state,
    )
    .await
    .expect("ordinary provider policy failure must remain distinct from a Source01 fault");

    let reselected = result
        .retry_selected
        .expect("transport failure must reselect");
    assert_eq!(reselected.candidate.provider_id, "second");
    assert_eq!(reselected.candidate.auth_alias, "key1");
    assert_eq!(
        control.dispatched_failed_providers(),
        std::collections::BTreeSet::from(["first".to_string()])
    );
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
    assert_eq!(
        result.event.health_record.failure_count, 0,
        "health-neutral transport failure does not increment provider health failure_count"
    );
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    assert!(
        health
            .availability("first", Some("key1"), Some("gpt-test"), 10_000)
            .available,
        "one failure must leave the key available to independent requests"
    );
    assert!(
        health
            .availability("first", Some("key2"), Some("gpt-test"), 10_000)
            .available,
        "the untried sibling key must stay eligible"
    );
    assert!(
        health
            .availability("second", Some("key1"), Some("gpt-test"), 10_000)
            .available,
        "another provider must stay eligible"
    );
    assert!(
        health
            .store()
            .availability_for_session(
                &context.failure_session_scope,
                "first",
                Some("key1"),
                Some("gpt-test"),
                10_000,
            )
            .available,
        "one policy-only transport observation must remain below the recoverable threshold"
    );
    assert!(
        health
            .store()
            .availability_for_session(
                &context.failure_session_scope,
                "first",
                Some("key2"),
                Some("gpt-test"),
                10_000,
            )
            .available,
        "the sibling key must keep its own health"
    );
    assert!(
        health
            .store()
            .availability_for_session(
                &context.failure_session_scope,
                "second",
                Some("key1"),
                Some("gpt-test"),
                10_000,
            )
            .available,
        "another provider must keep its own health"
    );
}

#[tokio::test]
async fn provider_project_step_cannot_override_terminal_projection_status() {
    let scope = "path_project_override";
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
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 1 }
]
[[error.provider_error_action_policy]]
policy_id = "path_only"
scope = { provider_type = "responses", model_id = "gpt-test" }
match = { http_status = 503 }
[[error.provider_error_action_policy.path]]
step = "project"
reason_code = "path_rate_limit"
public_code = "E_PATH_RATE_LIMIT"
"#
    .replace("__SCOPE__", scope);
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("path-project authoring"),
    )
    .expect("path-project manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(scope, scope, "session-path-project")
            .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut None,
    };

    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderReqOutbound09TransportRequest",
        503,
        Some("provider_http_503".to_string()),
        "service unavailable".to_string(),
        None,
        &mut state,
    )
    .await
    .expect("ordinary provider policy failure must remain distinct from a Source01 fault");

    let projection = result
        .terminal_projection
        .expect("default-floor exhausted non-429 failure must be terminal");
    assert_eq!(
        projection.status, 502,
        "terminal pool exhaustion must use the declared public network error"
    );
    assert_eq!(
        projection.body["error"]["code"], "network_error",
        "project step public_code must not override terminal pool exhaustion"
    );
}

#[tokio::test]
async fn matched_response_policy_identity_drives_retry_without_message_rematch() {
    let scope = "response_policy_identity";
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
[[providers.first.response_error_policy]]
policy_id = "exact_response_policy"
[providers.first.response_error_policy.match]
http_status = 200
content_contains_any = ["original diagnostic payload"]
[[providers.first.response_error_policy.path]]
step = "wait_retry"
retry_mode = "retry_same"
max_attempts = 3
backoff_ms = 7000
backoff_multiplier = 2
[[providers.first.response_error_policy.path]]
step = "project"
reason_code = "wrapped_provider_error"
public_code = "E_WRAPPED_PROVIDER"
[[providers.first.response_error_policy]]
policy_id = "reselect_then_retry_policy"
[providers.first.response_error_policy.match]
http_status = 429
[[providers.first.response_error_policy.path]]
step = "wait_retry"
retry_mode = "reselect_before_client_projection"
max_attempts = 3
backoff_ms = 5000
[[providers.first.response_error_policy.path]]
step = "project"
reason_code = "reselect_exhausted"
public_code = "E_RESELECT_EXHAUSTED"
[providers.first.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text", "tools"]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "gpt-test", key = "key1", priority = 1 }
]
"#
    .replace("__SCOPE__", scope);
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&source).expect("response-policy authoring"),
    )
    .expect("response-policy manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let selected = match resolve_target(&manifest, scope, &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(scope, scope, "session-policy-id")
            .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let matched_policy = manifest
        .error
        .provider_error_action_policy
        .iter()
        .find(|policy| policy.policy_id == "exact_response_policy")
        .expect("response-policy fixture must expose its captured policy");
    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderRespInbound01Raw",
        200,
        Some("provider_embedded_error".to_string()),
        "compressed message no longer contains configured keyword".to_string(),
        Some(matched_policy),
        &mut V3RelayProviderFailurePolicyState {
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("ordinary provider policy failure must remain distinct from a Source01 fault");

    assert_ne!(
        result.event.action, "policy_retry_same",
        "configured RetrySame must not create a production same-candidate retry"
    );
    assert_eq!(result.event.action, "terminal_route_and_default_exhausted");
    assert!(result.retry_selected.is_none());
    assert!(result.terminal_projection.is_some());
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
}

#[tokio::test]
async fn provider_response_event_codec_failure_never_retries_same_candidate() {
    let scope = "codec_failure_no_retry";
    let manifest = codec_failure_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(&manifest, scope, &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure(&selected.candidate.provider_id);
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest: &manifest,
        captured_target_09: None,
        failure_session_scope: test_provider_failure_scope(scope, scope, "session-codec")
            .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    assert_eq!(
        V3RelayProviderFailureRetryPolicy::from_manifest(&manifest).same_candidate_retries,
        0,
        "the default path must never expose a same-candidate retry budget"
    );
    let result = run_v3_relay_provider_failure_policy(
        &context,
        selected,
        "V3ProviderRespInbound01Raw",
        502,
        Some("provider_response_event_codec_failure".to_string()),
        "provider response event codec failed: Anthropic codec malformed reasoning content"
            .to_string(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            trace: &mut trace,
            last_external_http: &mut None,
        },
    )
    .await
    .expect("ordinary provider policy failure must remain distinct from a Source01 fault");

    assert_ne!(
        result.event.action, "policy_retry_same",
        "codec failure must never spend the same-candidate retry budget"
    );
    assert!(
        !trace.contains(&"V3TargetPolicyRetriedSame"),
        "codec failure must not allocate a same-candidate retry counter"
    );
    assert!(
        !trace.contains(&"V3TargetPolicyRetriedSame"),
        "codec failure trace must not contain V3TargetPolicyRetriedSame: {trace:?}"
    );
}

#[test]
fn s05_s06_pre_send_revalidation_account_rotation_and_concurrency() {
    let config_toml = r#"
version = 3
[providers.s05_prov_a]
type = "responses"
base_url = "https://example.invalid/a/v1"
default_model = "m1"
concurrency = { max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }
account_rotation = { members = ["ak1", "ak2"] }
auth = { type = "api_key", entries = [
  { alias = "ak1", api_key = "k1" },
  { alias = "ak2", api_key = "k2" }
] }
[providers.s05_prov_a.models.m1]
wire_name = "m1"
[providers.s05_prov_b]
type = "responses"
base_url = "https://example.invalid/b/v1"
default_model = "m1"
auth = { type = "api_key", entries = [{ alias = "bk1", api_key = "bk" }] }
[providers.s05_prov_b.models.m1]
wire_name = "m1"
[servers.main]
bind = "127.0.0.1"
port = 4444
routing_group = "main"
endpoints = ["responses"]
[servers.main.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.main.execution.attempt_store]
residence_timeout_ms = 5000
[route_groups.main.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "s05_prov_a", model = "m1", priority = 100 },
  { kind = "provider_model", provider = "s05_prov_b", model = "m1", priority = 10 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(config_toml).unwrap())
            .expect("manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let keys = routecodex_v3_target::V3ActiveKeySelectionState::default();
    keys.configure_provider_accounts(&manifest.providers);
    let scope = test_provider_failure_scope("main", "main", "s05-s06-session").expect("scope");
    let target = V3TargetInterpreter::default();
    let hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        "main",
        "responses",
        "/v1/responses",
        &json!({"model": "m1", "input": "hello"}),
        0,
    )
    .expect("resolve opaque target");
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let active_ctx = V3ActiveKeySelectionContext {
        listener_id: "main",
        session_id: Some("s05-s06-session"),
        state: &keys,
        excluded: &BTreeSet::new(),
    };
    let selected = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        None,
        1_000,
        0,
        Some(&active_ctx),
    )
    .expect("initial selection");
    assert_eq!(selected.candidate.provider_id, "s05_prov_a");
    assert_eq!(selected.candidate.auth_alias, "ak1");

    // s05: Advance account_rotation generation between selection and prepare_selected_dispatch
    let rot_selection = selected
        .account_rotation
        .as_ref()
        .expect("account rotation selection");
    keys.advance_provider_account_after_failure(rot_selection);
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "main")
            .expect("control s05");
    let admitted_after_rot = prepare_selected_dispatch(
        &selected,
        Some(&expanded),
        Some(&keys),
        None,
        &control,
        &health,
        &scope,
        1_001,
        false,
    )
    .expect("prepare dispatch s05");
    assert!(
        !admitted_after_rot,
        "s05: post-selection account rotation change must invalidate stale selection before send"
    );

    // s06: Saturate in-flight concurrency between selection and prepare_selected_dispatch
    let selected_fresh = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &scope,
        &health.session_bound_availability(&scope),
        &health,
        None,
        1_002,
        0,
        Some(&active_ctx),
    )
    .expect("reselection after rotation");
    assert_eq!(selected_fresh.candidate.provider_id, "s05_prov_a");
    assert_eq!(selected_fresh.candidate.auth_alias, "ak2");

    let tracker =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared();
    let lease_key = format!(
        "{}:{}",
        selected_fresh.candidate.provider_id, selected_fresh.candidate.auth_alias
    );
    let _lease = tracker.enter(&lease_key);
    let control2 =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "main")
            .expect("control s06");
    let admitted_while_saturated = prepare_selected_dispatch(
        &selected_fresh,
        Some(&expanded),
        Some(&keys),
        None,
        &control2,
        &health,
        &scope,
        1_003,
        false,
    )
    .expect("prepare dispatch s06");
    assert!(
        !admitted_while_saturated,
        "s06: post-selection concurrency saturation must reject dispatch before send"
    );
    assert!(
        control2
            .undispatched_skipped_identities()
            .contains(&selected_fresh.candidate.active_key_identity()),
        "s06: undispatched skip must be recorded in V3RequestExecutionControl"
    );
}

#[test]
fn session_and_identity_isolation_preserves_zero_wait_and_independent_health() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.iso_srv]
bind = "127.0.0.1"
port = 5559
routing_group = "iso_rg"
endpoints = ["responses"]
[providers.prov_a]
default_model = "model-a"
auth = { type = "api_key", entries = [
  { alias = "key-a", api_key = "sk-a" },
  { alias = "key-b", api_key = "sk-b" }
] }
[providers.prov_a.interfaces.default]
type = "responses"
base_url = "http://prov-a.invalid/v1"
[providers.prov_a.interfaces.alternate]
type = "responses"
base_url = "http://prov-a-alt.invalid/v1"
[providers.prov_a.models.model-a]
wire_name = "model-a"
[providers.prov_a.models.model-b]
wire_name = "model-b"
[providers.prov_b]
type = "responses"
base_url = "http://prov-b.invalid/v1"
default_model = "model-a"
auth = { type = "api_key", entries = [{ alias = "key-a", api_key = "sk-ba" }] }
[providers.prov_b.models.model-a]
wire_name = "model-a"
[route_groups.iso_rg.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "prov_a", model = "model-a", key = "key-a", priority = 20 },
  { kind = "provider_model", provider = "prov_b", model = "model-a", key = "key-a", priority = 10 },
]
"#,
        )
        .expect("isolation authoring"),
    )
    .expect("isolation manifest");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope_a = test_provider_failure_scope("iso_srv", "iso_rg", "session-a").unwrap();
    let scope_b = test_provider_failure_scope("iso_srv", "iso_rg", "session-b").unwrap();
    assert_ne!(scope_a, scope_b);

    // 1. Single transient recoverable error in session A does not trigger global cooldown or
    // degrade session B (zero waiting, no unwarranted degradation).
    let transient_src = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3Transport13ResponsesHttpRequest",
        "provider_transport_error",
        "transient eof",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Transport,
            status: None,
            code: Some("TRANSPORT_ERROR".to_string()),
            provider_id: Some("prov_a".to_string()),
            upstream_request_id: None,
            message: Some("transient eof".to_string()),
        },
    );
    let rec_transient = health
        .record_provider_failure_record_from_source_with_policy_for_interface(
            Some(&manifest),
            &scope_a,
            "prov_a",
            "default",
            Some("responses"),
            Some("key-a"),
            Some("model-a"),
            &transient_src,
            502,
            10_000,
        )
        .expect("record transient failure");
    assert!(rec_transient.cooldown_until_ms.is_none());
    assert!(
        health
            .store
            .availability_for_session_for_interface(
                &scope_a,
                "prov_a",
                "default",
                Some("key-a"),
                Some("model-a"),
                10_001,
            )
            .available,
        "single transient error must not cause immediate global cooldown"
    );
    assert!(
        health
            .store
            .availability_for_session_for_interface(
                &scope_b,
                "prov_a",
                "default",
                Some("key-a"),
                Some("model-a"),
                10_001,
            )
            .available,
        "session B must remain healthy and unblocked"
    );

    // 2. Non-429 5-tuple identity isolation in the same session:
    // cooling prov_a:default:key-a:model-a (5 consecutive 401 auth failures) does NOT affect
    // key-b, model-b, alternate interface, or prov_b.
    let auth_src = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_error",
        "unauthorized",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(401),
            code: Some("HTTP_401".to_string()),
            provider_id: Some("prov_a".to_string()),
            upstream_request_id: None,
            message: Some("invalid api key".to_string()),
        },
    );
    for idx in 0..5u64 {
        let rec = health
            .record_provider_failure_record_from_source_with_policy_for_interface(
                Some(&manifest),
                &scope_a,
                "prov_a",
                "default",
                Some("responses"),
                Some("key-a"),
                Some("model-a"),
                &auth_src,
                401,
                10_100 + idx,
            )
            .expect("record 401 auth failure");
        assert_eq!(rec.cooldown_until_ms.is_some(), idx == 4);
    }
    assert!(
        !health
            .availability_for_interface("prov_a", "default", Some("key-a"), Some("model-a"), 10_105)
            .available
    );
    for (prov, iface, key, model) in [
        ("prov_a", "default", "key-b", "model-a"),
        ("prov_a", "default", "key-a", "model-b"),
        ("prov_a", "alternate", "key-a", "model-a"),
        ("prov_b", "default", "key-a", "model-a"),
    ] {
        assert!(
            health
                .availability_for_interface(prov, iface, Some(key), Some(model), 10_101)
                .available,
            "sibling 5-tuple identity {prov}:{iface}:{key}:{model} must stay isolated"
        );
    }

    // 3. 429 score/backoff isolation per auth key + session B success does not clear session A's state.
    let rate_limit_src = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_429",
        "rate limited",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: Some("HTTP_429".to_string()),
            provider_id: Some("prov_a".to_string()),
            upstream_request_id: None,
            message: Some("rate limited".to_string()),
        },
    );
    for idx in 0..10u64 {
        health
            .record_provider_failure_record_from_source_with_policy_for_interface(
                Some(&manifest),
                &scope_a,
                "prov_a",
                "default",
                Some("responses"),
                Some("key-b"),
                Some("model-b"),
                &rate_limit_src,
                429,
                20_000 + idx * 100,
            )
            .expect("record 429");
    }
    assert!(
        !health
            .availability_for_interface("prov_a", "default", Some("key-b"), Some("model-b"), 21_000)
            .available,
        "10x 429 within 120s cools key-b"
    );
    // Session B success on prov_b does NOT clear prov_a key-a / key-b cooldown state.
    health
        .store
        .record_provider_key_success_for_interface("prov_b", "default", "key-a", "model-a", 21_050)
        .expect("record session B success on prov_b");
    assert!(
        !health
            .availability_for_interface("prov_a", "default", Some("key-a"), Some("model-a"), 21_051)
            .available
    );
    assert!(
        !health
            .availability_for_interface("prov_a", "default", Some("key-b"), Some("model-b"), 21_051)
            .available
    );
    assert!(
        health
            .availability_for_interface("prov_b", "default", Some("key-a"), Some("model-a"), 21_051)
            .available
    );
}

#[test]
fn transport_error_stays_health_neutral_unless_matched_cooldown_policy_applies() {
    let manifest = target_resolution_manifest("transport_health_table");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let V3RelayProviderTargetResolution::Selected(selected) =
        resolve_target(&manifest, "transport_health_table", &health)
    else {
        panic!("expected primary target selection");
    };
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3Transport13ResponsesHttpRequest",
        "provider_transport_error",
        "peer closed connection without sending TLS close_notify",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Transport,
            status: None,
            code: Some("TRANSPORT_ERROR".to_string()),
            provider_id: Some("primary".to_string()),
            upstream_request_id: None,
            message: Some("peer closed connection without sending TLS close_notify".to_string()),
        },
    );
    let decision = routecodex_v3_error::V3ErrorHandlingCenter::decide_provider(
        routecodex_v3_error::V3ErrorHandlingCenterInput {
            source,
            action_scope: routecodex_v3_error::V3ErrorActionScope::ProviderKeyModel {
                provider_id: "primary".to_string(),
                auth_alias: "key1".to_string(),
                model_id: "gpt-test".to_string(),
            },
            candidates_remaining: 1,
            source_status: Some(502),
        },
        false,
    );

    let neutral_input = V3SharedProviderFailureHealthInput {
        provider_health: &health,
        recovery_control: None,
        selected: &selected,
        candidate_key: "primary:default:key1:gpt-test",
        source_kind: &V3ErrorSourceKind::ProviderFailure,
        provider_http_status: None,
        source_stage: "V3Transport13ResponsesHttpRequest",
        error_type: Some("provider_transport_error"),
        body_read_failure: None,
        is_response_processing_failure: false,
        has_matched_cooldown_policy: false,
        session_turn_limit_rejected: false,
        cancel_recovery_trial: false,
        decision: &decision,
        reason: Some("peer closed connection without sending TLS close_notify"),
        error_signature: None,
        failure_now_ms: 1_000,
    };
    let interrupted_input = V3SharedProviderFailureHealthInput {
        body_read_failure: Some(&V3ProviderBodyReadFailure::new(
            "peer closed connection without sending TLS close_notify",
            V3ProviderBodyReadFailureOrigin::UpstreamReadError,
        )),
        ..neutral_input
    };
    let interrupted_out = settle_v3_provider_failure_health_precheck(&interrupted_input)
        .expect("upstream response interruption decision");
    assert!(
        interrupted_out.record.is_none(),
        "a real upstream response body interruption must be charged"
    );

    let neutral_out = settle_v3_provider_failure_health_precheck(&neutral_input)
        .expect("neutral transport decision");
    let record = neutral_out
        .record
        .expect("unmatched provider_transport_error without interruption evidence must remain health-neutral");
    assert_eq!(record.failure_count, 0);
    assert_eq!(record.cooldown_until_ms, None);

    let policy_input = V3SharedProviderFailureHealthInput {
        has_matched_cooldown_policy: true,
        ..neutral_input
    };
    let policy_out = settle_v3_provider_failure_health_precheck(&policy_input)
        .expect("matched cooldown policy transport decision");
    assert!(
        policy_out.record.is_none(),
        "explicit matched cooldown policy must authorize health failure recording"
    );
}

/// Drive the shared Relay failure policy for one body-read failure so the case
/// under test runs through the real Error04/Error05 successor facts.
async fn relay_body_read_failure_event(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    body_read_failure: Option<&V3ProviderBodyReadFailure>,
    error_type: &str,
) -> V3RelayProviderFailurePolicyResult {
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(manifest);
    let V3RelayProviderTargetResolution::Selected(selected) =
        resolve_target(manifest, server_id, &health)
    else {
        panic!("valid fixture must select the first provider");
    };
    let target = V3TargetInterpreter::default();
    let captured_target_09 = target
        .expand_candidates(manifest, target.classify_kind(selected.route.clone()), 0)
        .expect("capture Target09 before execution");
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&control),
        manifest,
        captured_target_09: Some(&captured_target_09),
        failure_session_scope: test_provider_failure_scope(
            server_id,
            server_id,
            "body-read-session",
        )
        .expect("test failure session scope"),
        provider_health: &health,
        deterministic_sample: 0,
    };
    let mut trace = Vec::new();
    let mut state = V3RelayProviderFailurePolicyState {
        trace: &mut trace,
        last_external_http: &mut None,
    };
    run_v3_relay_provider_failure_policy_with_response_source(
        &context,
        selected,
        "V3ProviderRespInbound01Raw",
        502,
        Some(error_type.to_string()),
        "error decoding response body: connection closed while reading body".to_string(),
        None,
        &mut state,
        None,
        None,
        None,
        body_read_failure,
    )
    .await
    .expect("upstream body-read failure must settle through the shared policy")
}

fn upstream_body_interruption(reason: &'static str) -> V3ProviderBodyReadFailure {
    V3ProviderBodyReadFailure::new(reason, V3ProviderBodyReadFailureOrigin::UpstreamReadError)
}

#[tokio::test]
async fn upstream_body_interruption_with_successor_candidate_is_charged() {
    let manifest = transport_thrash_manifest("body_interruption_successor");
    let result = relay_body_read_failure_event(
        &manifest,
        "body_interruption_successor",
        Some(&upstream_body_interruption("truncated upstream body")),
        "provider_transport_error",
    )
    .await;
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::Reselect,
        "a surviving routed candidate must stay selectable: {:?}",
        result.event
    );
    assert_eq!(
        result
            .retry_selected
            .as_ref()
            .map(|next| next.candidate.provider_id.clone()),
        Some("second".to_string()),
        "reselect must move to the surviving routed candidate"
    );
    assert_eq!(
        result.event.health_record.failure_count, 1,
        "a real upstream interruption with a usable successor must be charged: {:?}",
        result.event.health_record
    );
    assert_eq!(
        result.event.health_record.provider_key,
        "first:default:key1:gpt-test"
    );
}

#[tokio::test]
async fn upstream_body_interruption_on_last_candidate_stays_health_neutral() {
    let manifest = target_resolution_manifest("body_interruption_last_candidate");
    let result = relay_body_read_failure_event(
        &manifest,
        "body_interruption_last_candidate",
        Some(&upstream_body_interruption("truncated upstream body")),
        "provider_transport_error",
    )
    .await;
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::ProjectTerminal,
        "the last eligible candidate must keep its terminal decision: {:?}",
        result.event
    );
    assert_eq!(
        result.event.health_record.failure_count, 0,
        "no usable successor means no charge: {:?}",
        result.event.health_record
    );
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
}

#[tokio::test]
async fn upstream_body_interruption_on_only_candidate_stays_health_neutral() {
    let manifest = codec_failure_manifest("body_interruption_only_candidate");
    let result = relay_body_read_failure_event(
        &manifest,
        "body_interruption_only_candidate",
        Some(&upstream_body_interruption("truncated upstream body")),
        "provider_transport_error",
    )
    .await;
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::ProjectTerminal,
        "a sole candidate has no successor to reselect: {:?}",
        result.event
    );
    assert_eq!(
        result.event.health_record.failure_count, 0,
        "a sole candidate must stay health-neutral: {:?}",
        result.event.health_record
    );
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
}

#[tokio::test]
async fn transport_failure_without_interruption_evidence_stays_health_neutral() {
    let manifest = transport_thrash_manifest("body_interruption_absent");
    let result = relay_body_read_failure_event(
        &manifest,
        "body_interruption_absent",
        None,
        "provider_transport_error",
    )
    .await;
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::Reselect,
        "a plain transport failure still reselects: {:?}",
        result.event
    );
    assert_eq!(
        result.event.health_record.failure_count, 0,
        "a plain transport failure without interruption evidence stays neutral: {:?}",
        result.event.health_record
    );
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
}

#[tokio::test]
async fn timer_elapsed_body_read_failure_stays_health_neutral() {
    let manifest = transport_thrash_manifest("body_interruption_timer");
    let timer_elapsed = V3ProviderBodyReadFailure::new(
        "provider SSE stream did not produce a first frame within timeout",
        V3ProviderBodyReadFailureOrigin::TimerElapsed,
    );
    let result = relay_body_read_failure_event(
        &manifest,
        "body_interruption_timer",
        Some(&timer_elapsed),
        "provider_transport_error",
    )
    .await;
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::Reselect,
        "a timer-driven body-read failure still reselects: {:?}",
        result.event
    );
    assert_eq!(
        result.event.health_record.failure_count, 0,
        "a local timer budget is a provider timeout, not an upstream interruption: {:?}",
        result.event.health_record
    );
    assert_eq!(
        result.event.health_record.state,
        "request_local_provider_compat"
    );
}

#[tokio::test]
async fn zero_frame_empty_response_with_successor_is_charged_and_neutral_without_one() {
    // `provider_response_empty` is the zero-frame EOF class from BUG-0048. The
    // upstream really closed before its first frame, so it is a real upstream
    // interruption rather than a local timer. It must charge only while a usable
    // successor survives, and stay neutral on the last and the only candidate.
    let with_successor = transport_thrash_manifest("empty_successor");
    let charged = relay_body_read_failure_event(
        &with_successor,
        "empty_successor",
        None,
        "provider_response_empty",
    )
    .await;
    assert_eq!(
        charged.decision.action,
        V3Error05ExecutionAction::Reselect,
        "an empty response with a surviving candidate must reselect: {:?}",
        charged.event
    );
    assert_eq!(
        charged.event.health_record.failure_count, 1,
        "an empty response with a usable successor must be charged: {:?}",
        charged.event.health_record
    );
    assert_eq!(
        charged.event.health_record.provider_key,
        "first:default:key1:gpt-test"
    );

    let last_candidate = target_resolution_manifest("empty_last_candidate");
    let neutral_last = relay_body_read_failure_event(
        &last_candidate,
        "empty_last_candidate",
        None,
        "provider_response_empty",
    )
    .await;
    assert_eq!(
        neutral_last.decision.action,
        V3Error05ExecutionAction::ProjectTerminal,
        "the last eligible candidate keeps its terminal decision: {:?}",
        neutral_last.event
    );
    assert_eq!(
        neutral_last.event.health_record.failure_count, 0,
        "an empty response on the last candidate stays neutral: {:?}",
        neutral_last.event.health_record
    );

    let only_candidate = codec_failure_manifest("empty_only_candidate");
    let neutral_only = relay_body_read_failure_event(
        &only_candidate,
        "empty_only_candidate",
        None,
        "provider_response_empty",
    )
    .await;
    assert_eq!(
        neutral_only.decision.action,
        V3Error05ExecutionAction::ProjectTerminal,
        "a sole candidate has no successor to reselect: {:?}",
        neutral_only.event
    );
    assert_eq!(
        neutral_only.event.health_record.failure_count, 0,
        "an empty response on the only candidate stays neutral: {:?}",
        neutral_only.event.health_record
    );
}

#[test]
fn serialized_selection_reserves_in_flight_slot_before_next_hit() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.serial_srv]
bind = "127.0.0.1"
port = 19191
routing_group = "serial_srv"
endpoints = ["responses"]
[servers.serial_srv.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.serial_srv.execution.attempt_store]
residence_timeout_ms = 5000

[route_groups.serial_srv.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "serial_p1", model = "m1", priority = 10 },
  { kind = "provider_model", provider = "serial_p2", model = "m2", priority = 10 },
]

[providers.serial_p1]
type = "responses"
base_url = "https://serial-p1.example.invalid/v1"
default_model = "m1"
concurrency = { max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-serial-1" }] }
[providers.serial_p1.models.m1]
wire_name = "m1"

[providers.serial_p2]
type = "responses"
base_url = "https://serial-p2.example.invalid/v1"
default_model = "m2"
concurrency = { max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-serial-2" }] }
[providers.serial_p2.models.m2]
wire_name = "m2"
"#,
        )
        .expect("parse serial manifest"),
    )
    .expect("compile serial manifest");

    let target = V3TargetInterpreter::default();
    let hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        "serial_srv",
        "responses",
        "/v1/responses",
        &json!({"model": "m1", "input": "hello"}),
        0,
    )
    .expect("resolve opaque target");
    let mut expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .expect("expand candidates");
    expanded
        .candidates
        .sort_by(|a, b| a.provider_id.cmp(&b.provider_id));
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope1 =
        test_provider_failure_scope("serial_srv", "serial_srv", "req-serial-1").expect("scope1");
    let scope2 =
        test_provider_failure_scope("serial_srv", "serial_srv", "req-serial-2").expect("scope2");
    let control1 =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "serial_srv")
            .expect("control1");
    let control2 =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "serial_srv")
            .expect("control2");

    let first = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &scope1,
        &health.session_bound_availability(&scope1),
        &health,
        Some(&control1),
        2_000,
        0,
        None,
    )
    .expect("first selection succeeds");

    let second = select_v3_target_with_session_then_global(
        &target,
        expanded,
        &scope2,
        &health.session_bound_availability(&scope2),
        &health,
        Some(&control2),
        2_001,
        0,
        None,
    )
    .expect("second selection succeeds on distinct candidate");

    assert_ne!(
        first.candidate.provider_id, second.candidate.provider_id,
        "serialized selection + in-flight reservation must prevent two concurrent hits from landing on the same max_in_flight=1 candidate"
    );

    control1.release_reserved_in_flight();
    control2.release_reserved_in_flight();
}

#[tokio::test]
async fn attempt_recovery_always_switches_when_alternative_exists_even_after_residence_expiry() {
    for has_alternative in [false, true] {
        for timed_out in [false, true] {
            for expired in [false, true] {
                let residence_ms = if expired { 1 } else { 60_000 };
                let manifest = global_pool_alive_manifest_with_rescue_timeout(
                    "attempt_rec",
                    Some(residence_ms),
                );
                let control = crate::execution_control::V3RequestExecutionControl::from_manifest(
                    &manifest,
                    "attempt_rec",
                )
                .expect("control");
                if expired {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                let actual = attempt_recovery(Some(&control), timed_out, has_alternative)
                    .expect("attempt_recovery decision");
                let expected = if has_alternative {
                    AttemptRecovery::SwitchToAlternative
                } else {
                    AttemptRecovery::ProjectTerminal
                };
                assert_eq!(
                    actual, expected,
                    "has_alternative={has_alternative} timed_out={timed_out} expired={expired}"
                );
            }
        }
    }
}
