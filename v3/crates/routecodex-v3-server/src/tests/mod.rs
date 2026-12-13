use super::*;
use crate::endpoint_handlers::{format_v3_request_id_entry, format_v3_request_id_token};
use crate::request_id::{v3_request_id_clock_now, V3RequestCounterState};
use crate::webui_observability::{
    build_v3_obs_request_key, record_v3_observability_event, V3ObsErrorProjection, V3ObsErrorTruth,
    V3ObsEventType, V3ObsRequestMeta, V3ObsScope, V3WebuiObservability,
};
use axum::body::Bytes;
use axum::http::{HeaderValue, StatusCode};
use routecodex_v3_error::V3ErrorSourceKind;
use routecodex_v3_runtime::V3AnthropicRelayClientBody;
use std::collections::BTreeMap;
use std::fs;
use std::sync::Mutex as StdMutex;
use tokio::sync::Mutex as AsyncMutex;

#[path = "../../../routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

mod active_key_control_contention;
mod active_key_control_storage_race;
mod active_key_handoff_projection;
mod active_key_partial_release;
mod foundation_output;
mod frame_sdk_fault;
mod local599_output;
mod post_commit_sse_sdk_fault;
mod provider_request_dry_run_handoff;
mod target_origin_health_neutrality;
mod terminal_probe_join;
mod terminal_usage_closeout;
mod websocket_sdk_fault;

#[tokio::test]
async fn listener_bind_retries_eintr_once_before_success() {
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);

    let mut calls = 0;
    let listener = bind_v3_tcp_listener_retry_eintr(|| {
        let attempt = calls + 1;
        calls += 1;
        async move {
            if attempt == 1 {
                return Err(io::Error::from_raw_os_error(libc::EINTR));
            }
            TcpListener::bind(addr).await
        }
    })
    .await
    .unwrap();

    assert_eq!(calls, 2);
    assert_eq!(listener.local_addr().unwrap().port(), addr.port());
}

#[tokio::test]
async fn listener_bind_returns_non_eintr_without_retry() {
    let mut calls = 0;
    let error = bind_v3_tcp_listener_retry_eintr(|| {
        calls += 1;
        async { Err(io::Error::new(io::ErrorKind::AddrInUse, "occupied")) }
    })
    .await
    .unwrap_err();

    assert_eq!(calls, 1);
    assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
}

static TEST_TZ_LOCK: StdMutex<()> = StdMutex::new(());
static TEST_HOME_LOCK: AsyncMutex<()> = AsyncMutex::const_new(());

fn test_v3_provider_health(
    manifest: &V3Config05ManifestPublished,
) -> V3ResponsesRelayProviderHealthHandle {
    V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(manifest)
}

fn test_committed_anthropic_sse(events: Value) -> V3CommittedClientSseStream {
    routecodex_v3_runtime::hub_v1::project_v3_anthropic_client_sse_stream(json!({
        "events": events
    }))
    .expect("test SSE events must satisfy the Runtime terminal contract")
}

fn test_committed_responses_sse() -> V3CommittedClientSseStream {
    routecodex_v3_runtime::hub_v1::build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(
        json!({
            "id": "resp_test_committed",
            "object": "response",
            "status": "completed",
            "output": [],
            "usage": {
                "input_tokens": 1,
                "output_tokens": 1,
                "total_tokens": 2
            }
        }),
    )
    .expect("canonical completed response must produce a Runtime-sealed SSE replay")
}

unsafe extern "C" {
    fn tzset();
}

struct TestTzGuard {
    previous_tz: Option<std::ffi::OsString>,
}

struct TestHomeGuard {
    previous_home: Option<std::ffi::OsString>,
}

impl TestHomeGuard {
    fn set(path: &std::path::Path) -> Self {
        let previous_home = std::env::var_os("HOME");
        std::env::set_var("HOME", path);
        Self { previous_home }
    }

    fn unset() -> Self {
        let previous_home = std::env::var_os("HOME");
        std::env::remove_var("HOME");
        Self { previous_home }
    }
}

impl Drop for TestHomeGuard {
    fn drop(&mut self) {
        if let Some(previous_home) = self.previous_home.as_ref() {
            std::env::set_var("HOME", previous_home);
        } else {
            std::env::remove_var("HOME");
        }
    }
}

impl TestTzGuard {
    fn set(value: &str) -> Self {
        let previous_tz = std::env::var_os("TZ");
        std::env::set_var("TZ", value);
        unsafe {
            tzset();
        }
        Self { previous_tz }
    }
}

impl Drop for TestTzGuard {
    fn drop(&mut self) {
        if let Some(previous_tz) = self.previous_tz.take() {
            std::env::set_var("TZ", previous_tz);
        } else {
            std::env::remove_var("TZ");
        }
        unsafe {
            tzset();
        }
    }
}

fn strip_test_ansi(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars();
    while let Some(character) = chars.next() {
        if character == '\x1b' {
            for next in chars.by_ref() {
                if next == 'm' {
                    break;
                }
            }
        } else {
            output.push(character);
        }
    }
    output
}

pub(super) fn test_v3_console_log_file(name: &str) -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "routecodex-v3-{name}-{}-{}-{seq}.log",
        std::process::id(),
        console_timestamp_hhmmss()
    ))
}

pub(super) fn test_v3_listener_state(
    log_file: &std::path::Path,
    port: u16,
) -> Arc<V3ListenerState> {
    test_v3_listener_state_with_direct_snapshots(log_file, port, true)
}

fn test_v3_listener_state_with_direct_snapshots(
    log_file: &std::path::Path,
    port: u16,
    snapshot_direct: bool,
) -> Arc<V3ListenerState> {
    test_v3_listener_state_with_debug(log_file, port, false, true, None, snapshot_direct)
}

fn test_v3_listener_state_with_debug(
    log_file: &std::path::Path,
    port: u16,
    snapshots: bool,
    codex_samples: bool,
    snapshot_stages: Option<String>,
    snapshot_direct: bool,
) -> Arc<V3ListenerState> {
    // 显式 --snap-stages 授权（与 lifecycle 语义一致）：关闭只落错误样本，
    // 允许成功样本落盘（recorder / provider snapshot 机制测试依赖此授权）。
    let full_codex_sampling = snapshot_stages.is_some();
    let mut servers = BTreeMap::new();
    let server = V3ServerManifest {
        id: format!("server-{port}"),
        enabled: true,
        bind: "127.0.0.1".to_string(),
        port,
        routing_group: "controlled".to_string(),
        endpoints: vec!["responses".to_string()],
        features: BTreeMap::new(),
        execution: None,
        http_sse_keepalive_ms: 3_000,
        expose_models: Vec::new(),
        provider_priority_schedule: Default::default(),
    };
    servers.insert(server.id.clone(), server.clone());
    let manifest = Arc::new(V3Config05ManifestPublished {
        version: 3,
        scope_fingerprint: Default::default(),
        provider_scope_fingerprint: Default::default(),
        listener_scope_fingerprints: Default::default(),
        hub_v1: None,
        memory_raw_capture: Default::default(),
        servers,
        providers: BTreeMap::new(),
        forwarders: BTreeMap::new(),
        route_groups: BTreeMap::new(),
        features: BTreeMap::new(),
        debug: V3DebugManifest {
            log_console: false,
            log_file: Some(log_file.to_string_lossy().to_string()),
            projection_drop_log_file: None,
            snapshots,
            codex_samples,
            snapshot_stages,
            snapshot_direct,
            dry_run: false,
            retention: BTreeMap::new(),
            full_codex_sampling,
        },
        error: routecodex_v3_config::V3ErrorManifest {
            policies: BTreeMap::new(),
            provider_error_default_path: Vec::new(),
            provider_error_action_policy: Vec::new(),
        },
    });
    let debug = build_v3_debug_runtime_from_manifest(&manifest.debug).unwrap();
    Arc::new(V3ListenerState {
        active_keys: None,
        active_key_control_revoked: Default::default(),
        responses_handoff_observer: Default::default(),
        server,
        manifest_version: manifest.version,
        manifest: Arc::clone(&manifest),
        debug,
        console_enabled: true,
        sse_dump_enabled: false,
        request_counter: Arc::new(Mutex::new(V3RequestIdCounter {
            state_file: log_file.with_extension("request-id-counter.json"),
            state: V3RequestCounterState::default(),
            loaded: false,
            persistence_degraded: false,
        })),
        codex_sample_store: Arc::new(routecodex_v3_debug::V3CodexSampleStore::new(
            manifest.debug.codex_samples,
            routecodex_v3_debug::V3_CODEX_SAMPLE_REQUEST_RETENTION,
            routecodex_v3_config::internal::v3_error_samples_only()
                && !manifest.debug.full_codex_sampling
                && !manifest.debug.codex_samples,
        )),
        provider_health: Arc::new(test_v3_provider_health(&manifest)),
        image_history: Default::default(),
        realtime_cooled_provider_keys: Arc::new(Mutex::new(BTreeMap::new())),
        request_activity_gate: Arc::new(V3ServerRequestActivityGate::default()),
        front_transport_broker: V3FrontTransportBroker::new(1),
        webui_observability: V3WebuiObservability::new(),
    })
}

fn start_test_codex_sample_worker(
    state: &V3ListenerState,
) -> (
    tokio::runtime::Runtime,
    routecodex_v3_debug::V3CodexSamplePersistHandle,
) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let worker = {
        let _runtime = runtime.enter();
        state.codex_sample_store.start_persist_worker().unwrap()
    };
    (runtime, worker)
}

#[test]
fn test_listener_state_owns_request_counter_path_beside_log_file() {
    let log_file = test_v3_console_log_file("request-counter-isolation");
    let state = test_v3_listener_state(&log_file, 5555);

    assert_eq!(
        state.request_counter.lock().unwrap().state_file,
        log_file.with_extension("request-id-counter.json")
    );
}

#[test]
fn responses_protocol_plan_only_accepts_fresh_requests() {
    let fresh = V3ResponsesEntryFacts::project(&json!({
        "model": "client-test",
        "previous_response_id": null,
        "input": "fresh"
    }));
    assert!(responses_entry_facts_allow_fresh_protocol_plan(&fresh));

    let unpaired_tool_output = V3ResponsesEntryFacts::project(&json!({
        "model": "client-test",
        "input": [{
            "type": "function_call_output",
            "call_id": "call_local",
            "output": "ok"
        }]
    }));
    assert!(!responses_entry_facts_allow_fresh_protocol_plan(
        &unpaired_tool_output
    ));

    let paired_tool_turn = V3ResponsesEntryFacts::project(&json!({
        "model": "client-test",
        "input": [
            {
                "type": "function_call",
                "call_id": "call_inline",
                "name": "lookup",
                "arguments": "{}"
            },
            {
                "type": "function_call_output",
                "call_id": "call_inline",
                "output": "ok"
            }
        ]
    }));
    assert!(responses_entry_facts_allow_fresh_protocol_plan(
        &paired_tool_turn
    ));
}

#[test]
fn fresh_responses_preserves_pending_binding_and_wraps_implemented_modes() {
    let fresh = V3ResponsesEntryFacts::project(&json!({
        "model": "client-test",
        "input": "fresh"
    }));

    assert_eq!(
        responses_effective_execution_mode_for_entry_facts(
            V3EntryProtocolExecutionMode::PendingNotImplemented,
            &fresh,
        ),
        V3EntryProtocolExecutionMode::PendingNotImplemented,
        "Config-owned pending status must remain terminal for HTTP and WebSocket dispatch",
    );
    assert_eq!(
        responses_effective_execution_mode_for_entry_facts(
            V3EntryProtocolExecutionMode::Direct,
            &fresh,
        ),
        V3EntryProtocolExecutionMode::Relay,
    );
    assert_eq!(
        responses_effective_execution_mode_for_entry_facts(
            V3EntryProtocolExecutionMode::Relay,
            &fresh,
        ),
        V3EntryProtocolExecutionMode::Relay,
    );
}

#[test]
fn compaction_preserves_direct_binding_for_route_pool_selection() {
    let fresh = V3ResponsesEntryFacts::project(&json!({
        "model": "deepseek-v4-local",
        "input": "compact"
    }));

    assert_eq!(
        responses_effective_execution_mode_for_request_purpose(
            V3EntryProtocolExecutionMode::Direct,
            &fresh,
            V3RequestPurpose::NativeCompaction,
        ),
        V3EntryProtocolExecutionMode::Direct,
    );
    assert_eq!(
        responses_effective_execution_mode_for_request_purpose(
            V3EntryProtocolExecutionMode::Relay,
            &fresh,
            V3RequestPurpose::AuxiliaryCompaction,
        ),
        V3EntryProtocolExecutionMode::Relay,
    );
}

#[test]
fn codex_sample_scope_blocks_direct_and_preserves_relay() {
    let log_file = std::env::temp_dir().join(format!(
        "routecodex-v3-sample-scope-{}.log",
        std::process::id()
    ));
    let relay_only = test_v3_listener_state_with_direct_snapshots(&log_file, 5555, false);

    assert!(!v3_codex_sample_scope_allows(
        &relay_only,
        V3EntryProtocolExecutionMode::Direct
    ));
    assert!(v3_codex_sample_scope_allows(
        &relay_only,
        V3EntryProtocolExecutionMode::Relay
    ));

    let debug_only = test_v3_listener_state_with_debug(&log_file, 5556, true, false, None, true);
    assert!(!v3_codex_sample_scope_allows(
        &debug_only,
        V3EntryProtocolExecutionMode::Direct
    ));
    assert!(!v3_codex_sample_scope_allows(
        &debug_only,
        V3EntryProtocolExecutionMode::Relay
    ));

    let _ = fs::remove_file(log_file);
}

#[test]
fn codex_sample_store_persistence_and_retention_are_owned_by_debug_crate() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let _home = TestHomeGuard::unset();
    let log_file = std::env::temp_dir().join(format!(
        "routecodex-v3-missing-home-{}.log",
        std::process::id()
    ));
    let state = test_v3_listener_state_with_debug(&log_file, 5555, true, true, None, false);
    let (sample_runtime, mut sample_worker) = start_test_codex_sample_worker(&state);

    persist_v3_error_evidence_payload(
        &state,
        "responses",
        "/v1/responses",
        "missing-home",
        "error.json",
        &json!({"input":"must fail explicitly"}),
        Some(502),
    )
    .expect("authorized evidence must enter the sample worker");
    let persistence_error = sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .expect_err("missing HOME must not silently skip an authorized sample write");
    assert!(persistence_error.contains("HOME"), "{persistence_error}");

    let startup_error = state
        .codex_sample_store
        .enforce_listener_retention(5555)
        .expect_err("missing HOME must fail startup retention explicitly");
    assert!(startup_error.contains("HOME"), "{startup_error}");
    sample_runtime.block_on(sample_worker.shutdown());
}

#[test]
fn failure_evidence_preserves_distinct_terminal_sources() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-terminal-source-evidence-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let (sample_runtime, mut sample_worker) = start_test_codex_sample_worker(&state);

    let provider_source = routecodex_v3_error::build_v3_error_01_source_raised_external(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3Transport13ResponsesHttpRequest",
        "provider_http_429",
        "provider returned HTTP 429",
        routecodex_v3_error::V3ExternalErrorLink {
            kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
            status: Some(429),
            code: Some("rate_limit".to_string()),
            provider_id: Some("alpha".to_string()),
            upstream_request_id: Some("upstream-cause".to_string()),
            message: Some("rate limited".to_string()),
        },
    );
    let runtime_source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        "V3Error05ExecutionDecision",
        "sdk_error",
        "SDK policy decision failed",
    );
    let attempts = vec![V3RuntimeProviderFailureObservation {
        external_error_status: provider_source
            .external_error
            .as_ref()
            .and_then(|link| link.status),
        diagnostic_source: Some(provider_source.clone()),
        ..test_provider_failure_observation()
    }];

    persist_v3_chat_failure_evidence_sources(
        &state,
        "responses",
        "/v1/responses",
        "terminal-source-preserved",
        &attempts,
        Some(&runtime_source),
        Some(&provider_source),
    );
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();

    let evidence_path = root.join(
        ".rcc/codex-samples/openai-responses/ports/5555/\
         terminal-source-preserved/provider-failed-attempts.json",
    );
    let evidence: Value =
        serde_json::from_str(&fs::read_to_string(&evidence_path).unwrap()).unwrap();
    assert_eq!(
        evidence["terminal_source"],
        serde_json::to_value(&runtime_source).unwrap()
    );
    assert_eq!(
        evidence["terminal_cause"],
        serde_json::to_value(&provider_source).unwrap()
    );
    assert_eq!(
        evidence["attempts"][0]["diagnostic_source"],
        serde_json::to_value(&provider_source).unwrap()
    );
    assert_eq!(evidence["attempts"][0]["provider_status"], json!(429));

    persist_v3_chat_failure_evidence_sources(
        &state,
        "responses",
        "/v1/responses",
        "terminal-source-absent",
        &[],
        Some(&provider_source),
        None,
    );
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();
    let legacy_path = root.join(
        ".rcc/codex-samples/openai-responses/ports/5555/\
         terminal-source-absent/provider-failed-attempts.json",
    );
    let legacy: Value = serde_json::from_str(&fs::read_to_string(&legacy_path).unwrap()).unwrap();
    assert_eq!(
        legacy["terminal_source"],
        serde_json::to_value(&provider_source).unwrap()
    );
    assert!(
        legacy.get("terminal_cause").is_none(),
        "absence of a separate cause must preserve the existing artifact shape: {legacy}"
    );
    sample_runtime.block_on(sample_worker.shutdown());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn relay_consumers_preserve_sources_without_observation_or_attempts() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-relay-source-consumers-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let (runtime, mut worker) = start_test_codex_sample_worker(&state);
    let cause = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::ClientDisconnect,
        "V3ProviderReqOutbound09TransportRequest",
        "client_disconnect",
        "client closed",
    );
    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        "V3Error06ClientProjected",
        "relay_error_operator_sdk_failure",
        "SDK rejected input",
    );
    let chat = V3OpenAiChatRelayRuntimeOutput {
        status: 599,
        terminal_disposition: Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse),
        client_body: routecodex_v3_runtime::V3OpenAiChatRelayClientBody::Json(Value::Null),
        node_trace: Vec::new(),
        error_chain: None,
        error_class: None,
        error_detail: None,
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        provider_failure_attempts: Vec::new(),
        diagnostic_source: Some(source.clone()),
        diagnostic_cause: Some(cause.clone()),
    };
    persist_v3_chat_failure_evidence(
        &state,
        "openai_chat",
        "/v1/chat/completions",
        "relay-chat",
        &chat,
    );
    let anthropic = V3AnthropicRelayRuntimeOutput {
        status: 599,
        terminal_disposition: Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse),
        client_response: Value::Null,
        client_body: routecodex_v3_runtime::V3AnthropicRelayClientBody::Json,
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        provider_failure_attempts: Vec::new(),
        diagnostic_source: Some(source.clone()),
        diagnostic_cause: Some(cause.clone()),
    };
    persist_v3_anthropic_relay_failure_evidence(
        &state,
        "/v1/messages",
        "relay-anthropic",
        &anthropic,
    );
    let gemini = V3GeminiRelayRuntimeOutput {
        status: 599,
        terminal_disposition: Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse),
        client_body: routecodex_v3_runtime::V3GeminiRelayClientBody::Json(Value::Null),
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        provider_failure_attempts: Vec::new(),
        diagnostic_source: Some(source.clone()),
        diagnostic_cause: Some(cause.clone()),
    };
    persist_v3_gemini_relay_failure_evidence(
        &state,
        "/v1beta/models/model:generateContent",
        "relay-gemini",
        &gemini,
    );
    let responses = V3ResponsesRelayRuntimeOutput {
        request_execution_control: None,
        status: 599,
        terminal_disposition: Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse),
        client_body: routecodex_v3_runtime::V3ResponsesRelayClientBody::Json(Value::Null),
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        finalized_response: None,
        protocol_direct_handoff: None,
        diagnostic_source: Some(source.clone()),
        diagnostic_cause: Some(cause.clone()),
    };
    persist_v3_responses_relay_failure_sources(
        &state,
        "responses",
        "/v1/responses",
        "relay-responses",
        &responses,
    );
    runtime.block_on(worker.wait_until_idle()).unwrap();
    for (protocol, request) in [
        ("openai-chat-completions", "relay-chat"),
        ("anthropic-messages", "relay-anthropic"),
        ("gemini-generate-content", "relay-gemini"),
        ("openai-responses", "relay-responses"),
    ] {
        let path = root
            .join(".rcc/codex-samples")
            .join(protocol)
            .join("ports/5555")
            .join(request)
            .join("provider-failed-attempts.json");
        let evidence: Value = serde_json::from_str(
            &fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("{}: {error}", path.display())),
        )
        .unwrap();
        assert_eq!(
            evidence["terminal_source"],
            serde_json::to_value(&source).unwrap()
        );
        assert_eq!(
            evidence["terminal_cause"],
            serde_json::to_value(&cause).unwrap()
        );
        assert_eq!(evidence["attempts"], json!([]));
    }
    runtime.block_on(worker.shutdown());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn responses_direct_policy_failure_consumer_preserves_cause_and_transport_break() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-direct-policy-terminal-consumer-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();

    // The Runtime producer test proves the SDK policy fault and its original
    // cause. SDK failure is not inducible through the Server HTTP entry, so this
    // consumer starts from that actual output contract and exercises the real
    // Server persistence and terminal transport owners.
    let provider_source = routecodex_v3_error::build_v3_error_01_source_raised_external(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_http_200",
        "provider returned HTTP 200",
        routecodex_v3_error::V3ExternalErrorLink {
            kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
            status: Some(200),
            code: Some("HTTP_200".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: Some("upstream-200".to_string()),
            message: Some("provider returned HTTP 200".to_string()),
        },
    );
    let policy_source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        "V3Error05ExecutionDecision",
        "v3_route_target_runtime_failure",
        "SDK policy decision failed",
    );
    let mut attempt = test_provider_failure_observation();
    attempt.diagnostic_source = Some(provider_source.clone());
    attempt.external_error_status = Some(200);
    let raw_body = br#"{"id":"provider-response"}"#.to_vec();
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        200,
        vec![("content-type".to_string(), b"application/json".to_vec())],
        raw_body.clone(),
    );
    let mut output = routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        request_execution_control: None,
        client_payload: V3Resp15ClientPayload {
            status: 502,
            headers: BTreeMap::new(),
            body: V3ClientBody::Json(json!({
                "error": {"code": "must_not_reach_client"}
            })),
        },
        terminal_disposition: Some(
            routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
        ),
        diagnostic_source: Some(policy_source.clone()),
        diagnostic_cause: Some(provider_source.clone()),
        provider_request_snapshot: None,
        provider_response_snapshot: None,
        node_trace: vec!["V3Error05ExecutionDecision", "V3Error06ClientProjected"],
        error_chain: Some(vec![
            "V3Error05ExecutionDecision",
            "V3Error06ClientProjected",
        ]),
        observability: Some(test_direct_observability(vec![attempt])),
        stream_observation: None,
        protocol_relay_handoff: None,
    };

    let terminal =
        responses_direct_server_outcome::take_responses_direct_terminal_outcome(&mut output)
            .expect("Direct policy failure must retain its provider terminal disposition");
    terminal.publish_observations(
        &state,
        None,
        "responses",
        "/v1/responses",
        "direct-policy-failure-consumer",
    );
    let responses_direct_server_outcome::V3ResponsesDirectServerOutcome::ProviderTerminal(terminal) =
        terminal
    else {
        panic!("Direct policy failure must use the provider terminal transport owner");
    };
    let response = provider_terminal_response(
        &state,
        None,
        terminal.disposition,
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "responses",
            endpoint: "/v1/responses",
            request_id: "direct-policy-failure-consumer",
        },
    );
    sample_worker.wait_until_idle().await.unwrap();

    let sample_dir =
        root.join(".rcc/codex-samples/openai-responses/ports/5555/direct-policy-failure-consumer");
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-failed-attempts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        evidence["terminal_source"],
        serde_json::to_value(&policy_source).unwrap()
    );
    assert_eq!(
        evidence["terminal_cause"],
        serde_json::to_value(&provider_source).unwrap()
    );
    assert_eq!(
        evidence["attempts"][0]["diagnostic_source"],
        serde_json::to_value(&provider_source).unwrap()
    );
    assert_eq!(evidence["attempts"][0]["provider_status"], json!(200));

    let terminal: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-terminal.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(terminal["kind"], "external_http");
    assert_eq!(terminal["status"], 200);
    assert_eq!(terminal["body"], json!(raw_body));
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let error = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect_err("Direct policy failure must break the client transport");
    assert!(
        error.to_string().contains("provider pool exhausted"),
        "{error}"
    );
    assert!(
        !error.to_string().contains("must_not_reach_client"),
        "{error}"
    );
    assert!(!error.to_string().contains("provider-response"), "{error}");

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn direct_sdk_fault_consumer_keeps_witness_private_and_breaks_transport() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-direct-sdk-fault-consumer-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let original = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_http_429",
        "earlier provider attempt limited",
    );
    let sdk_fault = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Error06ClientProjected",
        "v3_route_target_runtime_failure",
        "Error06 SDK rejected the terminal projection",
    );
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"7".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let mut output = routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        request_execution_control: None,
        client_payload: V3Resp15ClientPayload {
            status: 599,
            headers: BTreeMap::from([("content-type".to_string(), "application/json".to_string())]),
            body: V3ClientBody::Json(Value::Null),
        },
        terminal_disposition: Some(
            routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness.clone()),
        ),
        diagnostic_source: Some(sdk_fault.clone()),
        diagnostic_cause: Some(original.clone()),
        provider_request_snapshot: None,
        provider_response_snapshot: None,
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        protocol_relay_handoff: None,
    };
    let terminal =
        responses_direct_server_outcome::take_responses_direct_terminal_outcome(&mut output)
            .expect("the fault output must reach the typed Server terminal consumer");
    terminal.publish_observations(
        &state,
        None,
        "responses",
        "/v1/responses",
        "direct-sdk-fault-consumer",
    );
    let responses_direct_server_outcome::V3ResponsesDirectServerOutcome::ProviderTerminal(terminal) =
        terminal
    else {
        panic!("an SDK fault must use the provider terminal transport owner");
    };
    let response = provider_terminal_response(
        &state,
        None,
        terminal.disposition,
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "responses",
            endpoint: "/v1/responses",
            request_id: "direct-sdk-fault-consumer",
        },
    );
    sample_worker.wait_until_idle().await.unwrap();
    let sample_dir =
        root.join(".rcc/codex-samples/openai-responses/ports/5555/direct-sdk-fault-consumer");
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-failed-attempts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["terminal_source"], json!(sdk_fault));
    assert_eq!(evidence["terminal_cause"], json!(original));
    let terminal: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-terminal.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(terminal["kind"], "external_http");
    assert_eq!(terminal["status"], 429);
    assert_eq!(terminal["body"], json!(witness.body()));
    let error = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect_err("the SDK fault cannot project the earlier provider error");
    assert!(!error.to_string().contains("rate_limit_error"), "{error}");
    assert!(
        !error
            .to_string()
            .contains("earlier provider attempt limited"),
        "{error}"
    );
    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

