use routecodex_v3_protocol_ir::{
    CanonicalRequest, DecodeOutcome, DiagnosticKind, EncodeOutcome, HookRegistry, Item, Message,
    ProtocolId, ProtocolIrEngine, ProtocolRegistry, Role, ToolChoice, ToolChoiceMode,
};
use serde_json::{json, Value};

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
}

fn request_with_tool_choice(choice: ToolChoice) -> CanonicalRequest {
    CanonicalRequest {
        model: Some("m".to_owned()),
        items: vec![Item::Message(Message {
            role: Role::User,
            content: Vec::new(),
            ..Message::default()
        })],
        tool_choice: Some(choice),
        ..CanonicalRequest::default()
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

fn auto_wire(protocol: ProtocolId) -> Value {
    match protocol {
        ProtocolId::OpenaiChat => json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": "auto"
        }),
        ProtocolId::Responses => json!({"model": "m", "input": "hi", "tool_choice": "auto"}),
        ProtocolId::Anthropic => json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": {"type": "auto"}
        }),
        ProtocolId::Gemini => json!({
            "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
            "toolConfig": {"functionCallingConfig": {"mode": "AUTO"}}
        }),
    }
}

fn wire_tool_choice(json: &Value, protocol: ProtocolId) -> &Value {
    match protocol {
        ProtocolId::Gemini => &json["toolConfig"],
        _ => &json["tool_choice"],
    }
}

#[test]
fn auto_tool_choice_roundtrips_and_uses_protocol_wire_shapes() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    for source in ProtocolId::ALL {
        let decoded = decode_json(&engine, source, &auto_wire(source));
        let choice = decoded
            .value
            .tool_choice
            .as_ref()
            .unwrap_or_else(|| panic!("source {source:?} must decode tool_choice"));
        assert_eq!(choice.mode, ToolChoiceMode::Auto, "source {source:?}");
        assert_eq!(decoded.stats.raw_value_clones, 0, "source {source:?}");
        assert_eq!(decoded.stats.deep_value_copies, 0, "source {source:?}");

        for target in ProtocolId::ALL {
            let encoded = encode_json(&engine, target, decoded.value.clone());
            let bytes = encoded.to_bytes().expect("encoded bytes");
            let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
            let wire = wire_tool_choice(&json, target);
            match target {
                ProtocolId::OpenaiChat | ProtocolId::Responses => {
                    assert_eq!(wire, "auto", "source {source:?} target {target:?}");
                }
                ProtocolId::Anthropic => {
                    assert_eq!(wire["type"], "auto", "source {source:?} target {target:?}");
                }
                ProtocolId::Gemini => {
                    assert_eq!(
                        wire["functionCallingConfig"]["mode"], "AUTO",
                        "source {source:?} target {target:?}"
                    );
                }
            }
            let roundtrip = decode_json(&engine, target, &json);
            assert_eq!(
                roundtrip
                    .value
                    .tool_choice
                    .as_ref()
                    .map(|choice| &choice.mode),
                Some(&ToolChoiceMode::Auto),
                "source {source:?} target {target:?}"
            );
            assert_eq!(roundtrip.stats.raw_value_clones, 0);
            assert_eq!(roundtrip.stats.deep_value_copies, 0);
        }
    }
}

#[test]
fn required_and_none_tool_choices_map_across_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    for (mode, expected_mode) in [
        (ToolChoiceMode::Required, ToolChoiceMode::Required),
        (ToolChoiceMode::None, ToolChoiceMode::None),
    ] {
        let source = request_with_tool_choice(ToolChoice {
            mode: mode.clone(),
            ..ToolChoice::default()
        });
        for target in ProtocolId::ALL {
            let encoded = encode_json(&engine, target, source.clone());
            let bytes = encoded.to_bytes().expect("encoded bytes");
            let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
            let wire = wire_tool_choice(&json, target);
            match (target, &mode) {
                (ProtocolId::OpenaiChat | ProtocolId::Responses, ToolChoiceMode::Required) => {
                    assert_eq!(wire, "required", "target {target:?}");
                }
                (ProtocolId::OpenaiChat | ProtocolId::Responses, ToolChoiceMode::None) => {
                    assert_eq!(wire, "none", "target {target:?}");
                }
                (ProtocolId::Anthropic, ToolChoiceMode::Required) => {
                    assert_eq!(wire["type"], "any", "target {target:?}");
                }
                (ProtocolId::Anthropic, ToolChoiceMode::None) => {
                    assert_eq!(wire["type"], "none", "target {target:?}");
                }
                (ProtocolId::Gemini, ToolChoiceMode::Required) => {
                    assert_eq!(
                        wire["functionCallingConfig"]["mode"], "ANY",
                        "target {target:?}"
                    );
                }
                (ProtocolId::Gemini, ToolChoiceMode::None) => {
                    assert_eq!(
                        wire["functionCallingConfig"]["mode"], "NONE",
                        "target {target:?}"
                    );
                }
                _ => unreachable!("tested modes are required and none"),
            }
            let roundtrip = decode_json(&engine, target, &json);
            assert_eq!(
                roundtrip
                    .value
                    .tool_choice
                    .as_ref()
                    .map(|choice| &choice.mode),
                Some(&expected_mode),
                "mode {mode:?} target {target:?}"
            );
            assert_eq!(roundtrip.stats.raw_value_clones, 0);
            assert_eq!(roundtrip.stats.deep_value_copies, 0);
        }
    }
}

