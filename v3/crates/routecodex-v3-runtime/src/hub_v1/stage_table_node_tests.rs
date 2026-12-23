use super::*;
use serde_json::{json, Value};

fn responses_chat(payload: &Value) -> Value {
    responses_openai_codec::build_v3_chat_canonical_request_from_responses_payload(payload)
        .expect("Responses request inbound stage table must project canonical Chat")
}

fn openai_chat_entry(payload: Value) -> V3HubReqInbound02Normalized {
    let raw = build_v3_hub_req_inbound_01_client_raw(
        payload,
        V3HubEntryProtocol::OpenAiChat,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("OpenAI Chat inbound must succeed")
}

#[test]
fn black_box_responses_request_inbound_table_preserves_business_fields_and_projects_declared_rows()
{
    let chat = responses_chat(&json!({
        "model": "gpt-test",
        "input": [
            {"type": "message", "role": "user", "content": "hello"}
        ],
        "instructions": "be concise",
        "previous_response_id": "resp_prev",
        "metadata": {"tenant": "opaque"},
        "client_metadata": {"client": "opaque"},
        "prompt_cache_key": "pk",
        "store": true,
        "text": {"format": {"type": "text"}},
        "max_output_tokens": 64,
        "top_logprobs": 2,
        "temperature": 0.25,
        "reasoning": {"effort": "high", "summary": "auto"},
        "unknown_business_field": {"must": "survive"}
    }));

    assert_eq!(chat["model"], "gpt-test");
    assert_eq!(chat["messages"].as_array().unwrap().len(), 2);
    assert_eq!(chat["messages"][0]["role"], "system");
    assert_eq!(chat["messages"][1]["content"], "hello");
    assert_eq!(chat["max_completion_tokens"], 64);
    assert_eq!(chat["top_logprobs"], 2);
    assert_eq!(chat["logprobs"], true);
    assert_eq!(chat["temperature"], 0.25);
    assert_eq!(chat["reasoning_effort"], "high");
    assert_eq!(
        chat["routecodex_chat_extension"]["responses_request"]["metadata"],
        json!({"tenant": "opaque"})
    );
    assert_eq!(
        chat["routecodex_chat_extension"]["responses_request"]["client_metadata"],
        json!({"client": "opaque"})
    );
    assert_eq!(
        chat["routecodex_chat_extension"]["responses_request"]["prompt_cache_key"],
        "pk"
    );
    assert_eq!(chat["unknown_business_field"], json!({"must": "survive"}));
    for consumed in [
        "input",
        "instructions",
        "previous_response_id",
        "metadata",
        "client_metadata",
        "prompt_cache_key",
        "store",
        "text",
        "max_output_tokens",
        "reasoning",
    ] {
        assert!(
            chat.get(consumed).is_none(),
            "consumed field {consumed} must be dropped: {chat}"
        );
    }
}

#[test]
fn black_box_gemini_request_inbound_node_uses_stage_table() {
    let chat = build_v3_chat_canonical_request_from_gemini_payload(&json!({
        "model": "gemini-test",
        "contents": [{"role": "user", "parts": [{"text": "hello"}]}],
        "generationConfig": {"temperature": 0.4, "maxOutputTokens": 32}
    }))
    .expect("Gemini request inbound stage table must project canonical Chat");
    assert_eq!(chat["model"], "gemini-test");
    assert_eq!(chat["messages"][0]["content"][0]["text"], "hello");
    assert_eq!(chat["temperature"], 0.4);
    assert_eq!(chat["max_completion_tokens"], 32);
}

#[test]
fn black_box_request_process_node_applies_wildcard_rows_for_chat_and_responses() {
    let chat =
        build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(openai_chat_entry(json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 11
        })));
    assert_eq!(chat.previous.payload()["max_completion_tokens"], 11);
    assert!(chat.previous.payload().get("max_tokens").is_none());

    let raw = build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "m",
            "input": "hi",
            "max_tokens": 22
        }),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let responses = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("Responses inbound must succeed");
    let processed = build_v3_hub_req_chat_process_04_from_v3_hub_req_inbound_02(responses);
    assert_eq!(processed.previous.payload()["max_completion_tokens"], 22);
    assert!(processed.previous.payload().get("max_tokens").is_none());
}

