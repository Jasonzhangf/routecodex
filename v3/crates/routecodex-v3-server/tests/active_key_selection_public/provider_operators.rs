use super::*;
use routecodex_v3_runtime::{
    direct_response_hooks::V3DirectResponseCompatContext, V3ChatDirect11Policy, V3ChatDirectCodec,
    V3DirectOutboundHooks, V3DirectProtocolCodec, V3DirectResponseProjectionFuture,
    V3HubEntryProtocol, V3Req04StandardizedChat, V3ResponsesRelayProviderHealthHandle,
    V3ToolThinkingTurnContext,
};

struct ExtensionChatCodec;

impl V3DirectProtocolCodec for ExtensionChatCodec {
    type Standardized = V3Req04StandardizedChat;
    type Policy = V3ChatDirect11Policy;
    type Control = ();
    type Projected = ();
    type Compatible = ();

    const ENTRY_PROTOCOL: &'static str = V3ChatDirectCodec::ENTRY_PROTOCOL;
    const HUB_ENTRY_PROTOCOL: V3HubEntryProtocol = V3ChatDirectCodec::HUB_ENTRY_PROTOCOL;
    const STANDARDIZED_STAGE: &'static str = V3ChatDirectCodec::STANDARDIZED_STAGE;
    const POLICY_STAGE: &'static str = V3ChatDirectCodec::POLICY_STAGE;

    fn build_standardized(
        raw: routecodex_v3_runtime::V3Server03HttpRequestRaw,
    ) -> Result<Self::Standardized, String> {
        V3ChatDirectCodec::build_standardized(raw)
    }

    fn server_id(input: &Self::Standardized) -> &str {
        V3ChatDirectCodec::server_id(input)
    }

    fn endpoint(input: &Self::Standardized) -> &str {
        V3ChatDirectCodec::endpoint(input)
    }

    fn request_id(input: &Self::Standardized) -> &str {
        V3ChatDirectCodec::request_id(input)
    }

    fn body(input: &Self::Standardized) -> &Value {
        V3ChatDirectCodec::body(input)
    }

    fn body_mut(input: &mut Self::Standardized) -> &mut Value {
        V3ChatDirectCodec::body_mut(input)
    }

    fn tool_thinking_turn_context(input: &Self::Standardized) -> &V3ToolThinkingTurnContext {
        V3ChatDirectCodec::tool_thinking_turn_context(input)
    }

    fn policy_target(
        policy: &Self::Policy,
    ) -> &routecodex_v3_target::V3Target10ConcreteProviderSelected {
        V3ChatDirectCodec::policy_target(policy)
    }

    fn policy_body(policy: &Self::Policy) -> &Value {
        V3ChatDirectCodec::policy_body(policy)
    }

    fn request_hooks() -> V3DirectOutboundHooks<Self::Policy, (), ()> {
        V3DirectOutboundHooks {
            project: |mut body, policy, keys, context| {
                if body["messages"][0]["content"] == "reject in extension" {
                    return Err(Ok(routecodex_v3_error::build_v3_error_01_source_raised(
                        routecodex_v3_error::V3ErrorSourceKind::InvalidRequest,
                        "V3RequestProjection",
                        "invalid_provider_request_payload",
                        "extension refused the request",
                    )));
                }
                body["messages"][0]["content"] = json!("projected exactly once by extension");
                (V3ChatDirectCodec::request_hooks().project)(body, policy, keys, context)
            },
            ..V3ChatDirectCodec::request_hooks()
        }
    }

    fn run_route(
        selected: routecodex_v3_target::V3Target10ConcreteProviderSelected,
        input: &Self::Standardized,
    ) -> Self::Policy {
        V3ChatDirectCodec::run_route(selected, input)
    }

