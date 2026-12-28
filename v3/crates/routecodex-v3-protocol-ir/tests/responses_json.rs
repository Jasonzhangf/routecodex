use routecodex_v3_protocol_ir::{
    ContentPart, ContentPartKind, DiagnosticKind, HookRegistry, Item, NodeKind, ProtocolId,
    ProtocolIrEngine, ProtocolRegistry, ResponseFormat, Role, ToolKind,
};
use serde_json::Value;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn parse_value(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("encoded JSON value")
}

fn content_text(part: &ContentPart) -> &str {
    part.text.as_deref().unwrap_or_default()
}

#[test]
fn responses_request_full_fixture_decodes_to_typed_ir_and_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/responses_request_full.json");
    let decoded = engine
        .decode_request(ProtocolId::Responses, fixture)
        .expect("decode full request");

    assert_eq!(decoded.value.model.as_deref(), Some("gpt-5.1"));
    assert_eq!(decoded.value.stream, Some(true));
    assert_eq!(decoded.value.sampling.temperature, Some(0.2));
    assert_eq!(decoded.value.sampling.top_p, Some(0.9));
    assert_eq!(decoded.value.sampling.max_output_tokens, Some(256));
    let reasoning = decoded.value.reasoning.as_ref().expect("reasoning config");
    assert_eq!(reasoning.effort.as_deref(), Some("high"));
    assert_eq!(reasoning.summary.as_deref(), Some("auto"));
    assert_eq!(
        decoded.value.metadata,
        vec![
            ("trace".to_owned(), "abc".to_owned()),
            ("tenant".to_owned(), "t1".to_owned())
        ]
    );
    assert_eq!(decoded.value.tools.len(), 3);
    assert_eq!(decoded.value.tools[0].kind, ToolKind::Function);
    assert_eq!(decoded.value.tools[0].name.as_deref(), Some("lookup"));
    assert!(decoded.value.tools[0]
        .payload
        .as_ref()
        .expect("tool payload")
        .get()
        .contains("\"strict\":true"));
    assert_eq!(
        decoded.value.tools[1].kind,
        ToolKind::Other("web_search".to_owned())
    );
    assert!(decoded.value.tools[1]
        .payload
        .as_ref()
        .expect("hosted tool payload")
        .get()
        .contains("\"search_context_size\":\"high\""));
    assert_eq!(decoded.value.tools[2].kind, ToolKind::Custom);

    assert_eq!(decoded.value.items.len(), 7);
    let Item::Message(system) = &decoded.value.items[0] else {
        panic!("first item must be a message");
    };
    assert_eq!(system.role, Role::System);
    assert_eq!(system.content.len(), 1);
    assert_eq!(system.content[0].kind, ContentPartKind::Text);
    assert_eq!(content_text(&system.content[0]), "You are concise.");

    let Item::Message(user) = &decoded.value.items[1] else {
        panic!("second item must be a message");
    };
    assert_eq!(user.role, Role::User);
    assert_eq!(user.content.len(), 2);
    assert_eq!(user.content[1].kind, ContentPartKind::Image);
    assert_eq!(
        user.content[1].url.as_deref(),
        Some("https://example.com/a.png")
    );
    assert_eq!(
        user.content[1]
            .extensions
            .get("detail")
            .map(|raw| raw.get()),
        Some("\"high\"")
    );

    let Item::Reasoning(thinking) = &decoded.value.items[2] else {
        panic!("third item must be reasoning");
    };
    assert_eq!(thinking.id.as_deref(), Some("rs_1"));
    assert_eq!(thinking.summary, vec!["plan".to_owned()]);
    assert_eq!(thinking.content, vec!["step one".to_owned()]);
    assert_eq!(thinking.encrypted_content.as_deref(), Some("enc=="));

    let Item::ToolCall(call) = &decoded.value.items[3] else {
        panic!("fourth item must be a function call");
    };
    assert_eq!(call.kind, ToolKind::Function);
    assert_eq!(call.id, "call_1");
    assert_eq!(call.name, "lookup");
    assert_eq!(
        call.arguments.as_ref().map(|raw| raw.get()),
        Some("{\"q\":\"rust\"}")
    );

    let Item::ToolResult(result) = &decoded.value.items[4] else {
        panic!("fifth item must be a function call output");
    };
    assert_eq!(result.kind, ToolKind::Function);
    assert_eq!(result.call_id, "call_1");
    assert_eq!(result.content.len(), 1);
    assert_eq!(content_text(&result.content[0]), "result text");

    let Item::ToolCall(custom_call) = &decoded.value.items[5] else {
        panic!("sixth item must be a custom tool call");
    };
    assert_eq!(custom_call.kind, ToolKind::Custom);
    assert_eq!(custom_call.id, "call_2");
    assert_eq!(custom_call.name, "paint");
    assert!(custom_call.extensions.get("input").is_some());

    let Item::ToolResult(custom_result) = &decoded.value.items[6] else {
        panic!("seventh item must be a custom tool call output");
    };
    assert_eq!(custom_result.kind, ToolKind::Custom);
    assert_eq!(content_text(&custom_result.content[0]), "painted");

    assert_eq!(
        decoded
            .value
            .tool_choice
            .as_ref()
            .map(|choice| choice.mode.as_ir_name()),
        Some("auto")
    );
    assert!(matches!(
        decoded.value.response_format,
        Some(ResponseFormat::JsonObject { .. })
    ));
    assert!(decoded.value.extensions.get("unknown_field").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_request(ProtocolId::Responses, decoded.value)
        .expect("encode full request");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("encode bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["model"], "gpt-5.1");
    assert_eq!(json["temperature"], 0.2);
    assert_eq!(json["top_p"], 0.9);
    assert_eq!(json["max_output_tokens"], 256);
    assert_eq!(json["reasoning"]["effort"], "high");
    assert_eq!(json["reasoning"]["summary"], "auto");
    assert_eq!(json["metadata"]["trace"], "abc");
    assert_eq!(json["tool_choice"], "auto");
    assert_eq!(json["text"]["format"]["type"], "json_object");
    assert_eq!(json["unknown_field"]["keep"][2], 3);
    let input = json["input"].as_array().expect("input array");
    assert_eq!(input.len(), 7);
    assert_eq!(input[0]["type"], "message");
    assert_eq!(input[0]["content"][0]["type"], "input_text");
    assert_eq!(input[1]["content"][1]["type"], "input_image");
    assert_eq!(
        input[1]["content"][1]["image_url"],
        "https://example.com/a.png"
    );
    assert_eq!(input[2]["type"], "reasoning");
    assert_eq!(input[2]["summary"][0]["type"], "summary_text");
    assert_eq!(input[2]["summary"][0]["text"], "plan");
    assert_eq!(input[2]["content"][0]["type"], "reasoning_text");
    assert_eq!(input[3]["type"], "function_call");
    assert_eq!(input[3]["call_id"], "call_1");
    assert_eq!(input[4]["type"], "function_call_output");
    assert_eq!(input[4]["output"], "result text");
    assert_eq!(input[5]["type"], "custom_tool_call");
    assert_eq!(input[5]["input"], "{\"color\":\"red\"}");
    assert_eq!(input[6]["type"], "custom_tool_call_output");
    assert_eq!(input[6]["output"][0]["type"], "input_text");
    let tools = json["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["parameters"]["required"][0], "q");
    assert_eq!(tools[0]["strict"], true);
    assert_eq!(tools[1]["type"], "web_search");
    assert_eq!(tools[1]["search_context_size"], "high");
    assert_eq!(tools[2]["type"], "custom");

    let redecoded = engine
        .decode_request(ProtocolId::Responses, &bytes)
        .expect("redecode encoded request");
    assert_eq!(redecoded.value.items.len(), 7);
    assert_eq!(redecoded.value.tools.len(), 3);
    assert_eq!(redecoded.value.sampling.max_output_tokens, Some(256));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn responses_response_full_fixture_roundtrips_items_usage_and_extensions() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/responses_response_full.json");
    let decoded = engine
        .decode_response(ProtocolId::Responses, fixture)
        .expect("decode full response");
    assert_eq!(decoded.value.id.as_deref(), Some("resp_1"));
    assert_eq!(decoded.value.model.as_deref(), Some("gpt-5.1"));
    assert_eq!(decoded.value.status.as_ir_name(), "completed");
    assert_eq!(decoded.value.items.len(), 3);
    assert!(decoded.value.extensions.get("incomplete_details").is_some());
    assert!(decoded.value.extensions.get("unknown_resp").is_some());
    assert!(decoded
        .value
        .usage
        .as_ref()
        .expect("usage")
        .extensions
        .get("output_tokens_details")
        .is_some());

    let Item::Message(message) = &decoded.value.items[0] else {
        panic!("first output item must be a message");
    };
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(message.content[0].kind, ContentPartKind::Text);
    assert_eq!(content_text(&message.content[0]), "Done");
    assert_eq!(
        message.content[0]
            .extensions
            .get("type")
            .map(|raw| raw.get()),
        Some("\"output_text\"")
    );
    let Item::Reasoning(reasoning) = &decoded.value.items[1] else {
        panic!("second output item must be reasoning");
    };
    assert_eq!(reasoning.summary, vec!["checked".to_owned()]);
    let Item::ToolCall(call) = &decoded.value.items[2] else {
        panic!("third output item must be a tool call");
    };
    assert_eq!(call.kind, ToolKind::Function);
    assert_eq!(call.id, "call_9");
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::Responses, decoded.value)
        .expect("encode full response");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("encode bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["id"], "resp_1");
    assert_eq!(json["status"], "completed");
    let output = json["output"].as_array().expect("output array");
    assert_eq!(output.len(), 3);
    assert_eq!(output[0]["content"][0]["type"], "output_text");
    assert_eq!(output[0]["content"][0]["text"], "Done");
    assert_eq!(output[1]["type"], "reasoning");
    assert_eq!(output[1]["summary"][0]["type"], "summary_text");
    assert_eq!(output[1]["summary"][0]["text"], "checked");
    assert_eq!(output[2]["type"], "function_call");
    assert_eq!(output[2]["arguments"], "{\"q\":\"x\"}");
    assert_eq!(json["usage"]["total_tokens"], 17);
    assert_eq!(
        json["usage"]["output_tokens_details"]["reasoning_tokens"],
        2
    );
    assert!(json.get("incomplete_details").is_some());
    assert_eq!(json["unknown_resp"], "keep");

    let redecoded = engine
        .decode_response(ProtocolId::Responses, &bytes)
        .expect("redecode encoded response");
    assert_eq!(redecoded.value.items.len(), 3);
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn opaque_items_and_refusal_parts_are_preserved() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{
      "id": "resp_opaque",
      "status": "completed",
      "output": [
        {"type": "web_search_call", "id": "ws_1", "status": "completed"},
        {"type": "message", "role": "assistant", "content": [{"type": "refusal", "refusal": "no"}]}
      ]
    }"#;
    let decoded = engine
        .decode_response(ProtocolId::Responses, input)
        .expect("decode opaque output");
    assert_eq!(decoded.value.items.len(), 2);
    let Item::Opaque {
        kind,
        payload,
        extensions,
    } = &decoded.value.items[0]
    else {
        panic!("unknown output type must stay opaque");
    };
    assert_eq!(kind, "web_search_call");
    assert_eq!(
        payload.get(),
        r#"{"type": "web_search_call", "id": "ws_1", "status": "completed"}"#
    );
    assert!(extensions.is_empty());
    let Item::Message(message) = &decoded.value.items[1] else {
        panic!("second item must be a message");
    };
    assert_eq!(message.content[0].kind, ContentPartKind::Refusal);
    assert!(message.content[0].extensions.get("refusal").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::Responses, decoded.value)
        .expect("encode opaque output");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["output"][0]["type"], "web_search_call");
    assert_eq!(json["output"][0]["id"], "ws_1");
    assert_eq!(json["output"][1]["content"][0]["type"], "refusal");
    assert_eq!(json["output"][1]["content"][0]["refusal"], "no");
}

#[test]
fn responses_string_input_becomes_user_message() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let decoded = engine
        .decode_request(ProtocolId::Responses, br#"{"model":"m","input":"hello"}"#)
        .expect("decode string input");
    assert_eq!(decoded.value.items.len(), 1);
    let Item::Message(message) = &decoded.value.items[0] else {
        panic!("string input must decode to a message");
    };
    assert_eq!(message.role, Role::User);
    assert_eq!(message.content[0].kind, ContentPartKind::Text);
    assert_eq!(content_text(&message.content[0]), "hello");
    let encoded = engine
        .encode_request(ProtocolId::Responses, decoded.value)
        .expect("encode request");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["input"][0]["type"], "message");
    assert_eq!(json["input"][0]["role"], "user");
    assert_eq!(json["input"][0]["content"], "hello");
}

