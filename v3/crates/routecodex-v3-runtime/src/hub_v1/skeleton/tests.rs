use super::request_outbound_format::{
    build_v3_openai_chat_standard_request_from_chat_canonical_recording,
    build_v3_openai_responses_standard_request_for_selected_target_with_drops,
    project_outbound_payload_for_target_protocol_with_drops, V3OutboundTargetProtocol,
};
use super::*;
use serde_json::json;

fn build_v3_openai_chat_provider_payload_from_responses_payload(
    payload: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    super::responses_openai_codec::build_v3_chat_canonical_request_from_responses_payload(payload)
}

#[test]
fn responses_reasoning_fields_decode_to_independent_chat_fields() {
    let chat = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "gpt-test",
        "input": "reason",
        "reasoning": {
            "effort": "high",
            "summary": "concise",
            "context": "all_turns",
            "mode": "pro"
        },
        "metadata": {"user_id": "opaque-user"}
    }))
    .expect("declared Responses reasoning fields must decode into Chat semantics");

    assert_eq!(chat["reasoning_effort"], "high");
    assert_eq!(chat["reasoning_summary_policy"], "concise");
    assert_eq!(chat["reasoning_context_policy"], "all_turns");
    assert_eq!(chat["reasoning_mode"], "pro");
    assert_eq!(
        chat["routecodex_chat_extension"]["responses_request"]["metadata"],
        json!({"user_id":"opaque-user"})
    );
    assert!(chat.get("reasoning").is_none());
    assert!(chat.get("metadata").is_none());
}

#[test]
fn responses_deprecated_generate_summary_alias_requires_exact_match() {
    let chat = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "gpt-test",
        "input": "reason",
        "reasoning": {"summary": "detailed", "generate_summary": "detailed"}
    }))
    .expect("matching deprecated summary alias must decode once");
    assert_eq!(chat["reasoning_summary_policy"], "detailed");

    let error = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "gpt-test",
        "input": "reason",
        "reasoning": {"summary": "detailed", "generate_summary": "concise"}
    }))
    .expect_err("conflicting summary aliases must fail at inbound");
    assert!(error.contains("conflicts"), "{error}");
}

#[test]
fn responses_reasoning_rejects_anthropic_fields_in_openai_source_schema() {
    for reasoning in [
        json!({"budget_tokens": 2048}),
        json!({"thinking": {"type":"enabled", "budget_tokens":2048}}),
    ] {
        let error = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
            "model": "gpt-test",
            "input": "reason",
            "reasoning": reasoning
        }))
        .expect_err("undeclared Responses reasoning fields must fail at inbound");
        assert!(
            error.contains("Unsupported Responses reasoning field"),
            "{error}"
        );
    }
}

#[test]
fn openai_chat_function_tool_redacted_schema_placeholders_pass_through() {
    let payload = json!({
        "model": "glm-5.2",
        "messages": [{"role": "user", "content": "continue the coding task"}],
        "tools": [{
            "type": "function",
            "function": {
                "name": "exec_command",
                "parameters": {
                    "type": "object",
                    "properties": {"max_output_tokens": "[REDACTED]"}
                }
            }
        }]
    });

    let (wire, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &payload,
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .expect("proxy must not process the client schema placeholder");
    assert_eq!(
        wire["tools"][0]["function"]["parameters"]["properties"]["max_output_tokens"],
        "[REDACTED]"
    );
}

#[test]
fn openai_responses_function_tool_redacted_schema_placeholders_pass_through() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [{"role": "user", "content": "continue the coding task"}],
        "tools": [{
            "type": "function",
            "name": "create_goal",
            "parameters": {
                "type": "object",
                "properties": {"token_budget": "[REDACTED]"}
            }
        }]
    });

    let (wire, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&payload)
            .expect("proxy must not process the client schema placeholder");
    assert_eq!(
        wire["tools"][0]["parameters"]["properties"]["token_budget"],
        "[REDACTED]"
    );
}

#[test]
fn openai_chat_tool_search_drops_unmapped_builtin_field_and_projects_function() {
    let (wire, drops) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({
            "model": "glm-5.2",
            "messages": [{"role": "user", "content": "search"}],
            "tools": [{
                "type": "tool_search",
                "name": "tool_search",
                "parameters": "invalid"
            }]
        }),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .expect(
        "tool_search unmapped field must emit drop record and continue with function projection",
    );

    assert_eq!(wire["tools"][0]["type"], "function");
    assert_eq!(wire["tools"][0]["function"]["name"], "tool_search");
    assert!(
        drops.iter().any(|drop| drop.json_path == "$.tools[0].name"),
        "expected drop record for $.tools[0].name: {drops:?}"
    );
}