/// Build a Responses Direct provider terminal outcome whose client status is the
/// projected Error06 status while the typed provider terminal facts stay
/// explicit. The ledger projection must derive `provider_status` and
/// `error_category` from these typed facts, not blindly from the client status.
fn make_provider_terminal_output(
    disposition: routecodex_v3_error::V3ProviderTerminalDisposition,
    source: routecodex_v3_error::V3Error01SourceRaised,
    status: u16,
) -> routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
    routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        request_execution_control: None,
        client_payload: V3Resp15ClientPayload {
            status,
            headers: BTreeMap::new(),
            body: V3ClientBody::Json(json!({"error": {"code": "unused_client_payload"}})),
        },
        terminal_disposition: Some(disposition),
        diagnostic_source: Some(source),
        diagnostic_cause: None,
        provider_request_snapshot: None,
        provider_response_snapshot: None,
        node_trace: vec!["V3Error05ExecutionDecision", "V3Error06ClientProjected"],
        error_chain: Some(routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS.to_vec()),
        observability: Some(test_direct_observability(Vec::new())),
        stream_observation: None,
        protocol_relay_handoff: None,
    }
}

fn publish_terminal_outcome(
    state: &Arc<V3ListenerState>,
    request_id: &str,
    output: routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput,
) {
    let mut output = output;
    let terminal =
        responses_direct_server_outcome::take_responses_direct_terminal_outcome(&mut output)
            .expect("terminal outcome");
    terminal.publish_observations(state, None, "responses", "/v1/responses", request_id);
}

/// Sub-form 1: a provider attempt delivered 2xx business content, then the
/// client closed. The terminal is a client disconnect, so the ledger must record
/// a distinct cancelled terminal with no fabricated provider HTTP 502.
#[tokio::test]
async fn client_cancelled_direct_terminal_is_cancelled_not_provider_502() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-client-cancel-ledger-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, false, None, true);

    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected after provider delivery",
    );
    let output = make_provider_terminal_output(
        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
        source,
        499,
    );
    publish_terminal_outcome(&state, "req-client-cancel-ledger", output);

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&build_v3_obs_request_key(5555, "req-client-cancel-ledger"))
        .expect("client cancel must record a terminal ledger row");
    assert_eq!(row.event_type, "request.cancelled", "{}", row.event_type);
    assert_eq!(
        row.meta.provider_status, None,
        "a no-response client cancel has no provider HTTP status"
    );
    assert_ne!(row.meta.provider_status, Some(502));
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("client_disconnect"),
        "client cancel keeps its typed source category"
    );

    fs::remove_dir_all(root).unwrap();
}

/// Sub-form 1 live shape: the post-commit client cancel surfaces as a provider
/// transport source, so the terminal writer is not skipped. Even then the
/// no-response disposition means no provider HTTP status and no `http_502`.
#[tokio::test]
async fn delivered_then_cancelled_no_response_is_not_provider_502() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-delivered-cancel-ledger-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, false, None, true);

    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_transport_error",
        "provider stream ended after the client closed",
    );
    let output = make_provider_terminal_output(
        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
        source,
        502,
    );
    publish_terminal_outcome(&state, "req-delivered-cancel-ledger", output);

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&build_v3_obs_request_key(
            5555,
            "req-delivered-cancel-ledger",
        ))
        .expect("delivered-then-cancelled terminal must record a ledger row");
    assert_eq!(
        row.meta.provider_status, None,
        "a no-response terminal must not record the projected 502 as the provider status"
    );
    assert_ne!(row.meta.provider_status, Some(502));
    assert_ne!(
        row.meta.error_category.as_deref(),
        Some("http_502"),
        "a no-response terminal must not be labeled http_502"
    );

    fs::remove_dir_all(root).unwrap();
}

/// Sub-form 2: a provider response-body decode/operation timeout reaches
/// `NoResponse` with `provider_response_body_error`. The ledger must name that
/// typed transport terminal instead of fabricating a provider HTTP 502.
#[tokio::test]
async fn provider_response_body_timeout_is_typed_transport_terminal_not_502() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-body-timeout-ledger-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, false, None, true);

    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_body_error",
        "provider inferai transport failed: error decoding response body: operation timed out",
    );
    let output = make_provider_terminal_output(
        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
        source,
        502,
    );
    publish_terminal_outcome(&state, "req-body-timeout-ledger", output);

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&build_v3_obs_request_key(5555, "req-body-timeout-ledger"))
        .expect("body timeout terminal must record a ledger row");
    assert_eq!(
        row.meta.provider_status, None,
        "a no-response body timeout has no provider HTTP status"
    );
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_response_body_error"),
        "the typed transport code owns the category"
    );
    assert_ne!(row.meta.provider_status, Some(502));

    fs::remove_dir_all(root).unwrap();
}

/// Inverse guard: a genuine provider HTTP 502 attempt still records 502. The
/// fix must not flatten the honest 502 family.
#[tokio::test]
async fn genuine_provider_http_502_terminal_still_records_502() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-genuine-502-ledger-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, false, None, true);

    let source = routecodex_v3_error::build_v3_error_01_source_raised_external(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_http_502",
        "provider returned HTTP 502",
        routecodex_v3_error::V3ExternalErrorLink {
            kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
            status: Some(502),
            code: Some("HTTP_502".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: None,
            message: Some("provider returned HTTP 502".to_string()),
        },
    );
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        502,
        vec![("content-type".to_string(), b"application/json".to_vec())],
        b"{\"error\":\"upstream\"}".to_vec(),
    );
    let output = make_provider_terminal_output(
        routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
        source,
        502,
    );
    publish_terminal_outcome(&state, "req-genuine-502-ledger", output);

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&build_v3_obs_request_key(5555, "req-genuine-502-ledger"))
        .expect("genuine 502 terminal must record a ledger row");
    assert_eq!(
        row.meta.provider_status,
        Some(502),
        "a real provider HTTP 502 keeps its provider status"
    );
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("http_502"),
        "a real provider HTTP 502 keeps the honest http_502 category"
    );

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn protocol_plan_operator_fault_consumer_preserves_sources_without_error06() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-protocol-plan-fault-consumer-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();

    // Runtime's real-rejection test proves this fault is the contract emitted by
    // the Error operator. SDK rejection has no public HTTP injection path, so this
    // test begins at that typed output and exercises the actual Server consumer.
    let original_source = routecodex_v3_error::build_v3_error_01_source_raised(
        routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
        "V3Execution11ProtocolDecision",
        "protocol_plan_runtime_failure",
        "protocol plan failed before dispatch",
    );
    let fault = routecodex_v3_runtime::V3RelayErrorOperatorFault {
        policy_failure: Box::new(routecodex_v3_error::build_v3_error_01_source_raised(
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
            "V3Error06ClientProjected",
            "relay_error_operator_sdk_failure",
            "Error06 SDK rejected the source projection",
        )),
        original_source: Some(Box::new(original_source.clone())),
    };
    let response = crate::endpoint_handlers::finish_v3_protocol_execution_plan_failure(
        &state,
        None,
        "responses",
        "/v1/responses",
        "protocol-plan-operator-fault",
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "responses",
            endpoint: "/v1/responses",
            request_id: "protocol-plan-operator-fault",
        },
        Err(fault.clone()),
    )
    .expect_err("the consumer must not turn an operator fault into Error06 success");
    sample_worker.wait_until_idle().await.unwrap();

    let sample_dir =
        root.join(".rcc/codex-samples/openai-responses/ports/5555/protocol-plan-operator-fault");
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-failed-attempts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        evidence["terminal_source"],
        serde_json::to_value(&fault.policy_failure).unwrap()
    );
    assert_eq!(
        evidence["terminal_cause"],
        serde_json::to_value(&original_source).unwrap()
    );
    assert_eq!(evidence["attempts"], json!([]));

    let terminal: Value = serde_json::from_str(
        &fs::read_to_string(sample_dir.join("provider-terminal.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(terminal["kind"], "no_response");
    assert_eq!(terminal["status"], Value::Null);
    assert_eq!(terminal["body"], Value::Null);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut client = response.into_body().into_data_stream();
    let mut wire = Vec::new();
    let terminal_error = loop {
        match client.next().await {
            Some(Ok(chunk)) => wire.extend_from_slice(chunk.as_ref()),
            Some(Err(error)) => break error,
            None => panic!("operator fault must break the client transport"),
        }
    };
    let wire = String::from_utf8(wire).unwrap();
    assert_eq!(wire, ":\n\n");
    assert!(!wire.contains("event:"), "{wire}");
    assert!(!wire.contains("data:"), "{wire}");
    assert!(!wire.contains("protocol_plan_runtime_failure"), "{wire}");
    assert!(!wire.contains("relay_error_operator_sdk_failure"), "{wire}");
    assert!(terminal_error
        .to_string()
        .contains("SSE transport unavailable"));
    assert!(
        client.next().await.is_none(),
        "operator fault must close the body after the transport break"
    );

    let rows = state.webui_observability.rows().unwrap();
    let terminal_rows = rows
        .values()
        .filter(|row| row.event_type == "request.failed")
        .collect::<Vec<_>>();
    assert_eq!(
        terminal_rows.len(),
        1,
        "the exact no-chain operator fault must write one failed terminal row: {terminal_rows:#?}"
    );
    let terminal_row = terminal_rows[0];
    assert_eq!(terminal_row.meta.request_id, "protocol-plan-operator-fault");
    assert_eq!(terminal_row.meta.provider_status, None);
    assert_eq!(
        terminal_row.meta.error_category.as_deref(),
        Some("relay_error_operator_sdk_failure")
    );
    assert_eq!(
        terminal_row.meta.observed_error.as_ref().unwrap().source,
        "error06_projection_not_exposed"
    );
    assert!(
        terminal_row
            .meta
            .observed_error
            .as_ref()
            .unwrap()
            .chain
            .is_empty(),
        "the no-chain operator fault must not invent an Error06 chain"
    );

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn responses_relay_operator_fault_terminal_without_error06_records_provider_terminal_row() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-responses-relay-terminal-no-chain-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, false, None, true);
    let request_id = "responses-relay-terminal-no-chain";
    let trace_scope = routecodex_v3_debug::V3DebugTraceScope {
        server_id: state.server.id.clone(),
        request_id: request_id.to_string(),
        execution_id: "execution-terminal-no-chain".to_string(),
    };
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        503,
        vec![("content-type".to_string(), b"application/json".to_vec())],
        br#"{"error":{"type":"provider_unavailable"}}"#.to_vec(),
    )
    .with_body_read_failure("provider closed the response body early");
    let diagnostic_source = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Error06ClientProjected",
        "relay_error_projection_nonterminal",
        "Error06 SDK completed without a terminal client projection",
    );
    let output = V3ResponsesRelayRuntimeOutput {
        status: 599,
        request_execution_control: None,
        terminal_disposition: Some(
            routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
        ),
        client_body: V3ResponsesRelayClientBody::Json(Value::Null),
        node_trace: vec!["V3ProviderRespInbound01Raw"],
        error_chain: None,
        observability: None,
        diagnostic_source: Some(diagnostic_source),
        diagnostic_cause: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
    };

    assert!(
        crate::live_snapshot::project_v3_responses_relay_error_chain(
            &state,
            &trace_scope,
            "responses",
            "/v1/responses",
            request_id,
            None,
            None,
            &output,
        )
        .is_none(),
        "terminal projection must not produce a debug-failure response"
    );

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&build_v3_obs_request_key(5555, request_id))
        .expect("a terminal without an Error06 chain must still record a request row");
    assert_eq!(row.meta.provider_status, Some(503));
    assert_eq!(row.meta.error_category.as_deref(), Some("http_503"));
    assert_eq!(
        row.meta.observed_error.as_ref().unwrap().source,
        "error06_projection_not_exposed"
    );
    assert_eq!(row.meta.observed_error.as_ref().unwrap().chain, Vec::new());

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn direct_sse_http_projection_injects_keepalive_and_preserves_provider_bytes() {
    let provider_bytes = b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec();
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::CommittedSse(test_committed_anthropic_sse(json!([{
            "event": "message_stop",
            "data": {"type": "message_stop"}
        }]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let response = responses_direct_output_response_with_console(
        frame,
        None,
        Some(Duration::from_millis(3_000)),
    );
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();

    // Direct SSE 投影保真传输 provider 字节，同时由 server 注入 transport
    // keepalive（客户端连接与 provider 状态解耦）；provider 帧必须原样在尾端。
    let text = std::str::from_utf8(body.as_ref()).unwrap();
    assert!(
        text.starts_with(": keepalive\n\n"),
        "expected keepalive comment first: {text:?}"
    );
    assert!(
        text.ends_with(std::str::from_utf8(&provider_bytes).unwrap()),
        "provider bytes must be preserved verbatim: {text:?}"
    );
}

#[tokio::test]
async fn direct_live_sse_reaches_front_before_provider_stream_eof() {
    let provider_bytes = b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"live\"}\n\n".to_vec();
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![Ok::<
            Vec<u8>,
            routecodex_v3_error::V3Error01SourceRaised,
        >(
            provider_bytes.clone(),
        )]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let response = responses_direct_output_response(frame, Some(Duration::from_millis(3_000)));
    let mut client = response.into_body().into_data_stream();
    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        b": keepalive\n\n"
    );
    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        provider_bytes.as_slice()
    );
    assert!(client.next().await.is_none());
}

#[tokio::test]
async fn direct_live_sse_provider_unavailable_closes_as_recoverable_disconnect() {
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![
            Ok::<Vec<u8>, routecodex_v3_error::V3Error01SourceRaised>(
                b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec(),
            ),
            Err(routecodex_v3_error::build_v3_error_01_source_raised(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                "provider_response_body_error",
                "provider secret detail must stay off the client stream",
            )),
        ]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let response = responses_direct_output_response(frame, None);
    let mut client = response.into_body().into_data_stream();
    let body = client.next().await.unwrap().unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("event: response.output_text.delta"), "{text}");
    assert!(!text.contains("event: response.failed"), "{text}");
    assert!(!text.contains("internal_response_stream_error"), "{text}");
    assert!(!text.contains("provider secret detail"), "{text}");
    assert!(!text.contains("data: [DONE]"), "{text}");
    assert!(
        client.next().await.unwrap().is_err(),
        "failure must abort, never clean EOF"
    );
}

#[test]
fn v3_http_server_responses_direct_sse_optional_snapshot_failure_is_diagnostic_only() {
    if std::env::var_os("V3_OPTIONAL_SNAPSHOT_DIAGNOSTIC_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::v3_http_server_responses_direct_sse_optional_snapshot_failure_is_diagnostic_only",
                "--nocapture",
            ])
            .env("V3_OPTIONAL_SNAPSHOT_DIAGNOSTIC_CHILD", "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "focused child failed; stdout={} stderr={stderr}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "focused child must execute exactly one test: {stderr}"
        );
        assert!(
            stderr.contains("[v3-sse-snapshot] client response capture failed"),
            "append failure must remain detectable as a diagnostic: {stderr}"
        );
        assert!(
            stderr.contains("[v3-sse-snapshot] client response finalize failed"),
            "terminal persistence failure must remain detectable as a diagnostic: {stderr}"
        );
        return;
    }
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-optional-snapshot-failure-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let evidence = runtime.block_on(async {
        let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
        let business_bytes =
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"business\"}\n\n"
                .to_vec();
        let frame = V3Server16HttpFrame {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: V3Server16Body::Bytes(Vec::new()),
            debug_node: "V3Debug01NodeEventRegistered",
            error_node: "none",
            error_chain: Vec::new(),
            error_body: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            node_trace: vec!["V3Server16HttpFrame"],
            observability: None,
            stream_observation: None,
        };
        let recorder = V3LiveSnapFinalSseResponseCapture::from_direct_frame(
            &state,
            "responses",
            "/v1/responses",
            "optional-snapshot-public-consumer",
            &frame,
        )
        .unwrap();
        recorder.poison_raw_sse_capture_for_test();
        let response = recorder.observe_response(responses_direct_output_response(
            V3Server16HttpFrame {
                body: V3Server16Body::Sse(Box::pin(
                    futures_util::stream::iter(vec![Ok::<
                        Vec<u8>,
                        routecodex_v3_error::V3Error01SourceRaised,
                    >(business_bytes.clone())]),
                )),
                ..frame
            },
            None,
        ));
        let mut client = response.into_body().into_data_stream();
        let mut delivered = Vec::new();
        let mut body_error = None;
        while let Some(item) = client.next().await {
            match item {
                Ok(bytes) => delivered.extend_from_slice(&bytes),
                Err(error) => {
                    body_error = Some(error.to_string());
                    break;
                }
            }
        }

        let original_source = routecodex_v3_error::build_v3_error_01_source_raised(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ServerRespOutbound05ClientFrame",
            "original_business_source",
            "original source must survive optional snapshot failure",
        );
        let source_frame = V3Server16HttpFrame {
            status: 200,
            content_type: "text/event-stream".to_string(),
            body: V3Server16Body::Bytes(Vec::new()),
            debug_node: "V3Debug01NodeEventRegistered",
            error_node: "none",
            error_chain: Vec::new(),
            error_body: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            node_trace: vec!["V3Server16HttpFrame"],
            observability: None,
            stream_observation: None,
        };
        let source_recorder = V3LiveSnapFinalSseResponseCapture::from_direct_frame(
            &state,
            "responses",
            "/v1/responses",
            "optional-snapshot-source-error",
            &source_frame,
        )
        .unwrap();
        source_recorder.poison_raw_sse_capture_for_test();
        #[derive(Debug)]
        struct PreservedSource(routecodex_v3_error::V3Error01SourceRaised);
        impl std::fmt::Display for PreservedSource {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(&self.0.message)
            }
        }
        impl std::error::Error for PreservedSource {}
        let source_response = source_recorder.observe_response(
            axum::http::Response::builder()
                .header("content-type", "text/event-stream")
                .body(axum::body::Body::from_stream(futures_util::stream::iter(vec![
                    Err::<axum::body::Bytes, _>(PreservedSource(original_source.clone())),
                ])))
                .unwrap(),
        );
        let error = source_response
            .into_body()
            .into_data_stream()
            .next()
            .await
            .expect("the original source must remain an error")
            .expect_err("the optional recorder must not replace the original error with bytes");
        let mut cause: &(dyn std::error::Error + 'static) = &error;
        let yielded_source = loop {
            if let Some(source) = cause.downcast_ref::<PreservedSource>() {
                break source.0.clone();
            }
            cause = cause.source().expect("the complete original source must remain in the error chain");
        };
        sample_worker.shutdown().await;
        (
            business_bytes,
            delivered,
            body_error,
            original_source,
            yielded_source,
        )
    });
    let (business_bytes, delivered, body_error, original_source, yielded_source) = evidence;

    assert_eq!(
        delivered, business_bytes,
        "optional snapshot failure must preserve every original business byte"
    );
    assert!(
        body_error.is_none(),
        "optional snapshot failure must not terminate the public SSE consumer: {body_error:?}"
    );
    assert_eq!(
        yielded_source, original_source,
        "optional snapshot failure must preserve the original upstream source"
    );

    fs::remove_dir_all(root).unwrap();
}

fn test_final_body_sse_capture(
    state: &Arc<V3ListenerState>,
    request_id: &str,
) -> V3LiveSnapFinalSseResponseCapture {
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Bytes(Vec::new()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };
    V3LiveSnapFinalSseResponseCapture::from_direct_frame(
        state,
        "responses",
        "/v1/responses",
        request_id,
        &frame,
    )
    .expect("Direct final-body capture must be enabled")
}

fn test_sse_response(
    stream: impl futures_util::Stream<Item = Result<Bytes, io::Error>> + Send + 'static,
) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

async fn collect_body_bytes(response: Response<Body>) -> Result<Vec<u8>, axum::Error> {
    let mut stream = response.into_body().into_data_stream();
    let mut collected = Vec::new();
    while let Some(chunk) = stream.next().await {
        collected.extend_from_slice(&chunk?);
    }
    Ok(collected)
}

