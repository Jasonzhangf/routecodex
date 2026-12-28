use routecodex_v3_protocol_ir::{
    ContentPartKind, FinishReason, HookRegistry, Item, ProtocolId, ProtocolIrEngine,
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

fn content_text(part: &routecodex_v3_protocol_ir::ContentPart) -> &str {
    part.text.as_deref().unwrap_or_default()
}

#[test]
fn gemini_request_full_fixture_decodes_to_typed_ir_and_roundtrips() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/gemini_request_full.json");
    let decoded = engine
        .decode_request(ProtocolId::Gemini, fixture)
        .expect("decode full gemini request");

    assert_eq!(decoded.value.model.as_deref(), Some("gemini-2.5-pro"));
    assert_eq!(decoded.value.sampling.temperature, Some(0.2));
    assert_eq!(decoded.value.sampling.top_p, Some(0.9));
    assert_eq!(decoded.value.sampling.top_k, Some(10));
    assert_eq!(decoded.value.sampling.max_output_tokens, Some(1024));
    assert_eq!(decoded.value.sampling.seed, Some(7));
    assert_eq!(decoded.value.sampling.stop, vec!["DONE".to_owned()]);
    assert!(decoded
        .value
        .sampling
        .extensions
        .get("candidateCount")
        .is_some());
    assert!(decoded
        .value
        .sampling
        .extensions
        .get("responseMimeType")
        .is_some());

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
        .expect("parameters payload")
        .get()
        .contains("\"parameters\""));
    assert!(decoded.value.tools[0].grouped);
    assert!(decoded.value.tools[0]
        .group_extensions
        .get("googleSearch")
        .is_some());
    assert_eq!(decoded.value.tools[1].name.as_deref(), Some("echo"));

    assert_eq!(decoded.value.items.len(), 7);
    let Item::Message(system) = &decoded.value.items[0] else {
        panic!("first item must be system message");
    };
    assert_eq!(system.role, Role::System);
    assert_eq!(system.content.len(), 2);
    assert_eq!(content_text(&system.content[1]), "Use tools.");

    let Item::Message(user) = &decoded.value.items[1] else {
        panic!("second item must be user message");
    };
    assert_eq!(user.role, Role::User);
    assert_eq!(user.content.len(), 2);
    assert_eq!(user.content[1].kind, ContentPartKind::Image);
    assert_eq!(user.content[1].media_type.as_deref(), Some("image/png"));
    assert_eq!(user.content[1].data.as_deref(), Some("aGVsbG8="));

    let Item::Message(assistant) = &decoded.value.items[2] else {
        panic!("third item must be assistant message");
    };
    assert_eq!(assistant.role, Role::Assistant);
    assert_eq!(assistant.content.len(), 1);
    assert_eq!(content_text(&assistant.content[0]), "Calling tool");

    let Item::Reasoning(thinking) = &decoded.value.items[3] else {
        panic!("fourth item must be reasoning");
    };
    let thinking_raw: Value =
        serde_json::from_str(thinking.opaque.as_ref().expect("opaque thinking").get())
            .expect("thinking value");
    assert_eq!(thinking_raw["thought"], true);
    assert_eq!(thinking_raw["text"], "need lookup");

    let Item::ToolCall(call) = &decoded.value.items[4] else {
        panic!("fifth item must be tool call");
    };
    assert_eq!(call.kind, ToolKind::Function);
    assert_eq!(call.id, "call_1");
    assert_eq!(call.name, "lookup");
    let arguments: Value =
        serde_json::from_str(call.arguments.as_ref().expect("args raw").get()).expect("args value");
    assert_eq!(arguments["q"], "rust");

    let Item::Message(continue_message) = &decoded.value.items[5] else {
        panic!("sixth item must be user message");
    };
    assert_eq!(continue_message.role, Role::User);
    assert_eq!(content_text(&continue_message.content[0]), "Continue");

    let Item::ToolResult(result) = &decoded.value.items[6] else {
        panic!("seventh item must be tool result");
    };
    assert_eq!(result.call_id, "call_1");
    assert_eq!(result.name.as_deref(), Some("lookup"));
    let function_response: Value = serde_json::from_str(
        result
            .extensions
            .get("functionResponse")
            .expect("raw functionResponse extension")
            .get(),
    )
    .expect("functionResponse value");
    assert_eq!(function_response["response"]["output"], "result text");

    assert!(decoded.value.extensions.get("toolConfig").is_some());
    assert!(decoded.value.extensions.get("unknown").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_request(ProtocolId::Gemini, decoded.value)
        .expect("encode full gemini request");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("encode bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["model"], "gemini-2.5-pro");
    assert_eq!(json["systemInstruction"]["parts"][0]["text"], "Be careful.");
    assert_eq!(json["systemInstruction"]["parts"][1]["text"], "Use tools.");
    assert_eq!(json["generationConfig"]["temperature"], 0.2);
    assert_eq!(json["generationConfig"]["topP"], 0.9);
    assert_eq!(json["generationConfig"]["topK"], 10);
    assert_eq!(json["generationConfig"]["maxOutputTokens"], 1024);
    assert_eq!(json["generationConfig"]["stopSequences"][0], "DONE");
    assert_eq!(json["generationConfig"]["seed"], 7);
    assert_eq!(json["generationConfig"]["candidateCount"], 2);
    assert_eq!(
        json["generationConfig"]["responseMimeType"],
        "application/json"
    );
    assert_eq!(json["toolConfig"]["functionCallingConfig"]["mode"], "AUTO");
    assert_eq!(json["unknown"]["keep"], true);

    let tools = json["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["googleSearch"], serde_json::json!({}));
    let declarations = tools[0]["functionDeclarations"]
        .as_array()
        .expect("functionDeclarations");
    assert_eq!(declarations.len(), 2);
    assert_eq!(declarations[0]["name"], "lookup");
    assert_eq!(declarations[0]["description"], "Find docs");
    assert_eq!(declarations[0]["parameters"]["required"][0], "q");
    assert_eq!(declarations[1]["name"], "echo");

    let contents = json["contents"].as_array().expect("contents array");
    assert_eq!(contents.len(), 3);
    assert_eq!(contents[0]["role"], "user");
    assert_eq!(contents[0]["parts"][0]["text"], "Find this");
    assert_eq!(
        contents[0]["parts"][1]["inlineData"]["mimeType"],
        "image/png"
    );
    assert_eq!(contents[0]["parts"][1]["inlineData"]["data"], "aGVsbG8=");
    assert_eq!(contents[1]["role"], "model");
    let model_parts = contents[1]["parts"].as_array().expect("model parts");
    assert_eq!(model_parts.len(), 3);
    assert_eq!(model_parts[0]["text"], "Calling tool");
    assert_eq!(model_parts[1]["thought"], true);
    assert_eq!(model_parts[1]["text"], "need lookup");
    assert_eq!(model_parts[2]["functionCall"]["name"], "lookup");
    assert_eq!(model_parts[2]["functionCall"]["id"], "call_1");
    assert_eq!(model_parts[2]["functionCall"]["args"]["q"], "rust");
    assert_eq!(contents[2]["role"], "user");
    let user_parts = contents[2]["parts"].as_array().expect("user parts");
    assert_eq!(user_parts.len(), 2);
    assert_eq!(user_parts[0]["text"], "Continue");
    assert_eq!(user_parts[1]["functionResponse"]["name"], "lookup");
    assert_eq!(user_parts[1]["functionResponse"]["id"], "call_1");
    assert_eq!(
        user_parts[1]["functionResponse"]["response"]["output"],
        "result text"
    );

    let redecoded = engine
        .decode_request(ProtocolId::Gemini, &bytes)
        .expect("redecode gemini request");
    assert_eq!(redecoded.value.items.len(), 7);
    assert_eq!(redecoded.value.tools.len(), 2);
    assert_eq!(redecoded.value.sampling.seed, Some(7));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}

#[test]
fn gemini_response_full_fixture_roundtrips_content_usage_and_extensions() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let fixture = include_bytes!("data/gemini_response_full.json");
    let decoded = engine
        .decode_response(ProtocolId::Gemini, fixture)
        .expect("decode full gemini response");
    assert_eq!(decoded.value.id.as_deref(), Some("resp_1"));
    assert_eq!(decoded.value.model.as_deref(), Some("gemini-2.5-pro"));
    assert_eq!(decoded.value.status.as_ir_name(), "completed");
    assert_eq!(decoded.value.finish, Some(FinishReason::Stop));
    assert_eq!(decoded.value.items.len(), 3);
    let Item::Message(message) = &decoded.value.items[0] else {
        panic!("first item must be assistant message");
    };
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(content_text(&message.content[0]), "Hello");
    let Item::Reasoning(thinking) = &decoded.value.items[1] else {
        panic!("second item must be reasoning");
    };
    let thinking_raw: Value =
        serde_json::from_str(thinking.opaque.as_ref().expect("opaque thinking").get())
            .expect("thinking value");
    assert_eq!(thinking_raw["thought"], true);
    let Item::ToolCall(call) = &decoded.value.items[2] else {
        panic!("third item must be tool call");
    };
    assert_eq!(call.id, "call_9");
    assert_eq!(call.name, "lookup");
    let usage = decoded.value.usage.as_ref().expect("usage");
    assert_eq!(usage.input_tokens, Some(10));
    assert_eq!(usage.output_tokens, Some(4));
    assert_eq!(usage.total_tokens, Some(15));
    assert_eq!(usage.reasoning_tokens, Some(1));
    assert_eq!(usage.cached_input_tokens, Some(3));
    assert!(usage.extensions.get("promptTokensDetails").is_some());
    assert!(decoded.value.extensions.get("promptFeedback").is_some());
    assert_eq!(decoded.stats.raw_value_clones, 0);
    assert_eq!(decoded.stats.deep_value_copies, 0);

    let encoded = engine
        .encode_response(ProtocolId::Gemini, decoded.value)
        .expect("encode gemini response");
    assert_eq!(encoded.stats.raw_value_clones, 0);
    assert_eq!(encoded.stats.deep_value_copies, 0);
    let bytes = encoded.to_bytes().expect("bytes");
    let json = parse_value(&bytes);
    assert_eq!(json["responseId"], "resp_1");
    assert_eq!(json["modelVersion"], "gemini-2.5-pro");
    assert_eq!(
        json["promptFeedback"]["blockReason"],
        "BLOCK_REASON_UNSPECIFIED"
    );
    let candidates = json["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["index"], 0);
    assert_eq!(candidates[0]["finishReason"], "STOP");
    assert_eq!(candidates[0]["content"]["role"], "model");
    let parts = candidates[0]["content"]["parts"].as_array().expect("parts");
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[0]["text"], "Hello");
    assert_eq!(parts[1]["thought"], true);
    assert_eq!(parts[1]["text"], "checked");
    assert_eq!(parts[2]["functionCall"]["name"], "lookup");
    assert_eq!(parts[2]["functionCall"]["args"]["q"], "x");
    let usage = &json["usageMetadata"];
    assert_eq!(usage["promptTokenCount"], 10);
    assert_eq!(usage["candidatesTokenCount"], 4);
    assert_eq!(usage["totalTokenCount"], 15);
    assert_eq!(usage["thoughtsTokenCount"], 1);
    assert_eq!(usage["cachedContentTokenCount"], 3);
    assert_eq!(usage["promptTokensDetails"][0]["modality"], "TEXT");

    let redecoded = engine
        .decode_response(ProtocolId::Gemini, &bytes)
        .expect("redecode gemini response");
    assert_eq!(redecoded.value.items.len(), 3);
    assert_eq!(redecoded.value.finish, Some(FinishReason::Stop));
    assert_eq!(redecoded.stats.raw_value_clones, 0);
    assert_eq!(redecoded.stats.deep_value_copies, 0);
}