#[test]
fn black_box_response_process_node_normalizes_usage_aliases() {
    let raw = build_v3_provider_resp_inbound_01_raw(
        json!({
            "id": "chatcmpl_1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13}
        }),
        V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::OpenAiChat,
        V3HubExecutionMode::Relay,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(raw)
        .expect("provider response compat must succeed");
    let inbound = build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat)
        .expect("response inbound must normalize");
    let processed = build_v3_hub_resp_chat_process_03_from_v3_hub_resp_inbound_02(inbound);
    let usage = &processed.provider_payload()["usage"];
    assert_eq!(usage["input_tokens"], 9);
    assert_eq!(usage["output_tokens"], 4);
}

#[test]
fn black_box_response_outbound_openai_chat_node_uses_stage_table() {
    let projected = project_v3_openai_chat_client_response_from_canonical(&json!({
        "id": "resp_1",
        "model": "gpt-test",
        "status": "completed",
        "output": [{
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": "done"}]
        }],
        "usage": {"input_tokens": 3, "output_tokens": 2}
    }))
    .expect("OpenAI Chat response outbound stage table must project client response");
    assert_eq!(projected["object"], "chat.completion");
    assert_eq!(projected["model"], "gpt-test");
    assert_eq!(projected["choices"][0]["message"]["content"], "done");
    assert_eq!(projected["usage"]["prompt_tokens"], 3);
    assert_eq!(projected["usage"]["completion_tokens"], 2);
}

#[test]
fn black_box_response_inbound_openai_chat_provider_projects_to_responses_canonical() {
    let response = build_v3_responses_provider_response_from_openai_chat_payload(
        &json!({
            "id": "chatcmpl_2",
            "model": "gpt-test",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello"},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}
        }),
        &json!({"tools": []}),
    )
    .expect("OpenAI Chat provider response conversion must succeed");
    assert_eq!(response["object"], "response");
    assert_eq!(response["status"], "completed");
    assert_eq!(response["usage"]["input_tokens"], 5);
    assert_eq!(response["usage"]["output_tokens"], 2);
    assert_eq!(response["output"][0]["type"], "output_text");
    assert_eq!(response["output"][0]["text"], "hello");
    assert_eq!(response["output_text"], "hello");
}

#[test]
fn black_box_responses_request_outbound_node_projects_from_canonical_chat() {
    let (request, _) =
        build_v3_openai_responses_standard_request_for_selected_target_with_drops(&json!({
            "model": "gpt-test",
            "messages": [{"role": "user", "content": "hello"}],
            "max_completion_tokens": 48
        }))
        .expect("Responses request outbound stage table must project provider payload");
    assert_eq!(request["model"], "gpt-test");
    assert_eq!(request["input"][0]["content"][0]["text"], "hello");
    assert_eq!(request["max_output_tokens"], 48);
}

#[test]
fn black_box_response_outbound_gemini_node_uses_stage_table() {
    let projected = gemini_responses_codec::project_responses_to_gemini_client(
        &json!({
            "id": "resp_1",
            "model": "gemini-test",
            "status": "completed",
            "output": [{
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "done"}]
            }],
            "usage": {"input_tokens": 5, "output_tokens": 2},
            "opaque_business_field": {"keep": true}
        }),
        V3HubProviderWireProtocol::OpenAiChat,
    )
    .expect("Gemini response outbound stage table must project client response");
    assert_eq!(projected["responseId"], "resp_1");
    assert_eq!(
        projected["candidates"][0]["content"]["parts"][0]["text"],
        "done"
    );
    assert_eq!(projected["candidates"][0]["finishReason"], "STOP");
    assert_eq!(projected["usageMetadata"]["promptTokenCount"], 5);
    assert_eq!(projected["usageMetadata"]["candidatesTokenCount"], 2);
    assert_eq!(projected["opaque_business_field"], json!({"keep": true}));
    for consumed in [
        "id",
        "object",
        "output",
        "output_text",
        "status",
        "incomplete_details",
        "usage",
        "gemini_candidate_outcomes",
        "finishReason",
    ] {
        assert!(
            projected.get(consumed).is_none(),
            "consumed field {consumed} must be dropped: {projected}"
        );
    }
}

