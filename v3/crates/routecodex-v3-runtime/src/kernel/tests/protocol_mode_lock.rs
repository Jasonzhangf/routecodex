use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct DirectOnlyFailureTransport {
    sends: AtomicUsize,
}

struct DirectProviderFamilyFailureTransport {
    sends: AtomicUsize,
}

struct DirectProviderCompatTerminalTransport {
    sends: AtomicUsize,
}

struct DirectTransportFailureWithoutResponse {
    sends: AtomicUsize,
}

struct DirectProviderInterruptedHttpError;

#[async_trait]
impl ResponsesTransport for DirectProviderInterruptedHttpError {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().into(),
            request.provider_id().into(),
            503,
            vec![V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(futures_util::stream::iter([
                Ok(b"data: {\"error\":".to_vec().into()),
                Err(V3ProviderError::Transport {
                    request_id: request.request_id().into(),
                    provider_id: request.provider_id().into(),
                    reason: "controlled incomplete Provider body".into(),
                }),
            ])),
        ))
    }
}

#[tokio::test]
async fn direct_incomplete_http_error_remains_private_evidence() {
    let scope = "direct_incomplete_http_error";
    let manifest = scoped_test_manifest(provider_compat_single_manifest(), scope);
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some(format!("test-pipeline:test-session:{scope}")),
        server_id: "test".into(),
        failure_session_scope: test_failure_session_scope(scope),
        request_id: scope.into(),
        execution_id: scope.into(),
        method: "POST".into(),
        path: "/v1/responses".into(),
        body: json!({"model":"client-model","input":"hello","stream":true}),
    };
    let output = execute_v3_responses_direct_runtime_kernel(
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &DirectProviderInterruptedHttpError,
    )
    .await;
    let Some(V3ProviderTerminalDisposition::ExternalHttp(witness)) =
        output.terminal_disposition.as_ref()
    else {
        panic!("the incomplete HTTP response must stay private: {output:?}");
    };
    assert_eq!(witness.status(), 503);
    assert_eq!(
        witness.headers(),
        &[("content-type".into(), b"text/event-stream".to_vec())]
    );
    assert!(witness
        .body_read_failure()
        .is_some_and(|failure| failure.contains("body was not materialized")));
    assert!(output.error_chain.is_some());
}

#[async_trait]
impl ResponsesTransport for DirectOnlyFailureTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        assert_eq!(request.provider_id(), "first");
        self.sends.fetch_add(1, Ordering::SeqCst);
        Err(V3ProviderError::Transport {
            request_id: request.request_id().to_string(),
            provider_id: request.provider_id().to_string(),
            reason: "first failed before relay-only candidate".to_string(),
        })
    }
}

#[async_trait]
impl ResponsesTransport for DirectProviderFamilyFailureTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        assert_eq!(request.provider_id(), "first");
        if self.sends.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(routecodex_v3_provider_responses::V3ProviderHttpFailure {
                    request_id: request.request_id().to_string(),
                    provider_id: request.provider_id().to_string(),
                    status: 400,
                    headers: Vec::new(),
                    body: br#"{"error":{"type":"invalid_request_error","message":"prompt is too long"}}"#.to_vec(),
                    body_read_failure: None,
                }),
            });
        }
        assert_eq!(request.body()["model"], "wire-sibling");
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            br#"{"id":"resp_sibling","status":"completed","output_text":"ok"}"#.to_vec(),
        ))
    }
}

#[async_trait]
impl ResponsesTransport for DirectProviderCompatTerminalTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        Err(V3ProviderError::HttpStatus {
            response: Box::new(routecodex_v3_provider_responses::V3ProviderHttpFailure {
                request_id: request.request_id().to_string(),
                provider_id: request.provider_id().to_string(),
                status: 400,
                headers: Vec::new(),
                body:
                    br#"{"error":{"type":"invalid_request_error","message":"prompt is too long"}}"#
                        .to_vec(),
                body_read_failure: None,
            }),
        })
    }
}

#[async_trait]
impl ResponsesTransport for DirectTransportFailureWithoutResponse {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        Err(V3ProviderError::Transport {
            request_id: request.request_id().to_string(),
            provider_id: request.provider_id().to_string(),
            reason: "connection closed before response headers".to_string(),
        })
    }
}