#[test]
fn openai_chat_stream_relay_requests_include_usage_when_client_does_not_set_stream_options() {
    let (provider, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({
            "model": "glm-5.2",
            "messages": [{"role": "user", "content": "report usage"}],
            "stream": true
        }),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .unwrap();

    assert_eq!(provider["stream"], json!(true));
    assert_eq!(
        provider["stream_options"],
        json!({"include_usage": true}),
        "OpenAI Chat streaming provider requests must ask upstream for final usage so V3 console usage is not unreported when the upstream supports streaming usage"
    );
}

#[test]
fn openai_chat_stream_relay_requests_preserve_explicit_stream_options() {
    let (provider, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({
            "model": "glm-5.2",
            "messages": [{"role": "user", "content": "report usage"}],
            "stream": true,
            "stream_options": {"include_usage": false}
        }),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .unwrap();

    assert_eq!(provider["stream_options"], json!({"include_usage": false}));
}

#[test]
fn openai_chat_provider_wire_consumes_registered_codex_client_metadata_as_local_context() {
    let (provider, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({
            "model": "glm-5.2",
            "messages": [{"role": "user", "content": "continue"}],
            "stream": true,
            "client_metadata": {
                "session_id": "client-session",
                "x-codex-turn-metadata": "{\"workspaces\":{\"/Volumes/extension/code\":{\"has_changes\":true}}}"
            }
        }),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .expect("registered Codex client metadata is local request context");

    assert!(
        provider.get("client_metadata").is_none(),
        "OpenAI Chat wire must not forward client_metadata: {provider}"
    );
    assert!(provider.get("metadata").is_none(), "{provider}");
}

#[test]
fn openai_responses_provider_wire_maps_chat_token_and_logprob_pairs() {
    let (provider, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&json!({
            "model": "responses-model",
            "messages": [{"role": "user", "content": "count tokens"}],
            "max_completion_tokens": 77,
            "max_tokens": 55,
            "logprobs": true,
            "top_logprobs": 4
        }))
        .unwrap();

    assert_eq!(provider["max_output_tokens"], json!(77));
    assert!(
        provider.get("max_completion_tokens").is_none(),
        "Responses provider wire must not emit Chat max_completion_tokens: {provider}"
    );
    assert!(
        provider.get("max_tokens").is_none(),
        "Responses provider wire must not emit non-spec max_tokens: {provider}"
    );
    assert_eq!(provider["top_logprobs"], json!(4));
    assert!(
        provider.get("logprobs").is_none(),
        "Responses provider wire has top_logprobs count but no Chat logprobs boolean: {provider}"
    );
}

#[test]
fn openai_responses_provider_wire_drops_top_logprobs_when_logprobs_disabled() {
    let (provider, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&json!({
            "model": "responses-model",
            "messages": [{"role": "user", "content": "count tokens"}],
            "logprobs": false,
            "top_logprobs": 4
        }))
        .unwrap();

    assert!(
        provider.get("top_logprobs").is_none(),
        "disabled Chat logprobs must not emit Responses top_logprobs: {provider}"
    );
    assert!(
        provider.get("logprobs").is_none(),
        "Chat logprobs boolean is not a Responses provider wire field: {provider}"
    );
}

#[test]
fn all_adjacent_builders_form_the_fixed_typed_topology() {
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        json!({"messages":[{"role":"user","content":"x"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let req02 = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01).unwrap();
    let req04 = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(req02);
    let req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        V3HubExecutionMode::Direct,
    );
    let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
        req05,
        V3HubTargetResolution::Routed,
        routecodex_v3_target::V3TargetCandidate {
            provider_id: "provider".into(),
            provider_type: "openai_chat".into(),
            interface_id: "default".into(),
            auth_alias: "primary".into(),
            model_id: "model".into(),
            wire_model: "wire-model".into(),
            visible_model_ids: vec!["model".into()],
            model_capabilities: vec!["text".into(), "tools".into()],
            web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens: None,
            context_token_estimate_scale_bps: 10_000,
            base_url: "http://127.0.0.1:1/v1".into(),
            responses_process: None,
            responses_transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: Default::default(),
            reasoning_effort: None,
            request_timeout_ms: 300_000,
            priority: 0,
            weight: 1,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
            is_local: false,
            supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
            cache_stable: true,
            concurrency_wait_until_slot: false,
            concurrency_backoff_ladder_ms: None,
            compatibility_profile: None,
            headers: Default::default(),
            env_name: Some("V3_TEST_KEY".into()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["test".into()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "test".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: false,
            path: vec!["provider".into()],
        },
    );
    let req07 = build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(
        req06,
        V3HubProviderWireProtocol::OpenAiChat,
    )
    .expect("Node06 standard projection must succeed for test fixture");
    build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07).unwrap();

    let resp01 = build_v3_provider_resp_inbound_01_raw(
        json!({"output":"x"}),
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        V3HubExecutionMode::Direct,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let resp_compat =
        build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01).unwrap();
    let resp02 = build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(resp_compat).unwrap();
    build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02(resp02);
}

#[test]
fn relay_json_response_graph_returns_frame_output_and_propagates_frame_errors() {
    use super::relay_runtime_core::{run_v3_relay_response_json_graph, V3RelayResponseGraphInput};

    for frame_error in [None, Some("JSON finalization failed explicitly")] {
        let raw = build_v3_provider_resp_inbound_01_raw(
            json!({"id": "resp_frame", "status": "completed", "output": []}),
            V3HubEntryProtocol::Responses,
            V3HubProviderWireProtocol::Responses,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let mut trace = Vec::new();
        let result = run_v3_relay_response_json_graph(
            V3RelayResponseGraphInput::Raw(raw),
            &mut trace,
            build_v3_hub_resp_inbound_02_from_provider_resp_compat_02,
            |normalized| {
                Ok(build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02(normalized))
            },
            |payload| Ok(json!({"projected_id": payload["id"]})),
            move |payload| match frame_error {
                Some(error) => Err(error.to_string()),
                None => Ok(json!({"framed_id": payload["projected_id"]})),
            },
            |error| error.reason,
            |error| error,
        );
        if let Some(error) = frame_error {
            assert!(result.unwrap_err().contains(error));
            assert_eq!(trace.last(), Some(&"V3HubRespOutbound05ClientSemantic"));
        } else {
            assert_eq!(result.unwrap(), json!({"framed_id": "resp_frame"}));
            assert_eq!(trace.last(), Some(&"V3ServerRespOutbound06ClientFrame"));
        }
    }
}

#[test]
fn direct_req_compat_projects_chat_to_selected_provider_protocol() {
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        json!({"messages":[{"role":"user","content":"direct"}],"tools":[{"type":"tool_search","name":"tool_search"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let req02 = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01).unwrap();
    let req04 = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(req02);
    let req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        V3HubExecutionMode::Direct,
    );
    let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
        req05,
        V3HubTargetResolution::Routed,
        routecodex_v3_target::V3TargetCandidate {
            provider_id: "provider".into(),
            provider_type: "responses".into(),
            interface_id: "default".into(),
            auth_alias: "primary".into(),
            model_id: "model".into(),
            wire_model: "wire-model".into(),
            visible_model_ids: vec!["model".into()],
            model_capabilities: vec!["text".into(), "tools".into()],
            web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens: None,
            context_token_estimate_scale_bps: 10_000,
            base_url: "http://127.0.0.1:1/v1".into(),
            responses_process: None,
            responses_transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: Default::default(),
            reasoning_effort: None,
            request_timeout_ms: 300_000,
            priority: 0,
            weight: 1,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
            is_local: false,
            supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
            cache_stable: true,
            concurrency_wait_until_slot: false,
            concurrency_backoff_ladder_ms: None,
            compatibility_profile: None,
            headers: Default::default(),
            env_name: Some("V3_TEST_KEY".into()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["test".into()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "test".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: false,
            path: vec!["provider".into()],
        },
    );
    let req07 = build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(
        req06,
        V3HubProviderWireProtocol::Responses,
    )
    .expect("Node06 standard projection must succeed for test fixture");
    let req_compat = build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07).unwrap();
    let payload = req_compat.provider_semantic_payload();
    assert!(
        payload
            .get("input")
            .and_then(serde_json::Value::as_array)
            .is_some(),
        "direct selected mode must project adjacent Chat payload to selected Responses provider protocol: {payload}"
    );
    assert!(
        payload.get("messages").is_none(),
        "direct selected mode must not cross-node pass Chat payload into Responses provider wire: {payload}"
    );
    assert_eq!(payload["tools"][0]["type"], "tool_search");
}

#[test]
fn provider_req_compat_loads_selected_target_profile() {
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "MiniMax-M3",
            "input": [{"role": "user", "content": "hi"}]
        }),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let req02 = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01).unwrap();
    let req04 = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(req02);
    let req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        V3HubExecutionMode::Relay,
    );
    let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
        req05,
        V3HubTargetResolution::Routed,
        routecodex_v3_target::V3TargetCandidate {
            provider_id: "minimax".into(),
            provider_type: "anthropic".into(),
            interface_id: "default".into(),
            auth_alias: "key1".into(),
            model_id: "MiniMax-M3".into(),
            wire_model: "MiniMax-M3".into(),
            visible_model_ids: vec!["MiniMax-M3".into()],
            model_capabilities: vec!["text".into(), "tools".into()],
            web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens: None,
            context_token_estimate_scale_bps: 10_000,
            base_url: "http://127.0.0.1:1/v1".into(),
            responses_process: None,
            responses_transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: Default::default(),
            reasoning_effort: None,
            request_timeout_ms: 300_000,
            priority: 0,
            weight: 1,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
            is_local: false,
            supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
            cache_stable: true,
            concurrency_wait_until_slot: false,
            concurrency_backoff_ladder_ms: None,
            compatibility_profile: Some("chat:minimax".into()),
            headers: Default::default(),
            env_name: Some("V3_TEST_KEY".into()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["test".into()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "test".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: false,
            path: vec!["provider".into()],
        },
    );
    let req07 = build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(
        req06,
        V3HubProviderWireProtocol::Responses,
    )
    .expect("Node06 standard projection must succeed for test fixture");
    let req_compat = build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07).unwrap();
    assert_eq!(req_compat.profile().as_str(), "chat:minimax");
}

#[test]
fn bug03df769_business_aliases_are_preserved_recursively() {
    for key in [
        "routecodexInternal",
        "routeHint",
        "metadataCenter",
        "__metadataCenter",
        "runtimeControl",
        "requestTruth",
        "providerRuntime",
        "continuationOwner",
        "routeSelection",
        "retryExclusionSet",
        "selectedTarget",
        "opaqueTarget",
        "resumeMeta",
        "servertoolState",
        "errorChain",
        "nodeTrace",
        "capturedChatRequest",
        "entryOriginRequest",
        "requestSemantics",
        "responsesRequestContext",
        "__raw_request_body",
        "__rt",
        "__rccDryRunSerialized",
        "requestCapabilities",
        "requiredCapabilities",
        "modelCapabilities",
        "selectionPlan",
    ] {
        let payload = json!({
            "input": [{
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "keep"
                }],
                key: {"internal": true}
            }]
        });
        let (projected, _) = project_outbound_payload_for_target_protocol_with_drops(
            &payload,
            V3OutboundTargetProtocol::OpenAiResponses,
        )
        .expect("field spelling is not control provenance");
        assert_eq!(projected["input"], payload["input"], "{key}");
    }
}

#[test]
fn protocol_data_fields_are_not_misclassified_as_routecodex_control() {
    let payload = json!({
        "metadata": {"client": "kept"},
        "client_metadata": {"session_id": "client-owned"},
        "x-codex-client-field": true,
        "tools": [{
            "type": "function",
            "name": "multi_agent_v1.spawn_agent",
            "namespace": "multi_agent_v1"
        }],
        "input": [{
            "type": "custom_tool_call",
            "call_id": "call_client_1",
            "name": "multi_agent_v1.spawn_agent",
            "namespace": "multi_agent_v1"
        }]
    });
    let (projected, _) = project_outbound_payload_for_target_protocol_with_drops(
        &payload,
        V3OutboundTargetProtocol::OpenAiResponses,
    )
    .expect("client metadata remains business data");
    assert_eq!(projected["metadata"], payload["metadata"]);
}

#[test]
fn responses_inbound_preserves_reasoning_summary_and_tool_context_without_wire_signature() {
    let request = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "client-responses",
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "inspect the cwd"}]
            },
            {
                "type": "reasoning",
                "id": "reasoning-1",
                "summary": [{"type": "summary_text", "text": "Need to inspect cwd first."}],
                "encrypted_content": "opaque-reasoning"
            },
            {
                "type": "function_call",
                "id": "fc-1",
                "call_id": "call-1",
                "name": "exec_command",
                "arguments": "{\"cmd\":\"pwd\"}"
            },
            {
                "type": "function_call_output",
                "call_id": "call-1",
                "output": "/tmp"
            }
        ]
    }))
    .expect("Responses reasoning must normalize into Chat with its signature association");

    let messages = request["messages"]
        .as_array()
        .expect("OpenAI Chat request messages");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(
        messages[0]["content"],
        json!([{"type":"text","text":"inspect the cwd"}])
    );
    assert_eq!(messages[1]["role"], "assistant");
    assert_eq!(
        messages[1]["reasoning_content"],
        "Need to inspect cwd first."
    );
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call-1");
    assert_eq!(messages[2]["role"], "tool");
    assert_eq!(messages[2]["tool_call_id"], "call-1");
    assert_eq!(messages[2]["content"], "/tmp");
    assert_eq!(
        messages[1]["routecodex_chat_extension"]["responses_reasoning_encrypted_content"],
        "opaque-reasoning"
    );
    let (wire, _) =
        super::request_outbound_format::build_v3_openai_chat_standard_request_from_chat_canonical_recording(
            &request,
            &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
        )
        .expect("canonical Chat must project to the provider wire");
    let serialized = serde_json::to_string(&wire).expect("OpenAI Chat provider wire JSON");
    assert!(!serialized.contains("opaque-reasoning"));
    assert!(!serialized.contains("routecodex_chat_extension"));
    assert!(!serialized.contains("summary_text"));
}

