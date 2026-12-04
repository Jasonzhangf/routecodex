use routecodex_v3_runtime::{
    build_v3_hub_req_inbound_01_client_raw, run_v3_anthropic_relay_runtime_req_inbound,
    V3AnthropicRelayProtocolHookError, V3HubEntryProtocol, V3HubInvocationSource,
    V3HubTransportIntent,
};
use serde_json::json;

fn anthropic_request() -> serde_json::Value {
    json!({
        "model": "client-visible-claude",
        "system": [{"type":"text","text":"be exact"}],
        "messages": [
            {"role":"user","content":[{"type":"text","text":"hello"}]},
            {"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"q":"x"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}
        ],
        "thinking": {"type":"enabled","budget_tokens":1024}
    })
}

#[test]
fn anthropic_entry_req_inbound_hook_normalizes_to_chat_extension_before_req04() {
    let payload = anthropic_request();
    let raw = build_v3_hub_req_inbound_01_client_raw(
        payload.clone(),
        V3HubEntryProtocol::Anthropic,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );

    let normalized =
        run_v3_anthropic_relay_runtime_req_inbound(raw).expect("Anthropic Relay req_inbound hook");

    assert_eq!(normalized.payload()["model"], payload["model"]);
    assert!(
        normalized.payload().get("input").is_none(),
        "ReqInbound must not carry the adjacent Anthropic->Responses bridge payload past the Chat normalization node"
    );
    assert!(normalized.payload().get("messages").is_some());
    assert_eq!(normalized.payload()["messages"][0]["role"], "system");
    assert_eq!(normalized.payload()["messages"][0]["content"], "be exact");
    assert_eq!(normalized.payload()["messages"][1]["role"], "user");
    assert_eq!(
        normalized.payload()["messages"][1]["content"],
        json!([{"type":"text","text":"hello"}])
    );
    assert_eq!(normalized.payload()["messages"][2]["role"], "assistant");
    assert_eq!(
        normalized.payload()["messages"][2]["tool_calls"][0]["id"],
        "toolu_1"
    );
    assert_eq!(
        normalized.payload()["messages"][2]["tool_calls"][0]["function"],
        json!({"name":"lookup","arguments":"{\"q\":\"x\"}"})
    );
    assert_eq!(normalized.payload()["messages"][3]["role"], "tool");
    assert_eq!(
        normalized.payload()["messages"][3]["tool_call_id"],
        "toolu_1"
    );
    assert_eq!(normalized.payload()["messages"][3]["content"], "ok");
    assert_eq!(
        normalized.payload()["messages"][3]["routecodex_chat_extension"],
        json!({"responses_tool_output_type":"function_call_output"})
    );
    assert_eq!(normalized.payload()["reasoning_thinking_mode"], "enabled");
    assert_eq!(normalized.payload()["reasoning_budget_tokens"], 1024);
    assert!(
        normalized.payload().get("reasoning_effort").is_none(),
        "Anthropic inbound thinking must not invent a reasoning effort value"
    );
    assert_eq!(normalized.entry_protocol(), V3HubEntryProtocol::Anthropic);
    assert_eq!(normalized.node_id(), "V3HubReqInbound02Normalized");
}

#[test]
fn anthropic_request_hook_rejects_the_wrong_client_protocol() {
    let raw = build_v3_hub_req_inbound_01_client_raw(
        anthropic_request(),
        V3HubEntryProtocol::Responses,
        V3HubInvocationSource::Client,
        V3HubTransportIntent::Json,
    );
    assert_eq!(
        run_v3_anthropic_relay_runtime_req_inbound(raw).unwrap_err(),
        V3AnthropicRelayProtocolHookError::EntryProtocolNotAnthropic
    );
}

#[test]
fn business_names_are_preserved_by_anthropic_request_normalization() {
    for leaked in [
        "routecodex_internal",
        "metadata_center",
        "debug_snapshot",
        "provider_protocol",
        "resource_handle",
    ] {
        let mut request = anthropic_request();
        request
            .as_object_mut()
            .unwrap()
            .insert(leaked.to_string(), json!({"leak":true}));
        let raw = build_v3_hub_req_inbound_01_client_raw(
            request.clone(),
            V3HubEntryProtocol::Anthropic,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        );
        let normalized = run_v3_anthropic_relay_runtime_req_inbound(raw)
            .expect("request business names are preserved");
        assert_eq!(normalized.payload()[leaked], request[leaked]);
    }
}