#[tokio::test]
async fn direct_generic_provider_http_400_exhausts_provider_family() {
    let routing_group = "direct_provider_compat_sibling";
    let manifest = scoped_test_manifest(provider_compat_sibling_manifest(), routing_group);
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some("test-pipeline:test-session:direct-provider-compat".to_string()),
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope(routing_group),
        request_id: "req-direct-provider-compat".to_string(),
        execution_id: "exec-direct-provider-compat".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };
    let transport = DirectProviderFamilyFailureTransport {
        sends: AtomicUsize::new(0),
    };
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("protocol plan");
    assert_eq!(plan.decision.target.candidate.provider_id, "first");
    assert_eq!(plan.decision.target.candidate.model_id, "test");

    let output = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new().with_initial_plan(&plan),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &transport,
    )
    .await;

    assert!(
        !output.node_trace.contains(&"V3TargetLocalReselected"),
        "the sibling model belongs to the same Provider: {output:?}"
    );
    assert_eq!(
        transport.sends.load(Ordering::SeqCst),
        1,
        "the request must dispatch only the first model: {output:?}"
    );
    assert!(
        output.error_chain.is_some(),
        "the terminal attempt retains its typed error: {output:?}"
    );
    assert!(matches!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ProjectExternalHttp(witness)) if witness.status() == 400
    ));
}

struct DirectSecondProviderSuccessTransport {
    sends: AtomicUsize,
}

#[async_trait]
impl ResponsesTransport for DirectSecondProviderSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.sends.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.provider_id(), "second");
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            br#"{"id":"resp_second","status":"completed","output_text":"ok"}"#.to_vec(),
        ))
    }
}

#[tokio::test]
async fn direct_post_selection_request_build_error_reselects_next_provider() {
    let routing_group = "direct_post_selection_build_recovery";
    let authoring = routecodex_v3_config::parse_v3_config_02_authoring(
        r#"
version = 3

[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json"]

[providers.first]
type = "responses"
base_url = "not-a-valid-url"
default_model = "test"
auth = { type = "api_key", entries = [{ alias = "key", env = "FIRST_KEY" }] }
[providers.first.models.test]
wire_name = "wire-first"

[providers.second]
type = "responses"
base_url = "http://second.invalid/v1"
default_model = "test"
auth = { type = "api_key", entries = [{ alias = "key", env = "FIRST_KEY" }] }
[providers.second.models.test]
wire_name = "wire-second"

[forwarders.responses]
model = "client-model"
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "first", model = "test", key = "key", priority = 2 },
  { kind = "provider_model", provider = "second", model = "test", key = "key", priority = 1 }
]

[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "responses", priority = 1 }]
"#,
    )
    .unwrap();
    let manifest = scoped_test_manifest(
        routecodex_v3_config::compile_v3_config_05_manifest(authoring).unwrap(),
        routing_group,
    );
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some("test-pipeline:test-session:direct-build-recovery".to_string()),
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope(routing_group),
        request_id: "req-direct-build-recovery".to_string(),
        execution_id: "exec-direct-build-recovery".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };
    let transport = DirectSecondProviderSuccessTransport {
        sends: AtomicUsize::new(0),
    };
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("protocol plan");
    assert_eq!(plan.decision.target.candidate.provider_id, "first");

    let output = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new().with_initial_plan(&plan),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &transport,
    )
    .await;

    assert!(
        output.node_trace.contains(&"V3TargetLocalReselected"),
        "post-selection build error must reselect second provider: {output:?}"
    );
    assert_eq!(
        transport.sends.load(Ordering::SeqCst),
        1,
        "only second provider should reach transport.send: {output:?}"
    );
    assert!(
        output.error_chain.is_none(),
        "second provider must succeed without terminal error: {output:?}"
    );
    assert_eq!(output.client_payload.status, 200);
}

