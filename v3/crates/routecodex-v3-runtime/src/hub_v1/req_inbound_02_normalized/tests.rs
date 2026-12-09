use super::*;
use crate::hub_v1::{V3HubInvocationSource, V3HubTransportIntent};
use serde_json::json;

#[test]
fn p5_ws2_inbound_messages_only_preserves_arc_and_unknown_extensions() {
    for protocol in [
        V3HubEntryProtocol::Responses,
        V3HubEntryProtocol::OpenAiChat,
    ] {
        let raw = raw_request(
            json!({"model":"m", "future":{"nested":[1,2]},
            "messages":[{"role":"user", "content":"hello", "future":{"x":true}}]}),
            protocol,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let original = Arc::clone(&raw.payload.0);
        let normalized =
            build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw).unwrap();
        assert!(Arc::ptr_eq(&original, &normalized.previous.payload.0));
        assert_eq!(*original, *normalized.previous.payload.0);
    }
}

#[test]
fn p5_ws2_inbound_input_only_preserves_unknown_extensions() {
    let raw = raw_request(
        json!({"model":"m", "future":{"nested":[1,2]},
        "input":[{"role":"user", "content":"hello", "future":{"x":true}}]}),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw).unwrap();
    assert_eq!(
        normalized.previous.payload.0["future"],
        json!({"nested":[1,2]})
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][0]["future"],
        json!({"x":true})
    );
}

fn raw_request(
    payload: Value,
    entry_protocol: V3HubEntryProtocol,
    invocation_source: V3HubInvocationSource,
    transport_intent: V3HubTransportIntent,
) -> V3HubReqInbound01ClientRaw {
    super::super::build_v3_hub_req_inbound_01_client_raw(
        payload,
        entry_protocol,
        invocation_source,
        transport_intent,
    )
}

#[test]
fn malformed_responses_inbound_canonicalization_failure_does_not_enter_chat_process() {
    let raw = super::super::build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "gpt-5.5",
            "input": [{
                "type": "unsupported_provider_private_event",
                "payload": {"query": "RouteCodex"}
            }]
        }),
        V3HubEntryProtocol::Responses,
        super::super::V3HubInvocationSource::Client,
        super::super::V3HubTransportIntent::Json,
    );

    let result =
        build_v3_hub_req_inbound_02_responses_chat_canonical_from_v3_hub_req_inbound_01(raw);
    assert!(
        result.is_err(),
        "unsupported Responses inbound canonicalization must fail-fast before Chat Process instead of silently continuing as non-canonicalized Chat"
    );
}

#[test]
fn responses_tool_history_is_normalized_to_chat_extension_without_raw_payload_carry() {
    let raw = super::super::build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "gpt-5.5",
            "input": [{
                "type": "web_search_call",
                "status": "failed",
                "action": {"type": "search", "query": "RouteCodex"}
            }]
        }),
        V3HubEntryProtocol::Responses,
        super::super::V3HubInvocationSource::Client,
        super::super::V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("Responses inbound must normalize hosted tool history into Chat extension data");
    assert!(normalized.canonicalized_from_responses);
    assert!(
        normalized.previous.payload.0.get("messages").is_some(),
        "ReqInbound must pass Chat-normalized data forward, not raw Responses payload"
    );
    assert!(
        normalized.previous.payload.0.get("input").is_none(),
        "raw Responses input must not be carried across ReqInbound after normalization"
    );
}

#[test]
fn responses_request_data_fields_enter_typed_chat_extension_without_raw_field_carry() {
    let client_metadata = json!({
        "session_id": "session-1",
        "thread_id": "thread-1",
        "turn_id": "turn-1"
    });
    let raw = super::super::build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "gpt-5.5",
            "input": "hello",
            "client_metadata": client_metadata,
            "prompt_cache_key": "session-1",
            "store": false,
            "text": {"verbosity": "high"}
        }),
        V3HubEntryProtocol::Responses,
        super::super::V3HubInvocationSource::Client,
        super::super::V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("Responses request fields must normalize into Chat extension data");
    let payload = &normalized.previous.payload.0;
    let extension = &payload["routecodex_chat_extension"]["responses_request"];

    assert_eq!(extension["client_metadata"], client_metadata);
    assert_eq!(extension["prompt_cache_key"], "session-1");
    assert_eq!(extension["store"], false);
    assert_eq!(extension["text"], json!({"verbosity":"high"}));
    for raw_field in ["client_metadata", "prompt_cache_key", "store", "text"] {
        assert!(
            payload.get(raw_field).is_none(),
            "Responses field {raw_field} must not cross ReqInbound as a raw top-level payload field: {payload}"
        );
    }
}