#[test]
fn openai_chat_request_encoding_preserves_reasoning_content_on_assistant_tool_call() {
    let request = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "client-responses",
        "input": [{
            "type": "function_call",
            "id": "fc-2",
            "call_id": "call-2",
            "name": "exec_command",
            "arguments": "{\"cmd\":\"ls\"}",
            "reasoning_content": "Need to inspect the directory before answering."
        }]
    }))
    .expect("Responses function_call must encode into OpenAI Chat");

    assert_eq!(
        request["messages"][0]["reasoning_content"],
        "Need to inspect the directory before answering."
    );
    assert_eq!(request["messages"][0]["tool_calls"][0]["id"], "call-2");
}

#[test]
fn openai_responses_request_encoding_preserves_assistant_reasoning_before_tool_call() {
    let (request, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&json!({
            "model": "client-responses",
            "messages": [{
                "role": "assistant",
                "content": "",
                "reasoning_content": "Need lookup",
                "tool_calls": [{
                    "id": "call-2",
                    "type": "function",
                    "function": {
                        "name": "lookup",
                        "arguments": "{\"q\":\"alpha\"}"
                    }
                }]
            }]
        }))
        .expect("assistant reasoning plus tool call must encode into Responses wire");

    assert_eq!(request["input"][0]["type"], "reasoning");
    assert_eq!(
        request["input"][0]["summary"],
        json!([{"type":"summary_text","text":"Need lookup"}])
    );
    assert_eq!(request["input"][1]["type"], "function_call");
    assert_eq!(request["input"][1]["call_id"], "call-2");
}