    fn provider_transport_handoff_scope(
        input: &Self::Standardized,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderTransportHandoffScope, String> {
        V3ChatDirectCodec::provider_transport_handoff_scope(input)
    }

    fn run_response_projection(
        raw: routecodex_v3_provider_responses::V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        V3ChatDirectCodec::run_response_projection(raw, context)
    }

    fn failure_session_scope(
        control: &Self::Control,
        input: &Self::Standardized,
    ) -> routecodex_v3_error::V3ProviderFailureSessionScope {
        V3ChatDirectCodec::failure_session_scope(control, input)
    }
}

const OUTBOUND_EXECUTION: [&str; 5] = [
    "project_standard_provider_request",
    "adjust_provider_private_request",
    "encode_provider_wire",
    "construct_transport_request",
    "v3.operation_runner.request.outbound",
];

const EXTENSION_POOL: &str = r#"
[route_groups.active_public.pools.default]
targets = [{kind="provider_model",provider="controlled",model="wire",priority=1,weight=1}]
"#;

#[tokio::test]
async fn responses_preplan_cannot_send_a_different_requests_body() {
    let _home = LOCK.lock().await;
    use routecodex_v3_runtime::{
        execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target,
        plan_v3_responses_protocol_execution_with_provider_health, register_responses_direct_hooks,
        V3ResponsesDirectRuntimeSharedState,
    };
    let entry = Entry::start_with_protocol_and_pools_mode(
        "active_queue",
        0,
        "tail",
        "responses",
        &["A", "B"],
        Some(EXTENSION_POOL),
        false,
        FixtureOptions::default(),
    )
    .await;
    let health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&entry.manifest);
    let raw = super::final_boundaries::raw_request(
        entry.ports[0],
        "/v1/responses",
        json!({"model":"client","input":"first request body"}),
    );
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &entry.manifest,
        raw.clone(),
        health.runtime_health(),
        1_800_000_000_000,
    )
    .unwrap();
    let debug = routecodex_v3_debug::V3DebugRuntime::new(Default::default()).unwrap();
    let mut other_request = raw.clone();
    other_request.request_id = "different-request".into();
    other_request.execution_id = "different-execution".into();
    other_request.body["input"] = json!("second request body");
    let mismatch = execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target(
        V3ResponsesDirectRuntimeSharedState::new(health.runtime_health()),
        &entry.manifest, other_request, register_responses_direct_hooks(), &debug,
        1_800_000_000_000, &plan, None, None,
    ).await;
    let mismatched_attempts = entry.state.script.lock().unwrap().calls.len();
    let matched = execute_v3_responses_direct_runtime_kernel_with_shared_state_default_transport_debug_and_initial_target(
        V3ResponsesDirectRuntimeSharedState::new(health.runtime_health()),
        &entry.manifest, raw, register_responses_direct_hooks(), &debug,
        1_800_000_000_000, &plan, None, None,
    ).await;
    let calls = entry.state.script.lock().unwrap().calls.clone();
    entry.stop().await;
    assert_eq!(mismatched_attempts, 0);
    assert_eq!(
        mismatch.diagnostic_source.unwrap().code,
        "preplanned_request_mismatch"
    );
    assert_eq!(
        matched.client_payload.status, 200,
        "{:?}",
        matched.diagnostic_source
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["input"], "first request body");
}

#[tokio::test]
async fn extension_direct_codec_uses_the_fixed_graph_and_stops_on_operator_failure() {
    let _home = LOCK.lock().await;
    let entry = Entry::start_with_protocol_and_pools_mode(
        "active_queue",
        0,
        "tail",
        "openai_chat",
        &["A", "B"],
        Some(EXTENSION_POOL),
        false,
        FixtureOptions {
            snapshots: true,
            ..FixtureOptions::default()
        },
    )
    .await;
    let health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&entry.manifest);
    let mut outputs = Vec::new();
    for content in ["ordinary user input", "reject in extension"] {
        let raw = super::final_boundaries::raw_request(
            entry.ports[0],
            "/v1/chat/completions",
            json!({"model":"client","messages":[{"role":"user","content":content}]}),
        );
        outputs.push(
            routecodex_v3_runtime::execute_v3_direct_runtime_kernel_core::<ExtensionChatCodec, _>(
                (),
                &entry.manifest,
                raw,
                routecodex_v3_runtime::default_responses_transport(),
                health.runtime_health(),
                1_800_000_000_000,
                false,
                None,
                None,
            )
            .await,
        );
    }
    let calls = entry.state.script.lock().unwrap().calls.clone();
    entry.stop().await;
    assert_eq!(
        outputs[0].client_payload.status, 200,
        "{:?}",
        outputs[0].diagnostic_source
    );
    assert_eq!(
        outputs[0]
            .node_trace
            .iter()
            .copied()
            .filter(|node| OUTBOUND_EXECUTION.contains(node))
            .collect::<Vec<_>>(),
        OUTBOUND_EXECUTION,
    );
    assert_eq!(
        outputs[1].diagnostic_source.as_ref().unwrap().code,
        "invalid_provider_request_payload"
    );
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["model"], "wire");
    assert_eq!(
        calls[0].1["messages"][0]["content"],
        "projected exactly once by extension"
    );
}

