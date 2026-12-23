use routecodex_v3_runtime::{
    encode_v3_anthropic_request_as_responses_semantic, validate_v3_anthropic_client_input_payload,
    V3HubEntryProtocol,
};
use serde_json::json;

#[test]
fn anthropic_message_source_scalar_and_array_keep_their_shapes() {
    let scalar = encode_v3_anthropic_request_as_responses_semantic(json!({
        "messages": [{"role": "user", "content": "hello"}]
    }))
    .unwrap();
    assert_eq!(scalar["input"][0]["content"], "hello");
    let array = encode_v3_anthropic_request_as_responses_semantic(json!({
        "messages": [{"role":"user","content":[
            {"type":"text","text":"one"},
            {"type":"text","text":"two","cache_control":{"type":"ephemeral"}}
        ]}]
    }))
    .unwrap();
    assert!(array["input"][0]["content"].is_array());
    assert_eq!(array["input"][0]["content"][0]["text"], "one");
    assert_eq!(array["input"][0]["content"][1]["text"], "two");
}

#[test]
fn anthropic_request_validation_preserves_messages_and_tools() {
    let client = json!({
        "model": "claude-sonnet",
        "system": [{"type":"text","text":"be exact"}],
        "messages": [
            {"role":"user","content":[{"type":"text","text":"hi"}]},
            {"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"lookup","input":{"q":"x"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]}
        ],
        "tools": [{"name":"lookup","input_schema":{"type":"object"}}],
        "thinking": {"type":"enabled","budget_tokens":1024},
        "stream": false
    });
    validate_v3_anthropic_client_input_payload(&client, V3HubEntryProtocol::Anthropic).unwrap();
}