#[test]
fn openai_chat_request_encoding_maps_assistant_reasoning_blocks_to_reasoning_content() {
    let request = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "client-responses",
        "input": [{
            "type": "message",
            "role": "assistant",
            "content": [{
                "type": "reasoning_text",
                "text": "I should verify the result before returning."
            }]
        }]
    }))
    .expect("assistant Responses reasoning block must encode into OpenAI Chat");

    assert_eq!(request["messages"][0]["role"], "assistant");
    assert_eq!(request["messages"][0]["content"], json!([]));
    assert_eq!(
        request["messages"][0]["reasoning_content"],
        "I should verify the result before returning."
    );
}

#[test]
fn native_search_history_keeps_order_without_fabricating_tool_call_ids() {
    let request = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "gpt-5.5",
        "input": [
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "prefix"}]
            },
            {
                "type": "web_search_call",
                "status": "failed",
                "action": {
                    "type": "search",
                    "query": "微信小程序 发布 流程 上传 审核 发布 官方 文档",
                    "queries": [
                        "微信小程序 发布 流程 上传 审核 发布 官方 文档",
                        "微信小程序 服务器域名 request合法域名 官方 文档"
                    ]
                }
            },
            {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "continue"}]
            },
            {
                "type": "web_search_call",
                "status": "failed",
                "action": {
                    "type": "search",
                    "query": "site:developers.weixin.qq.com miniprogram 发布 审核 上传"
                }
            }
        ]
    }))
    .expect("live 5555-like web_search_call history must project");

    let messages = request["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 4, "{request}");
    for position in [1, 3] {
        let extension = &messages[position]["routecodex_chat_extension"];
        assert_eq!(extension["responses_tool_input_order"], position);
        assert_eq!(
            extension["responses_native_search_item"]["type"],
            "web_search_call"
        );
        assert!(extension["responses_native_search_item"]
            .get("id")
            .is_none());
        assert!(messages[position].get("tool_calls").is_none());
    }
}