#[tokio::test]
async fn direct_generic_provider_http_400_exhaustion_records_exact_identity_without_wait() {
    let routing_group = "direct_provider_compat_terminal";
    let mut manifest = scoped_test_manifest(provider_compat_single_manifest(), routing_group);
    // The controller is process-shared; isolate this test's provider identity
    // so another test's legitimate lease cannot contaminate the zero assertion.
    let provider_id = "direct_terminal_lease_test";
    let mut provider = manifest.providers.remove("first").unwrap();
    provider.id = provider_id.into();
    manifest.providers.insert(provider_id.into(), provider);
    for target in &mut manifest.forwarders.get_mut("responses").unwrap().targets {
        target.provider = Some(provider_id.into());
    }
    manifest.servers.get_mut("test").unwrap().execution.as_mut().unwrap().attempt_store.residence_timeout_ms = 5_000;
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some("test-pipeline:test-session:direct-provider-compat-terminal".to_string()),
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope(routing_group),
        request_id: "req-direct-provider-compat-terminal".to_string(),
        execution_id: "exec-direct-provider-compat-terminal".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };
    let transport = DirectProviderCompatTerminalTransport {
        sends: AtomicUsize::new(0),
    };
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("protocol plan");
    assert_eq!(plan.decision.target.candidate.provider_id, provider_id);
    assert_eq!(plan.decision.target.candidate.model_id, "test");

    let execution = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new().with_initial_plan(&plan),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &transport,
    );
    let output = execution.await;
    assert_eq!(
        transport.sends.load(Ordering::SeqCst),
        1,
        "generic provider HTTP 400 exhausts the sole Provider: {output:?}"
    );
    assert_eq!(output.observability.as_ref().and_then(|value| value.attempts), Some(1),
        "exhaustion must preserve its completed provider attempts: {output:?}");
    assert!(matches!(output.terminal_disposition, Some(V3ProviderTerminalDisposition::ProjectExternalHttp(ref witness))
        if witness.status() == 400 && String::from_utf8_lossy(witness.body()).contains("prompt is too long")),
        "the complete final provider 400 stays available for client projection: {output:?}");
    assert!(
        output.error_chain.is_some(),
        "generic provider HTTP 400 exhaustion must retain its internal error: {output:?}"
    );
    let observation = output
        .observability
        .expect("generic provider failure must publish observability");
    assert!(observation.timing.is_some(), "exhaustion must finish the original Runtime timing");
    let failure = observation
        .provider_failure_events
        .last()
        .expect("generic provider failure event");
    assert_eq!(failure.error_type.as_deref(), Some("provider_http_400"));
    assert_eq!(
        failure.health_state, "last_candidate_terminal",
        "final eligible Direct HTTP 400 must stay health-neutral as last_candidate_terminal: {failure:?}"
    );
    assert_eq!(failure.failure_count, 0);
    assert_eq!(failure.wait_ms, Some(0), "the failure event records the immediate re-evaluation; the original request budget owns subsequent waiting");
    assert!(
        !observation
            .unavailable_candidates
            .contains(&"first:default:key:test".to_string()),
        "last candidate HTTP 400 must not exclude the candidate"
    );
}

#[tokio::test]
async fn direct_transport_failure_without_response_records_exact_identity_observation() {
    let routing_group = "direct_transport_last_candidate";
    let mut manifest = scoped_test_manifest(provider_compat_single_manifest(), routing_group);
    manifest.servers.get_mut("test").unwrap().execution.as_mut().unwrap()
        .attempt_store.residence_timeout_ms = 5_000;
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some("test-pipeline:test-session:direct-transport-last-candidate".to_string()),
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope(routing_group),
        request_id: "req-direct-transport-last-candidate".to_string(),
        execution_id: "exec-direct-transport-last-candidate".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };
    let transport = DirectTransportFailureWithoutResponse {
        sends: AtomicUsize::new(0),
    };
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("protocol plan");
    let output = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new().with_initial_plan(&plan),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &transport,
    )
    .await;

    assert_eq!(
        transport.sends.load(Ordering::SeqCst),
        1,
        "a response-less transport failure exhausts the sole Provider: {output:?}"
    );
    let observation = output
        .observability
        .expect("transport failure must publish observability");
    let failure = observation
        .provider_failure_events
        .last()
        .expect("transport failure event");
    assert_eq!(
        failure.error_type.as_deref(),
        Some("provider_transport_error"),
        "{failure:?}"
    );
    assert_eq!(
        failure.health_state, "request_local_provider_compat",
        "the final eligible response-less transport failure must stay health-neutral: {failure:?}"
    );
    assert_eq!(failure.failure_count, 0);
    assert_eq!(failure.cooldown_until_ms, None);
}