#[test]
fn responses_continuation_locator_does_not_enter_chat_canonical_payload() {
    let raw = super::super::build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model": "gpt-5.5",
            "previous_response_id": "resp_local_continuation",
            "input": [{
                "type": "function_call_output",
                "call_id": "call_lookup",
                "output": "done"
            }]
        }),
        V3HubEntryProtocol::Responses,
        super::super::V3HubInvocationSource::Client,
        super::super::V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("Responses continuation input must normalize to Chat");

    assert!(normalized.previous.payload.0.get("messages").is_some());
    assert!(
        normalized
            .previous
            .payload
            .0
            .get("previous_response_id")
            .is_none(),
        "continuation control locator must be consumed by its owner and never cross ReqInbound02 as Chat payload"
    );
}

#[test]
fn anthropic_system_extension_survives_req02_chat_canonicalization() {
    let system = json!([
        {"type":"text","text":"dynamic system"},
        {"type":"text","text":"cached system","cache_control":{"type":"ephemeral"}}
    ]);
    let raw = super::super::build_v3_hub_req_inbound_01_client_raw(
        json!({
            "model":"claude-test",
            "max_tokens":128,
            "system":system,
            "context_management":{"edits":[{"type":"clear_thinking_20251015","keep":"all"}]},
            "output_config":{"effort":"high"},
            "thinking":{"type":"enabled","budget_tokens":1024,"display":"omitted"},
            "messages":[{"role":"user","content":"hello"}]
        }),
        super::super::V3HubEntryProtocol::Anthropic,
        super::super::V3HubInvocationSource::Client,
        super::super::V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("Anthropic system data must survive non-destructive Req02 normalization");

    assert_eq!(
        normalized.previous.payload.0["routecodex_chat_extension"]["anthropic_request"]["system"],
        system
    );
    assert_eq!(
        normalized.previous.payload.0["context_management"],
        json!({"edits":[{"type":"clear_thinking_20251015","keep":"all"}]})
    );
    assert_eq!(normalized.previous.payload.0["reasoning_effort"], "high");
    assert_eq!(
        normalized.previous.payload.0["reasoning_thinking_mode"],
        "enabled"
    );
    assert_eq!(
        normalized.previous.payload.0["reasoning_budget_tokens"],
        1024
    );
    assert_eq!(
        normalized.previous.payload.0["reasoning_display_policy"],
        "omitted"
    );
    assert!(
        normalized.previous.payload.0.get("output_config").is_none(),
        "Anthropic effort must normalize into Chat reasoning_effort before Chat Process"
    );
}

#[test]
fn responses_history_image_and_opaque_tool_data_survive_req02_losslessly() {
    let historical_image = json!({
        "type": "input_image",
        "image_url": "data:image/png;base64,AAAA",
        "detail": "original",
        "future_sibling": {"keep": true}
    });
    let raw = raw_request(
        json!({
            "model": "gpt-5.5",
            "input": [
                {"type":"message","role":"user","content":[
                    {"type":"input_text","text":"inspect the image"}
                ]},
                {"type":"message","role":"user","content":[historical_image.clone()]},
                {"type":"function_call","call_id":"call_history","name":"lookup","arguments":"{\"q\":\"x\"}"},
                {"type":"function_call_output","call_id":"call_history","output":"done","future_status":{"keep":true}},
                {"type":"message","role":"user","content":[
                    {"type":"input_text","text":"compare with this image"},
                    {"type":"input_image","image_url":"data:image/png;base64,BBBB","detail":"high"}
                ]}
            ]
        }),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Refill,
        V3HubTransportIntent::Sse,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("lossless Responses inbound normalization");
    assert_eq!(
        normalized.previous.entry_protocol,
        V3HubEntryProtocol::Responses
    );
    assert_eq!(
        normalized.previous.invocation_source,
        V3HubInvocationSource::Refill
    );
    assert_eq!(
        normalized.previous.transport_intent,
        V3HubTransportIntent::Sse
    );
    assert_eq!(
        normalized.semantic_protocol,
        V3HubRequestSemanticProtocol::Chat
    );
    assert!(normalized.canonicalized_from_responses);
    assert!(!normalized.memory_raw_capture_guidance_injected);
    let messages = normalized.previous.payload.0["messages"]
        .as_array()
        .expect("canonical Chat messages");
    assert_eq!(
        messages[1]["content"][0]["image_url"]["url"], "data:image/png;base64,AAAA",
        "ReqInbound02 must not replace historical image source data: {messages:#?}"
    );
    assert_eq!(
        messages[1]["content"][0]["image_url"]["detail"], "original",
        "ReqInbound02 must retain mapped image metadata: {messages:#?}"
    );
    assert_eq!(
        messages[1]["content"][0]["future_sibling"],
        json!({"keep": true}),
        "ReqInbound02 must retain opaque fields on historical image parts: {messages:#?}"
    );
    assert_eq!(messages[2]["tool_calls"][0]["id"], "call_history");
    assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "lookup");
    assert_eq!(
        messages[2]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert_eq!(messages[3]["tool_call_id"], "call_history");
    assert_eq!(messages[3]["content"], "done");
}

#[test]
fn openai_chat_history_image_and_opaque_siblings_survive_req02_losslessly() {
    let payload = json!({
        "model": "gpt-5.5",
        "messages": [
            {"role":"user","content":[
                {"type":"input_text","text":"inspect"},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,AAAA"},"future_sibling":{"keep":true}}
            ]},
            {"role":"assistant","tool_calls":[{
                "id":"call_history",
                "type":"function",
                "function":{"name":"lookup","arguments":"{\"q\":\"x\"}"}
            }]},
            {"role":"tool","tool_call_id":"call_history","content":"done"},
            {"role":"user","content":[
                {"type":"text","text":"continue"},
                {"type":"image_url","image_url":{"url":"data:image/png;base64,BBBB"}}
            ]}
        ]
    });
    let raw = raw_request(
        payload.clone(),
        V3HubEntryProtocol::OpenAiChat,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("lossless OpenAI Chat inbound normalization");
    assert_eq!(*normalized.previous.payload.0, payload);
    assert_eq!(
        normalized.previous.payload.0["messages"][0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][0]["content"][1]["future_sibling"],
        json!({"keep": true})
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][1]["tool_calls"][0]["id"],
        "call_history"
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][1]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][1]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][2]["tool_call_id"],
        "call_history"
    );
    assert_eq!(
        normalized.previous.payload.0["messages"][2]["content"],
        "done"
    );
    assert!(!normalized.canonicalized_from_responses);
}

