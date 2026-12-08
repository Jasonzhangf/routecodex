use provider_compat_core::{
    run_req_outbound_stage3_compat_with_drops, AdapterContext, ReqOutboundCompatInput,
};
use serde_json::json;

fn input(profile: &str) -> ReqOutboundCompatInput {
    ReqOutboundCompatInput {
        payload: json!({"input":[{"type":"agent_message","id":"agent","author":"/root","recipient":"/worker","unknown":{"responses_agent_message":"business"},"content":[{"type":"input_text","text":"envelope"},{"type":"encrypted_content","encrypted_content":"STALE_FIXTURE_OPAQUE"}]}]}),
        adapter_context: AdapterContext {
            provider_protocol: Some("openai-responses".to_string()),
            ..Default::default()
        },
        explicit_profile: Some(profile.to_string()),
    }
}

#[test]
fn xingchiapi_profile_omits_only_direct_cipher_parts_and_returns_path_only_drops() {
    let (result, drops) =
        run_req_outbound_stage3_compat_with_drops(input("responses:xingchiapi-agent-message"))
            .unwrap();
    let item = &result.payload["input"][0];
    assert_eq!(item["id"], "agent");
    assert_eq!(item["author"], "/root");
    assert_eq!(item["unknown"]["responses_agent_message"], "business");
    assert_eq!(
        item["content"],
        json!([{"type":"input_text","text":"envelope"}])
    );
    assert_eq!(drops, vec!["$.input[0].content[1]"]);
}

#[test]
fn ciphertext_only_is_typed_incompatibility_without_empty_substitute() {
    let mut request = input("responses:xingchiapi-agent-message");
    request.payload["input"][0]["content"] =
        json!([{"type":"encrypted_content","encrypted_content":"STALE_FIXTURE_OPAQUE"}]);
    let error = run_req_outbound_stage3_compat_with_drops(request).unwrap_err();
    assert!(
        error.starts_with("ProviderCompatIncompatibleContent"),
        "{error}"
    );
    assert!(!error.contains("STALE_FIXTURE_OPAQUE"));
}

#[test]
fn unselected_profile_preserves_complete_native_item() {
    let request = input("compat:passthrough");
    let expected = request.payload.clone();
    let (result, drops) = run_req_outbound_stage3_compat_with_drops(request).unwrap();
    assert_eq!(result.payload, expected);
    assert!(drops.is_empty());
}

#[test]
fn xingchiapi_profile_strips_top_level_routecodex_chat_extension() {
    let mut request = input("responses:xingchiapi-agent-message");
    request.payload["routecodex_chat_extension"] = json!({
        "anthropic_request": {
            "system": [{"type": "text", "cache_control": {"type": "ephemeral"}}]
        }
    });
    let (result, drops) = run_req_outbound_stage3_compat_with_drops(request).unwrap();
    assert!(result.payload.get("routecodex_chat_extension").is_none());
    assert!(drops
        .iter()
        .any(|path| path == "$.routecodex_chat_extension"));
}
