use routecodex_v3_protocol_ir::{
    ContentPart, ContentPartKind, FinishReason, HookRegistry, Item, ProtocolId, ProtocolIrEngine,
    ProtocolRegistry, ResponseFormat, Role, ToolKind,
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
fn chat_request_full_fixture_decodes_to_typed_ir_and_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/chat_request_full.json");
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, fixture)
        .expect("decode full chat request");

    assert_eq!(decoded.value.model.as_deref(), Some("gpt-4.1"));
    assert_eq!(decoded.value.stream, Some(true));
    assert_eq!(decoded.value.sampling.temperature, Some(0.3));
    assert_eq!(decoded.value.sampling.top_p, Some(0.95));
    assert_eq!(decoded.value.sampling.top_k, Some(20));
    assert_eq!(decoded.value.sampling.max_output_tokens, Some(512));
    assert_eq!(decoded.value.sampling.stop, vec!["END".to_owned()]);
    assert_eq!(decoded.value.sampling.seed, Some(7));
    assert_eq!(
        decoded.value.metadata,
        vec![("trace".to_owned(), "abc".to_owned())]
    );
    assert_eq!(decoded.value.tools.len(), 1);
    assert_eq!(decoded.value.tools[0].kind, ToolKind::Function);
    assert_eq!(decoded.value.tools[0].name.as_deref(), Some("lookup"));
    assert_eq!(
        decoded.value.tools[0].description.as_deref(),
        Some("Find docs")
    );
    let payload = decoded.value.tools[0]
        .payload
        .as_ref()
        .expect("tool payload")
        .get();
    assert!(payload.contains("\"parameters\""));
    assert!(payload.contains("\"strict\":true"));

    assert_eq!(decoded.value.items.len(), 6);
    let Item::Message(system) = &decoded.value.items[0] else {
        panic!("first item must be a system message");
    };
    assert_eq!(system.role, Role::System);
    assert_eq!(content_text(&system.content[0]), "You are helpful.");

    let Item::Message(user) = &decoded.value.items[1] else {
        panic!("second item must be a user message");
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
            .get("image_url")
            .map(|raw| raw.get()),
        Some("{\"detail\":\"high\"}")
    );

    let Item::Message(call_message) = &decoded.value.items[2] else {
        panic!("third item must be the assistant message carrying tool calls");
    };
    assert_eq!(call_message.role, Role::Assistant);
    assert!(call_message.content.is_empty());
    let Item::ToolCall(call) = &decoded.value.items[3] else {
        panic!("fourth item must be the streamed tool call");
    };
    assert_eq!(call.kind, ToolKind::Function);
    assert_eq!(call.id, "call_1");
    assert_eq!(call.name, "lookup");
    assert_eq!(
        call.arguments.as_ref().map(|raw| raw.get()),
        Some("{\"q\":\"rust\"}")
    );

    let Item::ToolResult(result) = &decoded.value.items[4] else {
        panic!("fifth item must be a tool result");
    };
    assert_eq!(result.call_id, "call_1");
    assert_eq!(content_text(&result.content[0]), "result text");

    let Item::Message(final_message) = &decoded.value.items[5] else {
        panic!("sixth item must be the final assistant message");
    };
    assert_eq!(content_text(&final_message.content[0]), "Final answer");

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
    assert!(decoded.value.extensions.get("user").is_some());
    assert!(decoded.value.extensions.get("unknown").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_request(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode full chat request");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("encode bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["model"], "gpt-4.1");
    assert_eq!(json["temperature"], 0.3);
    assert_eq!(json["top_p"], 0.95);
    assert_eq!(json["max_tokens"], 512);
    assert_eq!(json["stop"][0], "END");
    assert_eq!(json["seed"], 7);
    assert_eq!(json["metadata"]["trace"], "abc");
    assert_eq!(json["tool_choice"], "auto");
    assert_eq!(json["response_format"]["type"], "json_object");
    assert_eq!(json["unknown"]["keep"], 1);
    let messages = json["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 5);
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], "You are helpful.");
    assert_eq!(messages[1]["content"][0]["type"], "text");
    assert_eq!(messages[1]["content"][1]["type"], "image_url");
    assert_eq!(
        messages[1]["content"][1]["image_url"]["url"],
        "https://example.com/a.png"
    );
    assert_eq!(messages[1]["content"][1]["image_url"]["detail"], "high");
    assert_eq!(messages[2]["role"], "assistant");
    assert!(messages[2]["content"].is_null());
    assert_eq!(messages[2]["tool_calls"][0]["type"], "function");
    assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "lookup");
    assert_eq!(messages[3]["role"], "tool");
    assert_eq!(messages[3]["tool_call_id"], "call_1");
    assert_eq!(messages[3]["content"], "result text");
    assert_eq!(messages[4]["content"], "Final answer");
    let tools = json["tools"].as_array().expect("tools array");
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["function"]["name"], "lookup");
    assert_eq!(tools[0]["function"]["description"], "Find docs");
    assert_eq!(tools[0]["function"]["strict"], true);
    assert_eq!(tools[0]["function"]["parameters"]["required"][0], "q");

    let redecoded = engine
        .decode_request(ProtocolId::OpenaiChat, &bytes)
        .expect("redecode chat request");
    assert_eq!(redecoded.value.items.len(), 6);
    assert_eq!(redecoded.value.tools.len(), 1);
    assert_eq!(redecoded.value.sampling.max_output_tokens, Some(512));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn chat_response_full_fixture_roundtrips_choices_tool_calls_and_usage() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/chat_response_full.json");
    let decoded = engine
        .decode_response(ProtocolId::OpenaiChat, fixture)
        .expect("decode full chat response");
    assert_eq!(decoded.value.id.as_deref(), Some("chatcmpl_1"));
    assert_eq!(decoded.value.model.as_deref(), Some("gpt-4.1"));
    assert_eq!(decoded.value.status.as_ir_name(), "completed");
    assert_eq!(decoded.value.finish, Some(FinishReason::ToolCalls));
    assert_eq!(decoded.value.items.len(), 2);
    let Item::Message(message) = &decoded.value.items[0] else {
        panic!("first item must be the assistant message");
    };
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(content_text(&message.content[0]), "Hello");
    let Item::ToolCall(call) = &decoded.value.items[1] else {
        panic!("second item must be a tool call");
    };
    assert_eq!(call.id, "call_9");
    assert_eq!(call.name, "lookup");
    assert_eq!(
        call.arguments.as_ref().map(|raw| raw.get()),
        Some("{\"q\":\"x\"}")
    );
    let usage = decoded.value.usage.as_ref().expect("usage");
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.total_tokens, Some(14));
    assert!(usage.extensions.get("completion_tokens_details").is_some());
    assert!(decoded.value.extensions.get("object").is_some());
    assert!(decoded.value.extensions.get("created").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode chat response");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["id"], "chatcmpl_1");
    assert_eq!(json["object"], "chat.completion");
    assert_eq!(json["created"], 123);
    let choices = json["choices"].as_array().expect("choices array");
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0]["index"], 0);
    assert_eq!(choices[0]["message"]["role"], "assistant");
    assert_eq!(choices[0]["message"]["content"], "Hello");
    assert_eq!(
        choices[0]["message"]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    assert_eq!(choices[0]["finish_reason"], "tool_calls");
    assert_eq!(json["usage"]["prompt_tokens"], 10);
    assert_eq!(json["usage"]["completion_tokens"], 4);
    assert_eq!(json["usage"]["total_tokens"], 14);
    assert_eq!(
        json["usage"]["completion_tokens_details"]["reasoning_tokens"],
        2
    );

    let redecoded = engine
        .decode_response(ProtocolId::OpenaiChat, &bytes)
        .expect("redecode chat response");
    assert_eq!(redecoded.value.items.len(), 2);
    assert_eq!(redecoded.value.finish, Some(FinishReason::ToolCalls));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn chat_unknown_role_item_stays_opaque_and_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{
      "model": "gpt-4.1",
      "messages": [
        {"role": "function", "name": "legacy", "content": "legacy result"},
        {"role": "user", "content": "hi"}
      ]
    }"#;
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, input)
        .expect("decode unknown role message");
    assert_eq!(decoded.value.items.len(), 2);
    let Item::Opaque { kind, payload, .. } = &decoded.value.items[0] else {
        panic!("unknown role must remain opaque");
    };
    assert_eq!(kind, "function");
    assert!(payload.get().contains("legacy result"));
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_request(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode request");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["messages"][0]["role"], "function");
    assert_eq!(json["messages"][0]["content"], "legacy result");
    assert_eq!(json["messages"][1]["content"], "hi");
}

