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
fn deepseek_public_wire_entry_consumer_equivalence_matrix() {
    for profile in [
        None,
        Some("chat:deepseek-max"),
        Some("responses:deepseek-console-go"),
        Some("CHAT:DEEPSEEK-MAX"),
    ] {
        for model in [
            "provider-wire-model",
            " DEEPSEEK-V4.1-FLASH ",
            "deepseek-v4-flash",
            "deepseek-v3",
        ] {
            for protocol in ["responses", "openai_chat", "anthropic", "gemini"] {
                let mut selected = target();
                selected.compatibility_profile = profile.map(str::to_string);
                selected.canonical_model_id = model.to_string();
                selected.wire_model = model.to_string();
                selected.provider_type = protocol.to_string();
                let body = json!({
                    "model": model,
                    "input": "hello",
                    "store": false,
                    "stream_options": {"include_usage": true},
                    "tool_choice": "required",
                    "parallel_tool_calls": true
                });
                let mut expected = body.clone();
                let family = matches!(
                    profile,
                    Some("chat:deepseek-max" | "responses:deepseek-console-go")
                ) || matches!(
                    model.trim().to_ascii_lowercase().as_str(),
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
