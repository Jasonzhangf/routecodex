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
    let selected = match resolve_target(&manifest, scope, &std::collections::BTreeMap::new(), &health) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let mut failed_candidates = std::collections::BTreeMap::from([(
        v3_relay_provider_candidate_key(&selected.candidate),
        2,
    )]);
    let mut trace = Vec::new();
    let context = V3RelayProviderFailurePolicyContext {
        recovery_control: Some(&crate::execution_control::V3RequestExecutionControl::for_isolated_tests()),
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
            failed_candidates: &mut failed_candidates,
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
    let gate = &health.action_gate;
    let transport = ClientDisconnectTransport::new();
    let generation_before = store.availability_generation();
    let failure_scope =
        V3ProviderFailureSessionScope::new("controlled", "controlled", "bug0014-typed-disconnect")
            .unwrap();
    let key = crate::V3ProviderActionGateKey::new(
        &failure_scope,
        v3_relay_provider_candidate_key_parts(
            "controlled",
            Some("default"),
            Some("controlled"),
            Some("chat-wire-model"),
        ),
        "client_disconnect",
    )
    .unwrap();

    let seeded = gate
        .record_failure(&key)
        .expect("seed the exact action lane");
    assert!(seeded.minimum_delay_ms > 0);
    let mut control = Box::pin(gate.wait_for_active_failure(key.clone()));
    assert!(futures_util::poll!(control.as_mut()).is_pending());
    assert_eq!(
        gate.active_waiters(&key).unwrap(),
        1,
        "seeded lane must expose its live waiter"
    );
    drop(control);
    assert_eq!(
        gate.active_waiters(&key).unwrap(),
        0,
        "dropping the control unregisters its waiter"
    );

    for index in 0..3 {
        let sends_before = transport.sends();
        let mut request = Box::pin(
            crate::execute_v3_openai_chat_relay_runtime_with_provider_health(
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
            ),
        );
        let output = std::future::poll_fn(|cx| {
            let progress = std::future::Future::poll(request.as_mut(), cx);
            assert_eq!(
                gate.active_waiters(&key).expect("read exact action lane"),
                0,
                "typed client disconnect entered a real provider action gate wait: {key:?}"
            );
            progress
        })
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
        assert_eq!(source.code, key.normalized_error_family);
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

    // Inspect the seeded lane through its recovery ticket, not wall-clock timing.
    // Unchanged generation must still admit the original ticket after its delay.
    tokio::time::advance(std::time::Duration::from_millis(seeded.minimum_delay_ms)).await;
    let mut recovered = Box::pin(
        gate.wait_for_recovery_ticket(seeded.recovery_ticket(), key.provider_scope.clone()),
    );
    let std::task::Poll::Ready(Ok(crate::V3ProviderActionRecoveryTransition::Admitted(admission))) =
        futures_util::poll!(recovered.as_mut())
    else {
        panic!("typed client disconnect changed the seeded action lane: {key:?}");
    };
    assert_eq!(admission.generation, seeded.generation);
    assert_eq!(admission.mode, seeded.mode);
    assert_eq!(admission.minimum_delay_ms, seeded.minimum_delay_ms);
    assert!(!admission.released_by_success);
    assert!(!admission.reevaluate_after_terminal);
}