#[test]
fn chat_request_stream_presence_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let explicit =
        br#"{"model":"gpt-4.1","stream":false,"messages":[{"role":"user","content":"hi"}]}"#;
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, explicit)
        .expect("decode explicit false stream");
    assert_eq!(decoded.value.stream, Some(false));
    let encoded = engine
        .encode_request(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode explicit false stream");
    let json = parse_value(&encoded.to_bytes().expect("bytes"));
    assert_eq!(json["stream"], false);

    let implicit = br#"{"model":"gpt-4.1","messages":[{"role":"user","content":"hi"}]}"#;
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, implicit)
        .expect("decode absent stream");
    assert_eq!(decoded.value.stream, None);
    let encoded = engine
        .encode_request(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode absent stream");
    let json = parse_value(&encoded.to_bytes().expect("bytes"));
    assert!(json.get("stream").is_none());
}

#[test]
fn chat_message_null_content_roundtrips_verbatim() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{
      "model": "gpt-4.1",
      "messages": [
        {"role": "user", "content": "lookup alpha and beta"},
        {
          "role": "assistant",
          "content": null,
          "tool_calls": [{
            "id": "prior_a",
            "type": "function",
            "function": {"name": "lookup", "arguments": "{\"q\":\"old\"}"}
          }]
        },
        {"role": "tool", "tool_call_id": "prior_a", "content": "old-result"}
      ]
    }"#;
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, input)
        .expect("decode null content history");
    let encoded = engine
        .encode_request(ProtocolId::OpenaiChat, decoded.value)
        .expect("encode null content history");
    let json = parse_value(&encoded.to_bytes().expect("bytes"));
    assert!(json["messages"][1]
        .as_object()
        .expect("assistant")
        .contains_key("content"));
    assert!(json["messages"][1]["content"].is_null());
}