#[test]
fn black_box_response_inbound_gemini_node_uses_stage_table() {
    let response = gemini_responses_codec::project_gemini_response(
        &json!({
            "candidates": [{
                "index": 0,
                "content": {"role": "model", "parts": [{"text": "hello"}]},
                "finishReason": "STOP"
            }],
            "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 2},
            "opaque_business_field": {"keep": true}
        }),
        "req_1",
    )
    .expect("Gemini response inbound stage table must project canonical response");
    assert_eq!(response["id"], "resp_req_1");
    assert_eq!(response["object"], "response");
    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["content"][0]["text"], "hello");
    assert_eq!(
        response["gemini_candidate_outcomes"][0]["candidate_index"],
        0
    );
    assert_eq!(response["finishReason"], "STOP");
    assert_eq!(response["usage"]["input_tokens"], 3);
    assert_eq!(response["usage"]["output_tokens"], 2);
    assert_eq!(response["opaque_business_field"], json!({"keep": true}));
    assert!(response.get("candidates").is_none());
    assert!(response.get("usageMetadata").is_none());
}

#[test]
fn black_box_response_inbound_anthropic_node_uses_stage_table() {
    let response = project_v3_anthropic_message_as_responses_response(&json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude-test",
        "content": [{"type": "text", "text": "hello"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 5, "output_tokens": 2},
        "opaque_business_field": {"keep": true}
    }))
    .expect("Anthropic response inbound stage table must project canonical response");
    assert_eq!(response["id"], "msg_1");
    assert_eq!(response["object"], "response");
    assert_eq!(response["status"], "completed");
    assert_eq!(response["model"], "claude-test");
    assert_eq!(response["output"][0]["content"][0]["text"], "hello");
    assert_eq!(response["usage"]["input_tokens"], 5);
    assert_eq!(response["usage"]["output_tokens"], 2);
    assert_eq!(response["opaque_business_field"], json!({"keep": true}));
    for consumed in [
        "type",
        "role",
        "content",
        "stop_reason",
        "stop_sequence",
        "stop_details",
    ] {
        assert!(
            response.get(consumed).is_none(),
            "consumed field {consumed} must be dropped: {response}"
        );
    }
}

#[test]
fn black_box_response_outbound_responses_node_uses_stage_table() {
    let projected = responses_relay_runtime::project_v3_responses_client_completed_response(
        &json!({
            "id": "resp_1",
            "object": "response",
            "status": "completed",
            "output": [
                {"type": "output_text", "id": "txt_1", "text": "hello"},
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "already"}]}
            ],
            "unknown_business_field": {"keep": true}
        }),
    )
    .expect("Responses response outbound stage table must project client response");
    assert_eq!(projected["id"], "resp_1");
    assert_eq!(projected["output"][0]["type"], "message");
    assert_eq!(projected["output"][0]["id"], "txt_1");
    assert_eq!(projected["output"][0]["content"][0]["text"], "hello");
    assert_eq!(projected["output"][1]["type"], "message");
    assert_eq!(projected["output"][1]["content"][0]["text"], "already");
    assert_eq!(projected["unknown_business_field"], json!({"keep": true}));
}