#[tokio::test]
async fn responses_registered_request_hook_edits_the_actual_provider_body_once() {
    let _home = LOCK.lock().await;
    let entry = Entry::start_with_protocol_and_pools_mode(
        "active_queue",
        0,
        "tail",
        "responses",
        &["A", "B"],
        Some(EXTENSION_POOL),
        false,
        FixtureOptions {
            snapshots: true,
            ..FixtureOptions::default()
        },
    )
    .await;
    let mut catalog = routecodex_v3_runtime::default_v3_direct_request_key_hook_catalog();
    let system = catalog
        .mounts
        .iter_mut()
        .find(|mount| mount.key == routecodex_v3_runtime::V3DirectRequestKeyKind::System)
        .unwrap();
    system.rewrite = |_, edits| {
        edits.system_append = Some("registered fixture hook".into());
        Ok(())
    };
    let registry =
        routecodex_v3_runtime::hooks::register_responses_direct_hooks_with_key_catalog(&catalog);
    let raw = super::final_boundaries::raw_request(
        entry.ports[0],
        "/v1/responses",
        json!({"model":"client","input":"ordinary input","instructions":"original"}),
    );
    let output = routecodex_v3_runtime::execute_v3_responses_direct_runtime_kernel(
        &entry.manifest,
        raw,
        registry,
        routecodex_v3_runtime::default_responses_transport(),
    )
    .await;
    let calls = entry.state.script.lock().unwrap().calls.clone();
    entry.stop().await;
    assert_eq!(
        output.client_payload.status, 200,
        "{:?}",
        output.diagnostic_source
    );
    assert_eq!(
        output
            .node_trace
            .iter()
            .copied()
            .filter(|node| OUTBOUND_EXECUTION.contains(node))
            .collect::<Vec<_>>(),
        OUTBOUND_EXECUTION,
    );
    assert_eq!(calls.len(), 1);
    let instructions = calls[0].1["instructions"].as_str().unwrap();
    assert!(instructions.contains("original"));
    assert_eq!(instructions.matches("registered fixture hook").count(), 1);
}

async fn outbound_execution(entry: &Entry) -> Vec<String> {
    let snapshots: Value = reqwest::get(format!("{}/_routecodex/debug/snapshots", entry.base))
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    snapshots["snapshots"]
        .as_array()
        .expect("public snapshot list")
        .iter()
        .filter_map(|snapshot| snapshot["node_id"].as_str())
        .filter(|node| OUTBOUND_EXECUTION.contains(node))
        .map(str::to_owned)
        .collect()
}