#[tokio::test]
async fn codex_sample_final_body_capture_persists_exact_large_sse_wire() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-final-body-sse-sample-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let request_id = "final-body-exact-wire";
    let capture = test_final_body_sse_capture(&state, request_id);
    let keepalive = b": keepalive\n\n".to_vec();
    let event = format!(
        "event: response.output_text.delta\ndata: {{\"type\":\"response.output_text.delta\",\"delta\":\"{}\"}}\n\n",
        "x".repeat(200_000)
    )
    .into_bytes();
    let terminal =
        b"event: response.completed\ndata: {\"type\":\"response.completed\"}\n\n".to_vec();
    let expected = [keepalive.clone(), event.clone(), terminal.clone()].concat();
    let response = test_sse_response(futures_util::stream::iter(vec![
        Ok::<Bytes, io::Error>(Bytes::from(keepalive)),
        Ok(Bytes::from(event)),
        Ok(Bytes::from(terminal)),
    ]));
    let response = capture.observe_response(response);
    let response_path = root
        .join(".rcc/codex-samples/openai-responses/ports/5555/final-body-exact-wire/response.json");
    assert!(
        !response_path.exists(),
        "final-body capture must not write a placeholder before the stream ends"
    );

    assert_eq!(collect_body_bytes(response).await.unwrap(), expected);
    sample_worker.wait_until_idle().await.unwrap();
    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(response_path).unwrap()).unwrap();
    assert_eq!(persisted["bodyKind"], "sse");
    assert_eq!(
        persisted["rawSse"].as_str(),
        Some(String::from_utf8(expected).unwrap().as_str())
    );
    assert_eq!(persisted["node_trace"], json!(["V3Server16HttpFrame"]));

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn codex_sample_final_body_capture_persists_source_error_and_preserves_business_error() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-final-body-source-error-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let request_id = "final-body-source-error";
    let capture = test_final_body_sse_capture(&state, request_id);
    let prefix =
        b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\"}\n\n"
            .to_vec();
    let response = test_sse_response(futures_util::stream::iter(vec![
        Ok::<Bytes, io::Error>(Bytes::from(prefix.clone())),
        Err(io::Error::other("provider source error")),
    ]));
    let response = capture.observe_response(response);
    let mut body = response.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap().as_ref(), prefix);
    let body_error = body
        .next()
        .await
        .expect("source error must remain visible")
        .expect_err("source error must not become a clean EOF");
    assert!(body_error.to_string().contains("provider source error"));
    assert!(body.next().await.is_none());

    sample_worker.wait_until_idle().await.unwrap();
    let response_path = root.join(
        ".rcc/codex-samples/openai-responses/ports/5555/final-body-source-error/response.json",
    );
    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(response_path).unwrap()).unwrap();
    assert_eq!(
        persisted["rawSse"].as_str(),
        Some(String::from_utf8(prefix).unwrap().as_str())
    );
    assert!(persisted["streamError"]
        .as_str()
        .is_some_and(|error| error.contains("provider source error")));

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn codex_sample_final_body_capture_persists_drop_prefix_with_stream_error() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-final-body-drop-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let request_id = "final-body-drop";
    let capture = test_final_body_sse_capture(&state, request_id);
    let prefix = b"event: message_delta\ndata: {\"type\":\"message_delta\"}\n\n".to_vec();
    let response = test_sse_response(
        futures_util::stream::iter(vec![Ok::<Bytes, io::Error>(Bytes::from(prefix.clone()))])
            .chain(futures_util::stream::pending()),
    );
    let response = capture.observe_response(response);
    let mut body = response.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap().as_ref(), prefix);
    drop(body);

    sample_worker.wait_until_idle().await.unwrap();
    let response_path =
        root.join(".rcc/codex-samples/openai-responses/ports/5555/final-body-drop/response.json");
    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(response_path).unwrap()).unwrap();
    assert_eq!(
        persisted["rawSse"].as_str(),
        Some(String::from_utf8(prefix).unwrap().as_str())
    );
    assert_eq!(
        persisted["streamError"],
        "client disconnected before response stream completed"
    );

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn codex_sample_final_body_capture_follows_transport_break_replacement() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-final-body-break-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let request_id = "final-body-break";
    let capture = test_final_body_sse_capture(&state, request_id);
    // A post-commit attempt has no client payload: the transport breaks and the
    // server replaces the outcome response with the break response.
    let response = capture.defer_into(model_no_response_output(true));
    let response = commit_model_transport_outcome(&state, None, response);
    let response = observe_v3_live_client_wire(response);
    let mut body = response.into_body().into_data_stream();
    assert_eq!(
        body.next().await.unwrap().unwrap().as_ref(),
        b":\n\n",
        "the client observes the transport break head"
    );
    body.next()
        .await
        .expect("transport break must stay visible")
        .expect_err("transport break must not become a clean EOF");
    assert!(body.next().await.is_none());

    sample_worker.wait_until_idle().await.unwrap();
    let response_path =
        root.join(".rcc/codex-samples/openai-responses/ports/5555/final-body-break/response.json");
    let persisted: Value =
        serde_json::from_str(&fs::read_to_string(response_path).unwrap()).unwrap();
    assert_eq!(
        persisted["rawSse"].as_str(),
        Some(":\n\n"),
        "the sample must record the bytes the client receives after the replacement"
    );
    assert!(persisted["streamError"]
        .as_str()
        .is_some_and(|error| error.contains("provider pool exhausted")));

    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn codex_sample_final_body_capture_write_failure_does_not_change_sse_wire() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-final-body-write-failure-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        5555,
        true,
        true,
        Some("client-response".to_string()),
        true,
    );
    let mut sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let request_id = "final-body-write-failure";
    let capture = test_final_body_sse_capture(&state, request_id);
    let response_path = root.join(
        ".rcc/codex-samples/openai-responses/ports/5555/final-body-write-failure/response.json",
    );
    fs::create_dir_all(&response_path).unwrap();
    let wire =
        b": keepalive\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec();
    let response = test_sse_response(futures_util::stream::iter(vec![Ok::<Bytes, io::Error>(
        Bytes::from(wire.clone()),
    )]));
    let response = capture.observe_response(response);
    assert_eq!(collect_body_bytes(response).await.unwrap(), wire);

    let persistence_failure = sample_worker
        .wait_until_idle()
        .await
        .expect_err("terminal filesystem failure must remain observable");
    assert!(persistence_failure.contains("request=final-body-write-failure"));
    assert!(persistence_failure.contains("file=response.json"));
    sample_worker.shutdown().await;
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn relay_provider_snapshots_are_persisted_verbatim_in_codex_samples() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-snapshot-redaction-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let log_file = root.join("server.log");
    let state = test_v3_listener_state_with_debug(&log_file, 5555, true, true, None, false);
    let (sample_runtime, mut sample_worker) = start_test_codex_sample_worker(&state);
    let media = format!("data:image/png;base64,{}", "A".repeat(16_384));
    let mut output = V3ResponsesRelayRuntimeOutput {
        status: 200,
        client_body: V3ResponsesRelayClientBody::Json(json!({})),
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: Some(routecodex_v3_runtime::V3ResponsesRelayProviderSnapshots {
            provider_request: Some(json!({
                "headers": {"authorization": "Bearer secret"},
                "body": {"input_image": media}
            })),
            provider_response: Some(json!({
                "output": [{"image_data": format!("data:image/png;base64,{}", "B".repeat(16_384))}]
            })),
        }),
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };

    assert!(capture_v3_responses_relay_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "redaction-request",
        &mut output,
    )
    .is_none());
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();

    let sample_dir = root.join(".rcc/codex-samples/openai-responses/ports/5555/redaction-request");
    let request = fs::read_to_string(sample_dir.join("provider-request.json")).unwrap();
    let response = fs::read_to_string(sample_dir.join("provider-response.json")).unwrap();
    assert!(request.contains("Bearer secret"));
    assert!(
        request.contains(&"A".repeat(4096)),
        "media payload must be preserved verbatim in samples, no placeholder replacement"
    );
    assert!(
        response.contains(&"B".repeat(4096)),
        "media payload must be preserved verbatim in samples, no placeholder replacement"
    );
    assert!(!request.contains("ROUTECODEX_DEBUG_"));
    assert!(!response.contains("ROUTECODEX_DEBUG_"));
    assert_eq!(
        output
            .provider_snapshots
            .as_ref()
            .and_then(|snapshots| snapshots.provider_request.as_ref()),
        None,
        "consumed debug payload must be released after persistence"
    );

    sample_runtime.block_on(sample_worker.shutdown());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn relay_missing_provider_snapshot_does_not_project_client_failure() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-relay-missing-provider-snapshot-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, false);
    let output = V3ResponsesRelayRuntimeOutput {
        status: 200,
        client_body: V3ResponsesRelayClientBody::Json(json!({"status": "completed"})),
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };
    let mut snapshots = Some(routecodex_v3_runtime::V3RelayProviderSnapshots {
        provider_request: None,
        provider_response: None,
    });
    assert!(capture_v3_relay_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "relay-missing-provider",
        &mut snapshots,
    )
    .is_none());
    assert_eq!(output.status, 200);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn anthropic_relay_client_response_is_persisted_in_codex_samples() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-anthropic-client-response-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, false);
    let (sample_runtime, mut sample_worker) = start_test_codex_sample_worker(&state);
    let mut output = V3AnthropicRelayRuntimeOutput {
        status: 200,
        client_response: json!({
            "type": "message",
            "content": [{"type": "text", "text": "调用工具 pwd：确认当前工作目录"}]
        }),
        client_body: V3AnthropicRelayClientBody::Json,
        node_trace: vec!["V3HubRespChatProcess03Governed"],
        error_chain: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        provider_failure_attempts: Vec::new(),
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        terminal_disposition: None,
    };

    assert!(capture_v3_anthropic_relay_response(
        &state,
        "anthropic",
        "/v1/messages",
        "anthropic-client-response",
        &mut output,
    )
    .is_none());
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();

    let response_path = root.join(
        ".rcc/codex-samples/anthropic-messages/ports/5555/anthropic-client-response/response.json",
    );
    let response = fs::read_to_string(response_path).unwrap();
    assert!(response.contains("调用工具 pwd：确认当前工作目录"));
    assert!(response.contains("V3HubRespChatProcess03Governed"));

    sample_runtime.block_on(sample_worker.shutdown());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn responses_direct_provider_snapshots_require_typed_carrier() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-direct-provider-snapshot-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state =
        test_v3_listener_state_with_debug(&root.join("server.log"), 5555, true, true, None, true);
    let (sample_runtime, mut sample_worker) = start_test_codex_sample_worker(&state);
    let mut output = routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        client_payload: V3Resp15ClientPayload {
            status: 200,
            headers: BTreeMap::new(),
            body: V3ClientBody::Json(json!({
                "output": [{"type": "message", "content": [{
                    "type": "output_text",
                    "text": "调用工具 pwd：确认当前工作目录"
                }]}]
            })),
        },
        provider_request_snapshot: Some(json!({"body": {"tools": [{"name": "pwd"}]}})),
        provider_response_snapshot: Some(json!({"body": {"output": [{"type": "function_call"}]}})),
        node_trace: vec![
            "V3Transport13ResponsesHttpRequest",
            "V3ProviderResp14Raw",
            "V3DirectResp15ClientPayload",
        ],
        error_chain: None,
        observability: None,
        stream_observation: None,
        protocol_relay_handoff: None,
        terminal_disposition: None,
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
    };
    assert!(capture_v3_responses_direct_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "typed-carrier",
        &mut output,
    )
    .is_none());
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();
    let sample_dir = root.join(".rcc/codex-samples/openai-responses/ports/5555/typed-carrier");
    assert!(sample_dir.join("provider-request.json").is_file());
    assert!(sample_dir.join("provider-response.json").is_file());
    assert!(output.provider_request_snapshot.is_none());
    assert!(output.provider_response_snapshot.is_none());

    let mut missing = output;
    assert!(capture_v3_responses_direct_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "missing-carrier",
        &mut missing,
    )
    .is_none());
    assert_eq!(missing.client_payload.status, 200);
    let missing_dir = root.join(".rcc/codex-samples/openai-responses/ports/5555/missing-carrier");
    assert!(
        !missing_dir.exists(),
        "server must not fabricate direct artifacts"
    );

    let mut pre_transport_error = routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        request_execution_control: None,
        client_payload: V3Resp15ClientPayload {
            status: 598,
            headers: BTreeMap::new(),
            body: V3ClientBody::Json(json!({"error": {"code": "original_error"}})),
        },
        provider_request_snapshot: None,
        provider_response_snapshot: None,
        node_trace: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
        error_chain: Some(vec!["V3Error01SourceRaised", "V3Error06ClientProjected"]),
        observability: None,
        stream_observation: None,
        protocol_relay_handoff: None,
        terminal_disposition: None,
        diagnostic_source: None,
        diagnostic_cause: None,
    };
    assert!(capture_v3_responses_direct_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "pre-transport-error",
        &mut pre_transport_error,
    )
    .is_none());
    assert_eq!(pre_transport_error.client_payload.status, 598);
    assert!(matches!(
        pre_transport_error.client_payload.body,
        V3ClientBody::Json(ref body) if body["error"]["code"] == "original_error"
    ));
    pre_transport_error.node_trace = vec!["V3Transport13ResponsesHttpRequest"];
    assert!(capture_v3_responses_direct_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "post-transport-error",
        &mut pre_transport_error,
    )
    .is_none());
    assert_eq!(pre_transport_error.client_payload.status, 598);

    let mut streaming_missing_carrier = routecodex_v3_runtime::V3ResponsesDirectRuntimeOutput {
        request_execution_control: None,
        client_payload: V3Resp15ClientPayload {
            status: 200,
            headers: BTreeMap::new(),
            body: V3ClientBody::Json(json!({"output": []})),
        },
        provider_request_snapshot: None,
        provider_response_snapshot: None,
        node_trace: vec!["V3Transport13ResponsesHttpRequest"],
        error_chain: None,
        observability: None,
        stream_observation: Some(V3RuntimeStreamObservation::default()),
        protocol_relay_handoff: None,
        terminal_disposition: None,
        diagnostic_source: None,
        diagnostic_cause: None,
    };
    assert!(capture_v3_responses_direct_provider_snapshots(
        &state,
        "responses",
        "/v1/responses",
        "streaming-missing-carrier",
        &mut streaming_missing_carrier,
    )
    .is_none());
    assert_eq!(streaming_missing_carrier.client_payload.status, 200);
    sample_runtime
        .block_on(sample_worker.wait_until_idle())
        .unwrap();
    sample_runtime.block_on(sample_worker.shutdown());
    fs::remove_dir_all(root).unwrap();
}

fn test_direct_console_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-routecodex-session-id",
        HeaderValue::from_static("direct-console-test"),
    );
    headers.insert(
        "x-routecodex-workdir",
        HeaderValue::from_static("/tmp/rules"),
    );
    headers
}

fn test_v3_console_emission_context(
    state: &Arc<V3ListenerState>,
    entry_protocol: &str,
    endpoint: &str,
    request_id: &str,
    headers: &HeaderMap,
    payload: &Value,
) -> V3ConsoleEmissionContext {
    let request_identity = V3AllocatedRequestIdentity {
        request_id: request_id.to_string(),
        pipeline_id: format!("pipeline-{request_id}"),
        total_count: 1,
        daily_count: 1,
    };
    build_v3_console_emission_context(
        state,
        entry_protocol,
        endpoint,
        &request_identity,
        headers,
        payload,
    )
}

fn test_provider_failure_observation() -> V3RuntimeProviderFailureObservation {
    V3RuntimeProviderFailureObservation {
        provider_key: "first:key:gpt-5.5".to_string(),
        provider_id: "first".to_string(),
        auth_alias: Some("key".to_string()),
        model_id: "gpt-5.5".to_string(),
        status: 502,
        error_type: Some("provider_error".to_string()),
        external_error_kind: None,
        external_error_code: None,
        external_error_status: None,
        internal_code: None,
        upstream_request_id: None,
        message: "upstream failed once".to_string(),
        failure_count: 1,
        health_state: "healthy".to_string(),
        cooldown_until_ms: None,
        action: "switch_provider".to_string(),
        next_provider_key: Some("second:key:gpt-5.5".to_string()),
        wait_ms: None,
        diagnostic_source: None,
        failed_attempt_evidence: None,
    }
}

pub(super) fn test_direct_observability(
    provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
) -> V3RuntimeObservability {
    V3RuntimeObservability {
        entry_protocol: "responses".to_string(),
        execution_mode: "direct".to_string(),
        transport: "json".to_string(),
        routing_group_id: Some("coding".to_string()),
        route_classification_reason: Some("direct:model-binding".to_string()),
        pool_id: Some("direct".to_string()),
        provider_id: Some("second".to_string()),
        auth_alias: Some("key".to_string()),
        provider_key: Some("second:key:gpt-5.5".to_string()),
        provider_type: Some("openai-responses".to_string()),
        model_id: Some("gpt-5.5".to_string()),
        wire_model: Some("gpt-5.5".to_string()),
        provider_status: Some(200),
        response_status: Some("completed".to_string()),
        finish_reason: Some("stop".to_string()),
        attempts: Some(2),
        unavailable_candidates: Vec::new(),
        provider_failure_events,
        target_path: vec!["direct".to_string(), "second".to_string()],
        usage: Some(V3RuntimeUsageSummary {
            input_tokens: Some(10),
            output_tokens: Some(2),
            total_tokens: Some(12),
            cached_tokens: Some(5),
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        }),
        timing: Some(V3RuntimeTimingSummary {
            runtime_total: std::time::Duration::from_millis(25),
            external: std::time::Duration::from_millis(20),
            internal: std::time::Duration::from_millis(5),
        }),
    }
}

#[test]
fn direct_to_relay_handoff_preserves_failure_event_order() {
    let direct_event = test_provider_failure_observation();
    let mut relay_event = test_provider_failure_observation();
    relay_event.provider_key = "second:key:gpt-5.5".to_string();
    relay_event.provider_id = "second".to_string();
    relay_event.next_provider_key = Some("third:key:gpt-5.5".to_string());
    let mut output = V3ResponsesRelayRuntimeOutput {
        status: 200,
        client_body: V3ResponsesRelayClientBody::Json(json!({"status":"completed"})),
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: Vec::new(),
        error_chain: None,
        observability: Some(test_direct_observability(vec![relay_event])),
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };

    merge_v3_direct_handoff_provider_failure_events(&mut output, vec![direct_event]);

    let events = &output
        .observability
        .expect("handoff observability")
        .provider_failure_events;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].provider_id, "first");
    assert_eq!(events[1].provider_id, "second");
}

#[test]
fn nested_relay_to_direct_handoff_uses_governed_handoff_payload() {
    let source = include_str!("../responses_direct_server_outcome.rs");
    let nested_handoff_block = source
        .split("if let Some(next_handoff) = relay_output.protocol_direct_handoff.take()")
        .nth(1)
        .expect("nested Relay-to-Direct handoff block")
        .split("Some(&next_handoff.plan)")
        .next()
        .expect("nested Direct recursive call");

    assert!(
        nested_handoff_block.contains("next_handoff.request_payload.clone(),"),
        "nested Direct handoff must consume Relay-owned governed request payload"
    );
    assert!(
        !nested_handoff_block.contains("\n                payload,\n"),
        "nested Direct handoff must not reuse the stale outer Direct payload"
    );
}

fn test_runtime_stream_observation_from_provider_event_json(
    event: Value,
) -> V3RuntimeStreamObservation {
    let observation = V3RuntimeStreamObservation::default();
    observation
        .record_direct_responses_payload_observation(&event)
        .expect("test provider event JSON observation must record");
    observation
}

#[test]
fn usage_summary_prints_cache_hit_rate() {
    let summary = V3RuntimeUsageSummary {
        input_tokens: Some(59_842),
        output_tokens: Some(822),
        total_tokens: Some(60_664),
        cached_tokens: Some(41_984),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
    };
    assert_eq!(
        format_v3_console_usage_summary(Some(&summary)),
        "usage_in=59842 usage_out=822 usage_cache=41984/59842(70.2%) usage_total=60664"
    );
}

#[test]
fn usage_summary_preserves_raw_input_and_total_with_separate_cache_read() {
    let summary = V3RuntimeUsageSummary {
        input_tokens: Some(184),
        output_tokens: Some(448),
        total_tokens: Some(632),
        cached_tokens: None,
        cache_read_input_tokens: Some(147_840),
        cache_creation_input_tokens: None,
    };
    assert_eq!(
        format_v3_console_usage_summary(Some(&summary)),
        "usage_in=184 usage_out=448 usage_cache=147840/148024(99.9%) usage_total=632"
    );
    assert_eq!(
        format_v3_console_human_usage_summary(Some(&summary)).as_deref(),
        Some("usage_in=184 usage_out=448 usage_cache=147840/148024(99.9%) usage_total=632")
    );
}

#[test]
fn usage_summary_does_not_add_cache_already_in_input_tokens() {
    let summary = V3RuntimeUsageSummary {
        input_tokens: Some(59_842),
        output_tokens: Some(822),
        total_tokens: Some(60_664),
        cached_tokens: Some(41_984),
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
    };
    assert_eq!(
        format_v3_console_usage_summary(Some(&summary)),
        "usage_in=59842 usage_out=822 usage_cache=41984/59842(70.2%) usage_total=60664"
    );
}

#[test]
fn usage_summary_preserves_no_cache_and_missing_usage_fields() {
    let no_cache = V3RuntimeUsageSummary {
        input_tokens: Some(12),
        output_tokens: Some(3),
        total_tokens: Some(15),
        cached_tokens: None,
        cache_read_input_tokens: None,
        cache_creation_input_tokens: None,
    };
    assert_eq!(
        format_v3_console_usage_summary(Some(&no_cache)),
        "usage_in=12 usage_out=3 usage_cache=0 usage_total=15"
    );
    assert_eq!(format_v3_console_usage_summary(None), "usage=unreported");
    assert_eq!(format_v3_console_human_usage_summary(None), None);
}

#[test]
fn usage_summary_extracts_cached_read_hit_tokens() {
    let summary = extract_v3_console_usage_summary(&json!({
        "usage": {
            "input_tokens": 59_842,
            "input_tokens_details": {
                "cached_read_tokens": 41_984,
                "cached_write_tokens": 7
            },
            "output_tokens": 822,
            "total_tokens": 60_664
        }
    }))
    .expect("usage summary");
    assert_eq!(summary.cache_read_input_tokens, Some(41_984));
    assert_eq!(summary.cache_creation_input_tokens, Some(7));
    assert_eq!(summary.cached_tokens, None);
    // Anthropic input excludes cache, so the denominator includes both the read
    // and the creation count: 59842 + 41984 + 7 = 101833.
    assert_eq!(
        format_v3_console_usage_summary(Some(&summary)),
        "usage_in=59842 usage_out=822 usage_cache=41984/101833(41.2%) usage_total=60664"
    );
}

fn format_v3_console_project_port(project_path: Option<&str>, port: u16) -> String {
    format!("{}:{port}", format_v3_console_project_name(project_path))
}