#[tokio::test]
async fn direct_reselect_can_handoff_to_relay_target_after_provider_failure() {
    let transport = DirectOnlyFailureTransport {
        sends: AtomicUsize::new(0),
    };
    let routing_group = "cross_protocol_reselection";
    let manifest = scoped_test_manifest(mixed_protocol_reselection_manifest(), routing_group);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: Some(7777),
        pipeline_id: Some("test-pipeline:test-session:cross_protocol_reselection".to_string()),
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope(routing_group),
        request_id: "req".to_string(),
        execution_id: "exec".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        health.clone(),
        0,
    )
    .expect("protocol plan");
    assert_eq!(
        plan.decision.mode,
        V3Execution11ProtocolDecisionMode::SameProtocolDirect
    );
    assert!(plan
        .protocol_candidate_keys
        .contains("first:default:key:test"));
    assert!(!plan.protocol_candidate_keys.contains("chat:key:test"));

    let output = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new()
            .with_provider_health(health.clone())
            .with_initial_plan(&plan),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &transport,
    )
    .await;

    assert!(transport.sends.load(Ordering::SeqCst) >= 1);
    assert!(
        output.node_trace.contains(&"V3TargetLocalReselected"),
        "provider failure should reselect across the full route pool: {output:?}"
    );
    assert!(
        output.error_chain.is_none(),
        "typed relay handoff must not be projected as a client error: {output:?}"
    );
    let handoff = output
        .protocol_relay_handoff
        .expect("reselected chat target should hand off to Relay");
    assert_eq!(handoff.target.candidate.provider_id, "chat");
    assert_eq!(
        handoff.observability_accumulator.attempts(),
        1,
        "Direct-to-Relay handoff must carry the completed provider attempt",
    );
    assert!(handoff
        .expanded
        .candidates
        .iter()
        .any(|candidate| candidate.provider_id == "first"));
    assert!(handoff
        .expanded
        .candidates
        .iter()
        .any(|candidate| candidate.provider_id == "chat"));
    assert_eq!(handoff.provider_failure_events.len(), 1);
    assert_eq!(
        handoff.provider_failure_events[0].health_state, "request_local_provider_compat",
        "transport failure must stay health-neutral without incrementing cooldown"
    );
    assert_eq!(handoff.provider_failure_events[0].failure_count, 0);
    assert_eq!(handoff.provider_failure_events[0].cooldown_until_ms, None);
    assert_eq!(
        transport.sends.load(Ordering::SeqCst),
        1,
        "Direct must not retry the failed first provider when a route candidate remains"
    );
    assert_eq!(
        handoff.request_execution_control.transport_attempts(),
        1,
        "typed Direct-to-Relay handoff must carry the admitted transport attempt"
    );
}

#[tokio::test]
async fn direct_continues_relay_handoff_attempts_and_timing_without_payload_leakage() {
    let accumulator = V3RuntimeObservabilityAccumulator::start();
    let timing = accumulator.timing();
    timing.start_external().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    timing.finish_external().unwrap();
    let accumulator = accumulator.with_additional_attempts(1);

    let manifest = test_manifest();
    let raw = test_responses_raw(
        "test",
        "req-relay-to-direct-observability",
        "exec-relay-to-direct-observability",
        json!({"model":"client-model","input":"hello"}),
    );
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw.clone(),
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("protocol plan");
    let output = execute_v3_responses_direct_runtime_kernel_core(
        V3ResponsesDirectRuntimeCoreState::new()
            .with_initial_plan(&plan)
            .with_observability_accumulator(Some(accumulator)),
        &manifest,
        raw,
        crate::register_responses_direct_hooks(),
        &CaptureTransport,
    )
    .await;

    let observability = output.observability.expect("terminal observability");
    assert_eq!(observability.attempts, Some(2));
    assert!(observability.timing.expect("request-wide timing").external > Duration::ZERO);
    let V3ClientBody::Json(client_payload) = output.client_payload.body else {
        panic!("expected JSON client payload");
    };
    assert!(client_payload.get("observability").is_none());
    assert!(client_payload.get("timing").is_none());
}

#[test]
fn compact_direct_protocol_plan_keeps_typed_compact_pool_after_route_policy() {
    let authoring = routecodex_v3_config::parse_v3_config_02_authoring(
        r#"
version = 3
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json"]
[providers.primary]
type = "responses"
base_url = "http://primary.invalid/v1"
default_model = "primary-model"
auth = { type = "api_key", entries = [{ alias = "key", env = "PRIMARY_KEY" }] }
[providers.primary.models.primary-model]
capabilities = ["text"]
[route_groups.default]
compact_route_object = "compact"
[[route_groups.default.route_policies]]
id = "compact-purpose"
precedence = 10
condition = { kind = "current_compaction" }
action = { select_route_pool = "compact" }
[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "primary", model = "primary-model", key = "key", priority = 1 }]
[route_groups.default.pools.compact]
route_object = "compact"
selection = { strategy = "priority" }
match = { precedence = 5, entry_protocol = "responses" }
targets = [{ kind = "provider_model", provider = "primary", model = "primary-model", key = "key", priority = 1 }]
"#,
    )
    .expect("compact test config");
    let manifest = routecodex_v3_config::compile_v3_config_05_manifest(authoring)
        .expect("compact test manifest");
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        V3Server03HttpRequestRaw {
            raw_http_body: None,
            request_purpose: V3RequestPurpose::NativeCompaction,
            port: None,
            pipeline_id: None,
            server_id: "test".to_string(),
            failure_session_scope: test_failure_session_scope("default"),
            request_id: "compact-plan".to_string(),
            execution_id: "compact-plan-exec".to_string(),
            method: "POST".to_string(),
            path: "/v1/responses/compact".to_string(),
            body: json!({"model":"primary-model","input":"compact"}),
        },
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("compact protocol plan");
    assert_eq!(plan.decision.target.route.pool_id, "compact");
}