#[test]
fn anthropic_outbound_strips_responses_only_reasoning_policy_fields_without_failing() {
    // Codex 10000 `/v1/responses` 入口命中 anthropic 兼容 provider（如 minimax_anthropic）
    // 时，responses_openai_codec 会把 Responses `reasoning.context/mode/include_thoughts`
    // 落到 chat canonical body。这些字段在 anthropic 出站白名单允许通过，但 anthropic
    // 出站 codec 二次硬护栏会把它们当 unmapped fail-fast。本测试要求改为：strip 字段、
    // 不报错、不进 provider wire、不进 response payload，只走一次 side-channel 诊断。
    let chat = json!({
        "model": "MiniMax-M3",
        "messages": [{"role": "user", "content": "hi"}],
        "reasoning_effort": "medium",
        "reasoning_context_policy": "all_turns",
        "reasoning_mode": "standard",
        "reasoning_include_thoughts": true,
    });

    let wire = encode_v3_responses_semantic_as_anthropic_request(chat)
        .expect("responses-only reasoning policy fields must be stripped, not failed");

    let wire_object = wire.as_object().expect("wire must be an object");
    assert!(
        !wire_object.contains_key("reasoning_context_policy"),
        "reasoning_context_policy must be stripped from anthropic wire: {wire}"
    );
    assert!(
        !wire_object.contains_key("reasoning_mode"),
        "reasoning_mode must be stripped from anthropic wire: {wire}"
    );
    assert!(
        !wire_object.contains_key("reasoning_include_thoughts"),
        "reasoning_include_thoughts must be stripped from anthropic wire: {wire}"
    );
    assert_eq!(wire_object["model"], json!("MiniMax-M3"));
    assert!(
        wire_object["messages"].is_array(),
        "messages must remain projected to anthropic wire"
    );
}

