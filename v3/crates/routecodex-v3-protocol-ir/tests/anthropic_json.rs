use routecodex_v3_protocol_ir::{
    ContentPart, ContentPartKind, FinishReason, HookRegistry, Item, ProtocolId, ProtocolIrEngine,
    ProtocolRegistry, Role, ToolKind,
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
fn anthropic_request_full_fixture_decodes_to_typed_ir_and_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/anthropic_request_full.json");
    let decoded = engine
        .decode_request(ProtocolId::Anthropic, fixture)
        .expect("decode full anthropic request");

    assert_eq!(decoded.value.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(decoded.value.stream, Some(true));
    assert_eq!(decoded.value.sampling.temperature, Some(0.2));
    assert_eq!(decoded.value.sampling.top_p, Some(0.9));
    assert_eq!(decoded.value.sampling.top_k, Some(10));
    assert_eq!(decoded.value.sampling.max_output_tokens, Some(1024));
    assert_eq!(decoded.value.sampling.stop, vec!["DONE".to_owned()]);
    assert_eq!(
        decoded.value.metadata,
        vec![("user_id".to_owned(), "u1".to_owned())]
    );
    assert_eq!(decoded.value.tools.len(), 2);
    assert_eq!(decoded.value.tools[0].kind, ToolKind::Function);
    assert_eq!(decoded.value.tools[0].name.as_deref(), Some("lookup"));
    assert_eq!(
        decoded.value.tools[0].description.as_deref(),
        Some("Find docs")
    );
    assert!(decoded.value.tools[0]
        .payload
        .as_ref()
        .expect("tool payload")
        .get()
        .contains("\"input_schema\""));
    assert_eq!(
        decoded.value.tools[1].kind,
        ToolKind::Other("web_search_20250305".to_owned())
    );
    assert!(decoded.value.tools[1]
        .payload
        .as_ref()
        .expect("server tool payload")
        .get()
        .contains("\"max_uses\":3"));

    assert_eq!(decoded.value.items.len(), 7);
    let Item::Message(system) = &decoded.value.items[0] else {
        panic!("first item must be system message");
    };
    assert_eq!(system.role, Role::System);
    assert_eq!(system.content.len(), 2);
    assert_eq!(content_text(&system.content[0]), "You are careful.");
    let cache_control: Value = serde_json::from_str(
        system.content[1]
            .extensions
            .get("cache_control")
            .expect("cache_control raw")
            .get(),
    )
    .expect("cache_control value");
    assert_eq!(cache_control["type"], "ephemeral");

    let Item::Message(user) = &decoded.value.items[1] else {
        panic!("second item must be user message");
    };
    assert_eq!(user.role, Role::User);
    assert_eq!(user.content.len(), 2);
    assert_eq!(user.content[1].kind, ContentPartKind::Image);
    assert_eq!(user.content[1].media_type.as_deref(), Some("image/png"));
    assert_eq!(user.content[1].data.as_deref(), Some("aGVsbG8="));
    assert_eq!(
        user.content[1]
            .extensions
            .get("source")
            .map(|raw| raw.get()),
        Some("{\"type\":\"base64\"}")
    );

    let Item::Message(assistant) = &decoded.value.items[2] else {
        panic!("third item must be assistant message");
    };
    assert_eq!(assistant.role, Role::Assistant);
    assert_eq!(assistant.content.len(), 1);
    assert_eq!(content_text(&assistant.content[0]), "Calling tool");

    let Item::Reasoning(thinking) = &decoded.value.items[3] else {
        panic!("fourth item must be opaque thinking reasoning");
    };
    let thinking_raw: Value =
        serde_json::from_str(thinking.opaque.as_ref().expect("thinking opaque").get())
            .expect("thinking opaque value");
    assert_eq!(thinking_raw["signature"], "sig==");

    let Item::ToolCall(call) = &decoded.value.items[4] else {
        panic!("fifth item must be tool call");
    };
    assert_eq!(call.kind, ToolKind::Function);
    assert_eq!(call.id, "toolu_1");
    assert_eq!(call.name, "lookup");
    let arguments: Value =
        serde_json::from_str(call.arguments.as_ref().expect("arguments raw").get())
            .expect("arguments value");
    assert_eq!(arguments["q"], "rust");

    let Item::Message(continue_message) = &decoded.value.items[5] else {
        panic!("sixth item must be continue user message");
    };
    assert_eq!(continue_message.role, Role::User);
    assert_eq!(content_text(&continue_message.content[0]), "Continue");

    let Item::ToolResult(result) = &decoded.value.items[6] else {
        panic!("seventh item must be tool result");
    };
    assert_eq!(result.call_id, "toolu_1");
    assert_eq!(content_text(&result.content[0]), "result text");

    assert_eq!(
        decoded
            .value
            .tool_choice
            .as_ref()
            .map(|choice| choice.mode.as_ir_name()),
        Some("auto")
    );
    let reasoning = decoded
        .value
        .reasoning
        .as_ref()
        .expect("typed reasoning config");
    assert_eq!(reasoning.max_tokens, Some(1024));
    assert!(reasoning.extensions.get("type").is_some());
    assert!(decoded.value.extensions.get("thinking").is_none());
    assert!(decoded.value.extensions.get("unknown").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_request(ProtocolId::Anthropic, decoded.value)
        .expect("encode full anthropic request");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("encode bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["model"], "claude-sonnet-4-5");
    assert_eq!(json["stream"], true);
    assert_eq!(json["temperature"], 0.2);
    assert_eq!(json["top_p"], 0.9);
    assert_eq!(json["max_tokens"], 1024);
    assert_eq!(json["stop_sequences"][0], "DONE");
    assert_eq!(json["metadata"]["user_id"], "u1");
    assert_eq!(json["tool_choice"]["type"], "auto");
    assert_eq!(json["thinking"]["budget_tokens"], 1024);
    assert_eq!(json["unknown"]["keep"], true);

    let system = json["system"].as_array().expect("system array");
    assert_eq!(system[0]["type"], "text");
    assert_eq!(system[0]["text"], "You are careful.");
    assert_eq!(system[1]["cache_control"]["type"], "ephemeral");

    let messages = json["messages"].as_array().expect("messages array");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[0]["role"], "user");
    assert_eq!(messages[0]["content"][0]["type"], "text");
    assert_eq!(messages[0]["content"][1]["type"], "image");
    assert_eq!(messages[0]["content"][1]["source"]["type"], "base64");
    assert_eq!(
        messages[0]["content"][1]["source"]["media_type"],
        "image/png"
    );
    assert_eq!(messages[0]["content"][1]["source"]["data"], "aGVsbG8=");
    assert_eq!(messages[1]["role"], "assistant");
    let assistant_content = messages[1]["content"].as_array().expect("assistant blocks");
    assert_eq!(assistant_content.len(), 3);
    assert_eq!(assistant_content[1]["type"], "thinking");
    assert_eq!(assistant_content[1]["signature"], "sig==");
    assert_eq!(assistant_content[2]["type"], "tool_use");
    assert_eq!(assistant_content[2]["id"], "toolu_1");
    assert_eq!(assistant_content[2]["input"]["q"], "rust");
    assert_eq!(messages[2]["role"], "user");
    let user_content = messages[2]["content"].as_array().expect("user blocks");
    assert_eq!(user_content.len(), 2);
    assert_eq!(user_content[0]["type"], "text");
    assert_eq!(user_content[0]["text"], "Continue");
    assert_eq!(user_content[1]["type"], "tool_result");
    assert_eq!(user_content[1]["tool_use_id"], "toolu_1");
    assert_eq!(user_content[1]["content"][0]["text"], "result text");

    let tools = json["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 2);
    assert!(tools[0].get("type").is_none());
    assert_eq!(tools[0]["name"], "lookup");
    assert_eq!(tools[0]["description"], "Find docs");
    assert_eq!(tools[0]["input_schema"]["required"][0], "q");
    assert_eq!(tools[1]["type"], "web_search_20250305");
    assert_eq!(tools[1]["name"], "web_search");
    assert_eq!(tools[1]["max_uses"], 3);

    let redecoded = engine
        .decode_request(ProtocolId::Anthropic, &bytes)
        .expect("redecode anthropic request");
    assert_eq!(redecoded.value.items.len(), 7);
    assert_eq!(redecoded.value.tools.len(), 2);
    assert_eq!(redecoded.value.sampling.max_output_tokens, Some(1024));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn anthropic_response_full_fixture_roundtrips_content_usage_and_opaque_blocks() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/anthropic_response_full.json");
    let decoded = engine
        .decode_response(ProtocolId::Anthropic, fixture)
        .expect("decode full anthropic response");
    assert_eq!(decoded.value.id.as_deref(), Some("msg_1"));
    assert_eq!(decoded.value.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(decoded.value.status.as_ir_name(), "completed");
    assert_eq!(decoded.value.finish, Some(FinishReason::ToolCalls));
    assert_eq!(decoded.value.items.len(), 4);
    let Item::Reasoning(thinking) = &decoded.value.items[0] else {
        panic!("first item must be thinking reasoning");
    };
    let thinking_raw: Value =
        serde_json::from_str(thinking.opaque.as_ref().expect("thinking opaque").get())
            .expect("thinking opaque value");
    assert_eq!(thinking_raw["thinking"], "checked");
    let Item::Message(message) = &decoded.value.items[1] else {
        panic!("second item must be assistant message");
    };
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(content_text(&message.content[0]), "Hello");
    let Item::ToolCall(call) = &decoded.value.items[2] else {
        panic!("third item must be tool call");
    };
    assert_eq!(call.id, "toolu_9");
    assert_eq!(call.name, "lookup");
    let Item::Opaque { kind, payload, .. } = &decoded.value.items[3] else {
        panic!("fourth item must stay opaque");
    };
    assert_eq!(kind, "container_upload");
    let opaque: Value = serde_json::from_str(payload.get()).expect("opaque payload");
    assert_eq!(opaque["file_id"], "file_1");
    let usage = decoded.value.usage.as_ref().expect("usage");
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.cached_input_tokens, Some(3));
    assert!(usage
        .extensions
        .get("cache_creation_input_tokens")
        .is_some());
    assert!(decoded.value.extensions.get("type").is_some());
    assert!(decoded.value.extensions.get("role").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::Anthropic, decoded.value)
        .expect("encode anthropic response");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["id"], "msg_1");
    assert_eq!(json["type"], "message");
    assert_eq!(json["role"], "assistant");
    assert_eq!(json["model"], "claude-sonnet-4-5");
    assert_eq!(json["stop_reason"], "tool_use");
    assert_eq!(json["usage"]["input_tokens"], 10);
    assert_eq!(json["usage"]["output_tokens"], 4);
    assert_eq!(json["usage"]["cache_read_input_tokens"], 3);
    assert_eq!(json["usage"]["cache_creation_input_tokens"], 2);
    let content = json["content"].as_array().expect("content blocks");
    assert_eq!(content.len(), 4);
    assert_eq!(content[0]["type"], "thinking");
    assert_eq!(content[0]["signature"], "sig==");
    assert_eq!(content[1]["type"], "text");
    assert_eq!(content[1]["text"], "Hello");
    assert_eq!(content[2]["type"], "tool_use");
    assert_eq!(content[2]["input"]["q"], "x");
    assert_eq!(content[3]["type"], "container_upload");
    assert_eq!(content[3]["file_id"], "file_1");

    let redecoded = engine
        .decode_response(ProtocolId::Anthropic, &bytes)
        .expect("redecode anthropic response");
    assert_eq!(redecoded.value.items.len(), 4);
    assert_eq!(redecoded.value.finish, Some(FinishReason::ToolCalls));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn anthropic_string_system_and_simple_messages_roundtrip() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{
      "model": "claude-sonnet-4-5",
      "max_tokens": 16,
      "system": "Be brief.",
      "messages": [
        {"role": "user", "content": "Hi"},
        {"role": "assistant", "content": "Hello"}
      ]
    }"#;
    let decoded = engine
        .decode_request(ProtocolId::Anthropic, input)
        .expect("decode simple anthropic request");
    assert_eq!(decoded.value.items.len(), 3);
    let Item::Message(system) = &decoded.value.items[0] else {
        panic!("first item must be system");
    };
    assert_eq!(system.role, Role::System);
    assert_eq!(content_text(&system.content[0]), "Be brief.");
    let encoded = engine
        .encode_request(ProtocolId::Anthropic, decoded.value)
        .expect("encode simple anthropic request");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["system"], "Be brief.");
    assert_eq!(json["messages"][0]["content"], "Hi");
    assert_eq!(json["messages"][1]["content"], "Hello");
}

#[test]
fn anthropic_unknown_content_block_preserves_type_and_fields() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let input = br#"{
      "model": "claude-sonnet-4-5",
      "max_tokens": 16,
      "messages": [
        {
          "role": "assistant",
          "content": [
            {"type": "server_tool_use", "id": "srv_1", "name": "web_search", "input": {"q": "x"}}
          ]
        }
      ]
    }"#;
    let decoded = engine
        .decode_request(ProtocolId::Anthropic, input)
        .expect("decode unknown content block");
    let Item::Message(message) = &decoded.value.items[0] else {
        panic!("first item must be assistant message");
    };
    assert_eq!(
        message.content[0].kind,
        ContentPartKind::Other("server_tool_use".to_owned())
    );
    assert_eq!(
        message.content[0]
            .extensions
            .get("name")
            .map(|raw| raw.get()),
        Some("\"web_search\"")
    );
    let encoded = engine
        .encode_request(ProtocolId::Anthropic, decoded.value)
        .expect("encode unknown content block");
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["messages"][0]["content"][0]["type"], "server_tool_use");
    assert_eq!(json["messages"][0]["content"][0]["id"], "srv_1");
    assert_eq!(json["messages"][0]["content"][0]["name"], "web_search");
    assert_eq!(json["messages"][0]["content"][0]["input"]["q"], "x");
}