#[test]
fn black_box_response_outbound_anthropic_node_uses_stage_table() {
    let message = crate::hub_v1::anthropic_relay_runtime_codec::project_v3_responses_json_as_anthropic_message(
        &json!({
            "id": "resp_1",
            "object": "response",
            "status": "completed",
            "model": "claude-test",
            "output": [
                {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "hi"}]},
                {"type": "function_call", "call_id": "call_1", "name": "lookup", "arguments": "{\"q\":1}"}
            ],
            "usage": {"input_tokens": 3, "output_tokens": 5, "total_tokens": 8},
            "unknown_business_field": {"keep": true}
        }),
    )
    .expect("Anthropic response outbound stage table must project client message");
    assert_eq!(message["id"], "msg_1");
    assert_eq!(message["type"], "message");
    assert_eq!(message["role"], "assistant");
    assert_eq!(message["model"], "claude-test");
    assert_eq!(message["stop_reason"], "tool_use");
    assert_eq!(message["content"][0]["text"], "hi");
    assert_eq!(message["content"][1]["type"], "tool_use");
    assert_eq!(message["content"][1]["input"], json!({"q": 1}));
    assert_eq!(message["usage"]["input_tokens"], 3);
    assert_eq!(message["unknown_business_field"], json!({"keep": true}));
    assert!(message.get("output").is_none());
}

#[test]
fn black_box_request_outbound_openai_chat_node_uses_stage_table() {
    let payload = json!({
        "model": "gpt-test",
        "messages": [{"role": "user", "content": "hi"}],
        "max_output_tokens": 42,
        "reasoning": {"effort": "HIGH"},
        "unknown_business_field": {"keep": true}
    });
    let context = crate::projection_drop_log::V3ProjectionDropContext::new(
        "req_stage_table",
        "12345",
        None,
        std::sync::Arc::new(payload.clone()),
    );
    let (wire, _) =
        crate::hub_v1::build_v3_openai_chat_standard_request_from_chat_canonical_recording(
            &payload, &context,
        )
        .expect("OpenAI Chat request outbound stage table must project provider wire");
    assert_eq!(wire["max_completion_tokens"], 42);
    assert!(wire.get("max_output_tokens").is_none());
    assert_eq!(wire["reasoning_effort"], "high");
    assert!(wire.get("reasoning").is_none());
    assert_eq!(wire["unknown_business_field"], json!({"keep": true}));
}

#[test]
fn black_box_request_outbound_anthropic_node_uses_stage_table() {
    let wire = crate::hub_v1::encode_v3_responses_semantic_as_anthropic_request(json!({
        "model": "claude-test",
        "messages": [{"role": "user", "content": "hello"}],
        "max_output_tokens": 128,
        "stop": ["END"],
        "temperature": 0.2,
        "service_tier": "auto",
        "stream": true
    }))
    .expect("Anthropic request outbound stage table must project provider wire");
    assert_eq!(wire["model"], "claude-test");
    assert_eq!(wire["messages"][0]["role"], "user");
    assert_eq!(wire["messages"][0]["content"][0]["text"], "hello");
    assert_eq!(wire["max_tokens"], 128);
    assert_eq!(wire["stop_sequences"], json!(["END"]));
    assert_eq!(wire["temperature"], 0.2);
    assert_eq!(wire["service_tier"], "auto");
    assert_eq!(wire["stream"], true);
}

#[test]
fn black_box_request_inbound_anthropic_node_uses_stage_table() {
    let semantic = crate::hub_v1::encode_v3_anthropic_request_as_responses_semantic(json!({
        "model": "claude-test",
        "messages": [{"role": "user", "content": "hello"}],
        "system": "be concise",
        "max_tokens": 64,
        "stop_sequences": ["END"],
        "temperature": 0.3,
        "thinking": {"type": "enabled", "budget_tokens": 4096},
        "metadata": {"user_id": "user-1"},
        "context_management": {"edits": []},
        "stream": true,
        "unknown_business_field": {"keep": true}
    }))
    .expect("Anthropic request inbound stage table must project semantic payload");
    assert_eq!(semantic["model"], "claude-test");
    assert_eq!(semantic["instructions"], "be concise");
    assert_eq!(semantic["input"][0]["role"], "user");
    assert_eq!(semantic["max_output_tokens"], 64);
    assert_eq!(semantic["stop"], json!(["END"]));
    assert_eq!(semantic["temperature"], 0.3);
    assert_eq!(semantic["reasoning_thinking_mode"], "enabled");
    assert_eq!(semantic["reasoning_budget_tokens"], 4096);
    assert_eq!(semantic["context_management"], json!({"edits": []}));
    assert_eq!(semantic["stream"], true);
    assert_eq!(
        semantic["routecodex_chat_extension"]["responses_request"]["metadata"]["user_id"],
        "user-1"
    );
    assert_eq!(semantic["unknown_business_field"], json!({"keep": true}));
    for consumed in [
        "messages",
        "system",
        "max_tokens",
        "stop_sequences",
        "thinking",
        "metadata",
    ] {
        assert!(
            semantic.get(consumed).is_none(),
            "consumed field {consumed} must be dropped: {semantic}"
        );
    }
}