#[test]
fn responses_reasoning_summary_survives_chat_canonical_round_trip_before_tool_output() {
    // 复现 opencode-go/Console Go 400 `reasoning_text must be passed back`：
    // 客户端回传 reasoning item 只携带 summary（content=null、encrypted_content=null），
    // 后面紧跟 assistant 文本消息与 function_call。chat canonical 阶段必须把
    // summary 投影为 assistant message 的 reasoning_content，再从 Responses wire
    // 重建时原样带回 reasoning.summary，禁止变成空 reasoning。
    let input = json!([
        {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "continue"}]},
        {
            "type": "reasoning",
            "id": "item_rsn_1",
            "summary": [{"type": "summary_text", "text": "**Deciding skill activation and compliance**"}],
            "encrypted_content": null,
            "content": null
        },
        {
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "I will read the skill first."}]
        },
        {
            "type": "function_call",
            "id": "item_fc_1",
            "call_id": "call_1",
            "name": "exec_command",
            "arguments": "{\"cmd\":\"cat SKILL.md\"}"
        },
        {
            "type": "function_call_output",
            "call_id": "call_1",
            "output": "skill body"
        }
    ]);
    let canonical = build_v3_openai_chat_provider_payload_from_responses_payload(&json!({
        "model": "gpt-5.5",
        "input": input,
        "reasoning": {"effort": "high", "summary": "detailed"}
    }))
    .expect("reasoning summary must canonicalize into Chat");
    let assistant = canonical["messages"]
        .as_array()
        .expect("canonical messages")
        .iter()
        .find(|message| message.get("tool_calls").is_some())
        .expect("assistant tool message must exist");
    assert_eq!(
        assistant["reasoning_content"], "**Deciding skill activation and compliance**",
        "summary must project into assistant reasoning_content before tool call"
    );

    let (rebuilt, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&canonical)
            .expect("Chat canonical must rebuild into Responses wire");
    let rebuilt_reasoning = rebuilt["input"]
        .as_array()
        .expect("rebuilt input")
        .iter()
        .filter(|item| item.get("type") == Some(&json!("reasoning")))
        .collect::<Vec<_>>();
    assert_eq!(
        rebuilt_reasoning.len(),
        1,
        "rebuild must keep the reasoning item"
    );
    assert_eq!(
        rebuilt_reasoning[0]["summary"],
        json!([{"type": "summary_text", "text": "**Deciding skill activation and compliance**"}]),
        "rebuild must carry the full summary as plaintext for the next wire"
    );
}

fn v3_output_cap_test_candidate(
    provider_type: &'static str,
    _entry_protocol: V3HubEntryProtocol,
    declared_max_tokens: Option<u64>,
) -> routecodex_v3_target::V3TargetCandidate {
    routecodex_v3_target::V3TargetCandidate {
        provider_id: "provider".into(),
        interface_id: "default".into(),
        provider_type: provider_type.into(),
        auth_alias: "primary".into(),
        model_id: "model".into(),
        wire_model: "wire-model".into(),
        visible_model_ids: vec!["model".into()],
        model_capabilities: vec!["text".into(), "tools".into()],
        web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
        model_availability: None,
        max_context_tokens: None,
        max_tokens: declared_max_tokens,
        context_token_estimate_scale_bps: 10_000,
        base_url: "http://127.0.0.1:1/v1".into(),
        responses_process: None,
        responses_transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
        websocket_v2_url: None,
        provider_request_cleanup: Default::default(),
        reasoning_effort: None,
        request_timeout_ms: 300_000,
        priority: 0,
        weight: 1,
        sse_first_frame_timeout_ms: None,
        initial_concurrency_budget: 8,
        concurrency_acquire_timeout_ms: 60_000,
        is_local: false,
        supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
        cache_stable: true,
        concurrency_wait_until_slot: false,
        concurrency_backoff_ladder_ms: None,
        compatibility_profile: None,
        headers: Default::default(),
        env_name: Some("V3_TEST_KEY".into()),
        token_file: None,
        secret_file: None,
        secret_key: None,
        api_key: None,
        oauth_declaration: None,
        required_capabilities: Vec::new(),
        pool_ids: vec!["test".into()],
        occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
            pool_id: "test".into(),
            tier_index: 0,
            plan_index: 0,
        }],
        default_pool_member: false,
        path: vec!["provider".into()],
    }
}