#[test]
fn responses_preplan_checks_continuation_before_routing_the_normalized_body() {
    let manifest = test_manifest();
    let failure = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        V3Server03HttpRequestRaw {
            raw_http_body: None,
            request_purpose: V3RequestPurpose::Conversation,
            port: None,
            pipeline_id: None,
            server_id: "test".into(),
            failure_session_scope: test_failure_session_scope("preplan-continuation"),
            request_id: "req-preplan-continuation".into(),
            execution_id: "exec-preplan-continuation".into(),
            method: "POST".into(),
            path: "/v1/responses".into(),
            body: json!({
                "model": "client-model",
                "input": "continue",
                "previous_response_id": "resp_existing"
            }),
        },
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect_err("preplanning must read previous_response_id from the Normalize output");
    assert!(failure.source.message.contains("non-continuation responses requests"));
    assert!(!failure.node_trace.contains(&"V3Router05RequestClassified"));
}

#[test]
fn relay_only_same_protocol_responses_is_planned_as_hub_relay() {
    let mut manifest = test_manifest();
    manifest
        .servers
        .get_mut("test")
        .expect("test server")
        .execution
        .as_mut()
        .expect("execution policy")
        .allowed_modes = vec!["relay".to_string()];
    let raw = V3Server03HttpRequestRaw {
        raw_http_body: None,
        request_purpose: V3RequestPurpose::Conversation,
        port: None,
        pipeline_id: None,
        server_id: "test".to_string(),
        failure_session_scope: test_failure_session_scope("default"),
        request_id: "req-relay-only".to_string(),
        execution_id: "exec-relay-only".to_string(),
        method: "POST".to_string(),
        path: "/v1/responses".to_string(),
        body: json!({"model":"client-model","input":"hello"}),
    };

    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw,
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("same-protocol Responses must remain valid through Relay-only execution");

    assert_eq!(
        plan.decision.mode,
        V3Execution11ProtocolDecisionMode::HubRelay
    );
}

#[test]
fn same_protocol_without_direct_or_relay_fails_explicitly() {
    let manifest = test_manifest();
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        V3Server03HttpRequestRaw {
            raw_http_body: None,
            request_purpose: V3RequestPurpose::Conversation,
            port: None,
            pipeline_id: None,
            server_id: "test".to_string(),
            failure_session_scope: test_failure_session_scope("default"),
            request_id: "req-no-mode".to_string(),
            execution_id: "exec-no-mode".to_string(),
            method: "POST".to_string(),
            path: "/v1/responses".to_string(),
            body: json!({"model":"client-model","input":"hello"}),
        },
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("baseline plan");

    let error = build_v3_execution_11_protocol_decision_from_v3_target_10(
        plan.decision.target,
        "responses",
        &[],
    )
    .expect_err("same protocol without an allowed execution mode must fail");

    assert_eq!(error.code, "protocol_same_execution_mode_not_allowed");
}

#[test]
fn protocol_mismatch_is_decided_before_same_protocol_process_policy() {
    let manifest = test_manifest();
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        V3Server03HttpRequestRaw {
            raw_http_body: None,
            request_purpose: V3RequestPurpose::Conversation,
            port: None,
            pipeline_id: None,
            server_id: "test".to_string(),
            failure_session_scope: test_failure_session_scope("default"),
            request_id: "req-protocol-first".to_string(),
            execution_id: "exec-protocol-first".to_string(),
            method: "POST".to_string(),
            path: "/v1/responses".to_string(),
            body: json!({"model":"client-model","input":"hello"}),
        },
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("baseline plan");
    let mut selected = plan.decision.target;
    selected.candidate.responses_process = Some("chat".to_string());

    let error = build_v3_execution_11_protocol_decision_from_v3_target_10(
        selected,
        "anthropic_messages",
        &["direct".to_string()],
    )
    .expect_err("protocol mismatch must require Relay before reading same-protocol policy");

    assert_eq!(error.code, "responses_process_chat_relay_not_allowed");
}