#[test]
fn black_box_request_inbound_openai_chat_node_uses_stage_table() {
    let raw = json!({
        "model": "gpt-test",
        "messages": [{"role": "user", "content": "hello"}],
        "future_business_field": {"nested": [1, 2]}
    });
    let normalized = openai_chat_entry(raw.clone());
    assert_eq!(*normalized.previous.payload.0, raw);
    assert!(!normalized.canonicalized_from_responses);
    let rules = crate::protocol_tables::stage_tables::stage_tables()
        .expect("stage tables load")
        .rules(
            crate::protocol_tables::stage_tables::V3Stage::RequestInbound,
            "openai_chat",
        )
        .expect("OpenAI Chat request inbound must be declared by the stage table");
    assert_eq!(rules.len(), 1);
    assert_eq!(
        rules[0].op,
        crate::protocol_tables::stage_tables::V3StageOp::Preserve
    );
}

#[test]
fn black_box_request_outbound_gemini_node_uses_stage_table() {
    let payload = json!({
        "model": "gemini-test",
        "contents": [{"role": "user", "parts": [{"text": "hello"}]}],
        "unknown_business_field": {"nested": [1, 2]}
    });
    let (projected, _) = crate::hub_v1::request_outbound_format::project_outbound_payload_for_target_protocol_with_drops(
        &payload,
        crate::hub_v1::request_outbound_format::V3OutboundTargetProtocol::Gemini,
    )
    .expect("Gemini request outbound stage table must preserve provider wire");
    assert_eq!(projected["model"], "gemini-test");
    assert_eq!(projected["contents"][0]["parts"][0]["text"], "hello");
    assert_eq!(
        projected["unknown_business_field"],
        json!({"nested": [1, 2]})
    );
    let rules = crate::protocol_tables::stage_tables::stage_tables()
        .expect("stage tables load")
        .rules(
            crate::protocol_tables::stage_tables::V3Stage::RequestOutbound,
            "gemini",
        )
        .expect("Gemini request outbound must be declared by the stage table");
    assert_eq!(rules.len(), 1);
    assert_eq!(
        rules[0].op,
        crate::protocol_tables::stage_tables::V3StageOp::Preserve
    );
}

#[test]
fn black_box_response_inbound_responses_node_uses_stage_table() {
    let raw = json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "output": [{"type": "message", "role": "assistant", "content": []}],
        "unknown_business_field": {"nested": [1, 2]}
    });
    let resp01 = build_v3_provider_resp_inbound_01_raw(
        raw.clone(),
        V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::Responses,
        V3HubExecutionMode::Relay,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let compat = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01).unwrap();
    let normalized = build_v3_hub_resp_inbound_02_from_provider_resp_compat_02(compat).unwrap();
    assert_eq!(normalized.provider_payload().as_ref(), &raw);
    assert!(normalized.source_terminal_completed);
    let rules = crate::protocol_tables::stage_tables::stage_tables()
        .expect("stage tables load")
        .rules(
            crate::protocol_tables::stage_tables::V3Stage::ResponseInbound,
            "responses",
        )
        .expect("Responses response inbound must be declared by the stage table");
    assert_eq!(rules.len(), 1);
    assert_eq!(
        rules[0].op,
        crate::protocol_tables::stage_tables::V3StageOp::Preserve
    );
}