fn project_v3_output_cap_wire(
    client_payload: serde_json::Value,
    entry_protocol: V3HubEntryProtocol,
    provider_protocol: V3HubProviderWireProtocol,
    declared_max_tokens: Option<u64>,
) -> serde_json::Value {
    let wire_model = match provider_protocol {
        V3HubProviderWireProtocol::OpenAiChat => "openai_chat",
        V3HubProviderWireProtocol::Responses => "responses",
        V3HubProviderWireProtocol::Anthropic => "anthropic",
        V3HubProviderWireProtocol::Gemini => "gemini",
        V3HubProviderWireProtocol::OpenAiImages => "openai_images",
    };
    let req01 = build_v3_hub_req_inbound_01_client_raw(
        client_payload,
        entry_protocol,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let req02 = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(req01).unwrap();
    let req04 = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(req02);
    let req05 = build_v3_hub_req_execution_05_from_v3_hub_req_chat_process_04(
        req04,
        V3HubExecutionMode::Relay,
    );
    let req06 = build_v3_hub_req_target_06_from_v3_hub_req_execution_05(
        req05,
        V3HubTargetResolution::Routed,
        v3_output_cap_test_candidate(wire_model, entry_protocol, declared_max_tokens),
    );
    let req07 = build_v3_hub_req_outbound_07_from_v3_hub_req_target_06(req06, provider_protocol)
        .expect("Node06 standard projection must succeed for test fixture");
    build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07)
        .expect("provider compat projection must succeed")
        .provider_semantic_payload()
        .clone()
}

#[test]
fn provider_req_compat_projects_declared_output_cap_when_client_sent_none() {
    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Responses,
        Some(20_000),
    );
    assert_eq!(
        wire["max_output_tokens"],
        json!(20_000),
        "declared provider cap must be projected on the Responses wire: {wire}"
    );
    assert!(wire.get("max_completion_tokens").is_none());
    assert!(wire.get("max_tokens").is_none());

    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::OpenAiChat,
        Some(20_000),
    );
    assert_eq!(
        wire["max_completion_tokens"],
        json!(20_000),
        "declared provider cap must be projected on the OpenAI Chat wire: {wire}"
    );
    assert!(wire.get("max_tokens").is_none());
    assert!(wire.get("max_output_tokens").is_none());

    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Anthropic,
        Some(20_000),
    );
    assert_eq!(
        wire["max_tokens"],
        json!(20_000),
        "declared provider cap must be projected on the Anthropic wire: {wire}"
    );

    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}]}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Gemini,
        Some(20_000),
    );
    assert_eq!(
        wire["generationConfig"]["maxOutputTokens"],
        json!(20_000),
        "declared provider cap must be projected on the Gemini wire: {wire}"
    );
}

#[test]
fn provider_req_compat_keeps_client_output_cap_over_declared_cap() {
    // Every Responses alias a client can send must win over the declared cap and
    // must not be joined by a second alias.
    for alias in ["max_output_tokens", "max_completion_tokens", "max_tokens"] {
        let _client_payload = serde_json::Map::new();
        let mut client_payload = json!({"messages":[{"role":"user","content":"hi"}]});
        client_payload[alias] = json!(64);
        let wire = project_v3_output_cap_wire(
            client_payload,
            V3HubEntryProtocol::OpenAiChat,
            V3HubProviderWireProtocol::Responses,
            Some(20_000),
        );
        assert_eq!(
            wire["max_output_tokens"],
            json!(64),
            "client Responses alias {alias} must win over the declared cap: {wire}"
        );
        assert!(
            wire.get("max_completion_tokens").is_none(),
            "a client Responses cap must not gain a second alias ({alias}): {wire}"
        );
        assert!(
            wire.get("max_tokens").is_none(),
            "a client Responses cap must not gain a second alias ({alias}): {wire}"
        );
    }

    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}], "max_completion_tokens": 64}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::OpenAiChat,
        Some(20_000),
    );
    assert_eq!(
        wire["max_completion_tokens"],
        json!(64),
        "client OpenAI Chat cap must win over the declared cap: {wire}"
    );

    let wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}], "max_tokens": 64}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Anthropic,
        Some(20_000),
    );
    assert_eq!(
        wire["max_tokens"],
        json!(64),
        "client Anthropic cap must win over the declared cap: {wire}"
    );
}

