use routecodex_v3_protocol_ir::{
    CanonicalRequest, DecodeOutcome, DiagnosticKind, EncodeOutcome, Extensions, HookRegistry, Item,
    Message, ProtocolId, ProtocolIrEngine, ProtocolRegistry, ResponseFormat, Role,
};
use serde_json::{json, Value};

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn request_with_format(format: ResponseFormat) -> CanonicalRequest {
    CanonicalRequest {
        model: Some("m".to_owned()),
        items: vec![Item::Message(Message {
            role: Role::User,
            content: Vec::new(),
            ..Message::default()
        })],
        response_format: Some(format),
        ..CanonicalRequest::default()
    }
}

fn raw_json(text: &str) -> Box<serde_json::value::RawValue> {
    serde_json::value::RawValue::from_string(text.to_owned()).expect("raw fixture")
}

fn schema_format(name: Option<&str>, schema: &str) -> ResponseFormat {
    ResponseFormat::JsonSchema {
        name: name.map(str::to_owned),
        description: Some("answer payload".to_owned()),
        schema: raw_json(schema),
        strict: Some(true),
        extensions: Extensions::new(),
        schema_extensions: Extensions::new(),
    }
}

fn decode_json(
    engine: &ProtocolIrEngine<'_>,
    protocol: ProtocolId,
    value: &Value,
) -> DecodeOutcome<CanonicalRequest> {
    let bytes = serde_json::to_vec(value).expect("fixture bytes");
    engine
        .decode_request(protocol, &bytes)
        .unwrap_or_else(|error| panic!("decode {protocol:?} failed: {error}"))
}

fn encode_json(
    engine: &ProtocolIrEngine<'_>,
    protocol: ProtocolId,
    request: CanonicalRequest,
) -> EncodeOutcome {
    engine
        .encode_request(protocol, request)
        .unwrap_or_else(|error| panic!("encode {protocol:?} failed: {error}"))
}

fn encoded_value(encoded: &EncodeOutcome) -> Value {
    let bytes = encoded.to_bytes().expect("encoded bytes");
    serde_json::from_slice(&bytes).expect("encoded JSON")
}

fn wire_format(json: &Value, protocol: ProtocolId) -> &Value {
    match protocol {
        ProtocolId::OpenaiChat => &json["response_format"],
        ProtocolId::Responses => &json["text"]["format"],
        ProtocolId::Gemini => &json["generationConfig"],
        ProtocolId::Anthropic => panic!("anthropic has no response_format wire shape"),
    }
}

fn assert_zero_copy(decoded: &DecodeOutcome<CanonicalRequest>, context: &str) {
    assert_eq!(decoded.stats.raw_value_clones, 0, "{context}");
    assert_eq!(decoded.stats.deep_value_copies, 0, "{context}");
}

#[test]
fn text_and_json_object_formats_roundtrip_across_supported_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    for format in [
        ResponseFormat::Text {
            extensions: Extensions::new(),
        },
        ResponseFormat::JsonObject {
            extensions: Extensions::new(),
        },
    ] {
        let is_json_object = matches!(format, ResponseFormat::JsonObject { .. });
        let source = request_with_format(format);
        for target in [
            ProtocolId::OpenaiChat,
            ProtocolId::Responses,
            ProtocolId::Gemini,
        ] {
            let encoded = encode_json(&engine, target, source.clone());
            let json = encoded_value(&encoded);
            let wire = wire_format(&json, target);
            match target {
                ProtocolId::OpenaiChat | ProtocolId::Responses => {
                    let expected = if is_json_object {
                        "json_object"
                    } else {
                        "text"
                    };
                    assert_eq!(wire["type"], expected, "target {target:?}");
                }
                ProtocolId::Gemini => {
                    let expected = if is_json_object {
                        "application/json"
                    } else {
                        "text/plain"
                    };
                    assert_eq!(wire["responseMimeType"], expected, "target {target:?}");
                }
                ProtocolId::Anthropic => unreachable!("Anthropic is not a supported target"),
            }
            let decoded = decode_json(&engine, target, &json);
            let decoded_format = decoded
                .value
                .response_format
                .as_ref()
                .unwrap_or_else(|| panic!("target {target:?} must decode response_format"));
            assert_eq!(
                matches!(decoded_format, ResponseFormat::JsonObject { .. }),
                is_json_object,
                "target {target:?}"
            );
            assert_zero_copy(&decoded, &format!("target {target:?}"));
        }
    }
}