async fn direct_outbound_execution(entry: &Entry, protocol: &str, endpoint: &str) -> Vec<String> {
    entry
        .handle
        .as_ref()
        .unwrap()
        .wait_for_codex_sample_persistence()
        .await
        .unwrap();
    let port = entry.ports[0];
    let root = routecodex_v3_debug::resolve_v3_codex_samples_root().unwrap();
    let port_dir = root
        .join(routecodex_v3_debug::format_v3_codex_sample_endpoint_dir(
            protocol, endpoint,
        ))
        .join("ports")
        .join(port.to_string());
    let sample_path = std::fs::read_dir(port_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("response.json"))
        .find(|path| path.is_file())
        .expect("one response sample for the isolated Direct request");
    let sample: Value = serde_json::from_slice(&std::fs::read(sample_path).unwrap()).unwrap();
    sample["node_trace"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|node| OUTBOUND_EXECUTION.contains(node))
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn relay_request_executes_provider_operators_before_sending_once() {
    let _home = LOCK.lock().await;
    for (protocol, responses_relay) in [("responses", true), ("openai_chat", false)] {
        let entry = Entry::start_with_protocol_and_pools_mode(
            "active_queue",
            0,
            "tail",
            protocol,
            &["A", "B"],
            None,
            responses_relay,
            FixtureOptions {
                snapshots: true,
                ..FixtureOptions::default()
            },
        )
        .await;
        let reply = entry.request("provider-operator-public").await;
        let observed = outbound_execution(&entry).await;
        let calls = entry.state.script.lock().unwrap().calls.clone();
        entry.stop().await;

        assert_eq!(text(&reply), "A");
        assert_eq!(calls.len(), 1, "{protocol}");
        assert_eq!(calls[0].0, "A");
        assert_eq!(calls[0].1["model"], "wire");
        let tools = calls[0].1["tools"].as_array().expect("provider tools");
        assert_eq!(tools.len(), 1);
        assert!(tools[0].to_string().contains("calculate"));

        assert_eq!(observed, OUTBOUND_EXECUTION, "{protocol}");
    }
}

#[tokio::test]
async fn native_direct_requests_use_the_same_provider_outbound_graph() {
    let _home = LOCK.lock().await;
    let tool_parameters =
        json!({"type":"object","properties":{"x":{"type":"number"}},"required":["x"]});
    let cases = [
        (
            "responses",
            "/v1/responses",
            "/output/0/content/0/text",
            json!({"model":"client","input":"controlled input","tools":[{"type":"function","name":"calculate","parameters":tool_parameters}]}),
        ),
        (
            "openai_chat",
            "/v1/chat/completions",
            "/choices/0/message/content",
            json!({"model":"client","messages":[{"role":"user","content":"controlled input"}],"tools":[{"type":"function","function":{"name":"calculate","parameters":tool_parameters}}]}),
        ),
        (
            "anthropic",
            "/v1/messages",
            "/content/0/text",
            json!({"model":"client","max_tokens":32,"messages":[{"role":"user","content":"controlled input"}],"tools":[{"name":"calculate","input_schema":tool_parameters}]}),
        ),
        (
            "gemini",
            "/v1beta/models/client:generateContent",
            "/candidates/0/content/parts/0/text",
            json!({"contents":[{"role":"user","parts":[{"text":"controlled input"}]}],"tools":[{"functionDeclarations":[{"name":"calculate","parameters":tool_parameters}]}]}),
        ),
    ];
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .unwrap();
    for (protocol, endpoint, text_path, payload) in cases {
        let entry = Entry::start_with_protocol_and_pools_mode(
            "active_queue",
            0,
            "tail",
            protocol,
            &["A", "B"],
            None,
            false,
            FixtureOptions {
                direct_samples: true,
                ..FixtureOptions::default()
            },
        )
        .await;
        let response = client
            .post(format!("{}{endpoint}", entry.base))
            .header("x-session-id", "native-provider-operator")
            .json(&payload)
            .send()
            .await
            .unwrap();
        let status = response.status();
        let reply: Value = response.json().await.unwrap();
        let observed = if protocol == "responses" {
            outbound_execution(&entry).await
        } else {
            direct_outbound_execution(&entry, protocol, endpoint).await
        };
        let calls = entry.state.script.lock().unwrap().calls.clone();
        entry.stop().await;

        assert_eq!(status, StatusCode::OK, "{protocol}: {reply}");
        assert_eq!(
            reply.pointer(text_path),
            Some(&json!("A")),
            "{protocol}: {reply}"
        );
        assert_eq!(calls.len(), 1, "{protocol}");
        assert_eq!(calls[0].0, "A");
        if protocol == "gemini" {
            assert!(calls[0].1.get("model").is_none());
        } else {
            assert_eq!(calls[0].1["model"], "wire");
        }
        assert!(
            calls[0].1["tools"].to_string().contains("calculate"),
            "{protocol}: {:?}",
            calls[0].1
        );
        assert_eq!(observed, OUTBOUND_EXECUTION, "{protocol}");
    }
}

#[tokio::test]
async fn responses_http_preplan_preserves_selected_history() {
    let _home = LOCK.lock().await;
    let entry = Entry::start_with_protocol_and_pools_mode(
        "active_queue",
        0,
        "tail",
        "responses",
        &["A", "B"],
        None,
        false,
        FixtureOptions {
            snapshots: true,
            ..FixtureOptions::default()
        },
    )
    .await;
    let history = json!([
        {"role":"user","content":"calculate 7"},
        {"type":"function_call","call_id":"call_preplan","name":"calculate","arguments":"{\"x\":7}"},
        {"type":"function_call_output","call_id":"call_preplan","output":"7"},
        {"role":"user","content":"retain the result"}
    ]);
    let response = reqwest::Client::new()
        .post(format!("{}/v1/responses", entry.base))
        .header("x-session-id", "preplan-native-ingress")
        .json(&json!({"model":"client","input":history,"stream":false,
            "tools":[{"type":"function","name":"calculate","parameters":{"type":"object","properties":{"x":{"type":"number"}}}}]}))
        .send().await.unwrap();
    let status = response.status();
    let reply: Value = response.json().await.unwrap();
    let snapshots: Value = reqwest::get(format!("{}/_routecodex/debug/snapshots", entry.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let nodes: Vec<_> = snapshots["snapshots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|snapshot| snapshot["node_id"].as_str())
        .map(str::to_owned)
        .collect();
    let calls = entry.state.script.lock().unwrap().calls.clone();
    entry.stop().await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "A");
    assert_eq!(calls[0].1["model"], "wire");
    assert_eq!(calls[0].1["input"], history);
    for node in [
        "V3Req04StandardizedResponses",
        "V3Router05RequestClassified",
        "V3Router07OpaqueTargetHitOnce",
    ] {
        assert_eq!(
            nodes
                .iter()
                .filter(|actual| actual.as_str() == node)
                .count(),
            1,
            "{node} must execute once: {nodes:?}"
        );
    }
}
