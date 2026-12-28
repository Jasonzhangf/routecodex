use routecodex_v3_protocol_ir::{
    CanonicalRequest, ContentPart, ContentPartKind, HookRegistry, Item, Message, ProtocolId,
    ProtocolIrEngine, ProtocolRegistry, Role,
};
use serde_json::Value;

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn request_with_part(part: ContentPart) -> CanonicalRequest {
    CanonicalRequest {
        model: Some("m".to_owned()),
        items: vec![Item::Message(Message {
            role: Role::User,
            content: vec![part],
            ..Message::default()
        })],
        ..CanonicalRequest::default()
    }
}

fn message_part<'a>(request: &'a CanonicalRequest, context: &str) -> &'a ContentPart {
    request
        .items
        .iter()
        .find_map(|item| match item {
            Item::Message(message) if message.role == Role::User => message.content.first(),
            _ => None,
        })
        .unwrap_or_else(|| panic!("missing user content part for {context}"))
}

fn image_data_part() -> ContentPart {
    ContentPart {
        kind: ContentPartKind::Image,
        data: Some("aGVsbG8=".to_owned()),
        media_type: Some("image/png".to_owned()),
        ..ContentPart::default()
    }
}

#[test]
fn base64_image_roundtrips_across_all_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = request_with_part(image_data_part());

    for target in ProtocolId::ALL {
        let encoded = engine
            .encode_request(target, source.clone())
            .unwrap_or_else(|error| panic!("encode {target:?} failed: {error}"));
        let bytes = encoded.to_bytes().expect("encoded bytes");
        let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
        match target {
            ProtocolId::OpenaiChat => {
                assert_eq!(
                    json["messages"][0]["content"][0]["image_url"]["url"],
                    "data:image/png;base64,aGVsbG8="
                );
            }
            ProtocolId::Responses => {
                assert_eq!(
                    json["input"][0]["content"][0]["image_url"],
                    "data:image/png;base64,aGVsbG8="
                );
            }
            ProtocolId::Anthropic => {
                let source = &json["messages"][0]["content"][0]["source"];
                assert_eq!(source["type"], "base64");
                assert_eq!(source["media_type"], "image/png");
                assert_eq!(source["data"], "aGVsbG8=");
            }
            ProtocolId::Gemini => {
                let inline = &json["contents"][0]["parts"][0]["inlineData"];
                assert_eq!(inline["mimeType"], "image/png");
                assert_eq!(inline["data"], "aGVsbG8=");
            }
        }
        let decoded = engine
            .decode_request(target, &bytes)
            .unwrap_or_else(|error| panic!("decode {target:?} failed: {error}"));
        let part = message_part(&decoded.value, target.as_str());
        assert_eq!(part.kind, ContentPartKind::Image, "target {target:?}");
        assert_eq!(part.data.as_deref(), Some("aGVsbG8="), "target {target:?}");
        assert_eq!(
            part.media_type.as_deref(),
            Some("image/png"),
            "target {target:?}"
        );
        assert!(part.url.is_none(), "target {target:?}");
        assert_eq!(decoded.stats.raw_value_clones, 0, "target {target:?}");
        assert_eq!(decoded.stats.deep_value_copies, 0, "target {target:?}");
    }
}

#[test]
fn remote_image_url_roundtrips_between_url_capable_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = request_with_part(ContentPart {
        kind: ContentPartKind::Image,
        url: Some("https://example.com/a.png".to_owned()),
        ..ContentPart::default()
    });

    for target in [
        ProtocolId::OpenaiChat,
        ProtocolId::Responses,
        ProtocolId::Anthropic,
    ] {
        let encoded = engine
            .encode_request(target, source.clone())
            .unwrap_or_else(|error| panic!("encode {target:?} failed: {error}"));
        let bytes = encoded.to_bytes().expect("encoded bytes");
        let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
        if target == ProtocolId::Anthropic {
            assert_eq!(json["messages"][0]["content"][0]["source"]["type"], "url");
        }
        let decoded = engine
            .decode_request(target, &bytes)
            .unwrap_or_else(|error| panic!("decode {target:?} failed: {error}"));
        let part = message_part(&decoded.value, target.as_str());
        assert_eq!(part.kind, ContentPartKind::Image, "target {target:?}");
        assert_eq!(
            part.url.as_deref(),
            Some("https://example.com/a.png"),
            "target {target:?}"
        );
        assert!(part.data.is_none(), "target {target:?}");
    }
}

#[test]
fn chat_and_responses_data_uri_normalize_to_typed_media() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let chat = br#"{"model":"m","messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,aGVsbG8="}}]}]}"#;
    let responses = br#"{"model":"m","input":[{"role":"user","content":[{"type":"input_image","image_url":"data:image/png;base64,aGVsbG8="}]}]}"#;

    for (protocol, bytes) in [
        (ProtocolId::OpenaiChat, chat.as_slice()),
        (ProtocolId::Responses, responses.as_slice()),
    ] {
        let decoded = engine
            .decode_request(protocol, bytes)
            .unwrap_or_else(|error| panic!("decode {protocol:?} failed: {error}"));
        let part = message_part(&decoded.value, protocol.as_str());
        assert_eq!(part.kind, ContentPartKind::Image);
        assert_eq!(part.data.as_deref(), Some("aGVsbG8="));
        assert_eq!(part.media_type.as_deref(), Some("image/png"));
        assert!(part.url.is_none());
    }
}