#[test]
fn named_tool_choice_roundtrips_across_all_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);
    let source = request_with_tool_choice(ToolChoice {
        mode: ToolChoiceMode::Named,
        name: Some("lookup".to_owned()),
        ..ToolChoice::default()
    });

    for target in ProtocolId::ALL {
        let encoded = encode_json(&engine, target, source.clone());
        let bytes = encoded.to_bytes().expect("encoded bytes");
        let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
        let wire = wire_tool_choice(&json, target);
        match target {
            ProtocolId::OpenaiChat => {
                assert_eq!(wire["type"], "function");
                assert_eq!(wire["function"]["name"], "lookup");
            }
            ProtocolId::Responses => {
                assert_eq!(wire["type"], "function");
                assert_eq!(wire["name"], "lookup");
            }
            ProtocolId::Anthropic => {
                assert_eq!(wire["type"], "tool");
                assert_eq!(wire["name"], "lookup");
            }
            ProtocolId::Gemini => {
                assert_eq!(wire["functionCallingConfig"]["mode"], "ANY");
                assert_eq!(
                    wire["functionCallingConfig"]["allowedFunctionNames"],
                    json!(["lookup"])
                );
            }
        }
        let roundtrip = decode_json(&engine, target, &json);
        let choice = roundtrip
            .value
            .tool_choice
            .as_ref()
            .unwrap_or_else(|| panic!("target {target:?} must decode named tool_choice"));
        assert_eq!(choice.mode, ToolChoiceMode::Named, "target {target:?}");
        assert_eq!(choice.name.as_deref(), Some("lookup"), "target {target:?}");
        assert_eq!(roundtrip.stats.raw_value_clones, 0);
        assert_eq!(roundtrip.stats.deep_value_copies, 0);
    }

    let namespaced = request_with_tool_choice(ToolChoice {
        mode: ToolChoiceMode::Named,
        name: Some("lookup".to_owned()),
        namespace: Some("ns".to_owned()),
        ..ToolChoice::default()
    });
    let encoded = encode_json(&engine, ProtocolId::Responses, namespaced.clone());
    let bytes = encoded.to_bytes().expect("encoded bytes");
    let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
    assert_eq!(json["tool_choice"]["name"], "lookup");
    assert_eq!(json["tool_choice"]["namespace"], "ns");
    let roundtrip = decode_json(&engine, ProtocolId::Responses, &json);
    let choice = roundtrip
        .value
        .tool_choice
        .as_ref()
        .expect("decoded namespaced tool_choice");
    assert_eq!(choice.name.as_deref(), Some("lookup"));
    assert_eq!(choice.namespace.as_deref(), Some("ns"));

    let encoded = encode_json(&engine, ProtocolId::OpenaiChat, namespaced);
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "namespace"
    }));
}

#[test]
fn tool_choice_extensions_follow_protocol_capabilities() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let anthropic = decode_json(
        &engine,
        ProtocolId::Anthropic,
        &json!({
            "model": "m",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": {"type": "auto", "disable_parallel_tool_use": true}
        }),
    );
    let choice = anthropic
        .value
        .tool_choice
        .as_ref()
        .expect("anthropic choice");
    assert_eq!(choice.mode, ToolChoiceMode::Auto);
    assert_eq!(
        choice
            .extensions
            .get("disable_parallel_tool_use")
            .map(|raw| raw.get()),
        Some("true")
    );
    let encoded = encode_json(&engine, ProtocolId::Anthropic, anthropic.value);
    let bytes = encoded.to_bytes().expect("encoded bytes");
    let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
    assert_eq!(
        json["tool_choice"]["disable_parallel_tool_use"],
        Value::Bool(true)
    );
    assert!(encoded.diagnostics.is_empty());

    let gemini_multi = decode_json(
        &engine,
        ProtocolId::Gemini,
        &json!({
            "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
            "toolConfig": {
                "functionCallingConfig": {
                    "mode": "ANY",
                    "allowedFunctionNames": ["lookup", "search"]
                }
            }
        }),
    );
    let choice = gemini_multi
        .value
        .tool_choice
        .as_ref()
        .expect("gemini choice");
    assert_eq!(choice.mode, ToolChoiceMode::Required);
    assert!(choice.extensions.get("toolConfig").is_some());
    let encoded = encode_json(&engine, ProtocolId::Gemini, gemini_multi.value);
    let bytes = encoded.to_bytes().expect("encoded bytes");
    let json: Value = serde_json::from_slice(&bytes).expect("encoded JSON");
    assert_eq!(json["toolConfig"]["functionCallingConfig"]["mode"], "ANY");
    assert_eq!(
        json["toolConfig"]["functionCallingConfig"]["allowedFunctionNames"],
        json!(["lookup", "search"])
    );

    let chat_extension = decode_json(
        &engine,
        ProtocolId::OpenaiChat,
        &json!({
            "model": "m",
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": {"type": "auto", "extra": "keep"}
        }),
    );
    let choice = chat_extension
        .value
        .tool_choice
        .as_ref()
        .expect("chat choice");
    assert_eq!(choice.mode, ToolChoiceMode::Auto);
    assert!(choice.extensions.get("extra").is_some());
    let encoded = encode_json(&engine, ProtocolId::OpenaiChat, chat_extension.value);
    assert!(encoded.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "tool_choice"
    }));
}
