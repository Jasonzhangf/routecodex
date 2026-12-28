use routecodex_v3_protocol_ir::{
    CanonicalRequest, ContentPart, ContentPartKind, HookRegistry, Item, ProtocolId,
    ProtocolIrEngine, ProtocolRegistry, ToolKind, ToolResult,
};
use serde_json::Value;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn request_with_tool_result() -> CanonicalRequest {
    CanonicalRequest {
        model: Some("m".to_owned()),
        items: vec![Item::ToolResult(ToolResult {
            kind: ToolKind::Function,
            call_id: "call_1".to_owned(),
            name: Some("lookup".to_owned()),
            content: vec![ContentPart {
                kind: ContentPartKind::Text,
                text: Some("result text".to_owned()),
                ..ContentPart::default()
            }],
            is_error: false,
            extensions: Default::default(),
        })],
        ..CanonicalRequest::default()
    }
}

fn tool_result(request: &CanonicalRequest) -> &ToolResult {
    request
        .items
        .iter()
        .find_map(|item| match item {
            Item::ToolResult(result) => Some(result),
            _ => None,
        })
        .expect("decoded request must contain a tool result")
}

#[test]
fn tool_result_text_roundtrips_across_all_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = request_with_tool_result();

    for target in ProtocolId::ALL {
        let encoded = engine
            .encode_request(target, source.clone())
            .unwrap_or_else(|error| panic!("encode {target:?} failed: {error}"));
        let bytes = encoded.to_bytes().expect("encoded bytes");
        let decoded = engine
            .decode_request(target, &bytes)
            .unwrap_or_else(|error| panic!("decode {target:?} failed: {error}"));
        let result = tool_result(&decoded.value);
        assert_eq!(result.call_id, "call_1", "target {target:?}");
        assert_eq!(result.name.as_deref(), Some("lookup"), "target {target:?}");
        assert_eq!(result.content.len(), 1, "target {target:?}");
        assert_eq!(result.content[0].kind, ContentPartKind::Text);
        assert_eq!(
            result.content[0].text.as_deref(),
            Some("result text"),
            "target {target:?}"
        );
        assert_eq!(decoded.stats.raw_value_clones, 0, "target {target:?}");
        assert_eq!(decoded.stats.deep_value_copies, 0, "target {target:?}");
    }
}

#[test]
fn gemini_function_response_output_maps_to_typed_content_and_preserves_extensions() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let wire = br#"{"contents":[{"role":"user","parts":[{"functionResponse":{"name":"lookup","id":"call_1","response":{"output":"result text","meta":{"trace":"t1"}}}}]}]}"#;
    let decoded = engine
        .decode_request(ProtocolId::Gemini, wire)
        .expect("decode gemini functionResponse");
    let result = tool_result(&decoded.value);
    assert_eq!(result.content.len(), 1);
    assert_eq!(result.content[0].text.as_deref(), Some("result text"));
    let extension: Value = serde_json::from_str(
        result
            .extensions
            .get("functionResponse")
            .expect("extension")
            .get(),
    )
    .expect("extension JSON");
    assert_eq!(extension["response"]["meta"]["trace"], "t1");
    assert!(extension["response"].get("output").is_none());

    let encoded = engine
        .encode_request(ProtocolId::Gemini, decoded.value)
        .expect("encode gemini functionResponse");
    let encoded_json: Value =
        serde_json::from_slice(&encoded.to_bytes().expect("encoded bytes")).expect("JSON");
    let response = &encoded_json["contents"][0]["parts"][0]["functionResponse"]["response"];
    assert_eq!(response["output"], "result text");
    assert_eq!(response["meta"]["trace"], "t1");
}
