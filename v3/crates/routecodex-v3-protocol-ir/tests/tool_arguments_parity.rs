use routecodex_v3_protocol_ir::{
    CanonicalRequest, HookRegistry, Item, ProtocolId, ProtocolIrEngine, ProtocolRegistry, ToolCall,
    ToolKind,
};
use serde_json::value::RawValue;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn raw(text: &str) -> Box<RawValue> {
    serde_json::from_str(text).expect("valid raw JSON")
}

fn request_with_call(arguments: Box<RawValue>) -> CanonicalRequest {
    CanonicalRequest {
        model: Some("m".to_owned()),
        items: vec![Item::ToolCall(ToolCall {
            kind: ToolKind::Function,
            id: "call_1".to_owned(),
            name: "lookup".to_owned(),
            namespace: None,
            arguments: Some(arguments),
            extensions: Default::default(),
        })],
        ..CanonicalRequest::default()
    }
}

fn tool_call(request: &CanonicalRequest) -> &ToolCall {
    request
        .items
        .iter()
        .find_map(|item| match item {
            Item::ToolCall(call) => Some(call),
            _ => None,
        })
        .expect("decoded request must contain a tool call")
}

#[test]
fn tool_arguments_roundtrip_across_all_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = request_with_call(raw("{\"q\":\"x\",\"n\":2}"));

    for target in ProtocolId::ALL {
        let encoded = engine
            .encode_request(target, source.clone())
            .unwrap_or_else(|error| panic!("encode {target:?} failed: {error}"));
        let bytes = encoded.to_bytes().expect("encoded bytes");
        let decoded = engine
            .decode_request(target, &bytes)
            .unwrap_or_else(|error| panic!("decode {target:?} failed: {error}"));
        let call = tool_call(&decoded.value);
        assert_eq!(call.id, "call_1", "target {target:?}");
        assert_eq!(call.name, "lookup", "target {target:?}");
        assert_eq!(
            call.arguments.as_ref().map(|value| value.get()),
            Some("{\"q\":\"x\",\"n\":2}"),
            "target {target:?}"
        );
        assert_eq!(decoded.stats.raw_value_clones, 0, "target {target:?}");
        assert_eq!(decoded.stats.deep_value_copies, 0, "target {target:?}");
    }
}

#[test]
fn string_tool_arguments_are_normalized_from_chat_and_responses() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let chat = br#"{"model":"m","messages":[{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"{\"q\":\"x\"}"}}]}]}"#;
    let responses = br#"{"model":"m","input":[{"type":"function_call","call_id":"call_1","name":"lookup","arguments":"{\"q\":\"x\"}"}]}"#;

    for (protocol, bytes) in [
        (ProtocolId::OpenaiChat, chat.as_slice()),
        (ProtocolId::Responses, responses.as_slice()),
    ] {
        let decoded = engine
            .decode_request(protocol, bytes)
            .unwrap_or_else(|error| panic!("decode {protocol:?} failed: {error}"));
        let call = tool_call(&decoded.value);
        assert_eq!(
            call.arguments.as_ref().map(|value| value.get()),
            Some("{\"q\":\"x\"}"),
            "source {protocol:?}"
        );
    }
}

#[test]
fn malformed_tool_arguments_are_preserved_with_typed_shape_mapping() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let chat = br#"{"model":"m","messages":[{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"lookup","arguments":"not json"}}]}]}"#;
    let decoded = engine
        .decode_request(ProtocolId::OpenaiChat, chat)
        .expect("decode malformed chat arguments");
    assert_eq!(
        tool_call(&decoded.value)
            .arguments
            .as_ref()
            .map(|value| value.get()),
        Some("\"not json\"")
    );

    let anthropic = engine
        .encode_request(ProtocolId::Anthropic, decoded.value.clone())
        .expect("encode malformed arguments as anthropic tool_use");
    let anthropic_json: serde_json::Value =
        serde_json::from_slice(&anthropic.to_bytes().expect("anthropic bytes"))
            .expect("anthropic json");
    assert_eq!(
        anthropic_json["messages"][0]["content"][0]["input"]["input"],
        "not json"
    );

    let gemini = engine
        .encode_request(ProtocolId::Gemini, decoded.value.clone())
        .expect("encode malformed arguments as gemini functionCall");
    let gemini_json: serde_json::Value =
        serde_json::from_slice(&gemini.to_bytes().expect("gemini bytes")).expect("gemini json");
    assert_eq!(
        gemini_json["contents"][0]["parts"][0]["functionCall"]["args"],
        "not json"
    );

    let responses = engine
        .encode_request(ProtocolId::Responses, decoded.value)
        .expect("encode malformed arguments as responses");
    let responses_json: serde_json::Value =
        serde_json::from_slice(&responses.to_bytes().expect("responses bytes"))
            .expect("responses json");
    let call = responses_json["input"]
        .as_array()
        .expect("responses input array")
        .iter()
        .find(|item| item["type"] == "function_call")
        .expect("responses function_call item");
    assert_eq!(
        call["arguments"], "not json",
        "string-shaped protocols must preserve the original malformed string"
    );
}