#[test]
fn responses_empty_output_array_roundtrips_with_incomplete_details() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = br#"{"id":"msg_cyber_refusal","incomplete_details":{"reason":"content_filter"},"model":"MiniMax-M3","object":"response","output":[],"status":"incomplete","stop_details":{"category":"cyber","explanation":"policy","type":"refusal"},"usage":{"input_tokens":7,"output_tokens":0,"total_tokens":7}}"#;
    let decoded = engine
        .decode_response(ProtocolId::Responses, source)
        .expect("decode incomplete response");
    assert!(decoded.value.items.is_empty());
    assert!(decoded.value.items_present);
    let encoded = engine
        .encode_response(ProtocolId::Responses, decoded.value)
        .expect("encode incomplete response");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["output"], serde_json::json!([]));
    assert_eq!(json["incomplete_details"]["reason"], "content_filter");
    assert_eq!(json["stop_details"]["type"], "refusal");
}

#[test]
fn responses_missing_status_roundtrips_without_synthesizing_completed() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let decoded = engine
        .decode_response(ProtocolId::Responses, br#"{"output":[]}"#)
        .expect("decode statusless response");
    assert!(!decoded.value.status_present);
    let encoded = engine
        .encode_response(ProtocolId::Responses, decoded.value)
        .expect("encode statusless response");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert!(json.get("status").is_none());
    assert_eq!(json["output"], serde_json::json!([]));
}

#[test]
fn unsupported_typed_ir_fields_emit_explicit_diagnostics() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let request = routecodex_v3_protocol_ir::CanonicalRequest {
        model: Some("gpt-5".to_owned()),
        response_format: Some(routecodex_v3_protocol_ir::ResponseFormat::Text {
            extensions: routecodex_v3_protocol_ir::Extensions::new(),
        }),
        ..Default::default()
    };
    let encoded = engine
        .encode_request(ProtocolId::Anthropic, request)
        .expect("encode request");
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode
            && diagnostic.node == NodeKind::Request
            && diagnostic.field == "response_format"
    }));
}
