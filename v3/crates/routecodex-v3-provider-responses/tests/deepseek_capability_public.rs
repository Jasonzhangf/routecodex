use routecodex_v3_config::V3ResponsesTransportKind;
use routecodex_v3_provider_responses::{
    build_v3_provider_12_responses_wire_payload, V3ProviderAuthHandle, V3ProviderAuthSecretHandle,
    V3ResponsesProviderTarget,
};
use serde_json::{json, Value};

fn target() -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: "deepseek-provider".to_string(),
        provider_type: "responses".to_string(),
        interface_id: "default".to_string(),
        base_url: "https://provider.invalid/v1".to_string(),
        canonical_model_id: "provider-model-id".to_string(),
        wire_model: "provider-wire-model".to_string(),
        compatibility_profile: None,
        headers: Default::default(),
        auth: V3ProviderAuthHandle {
            alias: "primary".to_string(),
            secret: V3ProviderAuthSecretHandle::Environment("TEST_KEY".to_string()),
        },
        responses_transport: V3ResponsesTransportKind::Http,
        websocket_v2_url: None,
        provider_request_cleanup: Default::default(),
        request_timeout_ms: 300_000,
        sse_first_frame_timeout_ms: None,
        initial_concurrency_budget: 8,
        concurrency_acquire_timeout_ms: 60_000,
    }
}

// Fixture-only standard projection, not a replacement for production normalization.
// wire.rs expands/binds declarations before DeepSeek compat; Chat's dual-field
// convention carries the complete schema inside function, not at tool root.
fn legacy_input_after_standard_projection(mut body: Value, protocol: &str) -> Value {
    if protocol == "openai_chat" {
        let function = body["tools"][0]["function"].clone();
        body["tools"] = json!([{
            "type": "function",
            "name": "echo",
            "function": function
        }]);
    }
    body
}

fn legacy_projection(body: &mut Value) {
    let root = body.as_object_mut().expect("request object");
    root.remove("stream_options");
    root.remove("store");
    let tool_choice = body
        .get("tool_choice")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    if !matches!(tool_choice.as_str(), "none" | "auto") {
        body["tool_choice"] = json!("auto");
    }
}

#[test]
fn deepseek_legacy_oracle_standard_input_boundary_is_publicly_observable() {
    // Neutral target isolates preprocessing: no DeepSeek compat can account for
    // this difference. Use a nontrivial schema so losing content cannot pass.
    for protocol in ["responses", "openai_chat", "anthropic", "gemini"] {
        for schema in [
            json!({"type":"object", "properties":{"text":{"type":"string"}}, "required":["text"], "additionalProperties":false}),
            json!({"type":"object", "properties":{"count":{"type":"integer", "minimum":2}}, "required":["count"]}),
        ] {
            let raw = json!({
                "model":"provider-wire-model", "input":"hello", "store":false,
                "stream_options":{"include_usage":true}, "tool_choice":"required",
                "opaque":{"keep":[1,2]}, "parallel_tool_calls":true,
                "tools":[{"type":"function", "name":"echo", "parameters":schema,
                    "function":{"name":"echo", "parameters":schema}}]
            });
            let mut selected = target();
            selected.provider_type = protocol.to_string();
            let actual = build_v3_provider_12_responses_wire_payload(
                "req-standard-boundary",
                selected,
                raw.clone(),
            )
            .expect("neutral public entry");
            let expected = legacy_input_after_standard_projection(raw.clone(), protocol);
            assert_eq!(
                actual.body(),
                &expected,
                "complete standard body: {protocol}"
            );
            let schema_path = if protocol == "openai_chat" {
                // Negative control: the old raw oracle MUST disagree, without
                // changing store/stream_options/tool_choice or any other field.
                assert_ne!(actual.body(), &raw, "stale raw oracle must be detected");
                "/tools/0/function/parameters"
            } else {
                assert_eq!(actual.body(), &raw, "non-Chat preprocessing is identity");
                "/tools/0/parameters"
            };
            assert_eq!(actual.body().pointer(schema_path), Some(&schema));
            // Negative control: the full-body oracle still detects schema loss.
            let mut missing_schema = expected;
            missing_schema
                .pointer_mut(schema_path)
                .expect("schema location")
                .take();
            assert_ne!(
                actual.body(),
                &missing_schema,
                "schema loss must be detected"
            );
        }
    }
}

#[test]
fn deepseek_public_wire_entry_consumer_equivalence_matrix() {
    for profile in [
        None,
        Some(""),
        Some(" "),
        Some("\t\r\n"),
        Some("chat:deepseek-max"),
        Some("responses:deepseek-console-go"),
        Some(" chat:deepseek-max "),
        Some("\tresponses:deepseek-console-go\r\n"),
        Some(" chat:deepseek-max "),
        Some(" responses:deepseek-console-go "),
        Some("\u{200B}chat:deepseek-max"),
        Some("chat:deepseek-max\u{200B}"),
        Some("CHAT:DEEPSEEK-MAX"),
        Some("chat: deepseek-max"),
        Some("xchat:deepseek-max"),
        Some("chat:deepseek-maxx"),
        Some("unknown"),
    ] {
        for model in [
            "provider-wire-model",
            " DEEPSEEK-V4.1-FLASH ",
            "deepseek-v4-flash",
            "deepseek-v3",
        ] {
            for protocol in ["responses", "openai_chat", "anthropic", "gemini"] {
                for wire_model in [
                    "other",
                    "deepseek-v4-flash",
                    " DEEPSEEK-V4.1-FLASH ",
                    "deepseek-v3",
                ] {
                    let mut selected = target();
                    selected.compatibility_profile = profile.map(str::to_string);
                    selected.canonical_model_id = model.to_string();
                    selected.wire_model = wire_model.to_string();
                    selected.provider_type = protocol.to_string();
                    let body = json!({
                        "model": wire_model,
                        "input": "hello",
                        "store": false,
                        "stream_options": {"include_usage": true},
                        "tool_choice": "required",
                        "opaque": {"keep": [1,2]},
                        "tools": [{"type":"function","name":"echo","parameters":{"type":"object"},"function":{"name":"echo","parameters":{"type":"object"}}}],
                        "parallel_tool_calls": true
                    });
                    let mut expected =
                        legacy_input_after_standard_projection(body.clone(), protocol);
                    let family = matches!(
                        profile,
                        Some("chat:deepseek-max" | "responses:deepseek-console-go")
                    ) || matches!(
                        model.trim().to_ascii_lowercase().as_str(),
                        "deepseek-v4-flash" | "deepseek-v4.1-flash"
                    ) || matches!(
                        wire_model.trim().to_ascii_lowercase().as_str(),
                        "deepseek-v4-flash" | "deepseek-v4.1-flash"
                    );
                    if family && matches!(protocol, "openai_chat" | "responses") {
                        legacy_projection(&mut expected);
                    }
                    let wire = build_v3_provider_12_responses_wire_payload(
                        "req-deepseek-matrix",
                        selected,
                        body,
                    )
                    .expect("public wire entry must forward every parseable request");
                    assert_eq!(wire.body(), &expected, "{profile:?}/{model}/{protocol}");
                }
            }
        }
    }
}