#[test]
fn json_schema_maps_between_chat_responses_and_gemini() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let schema = r#"{"title":"answer","type":"object","properties":{"q":{"type":"string"}},"required":["q"]}"#;
    let source = request_with_format(schema_format(Some("answer"), schema));

    for target in [ProtocolId::OpenaiChat, ProtocolId::Responses] {
        let encoded = encode_json(&engine, target, source.clone());
        let json = encoded_value(&encoded);
        let wire = wire_format(&json, target);
        if target == ProtocolId::OpenaiChat {
            assert_eq!(wire["type"], "json_schema");
            assert_eq!(wire["json_schema"]["name"], "answer");
            assert_eq!(wire["json_schema"]["description"], "answer payload");
            assert_eq!(wire["json_schema"]["strict"], true);
            assert_eq!(wire["json_schema"]["schema"]["title"], "answer");
        } else {
            assert_eq!(wire["type"], "json_schema");
            assert_eq!(wire["name"], "answer");
            assert_eq!(wire["description"], "answer payload");
            assert_eq!(wire["strict"], true);
            assert_eq!(wire["schema"]["title"], "answer");
        }

        let decoded = decode_json(&engine, target, &json);
        let Some(ResponseFormat::JsonSchema {
            name,
            description,
            schema: roundtripped_schema,
            strict,
            ..
        }) = decoded.value.response_format.as_ref()
        else {
            panic!("target {target:?} must decode json_schema");
        };
        assert_eq!(name.as_deref(), Some("answer"));
        assert_eq!(description.as_deref(), Some("answer payload"));
        assert_eq!(strict, &Some(true));
        assert_eq!(
            serde_json::from_str::<Value>(roundtripped_schema.get()).expect("schema JSON"),
            serde_json::from_str::<Value>(schema).expect("fixture schema JSON")
        );
        assert_zero_copy(&decoded, &format!("target {target:?}"));
    }

    let encoded = encode_json(&engine, ProtocolId::Gemini, source);
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode
            && diagnostic.field == "response_format"
            && diagnostic.reason.contains("responseSchema")
    }));
    let json = encoded_value(&encoded);
    let generation = &json["generationConfig"];
    assert_eq!(generation["responseMimeType"], "application/json");
    assert_eq!(generation["responseSchema"]["title"], "answer");
    assert_eq!(
        generation["responseSchema"]["properties"]["q"]["type"],
        "string"
    );

    let decoded = decode_json(&engine, ProtocolId::Gemini, &json);
    let Some(ResponseFormat::JsonSchema {
        name,
        schema: roundtripped_schema,
        ..
    }) = decoded.value.response_format.as_ref()
    else {
        panic!("Gemini must decode responseSchema");
    };
    assert_eq!(name.as_deref(), Some("answer"));
    assert_eq!(
        serde_json::from_str::<Value>(roundtripped_schema.get()).expect("schema JSON"),
        serde_json::from_str::<Value>(schema).expect("fixture schema JSON")
    );
    assert_zero_copy(&decoded, "Gemini response schema");
}

#[test]
fn responses_text_verbosity_and_format_roundtrip_but_anthropic_reports_drop() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let wire = json!({
        "model": "m",
        "input": "hi",
        "text": {
            "verbosity": "low",
            "format": {"type": "json_object", "format_extra": 1}
        }
    });
    let decoded = decode_json(&engine, ProtocolId::Responses, &wire);
    assert!(matches!(
        decoded.value.response_format,
        Some(ResponseFormat::JsonObject { .. })
    ));
    assert!(decoded.value.extensions.get("text").is_some());
    assert_zero_copy(&decoded, "Responses text.format");

    let encoded = encode_json(&engine, ProtocolId::Responses, decoded.value);
    let json = encoded_value(&encoded);
    assert_eq!(json["text"]["verbosity"], "low");
    assert_eq!(json["text"]["format"]["type"], "json_object");
    assert_eq!(json["text"]["format"]["format_extra"], 1);

    let source = request_with_format(ResponseFormat::JsonObject {
        extensions: Extensions::new(),
    });
    let encoded = encode_json(&engine, ProtocolId::Anthropic, source);
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "response_format"
    }));
}

#[test]
fn chat_json_schema_and_opaque_format_extensions_are_preserved() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let wire = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "response_format": {
            "type": "json_schema",
            "outer_extra": 2,
            "json_schema": {
                "name": "answer",
                "schema": {"type": "object"},
                "inner_extra": 1
            }
        }
    });
    let decoded = decode_json(&engine, ProtocolId::OpenaiChat, &wire);
    let Some(ResponseFormat::JsonSchema {
        extensions,
        schema_extensions,
        ..
    }) = decoded.value.response_format.as_ref()
    else {
        panic!("Chat must decode json_schema");
    };
    assert!(extensions.get("outer_extra").is_some());
    assert!(schema_extensions.get("inner_extra").is_some());
    assert_zero_copy(&decoded, "Chat json_schema extensions");

    let encoded = encode_json(&engine, ProtocolId::OpenaiChat, decoded.value);
    let json = encoded_value(&encoded);
    assert_eq!(json["response_format"]["outer_extra"], 2);
    assert_eq!(json["response_format"]["json_schema"]["inner_extra"], 1);

    let opaque = json!({
        "model": "m",
        "messages": [{"role": "user", "content": "hi"}],
        "response_format": {"type": "future_format", "payload": 3}
    });
    let decoded = decode_json(&engine, ProtocolId::OpenaiChat, &opaque);
    assert!(matches!(
        decoded.value.response_format,
        Some(ResponseFormat::Other(_))
    ));
    assert_zero_copy(&decoded, "Chat opaque response_format");
    let encoded = encode_json(&engine, ProtocolId::OpenaiChat, decoded.value);
    let json = encoded_value(&encoded);
    assert_eq!(json["response_format"], opaque["response_format"]);
    let source_for_gemini = decode_json(&engine, ProtocolId::OpenaiChat, &opaque).value;
    let encoded = encode_json(&engine, ProtocolId::Gemini, source_for_gemini);
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "response_format"
    }));
    let json = encoded_value(&encoded);
    assert!(json.get("generationConfig").is_none());
}