#[test]
fn provider_req_compat_does_not_inject_output_cap_without_declaration() {
    for protocol in [
        (
            V3HubProviderWireProtocol::Responses,
            vec!["max_output_tokens", "max_completion_tokens", "max_tokens"],
        ),
        (
            V3HubProviderWireProtocol::OpenAiChat,
            vec!["max_completion_tokens", "max_tokens", "max_output_tokens"],
        ),
        (V3HubProviderWireProtocol::Anthropic, vec!["max_tokens"]),
        (V3HubProviderWireProtocol::Gemini, vec!["maxOutputTokens"]),
    ] {
        let wire = project_v3_output_cap_wire(
            json!({"messages":[{"role":"user","content":"hi"}]}),
            V3HubEntryProtocol::OpenAiChat,
            protocol.0,
            None,
        );
        for field in protocol.1 {
            assert!(
                wire.get(field).is_none(),
                "no provider-declared cap means no injected {field} on {:?} wire: {wire}",
                protocol.0
            );
        }
    }
}

#[test]
fn provider_req_compat_leaves_existing_gemini_generation_config_untouched() {
    let (chat_payload, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({"messages":[{"role":"user","content":"hi"}]}),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .expect("chat canonical projection must succeed");
    let (mut payload, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&chat_payload)
            .expect("responses projection must succeed");
    payload["generationConfig"] = json!({"maxOutputTokens": 123});
    let selected =
        v3_output_cap_test_candidate("gemini", V3HubEntryProtocol::OpenAiChat, Some(20_000));

    let (wire, _) = apply_v3_provider_req_compat_to_provider_payload(
        payload,
        &selected,
        V3HubProviderWireProtocol::Gemini,
        &V3ProviderCompatProfileId::Passthrough,
    )
    .expect("a pre-existing generationConfig must not make the provider request fail");

    assert_eq!(
        wire["generationConfig"]["maxOutputTokens"],
        json!(123),
        "a pre-existing generationConfig.maxOutputTokens must not be replaced by the declared cap: {wire}"
    );
}

#[test]
fn provider_req_compat_clamps_client_output_cap_above_declared_cap() {
    for alias in ["max_output_tokens", "max_completion_tokens", "max_tokens"] {
        let mut client_payload = json!({"messages":[{"role":"user","content":"hi"}]});
        client_payload[alias] = json!(128_000);
        let wire = project_v3_output_cap_wire(
            client_payload,
            V3HubEntryProtocol::OpenAiChat,
            V3HubProviderWireProtocol::Responses,
            Some(32_768),
        );
        assert_eq!(
            wire["max_output_tokens"],
            json!(32_768),
            "client Responses alias {alias} above declared cap must be clamped: {wire}"
        );
        assert!(wire.get("max_completion_tokens").is_none());
        assert!(wire.get("max_tokens").is_none());
    }

    let chat_wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}], "max_completion_tokens": 128_000}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::OpenAiChat,
        Some(32_768),
    );
    assert_eq!(chat_wire["max_completion_tokens"], json!(32_768));

    let anthropic_wire = project_v3_output_cap_wire(
        json!({"messages":[{"role":"user","content":"hi"}], "max_tokens": 128_000}),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Anthropic,
        Some(32_768),
    );
    assert_eq!(anthropic_wire["max_tokens"], json!(32_768));

    let (chat_payload, _) = build_v3_openai_chat_standard_request_from_chat_canonical_recording(
        &json!({"messages":[{"role":"user","content":"hi"}]}),
        &crate::projection_drop_log::V3ProjectionDropContext::disabled(),
    )
    .expect("chat canonical projection must succeed");
    let (mut gemini_payload, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&chat_payload)
            .expect("responses projection must succeed");
    gemini_payload["generationConfig"] = json!({"temperature": 0.4, "maxOutputTokens": 128_000});
    let selected =
        v3_output_cap_test_candidate("gemini", V3HubEntryProtocol::OpenAiChat, Some(32_768));
    let (gemini_wire, _) = apply_v3_provider_req_compat_to_provider_payload(
        gemini_payload,
        &selected,
        V3HubProviderWireProtocol::Gemini,
        &V3ProviderCompatProfileId::Passthrough,
    )
    .expect("gemini clamp must succeed");
    assert_eq!(
        gemini_wire["generationConfig"]["maxOutputTokens"],
        json!(32_768)
    );
    assert_eq!(gemini_wire["generationConfig"]["temperature"], json!(0.4));
}