#[test]
fn console_project_path_reads_codex_environment_context_cwd() {
    let payload = json!({
        "model":"gpt-5.5",
        "client_metadata": {
            "x-codex-turn-metadata": "{\"workspaces\":{\"/Volumes/extension/code\":{\"associated_remote_urls\":{\"origin\":\"https://github.com/Jasonzhangf/OneStop.git\"}}}}"
        },
        "input": [{
            "type":"message",
            "role":"user",
            "content": [{
                "type":"input_text",
                "text":"<environment_context>\n  <cwd>/Volumes/extension/code/OneStop</cwd>\n  <shell>zsh</shell>\n  <filesystem><workspace_roots><root>/Volumes/extension/code/OneStop</root></workspace_roots></filesystem>\n</environment_context>"
            }]
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/Volumes/extension/code/OneStop")
    );
}

#[test]
fn console_project_path_reads_client_metadata_turn_metadata_workspaces() {
    // dsh/codex responses payloads place turn metadata in the body under
    // client_metadata.x-codex-turn-metadata (JSON string) with a workspaces
    // map keyed by project root. When the request has no HTTP
    // x-codex-turn-metadata and no inline cwd/input environment_context, the
    // console project path must still resolve from the first workspaces key.
    let payload = json!({
        "model": "gpt-5.5",
        "client_metadata": {
            "x-codex-turn-metadata": "{\"workspaces\":{\"/Volumes/extension/code/dsh\":{\"associated_remote_urls\":{\"origin\":\"https://github.com/Jasonzhangf/dsh.git\"}}}}"
        }
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/Volumes/extension/code/dsh")
    );
}

#[test]
fn console_project_path_uses_first_workspaces_key_in_source_order() {
    // serde_json::Map is a BTreeMap without preserve_order, so naive
    // .keys().next() would return the lexicographically first key. The
    // console project path must honor the workspaces map's source order.
    let payload = json!({
        "model": "gpt-5.5",
        "client_metadata": {
            "x-codex-turn-metadata": "{\"workspaces\":{\"zebra-root\":{\"associated_remote_urls\":{}},\"alpha-root\":{\"associated_remote_urls\":{}}}}"
        }
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("zebra-root")
    );
}

#[test]
fn console_project_path_reads_injected_workspace_cwd_from_chat_system() {
    let payload = json!({
        "model": "deepseek-v4-flash",
        "messages": [{
            "role": "system",
            "content": "You are a coding agent.\n\nCurrent workspace: \"/Users/fanzhang/github/routecodex\"\n\n## Environment\n\n- OS: darwin/arm64\n- Shell: bash"
        }, {
            "role": "user",
            "content": "ping"
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/Users/fanzhang/github/routecodex")
    );
}

#[test]
fn console_project_path_prefers_header_over_injected_workspace_cwd() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-routecodex-workdir",
        HeaderValue::from_static("/from/header"),
    );
    let payload = json!({
        "model": "deepseek-v4-flash",
        "messages": [{
            "role": "system",
            "content": "Current workspace: \"/from/injected\""
        }]
    });

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/from/header")
    );
}

#[test]
fn console_project_path_reads_pi_cwd_system_section() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [{
            "role": "developer",
            "content": "You are an expert coding assistant operating inside pi, a coding agent harness.\n\n<skills>\n</skills>\n\n<cwd>\n/Users/fanzhang/Documents/github/routecodex\n</cwd>\n\n# pi-crew Delegation Policy (MANDATORY)"
        }, {
            "role": "user",
            "content": "ping"
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/Users/fanzhang/Documents/github/routecodex")
    );
    assert_eq!(
        format_v3_console_project_name(
            resolve_v3_console_project_path(&headers, &payload).as_deref()
        ),
        "routecodex"
    );
}

#[test]
fn console_project_path_prefers_explicit_workdir_over_pi_cwd_section() {
    let payload = json!({
        "model": "gpt-5.5",
        "workdir": "/from/body",
        "messages": [{
            "role": "developer",
            "content": "<cwd>\n/from/pi-section\n</cwd>"
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/from/body")
    );
}

#[test]
fn console_project_path_prefers_environment_context_over_pi_cwd_section() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [{
            "role": "developer",
            "content": "<cwd>\n/from/pi-section\n</cwd>"
        }],
        "input": [{
            "type": "message",
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": "<environment_context>\n  <cwd>/from/codex</cwd>\n</environment_context>"
            }]
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/from/codex")
    );
}

#[test]
fn console_project_path_ignores_unpaired_pi_cwd_marker() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [{
            "role": "developer",
            "content": "the <cwd> marker without a closing tag must not resolve"
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(resolve_v3_console_project_path(&headers, &payload), None);
}

#[test]
fn console_project_path_falls_through_unquoted_prose_marker_to_pi_cwd_section() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [{
            "role": "system",
            "content": "Current workspace: unknown\n\n<cwd>\n/from/pi-section\n</cwd>"
        }]
    });
    let headers = HeaderMap::new();

    assert_eq!(
        resolve_v3_console_project_path(&headers, &payload).as_deref(),
        Some("/from/pi-section")
    );
}

#[test]
fn request_id_tokens_are_stable_and_path_safe() {
    assert_eq!(
        format_v3_request_id_entry("/v1/responses"),
        "openai-responses"
    );
    assert_eq!(format_v3_request_id_token("GPT-5.5 / SOL:β"), "GPT-5.5SOL");
}

#[test]
fn request_identity_allocation_keeps_persisted_and_typed_counts_atomic() {
    let _tz_guard = TEST_TZ_LOCK.lock().unwrap();
    let state_file = std::env::temp_dir().join(format!(
        "routecodex-v3-request-counter-{}-{}.json",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut counter = V3RequestIdCounter {
        state_file: state_file.clone(),
        state: V3RequestCounterState::default(),
        loaded: false,
        persistence_degraded: false,
    };

    let first = counter
        .next_request_identity("openai-responses", "router", "gpt-5.5")
        .unwrap();
    let second = counter
        .next_request_identity("openai-responses", "router", "gpt-5.5")
        .unwrap();

    assert_eq!((first.total_count, first.daily_count), (1, 1));
    assert_eq!((second.total_count, second.daily_count), (2, 2));
    assert!(
        first
            .request_id
            .ends_with(&format!("-{}-{}", first.total_count, first.daily_count)),
        "{first:?}"
    );
    assert!(
        second
            .request_id
            .ends_with(&format!("-{}-{}", second.total_count, second.daily_count)),
        "{second:?}"
    );

    let mut reloaded = V3RequestIdCounter {
        state_file: state_file.clone(),
        state: V3RequestCounterState::default(),
        loaded: false,
        persistence_degraded: false,
    };
    let third = reloaded
        .next_request_identity("openai-responses", "router", "gpt-5.5")
        .unwrap();
    assert_eq!((third.total_count, third.daily_count), (3, 3));

    let saved_state = std::fs::read(&state_file).unwrap();
    std::fs::remove_file(&state_file).unwrap();
    std::fs::create_dir(&state_file).unwrap();
    let mut recovering = V3RequestIdCounter {
        state_file: state_file.clone(),
        state: V3RequestCounterState::default(),
        loaded: false,
        persistence_degraded: false,
    };
    let during_failure = recovering
        .next_request_identity("openai-responses", "router", "gpt-5.5")
        .unwrap();
    assert_eq!(
        (during_failure.total_count, during_failure.daily_count),
        (1, 1)
    );
    assert!(state_file.is_dir());

    std::fs::remove_dir(&state_file).unwrap();
    std::fs::write(&state_file, saved_state).unwrap();
    let after_recovery = recovering
        .next_request_identity("openai-responses", "router", "gpt-5.5")
        .unwrap();
    assert_eq!(
        (after_recovery.total_count, after_recovery.daily_count),
        (5, 5)
    );
    assert_ne!(during_failure.request_id, after_recovery.request_id);

    std::fs::remove_file(state_file).unwrap();
}

#[test]
fn v3_console_v2_usage_request_id_and_project_helpers_are_stable() {
    assert_eq!(
        format_v3_usage_request_id("openai-responses-router-test-20260721T000000000-12-3"),
        "12-3"
    );
    assert_eq!(format_v3_usage_request_id("req_123_456"), "123-456");
    assert_eq!(format_v3_usage_request_id("abcdef123456"), "ef123456");
    assert_eq!(
        format_v3_console_project_port(Some("/Users/fanzhang/Documents/github/routecodex"), 5555),
        "routecodex:5555"
    );
}

#[test]
fn console_timed_content_aligns_tags_by_terminal_display_width() {
    assert_eq!(v3_console_char_display_width('▶'), 1);
    assert_eq!(v3_console_char_display_width('✅'), 2);
    assert_eq!(v3_console_char_display_width('❌'), 2);

    let started = format_v3_console_timed_content("▶ [/v1/responses]", "req=a");
    let completed = format_v3_console_timed_content("✅ [/v1/responses]", "req=b");
    let failed = format_v3_console_timed_content("❌ [provider-error]", "req=e");
    let usage = format_v3_console_timed_content("[usage]", "req=d");

    let data_columns = [&started, &completed, &failed, &usage].map(|line| {
        let boundary = line.find(" req=").expect("timed content must contain req");
        v3_console_display_width(&line[..boundary])
    });
    assert!(
        data_columns.windows(2).all(|pair| pair[0] == pair[1]),
        "timed content data columns must align by terminal display width: {data_columns:?}"
    );
}

#[test]
fn console_human_prefix_uses_fixed_terminal_columns() {
    let short = format_v3_console_human_prefix(
        "5520",
        "/v1/responses",
        Some("/tmp/OpenMinis"),
        "gpt-5.6-sol",
        "longcontext",
    );
    let cjk = format_v3_console_human_prefix(
        "10000",
        "/v1/messages",
        Some("/tmp/中文项目"),
        "claude-fable-5",
        "default",
    );
    let oversized_ascii = format_v3_console_human_prefix(
        "12345678901234567890",
        "/v1/chat/completions",
        Some("/tmp/project-name-that-exceeds-twenty-columns"),
        "provider-and-model-name-that-exceeds-thirty-six-columns",
        "route-name-that-also-exceeds-thirty-six-columns",
    );
    let oversized_cjk = format_v3_console_human_prefix(
        "端口端口端口端口端口端口端口",
        "/v1/responses",
        Some("/tmp/超长中文项目名称超过二十列"),
        "超长模型名称超长模型名称超长模型名称",
        "超长路由名称超长路由名称超长路由名称",
    );

    for prefix in [&short, &cjk, &oversized_ascii, &oversized_cjk] {
        let scopes = prefix
            .strip_prefix('[')
            .expect("prefix starts with scope")
            .strip_suffix(']')
            .expect("prefix ends with scope")
            .split("][")
            .collect::<Vec<_>>();
        assert_eq!(scopes.len(), 3, "{prefix}");
        assert_eq!(
            v3_console_display_width(scopes[0]),
            V3_CONSOLE_PREFIX_PORT_PROTOCOL_COLUMN_WIDTH,
            "{prefix}"
        );
        assert_eq!(
            v3_console_display_width(scopes[1]),
            V3_CONSOLE_PREFIX_PROJECT_COLUMN_WIDTH,
            "{prefix}"
        );
        assert_eq!(
            v3_console_display_width(scopes[2]),
            V3_CONSOLE_PREFIX_ROUTE_MODEL_COLUMN_WIDTH,
            "{prefix}"
        );
    }
    assert!(oversized_ascii.contains("..."), "{oversized_ascii}");
    assert!(oversized_cjk.contains("..."), "{oversized_cjk}");
}

#[test]
fn observability_prefix_keeps_full_provider_and_key_without_truncation() {
    let observability = V3RuntimeObservability {
        provider_id: Some("opencode-go".to_string()),
        provider_key: Some("opencode-go:key2:deepseek-v4-flash".to_string()),
        wire_model: Some("deepseek-v4-flash".to_string()),
        ..Default::default()
    };

    let prefix = format_v3_console_human_prefix_for_observability(
        "10000",
        "responses",
        Some("/tmp/routecodex"),
        &observability,
        "default",
    );

    assert!(
        prefix.contains("default:opencode-go[key2].deepseek-v4-flash"),
        "provider and key must remain fully visible in the response prefix: {prefix}"
    );
    assert!(
        !prefix.contains("..."),
        "provider/key must not truncate: {prefix}"
    );
}

#[test]
fn console_route_projection_surfaces_missing_route_without_panicking() {
    let projection = resolve_v3_console_route_projection(&V3RuntimeObservability::default());
    assert_eq!(projection.label, "-");
    assert_eq!(projection.reason, "route:missing");
}

#[test]
#[should_panic(
    expected = "provider-request dry-run must terminate before V3 console observability emission"
)]
fn console_route_projection_rejects_retired_dry_run_observability() {
    let _ = resolve_v3_console_route_projection(&V3RuntimeObservability {
        pool_id: Some("dry_run".to_string()),
        ..Default::default()
    });
}

#[test]
fn console_human_prefix_is_bright_while_debug_stays_dim() {
    let prefix = format_v3_console_human_prefix(
        "5520",
        "/v1/responses",
        Some("/tmp/OpenMinis"),
        "gpt-5.6-sol",
        "longcontext",
    );
    let colored = colorize_v3_layered_console_line(
        V3ConsoleLayeredBlock::new(
            &prefix,
            "▶ [/v1/responses] 13:27:35 route=longcontext",
            "req=req-1 event=started providerSwitchReason=pool:longcontext",
            "session-1",
        ),
        ANSI_REQUEST_CYAN,
        ANSI_DEBUG_DIM,
    );

    assert!(colored.starts_with(ANSI_REQUEST_CYAN), "{colored:?}");
    assert!(
        !colored.starts_with(ANSI_DEBUG_DIM),
        "human prefix must not use debug gray: {colored:?}"
    );
    assert!(
        !colored[..colored.find(ANSI_RESET).expect("human color reset")].contains(ANSI_DEBUG_DIM),
        "human line must not contain debug gray: {colored:?}"
    );
    assert!(
        colored.contains(&format!("{ANSI_RESET}{ANSI_DEBUG_DIM}")),
        "diagnostic layer must stay dim: {colored:?}"
    );
}

#[test]
fn console_layered_block_is_compact_by_default() {
    let block =
        V3ConsoleLayeredBlock::new("", "headline", "req=req-1 event=completed", "session-1");
    let colored = strip_test_ansi(&colorize_v3_layered_console_line(
        block,
        ANSI_REQUEST_CYAN,
        ANSI_DEBUG_DIM,
    ));
    let plain = format_v3_console_layered_block_plain(block);

    assert!(!colored.contains("\n\n"), "{colored:?}");
    assert!(!plain.contains("\n\n"), "{plain:?}");
    assert!(colored.contains("headline"), "{colored:?}");
    assert!(colored.contains("event=completed"), "{colored:?}");
    assert!(plain.contains("headline"), "{plain:?}");
    assert!(plain.contains("event=completed"), "{plain:?}");
}

#[test]
fn console_plain_layer_keeps_diagnostic_on_the_same_line() {
    let prefix = format_v3_console_human_prefix(
        "5520",
        "/v1/responses",
        Some("/tmp/OpenMinis"),
        "gpt-5.6-sol",
        "longcontext",
    );
    let plain = format_v3_console_layered_block_plain(V3ConsoleLayeredBlock::new(
        &prefix,
        "▶ [/v1/responses] 13:27:35 route=longcontext",
        "req=req-1 event=started providerSwitchReason=pool:longcontext",
        "session-1",
    ));

    let lines = plain.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "{plain:?}");
    assert!(lines[0].contains("▶ [/v1/responses]"), "{plain:?}");
    let expected_scope = align_v3_console_display_width(
        "[sessionID:session-1]",
        V3_CONSOLE_DEBUG_SCOPE_COLUMN_WIDTH,
    );
    assert_eq!(
        lines[0],
        format!(
            "{prefix} ▶ [/v1/responses] 13:27:35 route=longcontext  {expected_scope} req=req-1 event=started providerSwitchReason=pool:longcontext"
        )
    );
}

#[test]
fn console_machine_fields_align_within_session_width_budget() {
    let short = format_v3_console_layered_block_plain(V3ConsoleLayeredBlock::new(
        "",
        "headline",
        "req=short event=started",
        "s1",
    ));
    let long = format_v3_console_layered_block_plain(V3ConsoleLayeredBlock::new(
        "",
        "headline",
        "req=long event=started",
        "7a41-a44c-948f9ec6cf66",
    ));
    let wide_session = "session-0123456789-abcdefghijklmnopqrstuvwxyz";
    let wide_plain = format_v3_console_layered_block_plain(V3ConsoleLayeredBlock::new(
        "",
        "headline",
        "req=wide event=started",
        wide_session,
    ));
    let wide_color = strip_test_ansi(&colorize_v3_layered_console_line(
        V3ConsoleLayeredBlock::new("", "headline", "req=wide-color event=started", wide_session),
        ANSI_REQUEST_CYAN,
        ANSI_DEBUG_DIM,
    ));

    let columns = [&short, &long, &wide_plain, &wide_color].map(|block| {
        let debug = block.lines().next().expect("diagnostic line");
        let req = debug.find("req=").expect("machine field");
        v3_console_display_width(&debug[..req])
    });
    assert_eq!(columns[0], columns[1], "{short:?}\n{long:?}");
    assert_eq!(columns[0], columns[2], "{short:?}\n{wide_plain:?}");
    assert_eq!(columns[0], columns[3], "{short:?}\n{wide_color:?}");
}

#[test]
fn console_fallback_session_id_uses_full_request_id_without_truncation() {
    let request_id =
        "openai-responses-router-goaichat_ai_responses.deepseek-v4.1-flash-20261005T064615076-767995-11881";
    let color_key =
        resolve_v3_log_session_color_key(&HeaderMap::new(), &serde_json::json!({}), request_id);
    let expected_session = format!("rcc-session:request:{request_id}");
    assert_eq!(color_key.as_deref(), Some(expected_session.as_str()));

    let plain = format_v3_console_layered_block_plain(V3ConsoleLayeredBlock::new(
        "",
        "headline",
        "req=x event=started",
        &color_key.unwrap(),
    ));

    let expected_scope = format!("[sessionID:rcc-session:request:{request_id}]");
    assert!(plain.contains(&expected_scope), "{plain:?}");
    assert!(!plain.contains("..."), "must not truncate: {plain:?}");
    assert!(
        !plain.contains("sessionIDFull="),
        "must not append sessionIDFull: {plain:?}"
    );
    // Over-budget scopes shift the debug fields right instead of truncating;
    // `req=` must still be present in the diagnostic content.
    assert!(
        plain.contains("req="),
        "req= must survive over-budget scope: {plain:?}"
    );
}

#[test]
fn startup_console_uses_the_same_layered_builder() {
    let block = strip_test_ansi(&format_v3_startup_console_block(&[]));

    let lines = block.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 1, "{block:?}");
    assert!(lines[0].contains("[server:startup"), "{block}");
    assert!(lines[0].contains("✅ [RouteCodexV3]"), "{block}");
    assert!(lines[0].contains("event=started"), "{block}");
    assert!(lines[0].contains("version="), "{block}");
    assert!(lines[0].contains("binary="), "{block}");
}

#[test]
fn console_layering_keeps_request_debug_fields_off_human_headline() {
    let request_identity = V3AllocatedRequestIdentity {
        request_id: "openai-responses-router-gpt-5.5-sample-669944-7581".to_string(),
        pipeline_id: "pipeline-console-layering".to_string(),
        total_count: 669_944,
        daily_count: 7_581,
    };
    let headline = render_v3_request_console_block(&V3ConsoleRequestHeadline {
        endpoint: "/v1/responses",
        route: "longcontext",
        target: "cc-sol[key1].gpt-5.6-sol",
        reason: "pool:longcontext",
        request_identity: &request_identity,
    });
    let debug = format_v3_console_timed_content(
        "▶ [/v1/responses]",
        "req=req-1 event=started stream=true acceptsSse=true rawInputItems=31 preparedInputItems=31 plannedEntryMode=none",
    );

    for machine_only in [
        "req=",
        "event=",
        "stream=",
        "acceptsSse=",
        "rawInputItems=",
        "preparedInputItems=",
        "plannedEntryMode=",
    ] {
        assert!(!headline.contains(machine_only), "{headline}");
        assert!(debug.contains(machine_only), "{debug}");
    }
    assert!(headline.contains("route=longcontext"), "{headline}");
    assert!(
        headline.contains("target=cc-sol[key1].gpt-5.6-sol"),
        "{headline}"
    );
    assert!(headline.contains("[#669944/7581]"), "{headline}");
}

#[test]
fn console_request_count_keeps_following_human_fields_aligned() {
    let short = V3AllocatedRequestIdentity {
        request_id: "short".to_string(),
        pipeline_id: "pipeline-short".to_string(),
        total_count: 1,
        daily_count: 1,
    };
    let current = V3AllocatedRequestIdentity {
        request_id: "current".to_string(),
        pipeline_id: "pipeline-current".to_string(),
        total_count: 669_944,
        daily_count: 7_581,
    };
    let oversized = V3AllocatedRequestIdentity {
        request_id: "oversized".to_string(),
        pipeline_id: "pipeline-oversized".to_string(),
        total_count: 12_345_678_901_234,
        daily_count: 123_456,
    };

    let short_cell = format_v3_console_request_count(&short);
    let current_cell = format_v3_console_request_count(&current);
    let oversized_cell = format_v3_console_request_count(&oversized);

    assert_eq!(
        v3_console_display_width(&short_cell),
        V3_CONSOLE_REQUEST_COUNT_COLUMN_WIDTH
    );
    assert_eq!(
        v3_console_display_width(&current_cell),
        V3_CONSOLE_REQUEST_COUNT_COLUMN_WIDTH
    );
    assert!(
        v3_console_display_width(&oversized_cell) > V3_CONSOLE_REQUEST_COUNT_COLUMN_WIDTH,
        "oversized counts must remain complete instead of being truncated: {oversized_cell:?}"
    );
    assert!(short_cell.contains("[#1/1]"), "{short_cell:?}");
    assert!(current_cell.contains("[#669944/7581]"), "{current_cell:?}");
    assert!(
        oversized_cell.contains("[#12345678901234/123456]"),
        "{oversized_cell:?}"
    );
}

#[test]
fn console_layering_promotes_response_facts_before_debug_details() {
    let request_identity = V3AllocatedRequestIdentity {
        request_id: "openai-responses-router-gpt-5.5-sample-669944-7581".to_string(),
        pipeline_id: "pipeline-response-layering".to_string(),
        total_count: 669_944,
        daily_count: 7_581,
    };
    let headline = render_v3_response_console_block(&V3ConsoleResponseHeadline {
        endpoint: "/v1/responses",
        status: 200,
        response_status: "completed",
        finish_reason: "stop",
        elapsed_ms: 1234.5,
        reason: "pool:longcontext",
        usage: Some("usage_in=100 usage_out=20 usage_cache=0 usage_total=120"),
        internal_timing: "5.0ms",
        external_timing: "20.0ms",
        transport: "sse",
        request_identity: &request_identity,
    });
    let debug = format_v3_console_timed_content(
        "✅ [/v1/responses]",
        "req=req-1 event=completed nodes=16 providerStatus=200",
    );

    for human_fact in [
        "[#669944/7581]",
        "status=200",
        "responseStatus=completed",
        "finish_reason=stop",
        "elapsedMs=1234.5",
        "time_i=5.0ms",
        "time_e=20.0ms",
        "transport=sse",
    ] {
        assert!(headline.contains(human_fact), "{headline}");
    }
    for machine_only in ["req=", "event=", "nodes="] {
        assert!(!headline.contains(machine_only), "{headline}");
        assert!(debug.contains(machine_only), "{debug}");
    }

    let headline_without_usage = render_v3_response_console_block(&V3ConsoleResponseHeadline {
        endpoint: "/v1/responses",
        status: 200,
        response_status: "completed",
        finish_reason: "stop",
        elapsed_ms: 1234.5,
        reason: "pool:longcontext",
        usage: None,
        internal_timing: "5.0ms",
        external_timing: "20.0ms",
        transport: "sse",
        request_identity: &request_identity,
    });
    assert!(!headline_without_usage.contains("usage="));
    assert!(!headline_without_usage.contains("unreported"));
}

#[test]
fn console_timestamp_uses_local_timezone() {
    let _guard = TEST_TZ_LOCK.lock().unwrap();
    let _tz = TestTzGuard::set("Asia/Shanghai");
    let clock = v3_request_id_clock_now().unwrap();
    let local_hhmmss = clock.local_timestamp.get(9..15).unwrap();
    let expected = format!(
        "{}:{}:{}",
        &local_hhmmss[0..2],
        &local_hhmmss[2..4],
        &local_hhmmss[4..6]
    );
    assert_eq!(console_timestamp_hhmmss(), expected);
}

#[tokio::test]
async fn malformed_json_error_includes_body_length_without_raw_payload() {
    let request = Request::builder()
        .method("POST")
        .uri("/v1/responses")
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_LENGTH, "27")
        .body(Body::from(r#"{"model":"gpt-5.5","input":"#))
        .unwrap();

    let projection = read_json_payload(request)
        .await
        .expect_err("truncated JSON must fail at the HTTP boundary");
    let projected = projection.expect("normal malformed JSON must produce Error06");

    assert_eq!(projected.status, 400);
    assert_eq!(projected.body["error"]["code"], "malformed_json");
    let message = projected.body["error"]["message"].as_str().unwrap();
    assert!(message.contains("malformed JSON request body"));
    assert!(message.contains("EOF"));
    assert!(message.contains("body_bytes=27"));
    assert!(message.contains("content_length=27"));
    assert!(
        !message.contains("gpt-5.5") && !message.contains("input"),
        "malformed JSON diagnostics must not echo raw client payload: {message}"
    );
}

#[test]
fn provider_failure_scope_uses_existing_session_header() {
    let log_file = test_v3_console_log_file("provider-failure-session-header");
    let state = test_v3_listener_state(&log_file, 5555);
    let mut headers = HeaderMap::new();
    headers.insert(
        "session-id",
        HeaderValue::from_static("existing-session-id"),
    );
    let scope = build_v3_provider_failure_session_scope_for_request(&state.server, &headers)
        .expect("valid control header")
        .expect("existing session header must construct the control scope");

    assert_eq!(scope.session_id(), "existing-session-id");
    let _ = fs::remove_file(log_file);
}

#[test]
fn provider_failure_scope_reads_canonical_session_from_codex_turn_metadata() {
    let log_file = test_v3_console_log_file("provider-failure-codex-turn-metadata");
    let state = test_v3_listener_state(&log_file, 5555);
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-codex-turn-metadata",
        HeaderValue::from_static(r#"{"session_id":"dsh-session-id","thread_id":"dsh-session-id"}"#),
    );
    let scope = get_failure_session_scope(&state.server, &headers, "request-123")
        .expect("canonical session in codex turn metadata must construct the control scope");

    assert_eq!(scope.session_id(), "dsh-session-id");
    let _ = fs::remove_file(log_file);
}

#[test]
fn provider_failure_scope_allocates_distinct_request_local_identities() {
    let log_file = test_v3_console_log_file("provider-failure-session-header-missing");
    let state = test_v3_listener_state(&log_file, 5555);
    let scope = get_failure_session_scope(&state.server, &HeaderMap::new(), "request-123")
        .expect("body metadata must not prevent request-local scope allocation");

    assert_eq!(scope.session_id(), "request-local-request-123");
    let other = get_failure_session_scope(&state.server, &HeaderMap::new(), "request-456")
        .expect("another request-local scope");
    assert_ne!(scope.session_id(), other.session_id());
    let _ = fs::remove_file(log_file);
}

#[test]
fn provider_failure_scope_rejects_malformed_control_header() {
    let log_file = test_v3_console_log_file("provider-failure-invalid-control-header");
    let state = test_v3_listener_state(&log_file, 5555);
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-codex-turn-metadata",
        HeaderValue::from_static("not-json"),
    );
    assert!(get_failure_session_scope(&state.server, &headers, "request-123").is_err());
    let _ = fs::remove_file(log_file);
}

#[test]
fn provider_failure_scope_never_rejects_missing_session_identity() {
    let log_file = test_v3_console_log_file("provider-failure-session-missing-local");
    let state = test_v3_listener_state(&log_file, 5555);
    let scope = get_failure_session_scope(&state.server, &HeaderMap::new(), "request-123")
        .expect("ordinary requests must remain admissible without a session header");

    assert_eq!(scope.session_id(), "request-local-request-123");
    let _ = fs::remove_file(log_file);
}

#[test]
fn console_color_identity_reads_reasonix_root_session_id() {
    let payload = serde_json::json!({
        "sessionID": "reasonix-session-42",
        "model": "deepseek-v4-flash",
        "input": "hello"
    });
    let color_key =
        resolve_v3_log_session_color_key(&HeaderMap::new(), &payload, "request-should-not-be-used");

    assert_eq!(color_key.as_deref(), Some("reasonix-session-42"));
}

#[test]
fn console_identity_matches_request_fallback() {
    let identity = resolve_v3_console_log_identity_from_parts(
        &HeaderMap::new(),
        &serde_json::json!({}),
        "anthropic-messages-request-42",
    );

    assert_eq!(
        identity.session_id,
        "rcc-session:request:anthropic-messages-request-42"
    );
}

#[test]
fn console_color_identity_uses_injected_project_when_session_is_absent() {
    let payload = serde_json::json!({
        "model": "deepseek-v4-flash",
        "messages": [{
            "role": "system",
            "content": "Current workspace: \"/Users/fanzhang/github/routecodex\""
        }]
    });
    let color_key =
        resolve_v3_log_session_color_key(&HeaderMap::new(), &payload, "request-should-not-be-used");

    assert!(color_key
        .as_deref()
        .is_some_and(|key| key.contains("routecodex")));
    assert!(!color_key
        .as_deref()
        .is_some_and(|key| key.contains("request:")));
}

#[test]
fn responses_control_scope_reads_codex_turn_metadata_header() {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-codex-turn-metadata",
        HeaderValue::from_static(
            r#"{"session_id":"codex-session","thread_id":"codex-thread","turn_id":"turn-1"}"#,
        ),
    );

    let (session_id, conversation_id) =
        responses_control_scope_headers(&headers, None).expect("codex turn metadata header");

    assert_eq!(session_id.as_deref(), Some("codex-session"));
    assert_eq!(conversation_id.as_deref(), Some("codex-thread"));
}

#[test]
fn responses_control_scope_prefers_explicit_headers_over_codex_turn_metadata() {
    let mut headers = HeaderMap::new();
    headers.insert("session-id", HeaderValue::from_static("explicit-session"));
    headers.insert("thread-id", HeaderValue::from_static("explicit-thread"));
    headers.insert(
        "x-codex-turn-metadata",
        HeaderValue::from_static(
            r#"{"session_id":"codex-session","thread_id":"codex-thread","turn_id":"turn-1"}"#,
        ),
    );

    let (session_id, conversation_id) =
        responses_control_scope_headers(&headers, None).expect("explicit control headers");

    assert_eq!(session_id.as_deref(), Some("explicit-session"));
    assert_eq!(conversation_id.as_deref(), Some("explicit-thread"));
}

#[test]
fn resolve_client_affinity_session_id_covers_four_primary_entry_points() {
    // 1. Codex / DSH / HumanAgent: session_id + distinct conversation_id -> composite key.
    let mut headers = HeaderMap::new();
    headers.insert("session-id", HeaderValue::from_static("sess-1"));
    headers.insert("conversation-id", HeaderValue::from_static("conv-2"));
    assert_eq!(
        resolve_client_affinity_session_id(&headers, None)
            .unwrap()
            .as_deref(),
        Some("sess-1::conv-2")
    );

    // 2. Codex / DSH body prompt_cache_key when headers are absent.
    let responses_body = json!({
        "model": "gpt-6.1-sol",
        "prompt_cache_key": "pck-codex-99",
        "input": "hello"
    });
    assert_eq!(
        resolve_client_affinity_session_id(&HeaderMap::new(), Some(&responses_body))
            .unwrap()
            .as_deref(),
        Some("pck-codex-99")
    );

    // 3. Claude Code /v1/messages metadata.user_id with _session_<uuid>.
    let claude_body = json!({
        "model": "claude-sonnet",
        "metadata": {
            "user_id": "user_deadbeef_account_1111_session_cc-sess-42"
        },
        "messages": [{"role": "user", "content": "hi"}]
    });
    assert_eq!(
        resolve_client_affinity_session_id(&HeaderMap::new(), Some(&claude_body))
            .unwrap()
            .as_deref(),
        Some("cc-sess-42")
    );

    // 4. HumanAgent body conversation_id when headers are absent.
    let humanagent_body = json!({
        "model": "gpt-6.1-sol",
        "client_metadata": {
            "conversation_id": "ha-conv-77"
        },
        "input": "hello"
    });
    assert_eq!(
        resolve_client_affinity_session_id(&HeaderMap::new(), Some(&humanagent_body))
            .unwrap()
            .as_deref(),
        Some("ha-conv-77")
    );

    // 5. Anonymous request with no identity stays None (request-local).
    let anon_body = json!({"model": "gpt-6.1-sol", "input": "hello"});
    assert_eq!(
        resolve_client_affinity_session_id(&HeaderMap::new(), Some(&anon_body)).unwrap(),
        None
    );
}

#[test]
fn responses_paired_function_outputs_allow_fresh_protocol_plan() {
    let payload = json!({
        "input": [
            {"type": "function_call", "call_id": "call-1", "name": "tool", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call-1", "output": "ok"}
        ]
    });
    let facts = V3ResponsesEntryFacts::project(&payload);

    assert!(facts.has_function_call_output);
    assert!(!facts.has_unpaired_function_call_output);
    assert!(responses_entry_facts_allow_fresh_protocol_plan(&facts));
}

#[test]
fn v3_console_v2_provider_target_uses_auth_alias_and_wire_model() {
    let observability = V3RuntimeObservability {
        provider_id: Some("test".to_string()),
        auth_alias: Some("key".to_string()),
        model_id: Some("test".to_string()),
        wire_model: Some("wire-test".to_string()),
        ..Default::default()
    };
    assert_eq!(
        format_v3_console_provider_target(&observability),
        "test[key].wire-test"
    );
}

#[test]
fn provider_failure_console_content_exposes_red_error_and_switch() {
    let event = V3RuntimeProviderFailureObservation {
        provider_key: "limited:key1:gpt-5.5".to_string(),
        provider_id: "limited".to_string(),
        auth_alias: Some("key1".to_string()),
        model_id: "gpt-5.5".to_string(),
        status: 502,
        error_type: Some("provider_error".to_string()),
        external_error_kind: Some("transport".to_string()),
        external_error_code: Some("TRANSPORT_ERROR".to_string()),
        external_error_status: None,
        internal_code: None,
        upstream_request_id: None,
        message: "provider response event codec failed".to_string(),
        failure_count: 3,
        health_state: "cooldown".to_string(),
        cooldown_until_ms: Some(903_000),
        action: "switch_provider".to_string(),
        next_provider_key: Some("minimax:key1:MiniMax-M3".to_string()),
        wait_ms: None,
        diagnostic_source: None,
        failed_attempt_evidence: None,
    };
    let error_content = format_v3_provider_failure_console_content("req-provider-switch", &event);
    assert!(error_content.contains("❌ [provider-error]"));
    assert!(error_content.contains("target=limited[key1].gpt-5.5"));
    assert!(error_content.contains("next=minimax[key1].MiniMax-M3"));
    assert!(!error_content.contains("[switch to:"));
    assert!(!error_content.contains("[switch from:"));
    assert!(error_content.contains("result=switch_provider"));
    assert!(
        error_content.find("target=limited[key1].gpt-5.5").unwrap()
            < error_content.find("causeStatus=502").unwrap()
    );
    assert!(error_content.contains("failures=3"));
    assert!(error_content.contains("health=cooldown"));
    assert!(error_content.contains("external=transport"));
    assert!(error_content.contains("externalCode=TRANSPORT_ERROR"));
    assert!(error_content.contains("model=gpt-5.5"));
    let colored = colorize_v3_layered_console_line(
        V3ConsoleLayeredBlock::new("", &error_content, &error_content, ""),
        ANSI_ERROR_RED,
        ANSI_DEBUG_DIM,
    );
    assert!(
        colored.starts_with(ANSI_ERROR_RED),
        "provider error console line must be red: {colored:?}"
    );

    let inline_colored = colorize_v3_provider_failure_console_content(&error_content, &event);
    assert!(inline_colored.contains(&format!(
        "{ANSI_ERROR_TEXT_WHITE}target=limited[key1].gpt-5.5{ANSI_ERROR_RED}"
    )));
    assert!(inline_colored.contains(&format!(
        "{ANSI_RESET}next=minimax[key1].MiniMax-M3{ANSI_ERROR_RED}"
    )));
    assert!(inline_colored.contains(&format!(
        "{ANSI_ERROR_TEXT_WHITE}causeStatus=502{ANSI_ERROR_RED}"
    )));
    assert!(inline_colored.contains(&format!(
        "{ANSI_ERROR_TEXT_WHITE}externalCode=TRANSPORT_ERROR{ANSI_ERROR_RED}"
    )));
    assert!(
        colored.contains(&format!("{ANSI_RESET}{ANSI_DEBUG_DIM}")),
        "provider error diagnostic layer must be dim gray: {colored:?}"
    );

    let terminal_event = V3RuntimeProviderFailureObservation {
        action: "terminal_default_floor_exhausted".to_string(),
        next_provider_key: None,
        ..event
    };
    let terminal_content =
        format_v3_provider_failure_console_content("req-provider-terminal", &terminal_event);
    assert!(terminal_content.contains("target=limited[key1].gpt-5.5"));
    assert!(terminal_content.contains("result=terminal_default_floor_exhausted"));
    assert!(terminal_content.contains("next=-"));
    assert!(!terminal_content.contains("[switch to:"));
    assert!(!terminal_content.contains("[switch from:"));
}

#[test]
fn direct_frame_console_emits_provider_switch_complete_and_usage() {
    let log_file = test_v3_console_log_file("direct-console-json");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-json",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let provider_failure = test_provider_failure_observation();
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "status": "completed",
            "finish_reason": "stop",
            "usage": {
                "input_tokens": 10,
                "output_tokens": 2,
                "total_tokens": 12,
                "cached_tokens": 5
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(test_direct_observability(vec![provider_failure])),
        stream_observation: None,
    };

    assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(
        log.contains("[virtual-router-hit]")
            && log.contains("[direct:second[key].gpt-5.5]")
            && !log.contains("[gpt-5.5")
            && !log.contains("[pending")
            && log.contains("❌ [provider-error]")
            && !log.contains("[provider-switch]")
            && log.contains("event=route_selected")
            && log.contains("event=completed")
            && log.contains("[usage]")
            && log.contains("req=req-direct-console-json"),
        "direct JSON console must emit full provider/key/model route and terminal lines from pipeline observability, not request model or pre-route pending scope: {log}"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn realtime_provider_failure_sink_prints_before_final_and_final_dedupes() {
    let log_file = test_v3_console_log_file("provider-failure-realtime-dedupe");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5555);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-provider-realtime",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let provider_failure = test_provider_failure_observation();
    let observability = test_direct_observability(vec![provider_failure.clone()]);
    let route_sink = build_v3_route_selection_event_sink(&context);
    let sink = build_v3_provider_failure_event_sink(&context);

    route_sink(&observability);
    sink(&observability, &provider_failure);
    let after_realtime = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(
        after_realtime.contains("❌ [provider-error]"),
        "{after_realtime}"
    );
    let provider_error_line = after_realtime
        .lines()
        .find(|line| {
            line.contains("❌ [provider-error]") && line.contains("target=first[key].gpt-5.5")
        })
        .unwrap_or_else(|| {
            panic!("missing provider-error line for failed provider: {after_realtime}")
        });
    assert!(
        provider_error_line.contains("[direct:first[key].gpt-5.5]"),
        "provider failure prefix must name the full failed provider/key/model, not the selected next provider: {provider_error_line}"
    );
    assert!(
        !provider_error_line.contains("[direct:second[key].gpt-5.5]"),
        "provider failure line must not be displayed under the next provider target: {provider_error_line}"
    );
    assert!(
        provider_error_line.contains("next=second[key].gpt-5.5")
            && !provider_error_line.contains("[switch "),
        "provider failure line must preserve the selected next target without switch labels: {provider_error_line}"
    );
    assert_eq!(
        after_realtime.matches("target=first[key].gpt-5.5").count(),
        1,
        "one provider switch must emit one failed-provider line: {after_realtime}"
    );
    assert!(
        !after_realtime.contains("[provider-switch]"),
        "{after_realtime}"
    );
    assert!(
        !after_realtime.contains("event=completed"),
        "{after_realtime}"
    );

    let realtime_route_hits = after_realtime.matches("[virtual-router-hit]").count();
    let realtime_provider_errors = after_realtime.matches("❌ [provider-error]").count();
    emit_v3_provider_observability_console_lines(&context, &observability);
    let after_final = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert_eq!(
        after_final.matches("[virtual-router-hit]").count(),
        realtime_route_hits,
        "final observability must not reprint realtime route-selected blocks: {after_final}"
    );
    assert_eq!(
        after_final.matches("❌ [provider-error]").count(),
        realtime_provider_errors,
        "final observability must not reprint realtime provider-error blocks: {after_final}"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn provider_attempt_failure_does_not_close_webui_request_before_terminal_error() {
    let log_file = test_v3_console_log_file("provider-failure-nonterminal-lifecycle");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7777);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-provider-nonterminal",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let sink = build_v3_provider_failure_event_sink(&context);
    let first = test_provider_failure_observation();
    let first_observability = test_direct_observability(vec![first.clone()]);
    sink(&first_observability, &first);

    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove("7777:req-provider-nonterminal")
        .expect("provider attempt row");
    assert_eq!(
        row.result, None,
        "provider attempt must remain non-terminal"
    );
    assert_eq!(row.failed_attempts, 1);
    assert!(
        row.meta.error_category.is_some(),
        "attempt keeps error code"
    );

    let mut second = first.clone();
    second.provider_key = "second:key:gpt-5.5".to_string();
    second.next_provider_key = None;
    second.action = "provider_exhausted".to_string();
    sink(&test_direct_observability(vec![second.clone()]), &second);
    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove("7777:req-provider-nonterminal")
        .expect("provider retry row");
    assert_eq!(row.result, None, "all attempts precede terminal Error06");
    assert_eq!(row.failed_attempts, 2);
    assert!(
        !std::fs::read_to_string(&log_file)
            .unwrap()
            .contains("already terminal; refusing request.provider_attempt_failed"),
        "provider attempts must not be projected after a premature terminal row"
    );

    let body = json!({"error":{"code":"provider_pool_exhausted","message":"exhausted"}});
    record_v3_webui_error_for_context(&context, 502, Some(&body), V3ObsErrorProjection::default())
        .unwrap();
    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove("7777:req-provider-nonterminal")
        .expect("terminal error row");
    assert_eq!(row.result.as_deref(), Some("error"));
    assert_eq!(row.failed_attempts, 2);
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_pool_exhausted")
    );
    let _ = std::fs::remove_file(&log_file);
}

/// Regression: the provider attempt row's `provider_status` carries only the
/// upstream provider's real HTTP status. A transport failure (no HTTP response)
/// keeps `None` and falls back to its transport error identity, while a genuine
/// upstream HTTP failure keeps its own status.
#[test]
fn provider_attempt_row_keeps_no_upstream_status_for_transport_failure() {
    let log_file = test_v3_console_log_file("provider-transport-no-upstream-status");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7778);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-provider-transport-status",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let sink = build_v3_provider_failure_event_sink(&context);

    // Transport failure: the observed/projected status is the client-facing 502,
    // but no HTTP response was ever received, so `external_error_status` is None
    // and the lane's own observability carries no upstream status either.
    let mut transport = test_provider_failure_observation();
    transport.status = 502;
    transport.error_type = Some("provider_transport_error".to_string());
    transport.external_error_status = None;
    let mut transport_observability = test_direct_observability(vec![transport.clone()]);
    transport_observability.provider_status = transport.external_error_status;
    sink(&transport_observability, &transport);
    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove("7778:req-provider-transport-status")
        .expect("provider attempt row");
    assert_eq!(
        row.meta.provider_status, None,
        "a transport failure must not record the projected 502 as the upstream status"
    );
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_transport_error"),
        "the record falls back to its original transport error identity"
    );

    // Real upstream HTTP failure: the attempt row keeps the real status.
    let mut http = test_provider_failure_observation();
    http.status = 502;
    http.error_type = Some("provider_http_502".to_string());
    http.external_error_status = Some(502);
    let mut http_observability = test_direct_observability(vec![http.clone()]);
    http_observability.provider_status = http.external_error_status;
    sink(&http_observability, &http);
    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove("7778:req-provider-transport-status")
        .expect("provider attempt row");
    assert_eq!(row.meta.provider_status, Some(502));
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_http_502")
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn provider_attempt_category_uses_real_http_status_before_body_error_type() {
    let log_file = test_v3_console_log_file("provider-http-status-before-body-type");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7778);
    let headers = test_direct_console_headers();

    for (status, body_error_type) in [(429, "rate_limit_exceeded"), (503, "all_failed")] {
        let request_id = format!("req-provider-http-{status}");
        let context = test_v3_console_emission_context(
            &state,
            "responses",
            "/v1/responses",
            &request_id,
            &headers,
            &json!({"model":"gpt-5.5"}),
        );
        let sink = build_v3_provider_failure_event_sink(&context);
        let mut event = test_provider_failure_observation();
        event.status = 502;
        event.error_type = Some(body_error_type.to_string());
        event.external_error_code = Some(format!("HTTP_{status}"));
        event.external_error_status = Some(status);
        event.message = format!("controlled {status}");
        let mut observability = test_direct_observability(vec![event.clone()]);
        observability.provider_status = event.external_error_status;
        observability.response_status = Some("failed".to_string());
        sink(&observability, &event);

        let row = state
            .webui_observability
            .rows()
            .unwrap()
            .remove(&format!("7778:{request_id}"))
            .expect("provider attempt row");
        let expected_category = format!("provider_http_{status}");
        let expected_detail = format!("controlled {status}");
        assert_eq!(
            row.meta.error_category.as_deref(),
            Some(expected_category.as_str()),
            "the real provider HTTP status owns the ledger category"
        );
        assert_eq!(row.meta.provider_status, Some(status));
        assert_eq!(
            row.meta.error_detail.as_deref(),
            Some(expected_detail.as_str()),
            "the provider body message remains diagnostic detail"
        );
        assert_eq!(
            row.meta
                .observed_error
                .as_ref()
                .and_then(|observed| observed.external_error_status),
            Some(status)
        );
    }
    let request_id = "req-provider-http-200-body-failure";
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        request_id,
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let sink = build_v3_provider_failure_event_sink(&context);
    let mut event = test_provider_failure_observation();
    event.status = 502;
    event.error_type = Some("provider_response_body_error".to_string());
    event.external_error_code = Some("provider_response_body_error".to_string());
    event.external_error_status = Some(200);
    event.message = "controlled HTTP 200 body decode failure".to_string();
    let mut observability = test_direct_observability(vec![event.clone()]);
    observability.provider_status = event.external_error_status;
    observability.response_status = Some("failed".to_string());
    sink(&observability, &event);

    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove(&format!("7778:{request_id}"))
        .expect("HTTP 200 body failure attempt row");
    assert_eq!(row.meta.provider_status, Some(200));
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_response_body_error")
    );
    assert_eq!(
        row.meta.error_detail.as_deref(),
        Some("controlled HTTP 200 body decode failure")
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn openai_chat_relay_does_not_accept_sse_before_terminal_provider_outcome() {
    let source = include_str!("../executors.rs");
    assert!(
        !source.contains("v3_openai_chat_relay_sse_accept_response("),
        "OpenAI Chat Relay must not commit an SSE response before provider outcome"
    );
    assert!(
        !source.contains("append_v3_openai_chat_relay_sse_done(&data_frame)"),
        "Error06 must not be hand-wrapped as a Chat completion data frame"
    );
}

#[test]
fn openai_chat_relay_records_started_before_runtime_can_project_terminal_error() {
    let source = include_str!("../handlers/non_responses.rs");
    let branch_start = source
        .find("if entry_protocol == \"openai_chat\" && execution_mode == V3EntryProtocolExecutionMode::Relay")
        .expect("OpenAI Chat Relay branch");
    let branch = &source[branch_start..];
    let context = branch
        .find("let console_context = build_v3_console_emission_context(")
        .expect("OpenAI Chat Relay observability context");
    let runtime = branch
        .find("execute_v3_openai_chat_relay_runtime_with_active_keys(")
        .expect("OpenAI Chat Relay runtime");
    assert!(
        context < runtime,
        "request.started must be recorded before relay runtime can project Error06"
    );
}

#[test]
fn openai_chat_relay_internal_error_returns_typed_no_response() {
    let output = routecodex_v3_runtime::V3OpenAiChatRelayRuntimeOutput {
        status: 598,
        client_body: routecodex_v3_runtime::V3OpenAiChatRelayClientBody::Json(json!({
            "error": {"code": "internal_request_error", "message": "internal request failed"}
        })),
        node_trace: vec!["V3Error06ClientProjected"],
        error_chain: Some(vec!["V3Error01SourceRaised", "V3Error06ClientProjected"]),
        error_class: Some("internal_failure"),
        error_detail: Some("internal request failed".to_string()),
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        provider_failure_attempts: Vec::new(),
        diagnostic_source: None,
        diagnostic_cause: None,
        terminal_disposition: None,
    };
    let response = openai_chat_relay_output_response(output, None, Duration::from_secs(1), false);
    assert!(
        !response
            .extensions()
            .get::<V3ModelClientNoResponse>()
            .unwrap()
            .streaming
    );
}

#[test]
fn cooldown_console_logs_enter_and_recovery_once_without_per_request_filter_lines() {
    let log_file = test_v3_console_log_file("provider-cooldown-transition");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5555);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-provider-transition",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let mut cooldown = test_provider_failure_observation();
    cooldown.health_state = "cooldown".to_string();
    cooldown.failure_count = 3;
    cooldown.cooldown_until_ms = Some(900_000);
    emit_v3_provider_observability_console_lines(
        &context,
        &test_direct_observability(vec![cooldown.clone()]),
    );
    let mut same_request = test_direct_observability(vec![cooldown.clone()]);
    same_request.provider_key = Some("first:key:gpt-5.5".to_string());
    emit_v3_provider_observability_console_lines(&context, &same_request);
    let same_request_log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert_eq!(
        same_request_log.matches("[provider-recovered]").count(),
        0,
        "an observation that is still cooldown must not claim recovery: {same_request_log}"
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.unavailable_candidates =
        vec!["first:key:gpt-5.5:availability(provider_failure_session:cooldown)".to_string()];
    emit_v3_provider_observability_console_lines(&context, &observability);
    let mut recovered = test_direct_observability(Vec::new());
    recovered.provider_id = Some("first".to_string());
    recovered.provider_key = Some("first:key:gpt-5.5".to_string());
    recovered.target_path = vec!["direct".to_string(), "first".to_string()];
    emit_v3_provider_observability_console_lines(&context, &recovered);

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(
        log.contains("health=cooldown") && log.contains("cooldownUntilMs=900000"),
        "cooldown entry must be logged by the failure transition: {log}"
    );
    assert_eq!(
        log.matches("[provider-recovered]").count(),
        1,
        "cooldown recovery must be logged once when the provider is selected again: {log}"
    );
    let recovery_line = log
        .lines()
        .find(|line| line.contains("[provider-recovered]"))
        .expect("cooldown recovery line must be present");
    assert!(
        recovery_line.contains("first[key].gpt-5.5 next probe at ")
            && recovery_line.contains("1970-01-01T00:15:00.000Z"),
        "cooldown recovery must expose only the formatted provider and probe time: {recovery_line}"
    );
    assert!(
        !recovery_line.contains("req=")
            && !recovery_line.contains("reason=cooldown_expired")
            && !recovery_line.contains("nextProbeAtMs="),
        "cooldown recovery must not expose diagnostic labels: {recovery_line}"
    );
    assert!(
        !log.contains("provider-filtered") && !log.contains("provider-unavailable"),
        "cooldown must not emit a per-request filtered/unavailable line: {log}"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn background_probe_cycle_failures_are_not_human_console_output() {
    let source = [
        include_str!("../lib.rs"),
        include_str!("../../../routecodex-v3-runtime/src/provider_probe_lifecycle.rs"),
    ]
    .concat();

    assert!(!source.contains("run_due_global_subscription_probes"));
    assert!(!source.contains("run_due_provider_key_health_probes"));
    assert!(!source.contains("provider persistent startup probe cycle failed"));
    assert!(!source.contains("provider persistent startup key probe cycle failed"));
    assert!(!source.contains("adaptive provider cooldown probe cycle failed"));
    assert!(!source.contains("provider persistent key probe cycle failed"));
}

#[test]
fn routed_observability_emits_exactly_one_request_block() {
    let log_file = test_v3_console_log_file("routed-console-one-request-block");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5520);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-responses",
        &headers,
        &json!({"model":"gpt-5.5","input":[{"role":"user","content":"hi"}]}),
    );
    emit_v3_observability_console_lines(
        &context,
        200,
        &["V3Resp15ClientPayload"],
        &test_direct_observability(Vec::new()),
        Instant::now(),
        false,
    );

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert_eq!(
        log.matches("[virtual-router-hit]").count(),
        1,
        "the route-hit marker belongs only to the diagnostic line: {log}"
    );
    assert!(
        log.contains("▶ [/v1/responses]") && log.contains("route=direct"),
        "the single human request headline must carry endpoint and routed truth: {log}"
    );
    assert_eq!(
        log.matches("▶ [/v1/responses]").count(),
        1,
        "the request must emit one physical request block: {log}"
    );
    assert!(!log.contains("[pending"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn nonstream_relay_terminal_projects_webui_success_and_failure() {
    let log_file = test_v3_console_log_file("nonstream-relay-webui-terminal");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "openai_chat",
        "/v1/chat/completions",
        "req-nonstream-success",
        &headers,
        &json!({"model":"gpt-5.5","messages":[{"role":"user","content":"hi"}]}),
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.response_status = Some("success".to_string());
    observability.finish_reason = Some("stop".to_string());

    emit_v3_observability_console_lines(
        &context,
        200,
        &["V3OpenAiChatRelayClientPayload"],
        &observability,
        Instant::now(),
        true,
    );

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get("4444:req-nonstream-success")
        .expect("terminal nonstream request row");
    assert_eq!(row.result.as_deref(), Some("success"));
    assert_eq!(row.event_type, "request.completed");
    assert!(row.finished_epoch_ms.is_some());

    let failure_context = test_v3_console_emission_context(
        &state,
        "openai_chat",
        "/v1/chat/completions",
        "req-nonstream-failure",
        &headers,
        &json!({"model":"gpt-5.5","messages":[{"role":"user","content":"hi"}]}),
    );
    let mut failure = test_direct_observability(Vec::new());
    failure.response_status = Some("failed".to_string());
    // This case exercises the relay-terminal projection, so the fixture carries
    // the lane stamp the shared relay observability builder writes. The
    // "typed truth not exposed" marker is owned by lanes that cannot carry the
    // typed Error06 projection (the relay lane); a direct lane records the real
    // chain from its frame instead.
    failure.execution_mode = "relay".to_string();
    emit_v3_observability_console_lines(
        &failure_context,
        502,
        &["V3ErrorErr06ClientProjected"],
        &failure,
        Instant::now(),
        true,
    );

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get("4444:req-nonstream-failure")
        .expect("terminal nonstream failure row");
    assert_eq!(row.result.as_deref(), Some("error"));
    assert_eq!(row.event_type, "request.failed");
}

/// The direct lane holds real typed truth: its non-SSE error frame carries the
/// Error chain the runtime projected, so the WebUI row must record that chain and
/// `error06_projection` — never the `error06_projection_not_exposed` absence
/// marker, whose empty chain would read as "there was no error chain". A direct
/// frame with no chain has nothing to expose and records the honest marker.
#[test]
fn direct_frame_records_real_typed_error_truth_instead_of_the_absence_marker() {
    let log_file = test_v3_console_log_file("direct-frame-typed-error-truth");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();

    let typed_context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-typed-error",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let typed_frame = V3Server16HttpFrame {
        status: 502,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {"code": "upstream_unavailable", "message": "provider unreachable"}
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS.to_vec(),
        error_body: Some(json!({
            "error": {"code": "upstream_unavailable", "message": "provider unreachable"}
        })),
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: Some(test_direct_observability(Vec::new())),
        stream_observation: None,
    };
    assert!(
        emit_v3_direct_frame_console_lines(&typed_context, &typed_frame, Instant::now()).is_none()
    );

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get("4444:req-direct-typed-error")
        .expect("the direct lane must record a terminal row");
    assert_eq!(row.result.as_deref(), Some("error"));
    let observed = row
        .meta
        .observed_error
        .as_ref()
        .expect("the direct lane must record the typed error it holds");
    assert_eq!(
        observed.source, "error06_projection",
        "the direct lane holds typed truth, so the absence marker must not be recorded"
    );
    assert_eq!(
        observed.chain.len(),
        6,
        "the real six-node Error chain must be recorded verbatim: {:?}",
        observed.chain
    );
    assert_eq!(observed.chain[0].node, "V3Error01SourceRaised");
    assert_eq!(observed.chain[5].node, "V3Error06ClientProjected");
    assert_eq!(observed.chain[5].code.as_deref(), Some("502"));
    drop(rows);

    // A direct frame that carries no chain has no typed truth to expose, so the
    // absence marker stays the honest answer.
    let bare_context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-bare-error",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let bare_frame = V3Server16HttpFrame {
        status: 502,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {"code": "upstream_unavailable", "message": "provider unreachable"}
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: Some(test_direct_observability(Vec::new())),
        stream_observation: None,
    };
    assert!(
        emit_v3_direct_frame_console_lines(&bare_context, &bare_frame, Instant::now()).is_none()
    );

    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get("4444:req-direct-bare-error")
        .expect("the direct lane must still terminate a chainless error frame");
    let observed = row
        .meta
        .observed_error
        .as_ref()
        .expect("a chainless direct error still records an explicit marker");
    assert_eq!(observed.source, "error06_projection_not_exposed");
    assert!(
        observed.chain.is_empty(),
        "no chain exists on this frame, so none may be fabricated"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn response_console_rejects_missing_terminal_summary_instead_of_showing_unreported() {
    let log_file = test_v3_console_log_file("response-console-unreported-status");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5520);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-unreported-status",
        &headers,
        &json!({"model":"gpt-5.5","input":[{"role":"user","content":"hi"}]}),
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.response_status = None;
    observability.finish_reason = None;

    let missing_status_error = emit_v3_request_complete_console_line(
        &context,
        200,
        &["V3Resp15ClientPayload"],
        &observability,
        std::time::Duration::from_millis(1),
    )
    .expect_err("missing response_status must fail the success projection");
    assert!(missing_status_error.contains("missing response_status"));

    observability.response_status = Some("completed".to_string());
    let completed_result = emit_v3_request_complete_console_line(
        &context,
        200,
        &["V3Resp15ClientPayload"],
        &observability,
        std::time::Duration::from_millis(1),
    );
    assert!(
        completed_result.is_ok(),
        "finish_reason missing with response_status=completed must infer stop, not fail: {:?}",
        completed_result
    );

    observability.response_status = Some("in_progress".to_string());
    let missing_finish_result = emit_v3_request_complete_console_line(
        &context,
        200,
        &["V3Resp15ClientPayload"],
        &observability,
        std::time::Duration::from_millis(1),
    );
    assert!(
        missing_finish_result.is_ok(),
        "unreported reason is diagnostic absence, not a request failure"
    );

    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn response_console_treats_incomplete_terminal_as_success_with_length_finish_reason() {
    assert_eq!(
        infer_v3_console_finish_reason_from_response_status(Some("incomplete")),
        None
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.response_status = Some("incomplete".to_string());
    observability.finish_reason = Some("length".to_string());
    assert!(
        should_emit_v3_request_complete_console_line(200, &observability),
        "incomplete terminal must emit the completed console line"
    );
}

#[test]
fn direct_frame_console_infers_stop_finish_reason_from_completed_json_status() {
    let log_file = test_v3_console_log_file("direct-console-json-infer-finish");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-json-infer-finish",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "status": "completed",
            "usage": {
                "input_tokens": 41,
                "input_tokens_details": {"cached_tokens": 0},
                "output_tokens": 38,
                "total_tokens": 79
            },
            "output": [{"type":"message","content":[{"type":"output_text","text":"ok"}]}]
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            response_status: None,
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: None,
    };

    assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed"), "{log}");
    assert!(log.contains("responseStatus=completed"), "{log}");
    assert!(log.contains("finish_reason=stop"), "{log}");
    assert!(log.contains("usage_in=41 usage_out=38"), "{log}");
    assert!(log.contains("usage_total=79"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn direct_frame_console_infers_tool_calls_from_completed_json_output() {
    let log_file = test_v3_console_log_file("direct-console-json-tool-finish");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-json-tool-finish",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "status": "completed",
            "output": [{
                "type": "function_call",
                "status": "completed",
                "call_id": "call_json",
                "name": "lookup",
                "arguments": "{\"query\":\"json\"}"
            }]
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            response_status: None,
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: None,
    };

    assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("responseStatus=completed"), "{log}");
    assert!(log.contains("finish_reason=tool_calls"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn direct_frame_console_preserves_explicit_json_response_reason() {
    let log_file = test_v3_console_log_file("direct-console-json-explicit-finish");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-json-explicit-finish",
        &headers,
        &json!({"model":"gpt-5.5"}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "status": "completed",
            "response": {
                "status": "completed",
                "stopReason": "content_filter",
                "output": [{"type": "function_call", "call_id": "call_filtered", "name": "lookup", "arguments": "{}"}]
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            response_status: None,
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: None,
    };

    assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("finish_reason=content_filter"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

fn assert_direct_console_preserves_exact_reason(log: &str, request_id: &str) {
    // The rendered field keeps the provider string verbatim, so the leading
    // space follows `finish_reason=` and the trailing space doubles the field
    // separator. A trimmed value would render neither shape.
    assert!(
        log.contains("finish_reason= outer vendor reason  elapsedMs="),
        "missing exact headline reason: {log}"
    );
    assert!(
        log.contains(&format!(
            "req={request_id} event=completed detail=[usage] status=200 responseStatus=completed finish_reason= outer vendor reason  elapsedMs="
        )),
        "missing exact debug completion: {log}"
    );
}

#[test]
fn direct_frame_console_preserves_explicit_json_reason_whitespace() {
    let log_file = test_v3_console_log_file("direct-console-json-explicit-whitespace");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let request_id = "req-direct-console-json-explicit-whitespace";
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        request_id,
        &test_direct_console_headers(),
        &json!({"model":"gpt-5.5"}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "status": "completed",
            "finish_reason": " outer vendor reason ",
            "output": [{"type":"message","content":[{"type":"output_text","text":"ok"}]}]
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            response_status: None,
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: None,
    };

    assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert_direct_console_preserves_exact_reason(&log, request_id);
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn direct_frame_console_other_entry_protocols_keep_normalized_explicit_reason() {
    for (entry, endpoint, body) in [
        (
            "openai_chat",
            "/v1/chat/completions",
            json!({"choices":[{"finish_reason":" stop "}]}),
        ),
        (
            "anthropic",
            "/v1/messages",
            json!({"stop_reason":" end_turn "}),
        ),
        (
            "gemini",
            "/v1beta/models/gemini:generateContent",
            json!({"candidates":[{"finishReason":" STOP "}]}),
        ),
    ] {
        let log_file = test_v3_console_log_file(&format!("direct-other-{entry}-reason"));
        let _ = std::fs::remove_file(&log_file);
        let state = test_v3_listener_state(&log_file, 4444);
        let context = test_v3_console_emission_context(
            &state,
            entry,
            endpoint,
            "req-other-direct",
            &test_direct_console_headers(),
            &json!({"model":"test"}),
        );
        let frame = V3Server16HttpFrame {
            status: 200,
            content_type: "application/json".to_string(),
            body: V3Server16Body::Json(body),
            debug_node: "V3Debug01NodeEventRegistered",
            error_node: "none",
            error_chain: Vec::new(),
            error_body: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            node_trace: vec!["V3Resp15ClientPayload"],
            observability: Some(V3RuntimeObservability {
                response_status: Some("completed".to_string()),
                finish_reason: None,
                ..test_direct_observability(Vec::new())
            }),
            stream_observation: None,
        };
        assert!(emit_v3_direct_frame_console_lines(&context, &frame, Instant::now()).is_none());
        let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
        let reason = match entry {
            "anthropic" => "end_turn",
            "gemini" => "STOP",
            _ => "stop",
        };
        assert!(
            log.contains(&format!("finish_reason={reason} elapsedMs=")),
            "{log}"
        );
        let mut observed = test_direct_observability(Vec::new());
        observed.response_status = Some("completed".to_string());
        observed.finish_reason = Some(format!(" {reason} "));
        emit_v3_request_complete_console_line(
            &context,
            200,
            &[],
            &observed,
            std::time::Duration::ZERO,
        )
        .unwrap();
        let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
        assert!(
            !log.contains(&format!("finish_reason= {reason}  elapsedMs=")),
            "{log}"
        );
        let _ = std::fs::remove_file(&log_file);
    }
}

#[test]
fn relay_console_keeps_existing_trimmed_reason_semantics() {
    let log_file = test_v3_console_log_file("relay-console-explicit-whitespace");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-relay-console-explicit-whitespace",
        &test_direct_console_headers(),
        &json!({"model":"gpt-5.5"}),
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.execution_mode = "relay".to_string();
    observability.finish_reason = Some(" relay vendor ".to_string());
    emit_v3_request_complete_console_line(
        &context,
        200,
        &["V3Resp15ClientPayload"],
        &observability,
        std::time::Duration::from_millis(1),
    )
    .unwrap();

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("finish_reason=relay vendor "), "{log}");
    assert!(!log.contains("finish_reason= relay vendor "), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_sse_console_closeout_uses_runtime_stream_observation_for_usage_and_finish() {
    let log_file = test_v3_console_log_file("direct-console-sse-observed-usage");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-sse-observed",
        &headers,
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::CommittedSse(test_committed_responses_sse()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(test_runtime_stream_observation_from_provider_event_json(
            json!({
                "type":"response.completed",
                "response":{
                    "status":"completed",
                    "usage":{
                        "input_tokens":17,
                        "input_tokens_details":{"cached_tokens":5},
                        "output_tokens":3,
                        "total_tokens":20
                    },
                    "output":[{"type":"message","content":[{"type":"output_text","text":"ok"}]}]
                }
            }),
        )),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let response = responses_direct_output_response_with_console(
        frame,
        finalizer,
        Some(Duration::from_millis(3_000)),
    );
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .contains("response.completed"));

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed"), "{log}");
    assert!(log.contains("responseStatus=completed"), "{log}");
    assert!(log.contains("finish_reason=stop"), "{log}");
    assert!(log.contains("usage_in=17 usage_out=3"), "{log}");
    assert!(log.contains("usage_cache=5/17(29.4%)"), "{log}");
    assert!(log.contains("usage_total=20"), "{log}");
    assert!(!log.contains("usage=unreported"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_sse_console_closeout_infers_tool_calls_from_completed_function_call() {
    let log = direct_sse_console_completed_function_call_log(None).await;
    assert!(log.contains("finish_reason=tool_calls"), "{log}");
}

#[tokio::test]
async fn direct_sse_console_closeout_preserves_explicit_content_filter() {
    let log = direct_sse_console_completed_function_call_log(Some("content_filter")).await;
    assert!(log.contains("finish_reason=content_filter"), "{log}");
}

#[tokio::test]
async fn direct_sse_console_closeout_preserves_explicit_reason_whitespace() {
    let log = direct_sse_console_completed_function_call_log(Some(" outer vendor reason ")).await;
    assert_direct_console_preserves_exact_reason(&log, "req-direct-console-sse-completed-tool");
}

#[test]
fn direct_sse_console_conflicting_completed_status_keeps_incomplete_closeout() {
    let log_file = test_v3_console_log_file("direct-console-sse-conflicting-status");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-sse-conflicting-status",
        &test_direct_console_headers(),
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let event = json!({
        "type":"response.completed",
        "response":{"status":"incomplete","output":[]}
    });
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(Vec::<
            Result<Vec<u8>, routecodex_v3_error::V3Error01SourceRaised>,
        >::new()))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3DirectResp15ClientPayloadReady"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            finish_reason: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(test_runtime_stream_observation_from_provider_event_json(
            event,
        )),
    };
    emit_v3_direct_frame_console_lines(&context, &frame, Instant::now())
        .unwrap()
        .complete();

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(!log.contains("responseStatus=completed"), "{log}");
    assert!(!log.contains("finish_reason=stop"), "{log}");
    assert!(log.contains("responseStatus=incomplete"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

async fn direct_sse_console_completed_function_call_log(finish_reason: Option<&str>) -> String {
    let log_file = test_v3_console_log_file(if finish_reason.is_some() {
        "direct-console-sse-tool-explicit-reason"
    } else {
        "direct-console-sse-tool-missing-reason"
    });
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-sse-completed-tool",
        &test_direct_console_headers(),
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let mut terminal = json!({
        "type":"response.completed",
        "response":{
            "id":"resp_direct_completed_tool",
            "status":"completed",
            "output":[{
                "type":"function_call",
                "status":"completed",
                "id":"fc_exact",
                "call_id":"call_exact",
                "name":"lookup",
                "arguments":"{\"query\":\"exact\"}"
            }]
        }
    });
    if let Some(reason) = finish_reason {
        terminal["response"]["finish_reason"] = json!(reason);
    }
    let provider_bytes = format!("event: response.completed\ndata: {terminal}\n\n").into_bytes();
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![Ok::<
            Vec<u8>,
            routecodex_v3_error::V3Error01SourceRaised,
        >(
            provider_bytes.clone(),
        )]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3DirectResp15ClientPayloadReady"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            finish_reason: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(test_runtime_stream_observation_from_provider_event_json(
            terminal,
        )),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let response = responses_direct_output_response_with_console(frame, finalizer, None);
    let client_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_eq!(client_bytes.as_ref(), provider_bytes.as_slice());
    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed"), "{log}");
    assert!(log.contains("responseStatus=completed"), "{log}");
    let _ = std::fs::remove_file(&log_file);
    log
}

#[tokio::test]
async fn direct_sse_console_clean_eof_does_not_project_missing_runtime_timing_as_failure() {
    let log_file = test_v3_console_log_file("direct-console-sse-clean-eof-missing-timing");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-sse-clean-eof-missing-timing",
        &headers,
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let frame = V3Server16HttpFrame {
        status: 201,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::CommittedSse(test_committed_responses_sse()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            finish_reason: None,
            usage: None,
            timing: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(test_runtime_stream_observation_from_provider_event_json(
            json!({"type":"response.completed","response":{"status":"completed"}}),
        )),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let response = responses_direct_output_response_with_console(
        frame,
        finalizer,
        Some(Duration::from_millis(3_000)),
    );
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(std::str::from_utf8(&bytes)
        .unwrap()
        .contains("response.completed"));

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed_observation_warning"), "{log}");
    assert!(!log.contains("event=failed"), "{log}");
    assert!(!log.contains("status=500"), "{log}");
    assert!(
        log.contains("successful V3 Runtime observability is missing timing"),
        "{log}"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_live_sse_drop_after_completed_before_ping_is_completed() {
    let log_file = test_v3_console_log_file("direct-live-sse-drop-after-completed-before-ping");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7777);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-live-sse-drop-after-completed-before-ping",
        &headers,
        &json!({"model":"opencode-go.deepseek-v4-flash","stream":true}),
    );
    let observation = test_runtime_stream_observation_from_provider_event_json(json!({
        "type":"response.completed",
        "response":{"status":"completed"}
    }));
    observation
        .merge_snapshot(
            &routecodex_v3_runtime::hub_v1::V3RuntimeStreamObservationSnapshot {
                timing: Some(routecodex_v3_runtime::V3RuntimeTimingSummary {
                    runtime_total: Duration::from_millis(27),
                    external: Duration::from_millis(26),
                    internal: Duration::from_millis(1),
                }),
                ..Default::default()
            },
        )
        .unwrap();
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![
            Ok::<Vec<u8>, routecodex_v3_error::V3Error01SourceRaised>(
                b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n".to_vec(),
            ),
            Ok(b"event: ping\ndata: {\"type\":\"ping\"}\n\n".to_vec()),
        ]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3DirectResp15ClientPayloadReady"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(observation),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let client_stream = match frame.body {
        V3Server16Body::Sse(stream) => stream,
        _ => unreachable!("test frame owns Direct live SSE body"),
    };
    let mut stream: V3IoSseStream =
        wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
    let chunk = stream.next().await.unwrap().unwrap();
    assert!(std::str::from_utf8(&chunk)
        .unwrap()
        .contains("response.completed"));
    drop(stream);

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed"), "{log}");
    assert!(!log.contains("status=499"), "{log}");
    assert!(!log.contains("subcode=client_disconnect"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_live_sse_drop_before_terminal_remains_client_disconnect() {
    let log_file = test_v3_console_log_file("direct-live-sse-drop-before-terminal");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7777);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-live-sse-drop-before-terminal",
        &headers,
        &json!({"model":"opencode-go.deepseek-v4-flash","stream":true}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![Ok::<
            Vec<u8>,
            routecodex_v3_error::V3Error01SourceRaised,
        >(
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec(),
        )]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3DirectResp15ClientPayloadReady"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(V3RuntimeStreamObservation::default()),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let client_stream = match frame.body {
        V3Server16Body::Sse(stream) => stream,
        _ => unreachable!("test frame owns Direct live SSE body"),
    };
    let mut stream: V3IoSseStream =
        wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
    assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
    drop(stream);

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=failed"), "{log}");
    assert!(log.contains("status=499"), "{log}");
    assert!(log.contains("subcode=client_disconnect"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_live_sse_drop_after_failure_terminal_does_not_become_client_disconnect() {
    let log_file = test_v3_console_log_file("direct-live-sse-drop-after-failure-terminal");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 7777);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-live-sse-drop-after-failure-terminal",
        &headers,
        &json!({"model":"opencode-go.deepseek-v4-flash","stream":true}),
    );
    let observation = test_runtime_stream_observation_from_provider_event_json(json!({
        "type":"response.failed",
        "response":{"status":"failed"}
    }));
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Sse(Box::pin(futures_util::stream::iter(vec![Ok::<
            Vec<u8>,
            routecodex_v3_error::V3Error01SourceRaised,
        >(
            b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\"}}\n\n".to_vec(),
        )]))),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3DirectResp15ClientPayloadReady"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(observation),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let client_stream = match frame.body {
        V3Server16Body::Sse(stream) => stream,
        _ => unreachable!("test frame owns Direct live SSE body"),
    };
    let mut stream: V3IoSseStream =
        wrap_v3_direct_live_sse_console_stream(client_stream, finalizer);
    assert!(stream.next().await.unwrap().unwrap().starts_with(b"event:"));
    drop(stream);

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(!log.contains("status=499"), "{log}");
    assert!(!log.contains("subcode=client_disconnect"), "{log}");
    assert!(!log.contains("event=completed"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn direct_committed_sse_console_closeout_keeps_499_on_client_drop() {
    let log_file = test_v3_console_log_file("direct-console-sse-drop-before-terminal");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 4444);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "responses",
        "/v1/responses",
        "req-direct-console-sse-drop-before-terminal",
        &headers,
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::CommittedSse(test_committed_responses_sse()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Resp15ClientPayload"],
        observability: Some(V3RuntimeObservability {
            transport: "sse".to_string(),
            response_status: Some("streaming".to_string()),
            finish_reason: None,
            usage: None,
            ..test_direct_observability(Vec::new())
        }),
        stream_observation: Some(V3RuntimeStreamObservation::default()),
    };
    let finalizer = emit_v3_direct_frame_console_lines(&context, &frame, Instant::now());
    let mut stream = wrap_v3_direct_committed_sse_console_stream(
        match frame.body {
            V3Server16Body::CommittedSse(stream) => stream,
            _ => unreachable!("test frame owns SSE body"),
        },
        finalizer,
    );
    let chunk = stream.next().await.unwrap();
    assert!(std::str::from_utf8(&chunk)
        .unwrap()
        .contains("response.created"));
    drop(stream);

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=failed"), "{log}");
    assert!(log.contains("status=499"), "{log}");
    assert!(log.contains("subcode=client_disconnect"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn relay_sse_console_finalizer_prints_usage_for_chat_wire_finish_reason_terminal() {
    // chat/gemini 客户端 wire 没有 `status` 字段：finish_reason 语义终态必须
    // 推导出 completed，SSE 收口才能打印 usage 行而不是 missing-terminal 错误。
    let log_file = test_v3_console_log_file("relay-console-sse-chat-usage");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5555);
    let headers = test_direct_console_headers();
    let context = test_v3_console_emission_context(
        &state,
        "openai_chat",
        "/v1/chat/completions",
        "req-relay-console-sse-chat-usage",
        &headers,
        &json!({"model":"gpt-5.5","stream":true}),
    );
    let stream_observation = test_runtime_stream_observation_from_provider_event_json(json!({
        "id":"chatcmpl_1",
        "object":"chat.completion.chunk",
        "choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":10,"completion_tokens":4,"total_tokens":14}
    }));
    let snapshot = stream_observation.snapshot().unwrap();
    assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
    assert_eq!(snapshot.finish_reason.as_deref(), Some("stop"));
    assert_eq!(
        snapshot.usage.unwrap().input_tokens,
        Some(10),
        "chat wire usage must normalize into the observation"
    );
    let mut observability = test_direct_observability(Vec::new());
    observability.execution_mode = "relay".to_string();
    observability.pool_id = Some("relay".to_string());
    observability.response_status = None;
    observability.finish_reason = None;
    observability.usage = None;
    let finalizer = V3SseConsoleFinalizer {
        context,
        status: 200,
        node_trace: vec!["V3HubRespOutbound05ClientSemantic"],
        observability,
        stream_observation,
        started_at: Instant::now(),
    };
    finalizer.complete_relay_sse();

    let log = strip_test_ansi(&std::fs::read_to_string(&log_file).unwrap());
    assert!(log.contains("event=completed"), "{log}");
    assert!(log.contains("responseStatus=completed"), "{log}");
    assert!(log.contains("finish_reason=stop"), "{log}");
    assert!(log.contains("usage_in=10"), "{log}");
    assert!(log.contains("usage_out=4"), "{log}");
    assert!(!log.contains("missing terminal"), "{log}");
    let _ = std::fs::remove_file(&log_file);
}

#[tokio::test]
async fn front_io_sse_error_aborts_without_error_event() {
    let stream: V3IoSseStream =
        Box::pin(stream::iter(vec![Err::<Vec<u8>, _>(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "synthetic front IO failure",
        ))]));
    let body = to_bytes(v3_io_sse_body(stream, None), usize::MAX)
        .await
        .expect_err("Front IO failure must abort without encoding an error event");
    assert!(body.to_string().contains("synthetic front IO failure"));
}

/// The predicate reads the client status only. A recovered (2xx) provider attempt
/// never creates terminal client error truth, and a terminal failure status always
/// does — whether or not the output also carried an Error chain, since a chain is
/// not what makes the client failure terminal.
#[test]
fn recovered_provider_attempts_do_not_create_terminal_client_error_truth() {
    assert!(!v3_output_has_terminal_client_error(200));
    assert!(v3_output_has_terminal_client_error(502));
    assert!(v3_output_has_terminal_client_error(503));
}

#[test]
fn recovered_provider_attempts_do_not_fabricate_missing_relay_snapshot_errors() {
    let _home_lock = TEST_HOME_LOCK.blocking_lock();
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-recovered-provider-snapshot-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let state = test_v3_listener_state_with_debug(
        &root.join("server.log"),
        4444,
        false,
        false,
        None,
        false,
    );
    let provider_failure = routecodex_v3_runtime::V3RuntimeProviderFailureObservation {
        provider_key: "provider.key.model".to_string(),
        provider_id: "provider".to_string(),
        model_id: "model".to_string(),
        message: "synthetic provider attempt failure".to_string(),
        ..Default::default()
    };
    let mut recovered = V3ResponsesRelayRuntimeOutput {
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        status: 200,
        client_body: V3ResponsesRelayClientBody::Json(json!({"status": "completed"})),
        node_trace: Vec::new(),
        error_chain: None,
        observability: Some(V3RuntimeObservability {
            provider_failure_events: vec![provider_failure],
            ..Default::default()
        }),
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };
    assert!(
        capture_v3_responses_relay_provider_snapshots(
            &state,
            "responses",
            "/v1/responses",
            "recovered-provider-attempt",
            &mut recovered,
        )
        .is_none(),
        "a recovered HTTP 200 must not fabricate a missing-carrier failure"
    );

    let mut terminal_failure = V3ResponsesRelayRuntimeOutput {
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        status: 502,
        client_body: V3ResponsesRelayClientBody::Json(json!({})),
        node_trace: Vec::new(),
        error_chain: None,
        observability: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };
    assert!(
        capture_v3_responses_relay_provider_snapshots(
            &state,
            "responses",
            "/v1/responses",
            "terminal-provider-attempt",
            &mut terminal_failure,
        )
        .is_none(),
        "missing diagnostic carrier must not manufacture a client failure"
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn error_observability_does_not_emit_green_completed_line() {
    let mut observability = V3RuntimeObservability {
        response_status: Some("error".to_string()),
        ..Default::default()
    };
    assert!(!should_emit_v3_request_complete_console_line(
        429,
        &observability
    ));
    assert!(!should_emit_v3_request_complete_console_line(
        200,
        &observability
    ));

    observability.response_status = Some("streaming".to_string());
    assert!(should_emit_v3_request_complete_console_line(
        200,
        &observability
    ));
}

#[tokio::test]
async fn direct_stream_request_error06_retains_diagnostics_without_wire_event() {
    let frame = V3Server16HttpFrame {
        status: 429,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {
                "code": "HTTP_429",
                "message": "Rate limited by upstream provider"
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let projected = project_v3_responses_direct_stream_error_frame_if_requested(frame, true);
    assert_eq!(projected.status, 429);
    assert_eq!(projected.content_type, "text/event-stream");
    match projected.body {
        V3Server16Body::Bytes(bytes) => {
            assert!(bytes.is_empty());
            assert_eq!(
                projected.error_body.as_ref().unwrap()["error"]["code"],
                "HTTP_429"
            );
        }
        other => panic!("stream request Error06 must project SSE body, got {other:?}"),
    }
}

#[test]
fn non_responses_stream_error06_never_prepares_protocol_error_event() {
    for protocol in [
        V3SseClientProtocol::OpenAiChat,
        V3SseClientProtocol::Anthropic,
        V3SseClientProtocol::Gemini,
    ] {
        let frame = V3Server16HttpFrame {
            status: 502,
            content_type: "application/json".to_string(),
            body: V3Server16Body::Json(json!({
                "error": {
                    "code": "provider_pool_exhausted",
                    "message": "provider unavailable"
                }
            })),
            debug_node: "V3Debug01NodeEventRegistered",
            error_node: "V3Error06ClientProjected",
            error_chain: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
            error_body: None,
            diagnostic_source: None,
            diagnostic_cause: None,
            node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
            observability: None,
            stream_observation: None,
        };

        let projected = project_v3_protocol_stream_error_frame_if_requested(frame, true, protocol);
        assert_eq!(projected.content_type, "text/event-stream");
        match projected.body {
            V3Server16Body::Bytes(bytes) => {
                assert!(bytes.is_empty());
                assert_eq!(
                    projected.error_body.as_ref().unwrap()["error"]["code"],
                    "provider_pool_exhausted"
                );
            }
            other => panic!("stream Error06 must project SSE body, got {other:?}"),
        }
    }
}

#[test]
fn stream_projection_requires_typed_error_chain() {
    let frame = V3Server16HttpFrame {
        status: 502,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {
                "code": "provider_pool_exhausted",
                "message": "untyped payload must remain payload"
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let projected = project_v3_protocol_stream_error_frame_if_requested(
        frame,
        true,
        V3SseClientProtocol::OpenAiChat,
    );
    assert_eq!(projected.content_type, "application/json");
    assert!(matches!(projected.body, V3Server16Body::Json(_)));
}

#[test]
fn direct_stream_error_projection_response_uses_error_channel() {
    let frame = V3Server16HttpFrame {
        status: 502,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {
                "code": "target_pool_exhausted",
                "message": "34 candidates unavailable"
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let response = responses_direct_output_response(
        project_v3_responses_direct_stream_error_frame_if_requested(frame, true),
        None,
    );
    let outcome = response
        .extensions()
        .get::<V3ModelClientNoResponse>()
        .unwrap();
    assert!(outcome.streaming);
}

#[tokio::test]
async fn accept_sse_error06_without_payload_preserves_only_internal_diagnostics() {
    let mut headers = HeaderMap::new();
    headers.insert("accept", HeaderValue::from_static("text/event-stream"));
    let frame = V3Server16HttpFrame {
        status: 400,
        content_type: "application/json".to_string(),
        body: V3Server16Body::Json(json!({
            "error": {
                "code": "malformed_json",
                "message": "malformed JSON request body"
            }
        })),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };

    let projected = project_v3_responses_error_frame_for_request_if_sse(frame, &headers, None);
    assert_eq!(projected.content_type, "text/event-stream");
    match projected.body {
        V3Server16Body::Bytes(bytes) => {
            assert!(bytes.is_empty());
            assert_eq!(
                projected.error_body.as_ref().unwrap()["error"]["code"],
                "malformed_json"
            );
        }
        other => panic!("Accept SSE Error06 must project SSE body, got {other:?}"),
    }
}

#[test]
fn error_projection_appends_human_console_failure_line() {
    let log_file = std::env::temp_dir().join(format!(
        "routecodex-v3-error-console-{}-{}.log",
        std::process::id(),
        console_timestamp_hhmmss()
    ));
    let _ = std::fs::remove_file(&log_file);
    let mut servers = BTreeMap::new();
    let server = V3ServerManifest {
        id: "server".to_string(),
        enabled: true,
        bind: "127.0.0.1".to_string(),
        port: 5555,
        routing_group: "controlled".to_string(),
        endpoints: vec!["responses".to_string()],
        features: BTreeMap::new(),
        execution: None,
        http_sse_keepalive_ms: 3_000,
        expose_models: Vec::new(),
        provider_priority_schedule: Default::default(),
    };
    servers.insert(server.id.clone(), server.clone());
    let manifest = Arc::new(V3Config05ManifestPublished {
        version: 3,
        scope_fingerprint: Default::default(),
        provider_scope_fingerprint: Default::default(),
        listener_scope_fingerprints: Default::default(),
        hub_v1: None,
        memory_raw_capture: Default::default(),
        servers,
        providers: BTreeMap::new(),
        forwarders: BTreeMap::new(),
        route_groups: BTreeMap::new(),
        features: BTreeMap::new(),
        debug: V3DebugManifest {
            log_console: false,
            log_file: Some(log_file.to_string_lossy().to_string()),
            projection_drop_log_file: None,
            snapshots: false,
            codex_samples: false,
            snapshot_stages: None,
            snapshot_direct: true,
            dry_run: false,
            retention: BTreeMap::new(),
            full_codex_sampling: false,
        },
        error: routecodex_v3_config::V3ErrorManifest {
            policies: BTreeMap::new(),
            provider_error_default_path: Vec::new(),
            provider_error_action_policy: Vec::new(),
        },
    });
    let debug = build_v3_debug_runtime_from_manifest(&manifest.debug).unwrap();
    let state = V3ListenerState {
        active_keys: None,
        active_key_control_revoked: Default::default(),
        responses_handoff_observer: Default::default(),
        server,
        manifest_version: manifest.version,
        manifest: Arc::clone(&manifest),
        debug: debug.clone(),
        console_enabled: true,
        sse_dump_enabled: false,
        request_counter: Arc::new(Mutex::new(V3RequestIdCounter::new())),
        codex_sample_store: Arc::new(routecodex_v3_debug::V3CodexSampleStore::new(
            manifest.debug.codex_samples,
            routecodex_v3_debug::V3_CODEX_SAMPLE_REQUEST_RETENTION,
            routecodex_v3_config::internal::v3_error_samples_only()
                && !manifest.debug.full_codex_sampling,
        )),
        provider_health: Arc::new(test_v3_provider_health(&manifest)),
        image_history: Default::default(),
        realtime_cooled_provider_keys: Arc::new(Mutex::new(BTreeMap::new())),
        request_activity_gate: Arc::new(V3ServerRequestActivityGate::default()),
        front_transport_broker: V3FrontTransportBroker::new(1),
        webui_observability: V3WebuiObservability::new(),
    };
    let trace_scope = state
        .debug
        .start_trace("server", "req-error-console", "exec-error-console")
        .unwrap();

    let response = record_and_emit_v3_error_projection(
        &state,
        &trace_scope,
        V3ErrorProjectionConsoleInput {
            endpoint: "/v1/responses",
            request_id: "req-error-console",
            entry_protocol: "responses",
            session_id: None,
            status: 500,
            error_chain: &routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS,
            body: Some(&json!({
                "error": {
                    "type":"runtime_error",
                    "message":"controlled error"
                }
            })),
            project_path: None,
            execution_mode: Some("relay"),
            error06_exposed: true,
            error_class: Some("runtime_failure"),
            health_action: None,
            diagnostic_source: None,
            terminal_disposition: None,
            terminal_attempt_provider_status: None,
            upstream_request_id: None,
        },
    );

    assert!(response.is_none());
    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&format!("{}:req-error-console", state.server.port))
        .expect("Error06 projection must create a WebUI request row");
    assert_eq!(row.result.as_deref(), Some("error"));
    assert_eq!(row.meta.provider_status, Some(500));
    assert_eq!(row.meta.execution_mode.as_deref(), Some("relay"));
    assert_eq!(row.meta.error_category.as_deref(), Some("runtime_error"));
    let observed = row
        .meta
        .observed_error
        .as_ref()
        .expect("typed Error06 truth must be projected into the row");
    assert_eq!(observed.source, "error06_projection");
    assert_eq!(observed.error_class.as_deref(), Some("runtime_failure"));
    assert_eq!(
        observed.chain.len(),
        6,
        "the typed Error01..Error06 chain must be recorded per node"
    );
    assert_eq!(observed.chain[0].node, "V3Error01SourceRaised");
    assert_eq!(observed.chain[5].node, "V3Error06ClientProjected");
    assert_eq!(observed.chain[5].code.as_deref(), Some("500"));
    assert_eq!(
        observed.chain[1].code.as_deref(),
        Some("runtime_failure"),
        "the classified node carries the error class it produced"
    );
    let log = std::fs::read_to_string(&log_file).unwrap();
    let plain_log = strip_test_ansi(&log);
    assert!(
        plain_log.contains("❌ [/v1/responses]")
            && plain_log.contains("req=req-error-console event=failed")
            && plain_log.contains("message=controlled error"),
        "human console log must include the visible failed line, not only JSON debug events: {log}"
    );
    let _ = std::fs::remove_file(&log_file);
}

#[test]
fn relay_terminal_projection_uses_typed_http200_body_failure_source() {
    let log_file = test_v3_console_log_file("relay-http200-body-failure-terminal");
    let _ = std::fs::remove_file(&log_file);
    let state = test_v3_listener_state(&log_file, 5556);
    let trace_scope = state
        .debug
        .start_trace(
            "server",
            "req-relay-http200-body-failure",
            "exec-relay-http200-body-failure",
        )
        .unwrap();
    let source = routecodex_v3_error::build_v3_error_01_source_raised_external(
        routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_body_error",
        "provider response JSON decode failed",
        routecodex_v3_error::V3ExternalErrorLink {
            kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
            status: Some(200),
            code: Some("provider_response_body_error".to_string()),
            provider_id: Some("provider-b".to_string()),
            upstream_request_id: Some("upstream-b".to_string()),
            message: Some("provider response JSON decode failed".to_string()),
        },
    );

    let response = record_and_emit_v3_error_projection(
        &state,
        &trace_scope,
        V3ErrorProjectionConsoleInput {
            execution_mode: Some("relay"),
            endpoint: "/v1/responses",
            request_id: "req-relay-http200-body-failure",
            entry_protocol: "responses",
            session_id: None,
            status: 502,
            error_chain: &routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS,
            body: Some(&json!({
                "error": {
                    "type": "network_error",
                    "message": "internal response processing failed"
                }
            })),
            project_path: None,
            diagnostic_source: Some(&source),
            error06_exposed: false,
            error_class: None,
            health_action: None,
            terminal_disposition: None,
            terminal_attempt_provider_status: None,
            upstream_request_id: None,
        },
    );

    assert!(response.is_none());
    let rows = state.webui_observability.rows().unwrap();
    let row = rows
        .get(&format!(
            "{}:req-relay-http200-body-failure",
            state.server.port
        ))
        .expect("relay terminal projection must append a failed request row");
    assert_eq!(row.result.as_deref(), Some("error"));
    assert_eq!(row.meta.provider_status, Some(200));
    assert_eq!(
        row.meta.error_category.as_deref(),
        Some("provider_response_body_error")
    );
    assert_eq!(
        row.meta.error_detail.as_deref(),
        Some("provider response JSON decode failed")
    );
    let observed = row.meta.observed_error.as_ref().unwrap();
    assert_eq!(
        observed.external_error_status,
        Some(200),
        "the terminal keeps the typed real upstream status"
    );
    assert_eq!(
        observed.external_error_code.as_deref(),
        Some("provider_response_body_error")
    );
    assert_eq!(observed.chain.len(), 6);
    let _ = std::fs::remove_file(&log_file);
}

fn project_relay_terminal_for_witness_test(
    request_id: &str,
    client_status: u16,
    provider_status: Option<u16>,
    terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    source_code: &str,
    previous_attempt: bool,
) -> V3ObsRequestMeta {
    let log_file = test_v3_console_log_file(request_id);
    let state = test_v3_listener_state(&log_file, 5557);
    let trace = state
        .debug
        .start_trace("server", request_id, request_id)
        .unwrap();
    let key = build_v3_obs_request_key(state.server.port, request_id);
    if previous_attempt {
        record_v3_observability_event(
            &state.webui_observability,
            V3ObsEventType::ProviderAttemptFailed,
            &key,
            V3ObsScope {
                port: state.server.port,
                workdir: None,
                session: None,
            },
            V3ObsRequestMeta {
                request_id: request_id.to_string(),
                endpoint: "/v1/responses".to_string(),
                provider_id: Some("provider-a".to_string()),
                provider_status: Some(200),
                error_category: Some("provider_response_body_error".to_string()),
                error_detail: Some("provider A earlier decode failed".to_string()),
                ..Default::default()
            },
            &V3RuntimeObservability::default(),
        )
        .unwrap();
    }
    let source = routecodex_v3_error::build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        source_code,
        "provider B JSON decode failed",
        routecodex_v3_error::V3ExternalErrorLink {
            kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
            status: None,
            code: Some("PROVIDER_RESPONSE_BODY".to_string()),
            provider_id: Some("provider-b".to_string()),
            upstream_request_id: None,
            message: None,
        },
    );
    let output = V3ResponsesRelayRuntimeOutput {
        status: client_status,
        terminal_disposition,
        client_body: V3ResponsesRelayClientBody::Json(json!({
            "error": {"code": "network_error", "message": "network error"}
        })),
        node_trace: vec!["V3ProviderRespInbound01Raw"],
        error_chain: Some(routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS.to_vec()),
        observability: Some(V3RuntimeObservability {
            execution_mode: "relay".to_string(),
            provider_id: Some("provider-b".to_string()),
            provider_status,
            ..Default::default()
        }),
        diagnostic_source: Some(source),
        diagnostic_cause: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        request_execution_control: None,
    };
    assert!(
        crate::live_snapshot::project_v3_responses_relay_error_chain(
            &state,
            &trace,
            "responses",
            "/v1/responses",
            request_id,
            None,
            None,
            &output,
        )
        .is_none()
    );
    let row = state
        .webui_observability
        .rows()
        .unwrap()
        .remove(&key)
        .unwrap();
    assert_eq!(row.result.as_deref(), Some("error"));
    if log_file.exists() {
        fs::remove_file(log_file).unwrap();
    }
    row.meta
}

#[test]
fn relay_terminal_projection_uses_same_attempt_2xx_witness() {
    use routecodex_v3_error::{V3ExternalHttpWitness, V3ProviderTerminalDisposition::ExternalHttp};

    for status in [200, 201] {
        let meta = project_relay_terminal_for_witness_test(
            &format!("relay-same-attempt-{status}"),
            502,
            Some(status),
            Some(ExternalHttp(V3ExternalHttpWitness::new(
                status,
                vec![],
                vec![],
            ))),
            "provider_response_body_error",
            false,
        );
        assert_eq!(
            meta.error_category.as_deref().unwrap(),
            "provider_response_body_error"
        );
        assert_eq!(
            meta.error_detail.as_deref(),
            Some("provider B JSON decode failed")
        );
        assert_eq!(meta.provider_status, Some(status));
        let observed = meta.observed_error.unwrap();
        assert_eq!(
            observed.external_error_code.as_deref(),
            Some("PROVIDER_RESPONSE_BODY")
        );
        assert_eq!(observed.external_error_status, None);
        assert_eq!(observed.source, "error06_projection_not_exposed");
        assert!(observed
            .chain
            .iter()
            .map(|node| node.node.as_str())
            .eq(routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS));
        assert_eq!(observed.chain[5].code.as_deref(), Some("502"));
    }
}

#[test]
fn relay_terminal_projection_rejects_unbound_body_witness() {
    use routecodex_v3_error::{V3ExternalHttpWitness, V3ProviderTerminalDisposition::*};

    let witness = |status| V3ExternalHttpWitness::new(status, vec![], vec![]);
    let body = "provider_response_body_error";
    for (id, client, current, disposition, cause, previous, displayed) in [
        (
            "no-response",
            200,
            None,
            Some(NoResponse),
            body,
            false,
            None,
        ),
        (
            "stale-observation",
            502,
            Some(200),
            Some(NoResponse),
            body,
            false,
            None,
        ),
        // Without typed terminal facts the existing lane displays the client status.
        (
            "no-disposition",
            502,
            Some(200),
            None,
            body,
            false,
            Some(502),
        ),
        (
            "prior-attempt",
            502,
            None,
            Some(ExternalHttp(witness(200))),
            body,
            true,
            Some(200),
        ),
        (
            "mismatched",
            502,
            Some(201),
            Some(ExternalHttp(witness(200))),
            body,
            false,
            Some(200),
        ),
        (
            "other-cause",
            502,
            Some(200),
            Some(ExternalHttp(witness(200))),
            "provider_malformed_sse",
            false,
            Some(200),
        ),
    ] {
        let meta = project_relay_terminal_for_witness_test(
            id,
            client,
            current,
            disposition,
            cause,
            previous,
        );
        assert_eq!(
            meta.error_category.as_deref(),
            Some("network_error"),
            "{id}"
        );
        assert_eq!(meta.error_detail.as_deref(), Some("network error"), "{id}");
        assert_eq!(meta.provider_status, displayed, "{id}");
    }
    for (id, disposition, category) in [
        ("private-429", ExternalHttp(witness(429)), "http_429"),
        (
            "project-429",
            ProjectExternalHttp(witness(429)),
            "provider_http_429",
        ),
    ] {
        let meta = project_relay_terminal_for_witness_test(
            id,
            502,
            Some(429),
            Some(disposition),
            body,
            false,
        );
        assert_eq!(meta.error_category.as_deref(), Some(category), "{id}");
        assert_eq!(
            meta.error_detail.as_deref(),
            Some("HTTP status 429"),
            "{id}"
        );
        assert_eq!(meta.provider_status, Some(429), "{id}");
    }
}

/// `raw_artifact_ref` is a real reference, not a convention: the store assigns
/// it from the single debug layout owner only after the sample directory exists,
/// and leaves it `None` when the directory is absent or belongs to another
/// request. Nothing is fabricated from the request id alone.
#[tokio::test]
async fn provider_attempt_failure_records_raw_artifact_ref_only_when_the_sample_dir_exists() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let home = std::env::temp_dir().join(format!(
        "v3-obs-raw-artifact-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let _home = TestHomeGuard::set(&home);

    let observability = V3WebuiObservability::new();
    let scope = V3ObsScope {
        port: 4444,
        workdir: None,
        session: None,
    };
    let attempt = |request_id: &str| {
        let meta = V3ObsRequestMeta {
            request_id: request_id.to_string(),
            endpoint: "/v1/responses".to_string(),
            entry_protocol: Some("responses".to_string()),
            provider_status: Some(502),
            error_category: Some("provider_http_502".to_string()),
            observed_error: Some(V3ObsErrorTruth {
                source: "provider_attempt_failure".to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        record_v3_observability_event(
            &observability,
            V3ObsEventType::ProviderAttemptFailed,
            &build_v3_obs_request_key(4444, request_id),
            scope.clone(),
            meta,
            &routecodex_v3_runtime::V3RuntimeObservability::default(),
        )
        .unwrap()
    };

    let absent_key = build_v3_obs_request_key(4444, "req-artifact-absent");
    let present_key = build_v3_obs_request_key(4444, "req-artifact-present");
    attempt("req-artifact-absent");
    attempt("req-artifact-present");

    let rows = observability.rows().unwrap();
    assert_eq!(
        rows.get(&absent_key).unwrap().raw_artifact_ref,
        None,
        "an absent sample directory must not yield a fabricated reference"
    );
    assert_eq!(rows.get(&present_key).unwrap().raw_artifact_ref, None);

    // Capture the real sample directory for exactly one of the two requests.
    let dir = home
        .join(".rcc")
        .join("codex-samples")
        .join("openai-responses")
        .join("ports")
        .join("4444")
        .join("req-artifact-present");
    std::fs::create_dir_all(&dir).unwrap();
    attempt("req-artifact-present");

    let rows = observability.rows().unwrap();
    assert_eq!(
        rows.get(&present_key).unwrap().raw_artifact_ref.as_deref(),
        Some(dir.display().to_string().as_str()),
        "an existing sample directory must resolve to its real path"
    );
    assert_eq!(
        rows.get(&absent_key).unwrap().raw_artifact_ref,
        None,
        "another request's sample directory must not resolve"
    );
    assert_eq!(
        rows.get(&present_key)
            .unwrap()
            .meta
            .observed_error
            .as_ref()
            .and_then(|truth| truth.attempt_index),
        Some(1),
        "attempt_index is the row attempt counter at the failing attempt"
    );

    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test]
async fn responses_relay_output_accepts_runtime_sealed_sse() {
    let output = V3ResponsesRelayRuntimeOutput {
        status: 200,
        client_body: V3ResponsesRelayClientBody::Sse(test_committed_responses_sse()),
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3HubRespOutbound05ClientSemantic"],
        error_chain: None,
        observability: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };

    let response =
        responses_relay_output_response(output, None, Some(Duration::from_millis(3_000)), true);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8(body.to_vec()).unwrap();
    assert!(text.contains("event: response.completed"), "{text}");
    // Responses 客户端帧只由协议终态收口：不得追加 response.done 或 Chat
    // Completions 的 [DONE] 终止符。
    assert!(!text.contains("data: [DONE]"), "{text}");
    assert!(
        text.trim_end()
            .rsplit("event: ")
            .next()
            .unwrap_or_default()
            .starts_with("response.completed"),
        "{text}"
    );
}

#[tokio::test]
async fn responses_relay_json_error_returns_typed_no_response() {
    let output = V3ResponsesRelayRuntimeOutput {
        status: 598,
        request_execution_control: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        client_body: V3ResponsesRelayClientBody::Json(json!({
            "error": {
                "code": "provider_request_payload_invalid",
                "message": "MalformedOutboundField target_protocol=anthropic path=$.request.text.output_config.format.name"
            }
        })),
        node_trace: vec!["V3HubReqChatProcess04Governed", "V3Error06ClientProjected"],
        error_chain: Some(vec!["V3Error01SourceRaised", "V3Error06ClientProjected"]),
        observability: None,
        stream_observation: None,
        finalized_response: None,
        provider_snapshots: None,
        protocol_direct_handoff: None,
        terminal_disposition: None,
    };

    let response = responses_relay_output_response(output, None, None, true);
    assert!(response
        .extensions()
        .get::<V3ModelClientNoResponse>()
        .is_some());
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(body.is_empty());
}

#[tokio::test]
async fn provider_terminal_external_http_keeps_final_provider_error_internal() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-terminal-external-http-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let log_file = root.join("server.log");
    let state = test_v3_listener_state_with_debug(&log_file, 5555, true, true, None, true);
    let sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let raw_body = br#"{"error":{"type":"rate_limit_error","message":"later"}}"#.to_vec();
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![
            ("content-type".to_string(), b"application/json".to_vec()),
            ("retry-after".to_string(), b"17".to_vec()),
        ],
        raw_body.clone(),
    );
    let response = provider_terminal_response(
        &state,
        None,
        routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "openai_chat",
            endpoint: "/v1/chat/completions",
            request_id: "provider-terminal-external-http-unit",
        },
    );
    sample_worker.wait_until_idle().await.unwrap();
    // The witness is the provider's real error, so it has to stay readable as
    // provider-private evidence: its status, headers, and body are recorded
    // losslessly instead of being carried and discarded at the boundary.
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(root.join(
            ".rcc/codex-samples/openai-chat-completions/ports/5555/\
             provider-terminal-external-http-unit/provider-terminal.json",
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["kind"], "external_http");
    assert_eq!(evidence["status"], 429);
    assert_eq!(
        evidence["headers"],
        json!([
            [
                "content-type",
                [97, 112, 112, 108, 105, 99, 97, 116, 105, 111, 110, 47, 106, 115, 111, 110]
            ],
            ["retry-after", [49, 55]],
        ])
    );
    assert_eq!(evidence["body"], json!(raw_body));
    // The real error remains available in internal evidence, but never crosses
    // the client boundary.
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert!(!response.headers().contains_key("retry-after"));
    assert!(!response.headers().contains_key("connection"));
    assert!(!response.headers().contains_key("x-hop"));
    assert!(!response.headers().contains_key("content-length"));
    let error = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect_err("a final provider HTTP error must end the client stream");
    assert!(
        !error.to_string().contains("rate_limit_error"),
        "provider error body must stay internal: {error}"
    );
}

#[tokio::test]
async fn provider_terminal_external_http_records_body_read_failure_without_erasing_the_status() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-terminal-body-read-failure-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let log_file = root.join("server.log");
    let state = test_v3_listener_state_with_debug(&log_file, 5555, true, true, None, true);
    let sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        503,
        vec![("content-type".to_string(), b"application/json".to_vec())],
        Vec::new(),
    )
    .with_body_read_failure("upstream closed the response body early");
    let response = provider_terminal_response(
        &state,
        None,
        routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "openai_chat",
            endpoint: "/v1/chat/completions",
            request_id: "provider-terminal-body-read-failure-unit",
        },
    );
    sample_worker.wait_until_idle().await.unwrap();
    // The upstream really did answer 503 with headers before the body read
    // failed. That is a real response head, so the record keeps the status and
    // headers and names the read failure instead of claiming no response.
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(root.join(
            ".rcc/codex-samples/openai-chat-completions/ports/5555/\
             provider-terminal-body-read-failure-unit/provider-terminal.json",
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["kind"], "external_http", "{evidence}");
    assert_eq!(evidence["status"], 503);
    assert_eq!(
        evidence["body_read_failure"],
        "upstream closed the response body early"
    );
    assert!(evidence.get("body").is_some(), "{evidence}");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let error = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect_err("a streaming external provider terminal must break the client transport");
    assert!(
        error.to_string().contains("provider pool exhausted"),
        "{error}"
    );
}

#[tokio::test]
async fn provider_terminal_no_response_breaks_streaming_client_transport() {
    let _home_lock = TEST_HOME_LOCK.lock().await;
    let root = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-terminal-no-response-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let _home = TestHomeGuard::set(&root);
    let log_file = root.join("server.log");
    let state = test_v3_listener_state_with_debug(&log_file, 5555, true, true, None, true);
    let sample_worker = state.codex_sample_store.start_persist_worker().unwrap();
    let response = provider_terminal_response(
        &state,
        None,
        routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
        true,
        V3ProviderTerminalEvidence {
            entry_protocol: "openai_chat",
            endpoint: "/v1/chat/completions",
            request_id: "provider-terminal-no-response-unit",
        },
    );
    sample_worker.wait_until_idle().await.unwrap();
    // No provider response exists, so the recorded terminal states exactly that
    // instead of a fabricated status.
    let evidence: Value = serde_json::from_str(
        &fs::read_to_string(root.join(
            ".rcc/codex-samples/openai-chat-completions/ports/5555/\
             provider-terminal-no-response-unit/provider-terminal.json",
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(evidence["kind"], "no_response");
    assert!(evidence.get("status").is_none(), "{evidence}");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let error = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect_err("a streaming no-response must break the client transport");
    assert!(
        error.to_string().contains("provider pool exhausted"),
        "{error}"
    );
}

#[test]
fn relay_chat_sse_json_projection_has_explicit_terminal_marker() {
    let frame = build_v3_openai_chat_relay_json_sse_frame(&json!({
        "id": "chatcmpl_test",
        "choices": []
    }))
    .expect("JSON relay SSE projection");
    assert!(frame.starts_with(b"data: {"));
    assert!(frame[..frame.len() - b"\n\ndata: [DONE]\n\n".len()]
        .windows(b"chatcmpl_test".len())
        .any(|window| window == b"chatcmpl_test"));
    assert!(frame.ends_with(b"data: [DONE]\n\n"));
}

#[test]
fn openai_chat_relay_has_no_secondary_client_sse_accept_or_error06_payload_wrapper() {
    let source = include_str!("../executors.rs");
    assert!(
        !source.contains("fn v3_openai_chat_relay_sse_accept_response("),
        "Relay runtime must finish provider retry/reselection before Server projects a client response"
    );
    assert!(
        !source.contains("append_v3_openai_chat_relay_sse_done(&data_frame)"),
        "Server must not reparse Error06 JSON and wrap it as a normal Chat data frame"
    );
}

#[tokio::test]
async fn successful_responses_sse_emits_immediate_and_idle_periodic_keepalive_comments() {
    let provider = futures_util::stream::pending::<Result<Vec<u8>, io::Error>>();
    let body = v3_io_sse_body(Box::pin(provider), Some(Duration::from_millis(10)));
    let mut client = body.into_data_stream();

    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        b": keepalive\n\n"
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_millis(100), client.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .as_ref(),
        b": keepalive\n\n"
    );
}

#[tokio::test]
async fn completed_responses_sse_reaches_eof_without_late_keepalive_comments() {
    let provider = futures_util::stream::iter(vec![Ok::<Vec<u8>, io::Error>(
        b"event: response.completed\ndata: {}\n\n".to_vec(),
    )]);
    let body = v3_io_sse_body(Box::pin(provider), Some(Duration::from_millis(10)));
    let mut client = body.into_data_stream();

    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        b": keepalive\n\n"
    );
    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        b"event: response.completed\ndata: {}\n\n"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), client.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn io_sse_body_internal_error_aborts_instead_of_emitting_599() {
    let provider = futures_util::stream::iter(vec![Err::<Vec<u8>, io::Error>(io::Error::other(
        "response body transport failed",
    ))]);
    let body = v3_io_sse_body(Box::pin(provider), None);
    let mut client = body.into_data_stream();

    let error = client
        .next()
        .await
        .expect("internal response error must abort the transfer")
        .expect_err("no error event may be transportable");
    assert!(error.to_string().contains("response body transport failed"));
    assert!(
        client.next().await.is_none(),
        "error event must close the body"
    );
}

#[tokio::test]
async fn responses_live_sse_error_aborts_without_failed_terminal() {
    let provider = futures_util::stream::iter(vec![Err(
        routecodex_v3_error::raise_v3_sse_runtime_failure(
            "V3ProviderRespInbound01Raw",
            "provider_response_stream_failed",
            "provider stream failed",
        ),
    )]);
    let body = v3_live_client_sse_body_for_protocol(
        Box::pin(provider),
        None,
        None,
        V3SseClientProtocol::Responses,
    );
    let mut client = body.into_data_stream();

    let error = client
        .next()
        .await
        .expect("Responses stream failure must abort the transfer")
        .expect_err("a failed terminal must not be transportable");
    assert!(error.to_string().contains("provider stream failed"));
    assert!(
        client.next().await.is_none(),
        "terminal event must close the body"
    );
}

#[tokio::test]
async fn anthropic_sse_projection_error_is_explicit_not_silent_eof() {
    let error = routecodex_v3_runtime::hub_v1::project_v3_anthropic_client_sse_stream(json!({}))
        .expect_err("missing Anthropic events must fail before client stream creation");
    assert!(error.contains("missing events"), "{error}");
}

#[tokio::test]
async fn anthropic_relay_output_consumes_typed_sealed_sse_body() {
    let events = json!([{
        "event": "message_stop",
        "data": {"type": "message_stop"}
    }]);
    let output = V3AnthropicRelayRuntimeOutput {
        status: 200,
        client_response: json!({"events": events.clone()}),
        client_body: V3AnthropicRelayClientBody::Sse(test_committed_anthropic_sse(events)),
        diagnostic_source: None,
        diagnostic_cause: None,
        provider_failure_attempts: Vec::new(),
        node_trace: vec!["V3ServerRespOutbound06ClientFrame"],
        error_chain: None,
        observability: None,
        stream_observation: None,
        provider_snapshots: None,
        terminal_disposition: None,
    };

    let response = anthropic_relay_output_response(output, false);
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers().get("content-type").unwrap(),
        "text/event-stream"
    );
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("event: message_stop"), "{body}");
    assert!(body.contains("\"type\":\"message_stop\""), "{body}");
}

#[tokio::test]
async fn dropping_responses_sse_body_releases_source_and_keepalive_timer_state() {
    struct DropProbe(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for DropProbe {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let provider =
        futures_util::stream::unfold(DropProbe(Arc::clone(&dropped)), |probe| async move {
            futures_util::future::pending::<()>().await;
            Some((Ok::<Vec<u8>, io::Error>(Vec::new()), probe))
        });
    let body = v3_io_sse_body(Box::pin(provider), Some(Duration::from_millis(10)));
    let mut client = body.into_data_stream();
    assert_eq!(
        client.next().await.unwrap().unwrap().as_ref(),
        b": keepalive\n\n"
    );
    drop(client);

    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn successful_direct_responses_sse_injects_keepalive_then_preserves_provider_bytes() {
    let frame = V3Server16HttpFrame {
        status: 200,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::CommittedSse(test_committed_responses_sse()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "none",
        error_chain: Vec::new(),
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };
    let response = responses_direct_output_response(frame, Some(Duration::from_millis(3_000)));
    let mut client = response.into_body().into_data_stream();

    // server 注入的 transport keepalive 是首个 chunk（客户端连接与 provider
    // 解耦），随后保真传输 provider 字节。
    let first = client.next().await.unwrap().unwrap();
    assert_eq!(first.as_ref(), b": keepalive\n\n");
    let mut replay = Vec::new();
    while let Some(chunk) = client.next().await {
        replay.extend_from_slice(&chunk.unwrap());
    }
    let replay = String::from_utf8(replay).unwrap();
    assert!(replay.contains("event: response.created"), "{replay}");
    assert!(replay.contains("event: response.completed"), "{replay}");
    // Direct Responses 客户端帧同样只由协议终态收口：不得出现 [DONE]。
    assert!(!replay.contains("data: [DONE]"), "{replay}");
    assert!(
        replay
            .trim_end()
            .rsplit("event: ")
            .next()
            .unwrap_or_default()
            .starts_with("response.completed"),
        "{replay}"
    );
}

#[tokio::test]
async fn error06_responses_sse_returns_empty_typed_outcome() {
    let error_chunk = b"event: error\ndata: {\"code\":\"request_in_flight\"}\n\n".to_vec();
    let frame = V3Server16HttpFrame {
        status: 409,
        content_type: "text/event-stream".to_string(),
        body: V3Server16Body::Bytes(error_chunk.clone()),
        debug_node: "V3Debug01NodeEventRegistered",
        error_node: "V3Error06ClientProjected",
        error_chain: vec!["V3Error01SourceRaised", "V3Error06ClientProjected"],
        error_body: None,
        diagnostic_source: None,
        diagnostic_cause: None,
        node_trace: vec!["V3Error06ClientProjected", "V3Server16HttpFrame"],
        observability: None,
        stream_observation: None,
    };
    let response = responses_direct_output_response(frame, Some(Duration::from_millis(10)));
    assert!(
        response
            .extensions()
            .get::<V3ModelClientNoResponse>()
            .unwrap()
            .streaming
    );
    let mut client = response.into_body().into_data_stream();
    assert!(
        tokio::time::timeout(Duration::from_millis(50), client.next())
            .await
            .unwrap()
            .is_none()
    );
}

#[test]
fn console_finish_reason_inferred_when_missing_on_completed_response() {
    let log_file = test_v3_console_log_file("console-finish-reason-infer");
    let state = test_v3_listener_state(&log_file, 1);
    let context = test_v3_console_emission_context(
        &state,
        "openai_chat",
        "/v1/chat/completions",
        "req-console-finish-reason-infer",
        &HeaderMap::new(),
        &serde_json::Value::Null,
    );
    let observability = V3RuntimeObservability {
        routing_group_id: Some("controlled".to_string()),
        pool_id: Some("default".to_string()),
        response_status: Some("completed".to_string()),
        finish_reason: None,
        timing: Some(V3RuntimeTimingSummary {
            runtime_total: std::time::Duration::from_millis(2),
            external: std::time::Duration::from_millis(1),
            internal: std::time::Duration::from_millis(1),
        }),
        ..V3RuntimeObservability::default()
    };
    let result = emit_v3_request_complete_console_line(
        &context,
        200,
        &["HubRespOutbound04ClientSemantic"],
        &observability,
        std::time::Duration::from_millis(1),
    );
    assert!(
        result.is_ok(),
        "finish_reason missing with response_status=completed must infer stop, not fail: {result:?}"
    );
}
