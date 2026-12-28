use routecodex_v3_protocol_ir::{
    CanonicalRequest, DecodeOutcome, DiagnosticKind, EncodeOutcome, HookRegistry, ProtocolId,
    ProtocolIrEngine, ProtocolRegistry,
};
use serde_json::{json, Value};

fn engine_parts() -> (ProtocolRegistry, HookRegistry) {
    let hooks = HookRegistry::new();
    let registry = ProtocolRegistry::load_embedded(&hooks).expect("embedded tables must load");
    (registry, hooks)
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

#[test]
fn reasoning_effort_projects_across_all_protocols() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let fixtures = [
        (
            ProtocolId::Responses,
            json!({"model": "m", "reasoning": {"effort": "high"}}),
        ),
        (
            ProtocolId::OpenaiChat,
            json!({"model": "m", "reasoning_effort": "high"}),
        ),
        (
            ProtocolId::Anthropic,
            json!({"model": "m", "output_config": {"effort": "high"}}),
        ),
        (
            ProtocolId::Gemini,
            json!({"model": "m", "generationConfig": {"thinkingConfig": {"thinkingLevel": "HIGH"}}}),
        ),
    ];

    for (source, fixture) in fixtures {
        let decoded = decode_json(&engine, source, &fixture);
        let reasoning = decoded
            .value
            .reasoning
            .as_ref()
            .unwrap_or_else(|| panic!("{source:?} must decode typed reasoning"));
        assert_eq!(reasoning.effort.as_deref(), Some("high"), "{source:?}");

        let chat = encoded_value(&encode_json(
            &engine,
            ProtocolId::OpenaiChat,
            decoded.value.clone(),
        ));
        assert_eq!(chat["reasoning_effort"], "high", "{source:?} -> chat");

        let responses = encoded_value(&encode_json(
            &engine,
            ProtocolId::Responses,
            decoded.value.clone(),
        ));
        assert_eq!(
            responses["reasoning"]["effort"], "high",
            "{source:?} -> responses"
        );

        let anthropic = encoded_value(&encode_json(
            &engine,
            ProtocolId::Anthropic,
            decoded.value.clone(),
        ));
        assert_eq!(
            anthropic["output_config"]["effort"], "high",
            "{source:?} -> anthropic"
        );

        let gemini = encoded_value(&encode_json(
            &engine,
            ProtocolId::Gemini,
            decoded.value.clone(),
        ));
        assert_eq!(
            gemini["generationConfig"]["thinkingConfig"]["thinkingLevel"], "HIGH",
            "{source:?} -> gemini"
        );
    }
}

#[test]
fn reasoning_budget_maps_between_anthropic_and_gemini_with_explicit_openai_drops() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let anthropic = decode_json(
        &engine,
        ProtocolId::Anthropic,
        &json!({
            "model": "m",
            "thinking": {"type": "enabled", "budget_tokens": 2048},
            "output_config": {"effort": "medium"}
        }),
    );
    let reasoning = anthropic
        .value
        .reasoning
        .as_ref()
        .expect("typed anthropic reasoning");
    assert_eq!(reasoning.effort.as_deref(), Some("medium"));
    assert_eq!(reasoning.max_tokens, Some(2048));

    let gemini = encoded_value(&encode_json(
        &engine,
        ProtocolId::Gemini,
        anthropic.value.clone(),
    ));
    assert_eq!(
        gemini["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "MEDIUM"
    );
    assert_eq!(
        gemini["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        2048
    );

    let responses = encode_json(&engine, ProtocolId::Responses, anthropic.value.clone());
    let responses_json = encoded_value(&responses);
    assert_eq!(responses_json["reasoning"]["effort"], "medium");
    assert!(responses.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "reasoning"
    }));

    let chat = encode_json(&engine, ProtocolId::OpenaiChat, anthropic.value);
    let chat_json = encoded_value(&chat);
    assert_eq!(chat_json["reasoning_effort"], "medium");
    assert!(chat.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "reasoning"
    }));

    let gemini_source = decode_json(
        &engine,
        ProtocolId::Gemini,
        &json!({
            "model": "m",
            "generationConfig": {
                "thinkingConfig": {"thinkingBudget": 4096, "includeThoughts": true}
            }
        }),
    );
    let gemini_reasoning = gemini_source
        .value
        .reasoning
        .as_ref()
        .expect("typed gemini reasoning");
    assert_eq!(gemini_reasoning.max_tokens, Some(4096));
    assert!(gemini_reasoning.extensions.get("includeThoughts").is_some());

    let anthropic_encoded = encoded_value(&encode_json(
        &engine,
        ProtocolId::Anthropic,
        gemini_source.value.clone(),
    ));
    assert_eq!(anthropic_encoded["thinking"]["budget_tokens"], 4096);
    assert_eq!(anthropic_encoded["thinking"]["type"], "enabled");

    let gemini_roundtrip = encoded_value(&encode_json(
        &engine,
        ProtocolId::Gemini,
        gemini_source.value,
    ));
    assert_eq!(
        gemini_roundtrip["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        4096
    );
    assert_eq!(
        gemini_roundtrip["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );
}

#[test]
fn reasoning_summary_and_extensions_preserve_or_report_explicit_drops() {
    let (registry, hooks) = engine_parts();
    let engine = ProtocolIrEngine::new(&registry, &hooks);

    let decoded = decode_json(
        &engine,
        ProtocolId::Responses,
        &json!({
            "model": "m",
            "reasoning": {"effort": "minimal", "summary": "auto", "extra": {"x": 1}}
        }),
    );
    let reasoning = decoded
        .value
        .reasoning
        .as_ref()
        .expect("typed responses reasoning");
    assert_eq!(reasoning.effort.as_deref(), Some("minimal"));
    assert_eq!(reasoning.summary.as_deref(), Some("auto"));
    assert!(reasoning.extensions.get("extra").is_some());

    let responses = encoded_value(&encode_json(
        &engine,
        ProtocolId::Responses,
        decoded.value.clone(),
    ));
    assert_eq!(responses["reasoning"]["summary"], "auto");
    assert_eq!(responses["reasoning"]["extra"]["x"], 1);

    let anthropic = encode_json(&engine, ProtocolId::Anthropic, decoded.value.clone());
    let anthropic_json = encoded_value(&anthropic);
    assert_eq!(anthropic_json["output_config"]["effort"], "low");
    assert!(anthropic.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "reasoning"
    }));

    let gemini = encode_json(&engine, ProtocolId::Gemini, decoded.value);
    assert!(gemini.diagnostics.iter().any(|diagnostic| {
        diagnostic.kind == DiagnosticKind::DroppedOnEncode && diagnostic.field == "reasoning"
    }));
}
