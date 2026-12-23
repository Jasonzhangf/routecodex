use super::*;

#[test]
fn openai_chat_deepseek_v41_consumes_responses_only_transport_options_before_provider_wire() {
    let mut req07 = relay_req07_for_entry(
        V3HubEntryProtocol::Responses,
        json!({
            "model": "client-route-alias",
            "input": "hello",
            "parallel_tool_calls": true,
            "store": false,
            "stream_options": {"include_usage": true}
        }),
        V3HubProviderWireProtocol::OpenAiChat,
    );
    req07.previous.selected_target.compatibility_profile = Some("chat:openai".to_string());
    req07.previous.selected_target.model_id = "deepseek-v4.1-flash".to_string();
    req07.previous.selected_target.wire_model = "deepseek-v4.1-flash".to_string();

    let req_compat = build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07)
        .expect("Responses transport options must not become DeepSeek wire fields");
    let payload = req_compat.provider_semantic_payload();
    assert!(payload.get("store").is_none(), "{payload}");
    assert!(payload.get("stream_options").is_none(), "{payload}");
    assert_eq!(payload["parallel_tool_calls"], true, "{payload}");
}

#[test]
fn openai_chat_deepseek_v41_preserves_standard_chat_parallel_tool_calls() {
    let mut req07 = relay_req07_for_entry(
        V3HubEntryProtocol::OpenAiChat,
        json!({
            "model": "deepseek-v4.1-flash",
            "messages": [{"role": "user", "content": "hello"}],
            "parallel_tool_calls": true
        }),
        V3HubProviderWireProtocol::OpenAiChat,
    );
    req07.previous.selected_target.compatibility_profile = Some("chat:openai".to_string());
    req07.previous.selected_target.model_id = "deepseek-v4.1-flash".to_string();
    req07.previous.selected_target.wire_model = "deepseek-v4.1-flash".to_string();

    let req_compat = build_provider_req_compat_06_from_v3_hub_req_outbound_07(req07)
        .expect("standard Chat tool policy must pass through provider compat unchanged");
    let payload = req_compat.provider_semantic_payload();
    assert_eq!(payload["parallel_tool_calls"], true, "{payload}");
}

#[test]
fn deepseek_runtime_consumer_equivalence_matrix() {
    for profile in [None, Some(""), Some(" "), Some("\t\r\n"), Some("chat:deepseek-max"), Some("responses:deepseek-console-go"), Some(" chat:deepseek-max "), Some("\tresponses:deepseek-console-go\r\n"), Some(" chat:deepseek-max "), Some(" responses:deepseek-console-go "), Some("\u{200B}chat:deepseek-max"), Some("chat:deepseek-max\u{200B}"), Some("CHAT:DEEPSEEK-MAX"), Some("chat: deepseek-max"), Some("xchat:deepseek-max"), Some("chat:deepseek-maxx"), Some("unknown")] {
        for model in ["alias", " DEEPSEEK-V4.1-FLASH ", "deepseek-v3"] {
            for protocol in [
                V3HubProviderWireProtocol::OpenAiChat,
                V3HubProviderWireProtocol::Responses,
                V3HubProviderWireProtocol::Anthropic,
                V3HubProviderWireProtocol::Gemini,
            ] {
                for wire_model in ["other", "deepseek-v4-flash", " DEEPSEEK-V4.1-FLASH ", "deepseek-v3"] {
                let req = relay_req07_for_entry(
                    V3HubEntryProtocol::OpenAiChat,
                    json!({"model":"alias","messages":[{"role":"user","content":"hello"}]}),
                    protocol,
                );
                let mut selected = req.previous.selected_target;
                selected.compatibility_profile = profile.map(str::to_string);
                selected.model_id = model.to_string();
                selected.wire_model = wire_model.to_string();
                let mut actual =
                    json!({"store":false,"tool_choice":"required","parallel_tool_calls":true,"opaque":{"keep":[1,2]},"tools":[{"type":"function","function":{"name":"echo","parameters":{"type":"object"}}}],"messages":[{"role":"assistant","tool_calls":[{"id":"call_1","type":"function","function":{"name":"echo","arguments":"{}"}}]},{"role":"tool","tool_call_id":"call_1","content":"ok"}]});
                let mut expected = actual.clone();
                let family = matches!(
                    profile.map(str::trim),
                    Some("chat:deepseek-max" | "responses:deepseek-console-go")
                ) || matches!(
                    model.trim().to_ascii_lowercase().as_str(),
                    "deepseek-v4-flash" | "deepseek-v4.1-flash"
                ) || matches!(wire_model.trim().to_ascii_lowercase().as_str(), "deepseek-v4-flash" | "deepseek-v4.1-flash");
                if family
                    && matches!(
                        protocol,
                        V3HubProviderWireProtocol::OpenAiChat
                            | V3HubProviderWireProtocol::Responses
                    )
                {
                    provider_compat_core::apply_deepseek_v4_request_compat(&mut expected);
                }
                normalize_deepseek_tool_choice(&mut actual, &selected, protocol);
                assert_eq!(actual, expected, "{profile:?}/{model}/{protocol:?}");
                }
            }
        }
    }
}