#[test]
fn anthropic_history_image_and_paired_tool_history_survive_req02_losslessly() {
    let raw = raw_request(
        json!({
            "model":"claude-test",
            "max_tokens":128,
            "messages":[
                {"role":"user","content":[
                    {"type":"text","text":"inspect"},
                    {"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"},"future_sibling":{"keep":true}}
                ]},
                {"role":"assistant","content":[{"type":"tool_use","id":"call_history","name":"lookup","input":{"q":"x"}}]},
                {"role":"user","content":[{"type":"tool_result","tool_use_id":"call_history","content":"done"}]},
                {"role":"user","content":[
                    {"type":"text","text":"continue"},
                    {"type":"image","source":{"type":"base64","media_type":"image/png","data":"BBBB"}}
                ]}
            ]
        }),
        V3HubEntryProtocol::Anthropic,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("lossless Anthropic inbound normalization");
    let messages = normalized.previous.payload.0["messages"]
        .as_array()
        .expect("canonical Chat messages");
    assert_eq!(
        messages[0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(
        messages[0]["content"][1]["future_sibling"],
        json!({"keep": true}),
        "Anthropic image siblings must remain associated with their source part"
    );
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_history");
    assert_eq!(messages[1]["tool_calls"][0]["function"]["name"], "lookup");
    assert_eq!(
        messages[1]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert_eq!(messages[2]["tool_call_id"], "call_history");
    assert_eq!(messages[2]["content"], "done");
    assert_eq!(
        messages[3]["content"][1]["image_url"]["url"],
        "data:image/png;base64,BBBB"
    );
}

#[test]
fn gemini_history_image_unknown_native_fields_and_tool_history_survive_req02_losslessly() {
    let raw = raw_request(
        json!({
            "model":"gemini-test",
            "contents":[
                {"role":"user","parts":[
                    {"text":"inspect"},
                    {"inlineData":{"mimeType":"image/png","data":"AAAA"},"futureSibling":{"keep":true}}
                ],"turnSibling":{"keep":"container"}},
                {"role":"model","parts":[{"functionCall":{"id":"call_history","name":"lookup","args":{"q":"x"}}}]},
                {"role":"user","parts":[{"functionResponse":{"id":"call_history","name":"lookup","response":{"result":"done"}}}]},
                {"role":"user","parts":[
                    {"text":"continue"},
                    {"inlineData":{"mimeType":"image/png","data":"BBBB"}}
                ]}
            ],
            "futureRequest":{"keep":true}
        }),
        V3HubEntryProtocol::Gemini,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("lossless Gemini inbound normalization");
    let payload = &normalized.previous.payload.0;
    let messages = payload["messages"]
        .as_array()
        .expect("canonical Chat messages");
    assert_eq!(
        messages[0]["content"][1]["image_url"]["url"],
        "data:image/png;base64,AAAA"
    );
    assert_eq!(
        messages[0]["content"][1]["routecodex_chat_extension"]["gemini_native_fields"][0]["fields"]
            ["futureSibling"],
        json!({"keep": true})
    );
    assert_eq!(
        messages[0]["routecodex_chat_extension"]["gemini_native_fields"][0]["fields"]
            ["turnSibling"],
        json!({"keep": "container"})
    );
    assert_eq!(
        payload["routecodex_chat_extension"]["gemini_native_fields"][0]["fields"]["futureRequest"],
        json!({"keep": true})
    );
    assert_eq!(messages[1]["tool_calls"][0]["id"], "call_history");
    assert_eq!(messages[1]["tool_calls"][0]["function"]["name"], "lookup");
    assert_eq!(
        messages[1]["tool_calls"][0]["function"]["arguments"],
        "{\"q\":\"x\"}"
    );
    assert_eq!(messages[2]["tool_call_id"], "call_history");
    assert_eq!(messages[2]["content"], "{\"result\":\"done\"}");
    assert_eq!(
        messages[3]["content"][1]["image_url"]["url"],
        "data:image/png;base64,BBBB"
    );
}

#[test]
fn canonical_execution_returns_the_operator_error_without_swallowing_it() {
    let raw = raw_request(
        json!({
            "model":"gpt-5.5",
            "input":[{"type":"unsupported_provider_private_event","payload":{"query":"x"}}]
        }),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let error = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect_err("unsupported Responses input must preserve the canonical execution error");
    assert_eq!(
        error,
        "Responses inbound canonicalization failed: unsupported Responses input item type for OpenAI Chat provider encoding: unsupported_provider_private_event"
    );
}

#[test]
fn canonical_execution_does_not_mask_a_runner_error_after_operator_side_output() {
    let raw = raw_request(
        json!([]),
        V3HubEntryProtocol::OpenAiChat,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let error = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect_err("a canonical output-schema failure must not be masked by side output");
    assert!(
        error.contains("normalize_request_losslessly canonical execution failed"),
        "runner failure must remain explicit: {error}"
    );
}

#[test]
fn responses_duplicate_image_urls_keep_their_occurrence_siblings() {
    let image_url = "data:image/png;base64,AAAA";
    let raw = raw_request(
        json!({
            "model":"gpt-5.5",
            "input":[
                {"type":"message","role":"user","content":[
                    {"type":"input_image","image_url":image_url,"future_sibling":{"occurrence":1}}
                ]},
                {"type":"message","role":"user","content":[
                    {"type":"input_image","image_url":image_url,"future_sibling":{"occurrence":2}}
                ]}
            ]
        }),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let normalized = build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .expect("duplicate Responses image URLs must normalize losslessly");
    let messages = normalized.previous.payload.0["messages"]
        .as_array()
        .expect("canonical Chat messages");
    assert_eq!(
        messages[0]["content"][0]["future_sibling"],
        json!({"occurrence":1})
    );
    assert_eq!(
        messages[1]["content"][0]["future_sibling"],
        json!({"occurrence":2}),
        "image siblings must follow source occurrence, not the first equal URL"
    );
}
