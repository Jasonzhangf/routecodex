use routecodex_v3_runtime::{
    validate_v3_openai_chat_client_input_payload,
    validate_v3_openai_chat_provider_response_payload, V3HubEntryProtocol,
    V3HubProviderWireProtocol, V3HubTransportIntent, V3OpenAiChatCodecError,
};
use serde_json::json;

#[test]
fn openai_chat_request_validation_accepts_messages() {
    let request = json!({
        "model": "gpt-chat",
        "messages": [
            {"role": "system", "content": "be exact"},
            {"role": "user", "content": "lookup"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "call_1", "type": "function", "function": {"name": "lookup", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "call_1", "content": "ok"}
        ]
    });
    assert_eq!(
        validate_v3_openai_chat_client_input_payload(&request, V3HubEntryProtocol::OpenAiChat),
        Ok(())
    );
}

#[test]
fn openai_chat_request_validation_rejects_wrong_shape() {
    assert_eq!(
        validate_v3_openai_chat_client_input_payload(&json!({}), V3HubEntryProtocol::Responses),
        Err(V3OpenAiChatCodecError::EntryProtocolNotOpenAiChat)
    );
    assert_eq!(
        validate_v3_openai_chat_client_input_payload(&json!({}), V3HubEntryProtocol::OpenAiChat),
        Err(V3OpenAiChatCodecError::MessagesNotArray)
    );
    assert_eq!(
        validate_v3_openai_chat_client_input_payload(
            &json!({"model": "missing-messages"}),
            V3HubEntryProtocol::OpenAiChat,
        ),
        Err(V3OpenAiChatCodecError::MessagesNotArray)
    );
}

#[test]
fn openai_chat_response_validation_checks_choices_and_error_shape() {
    assert_eq!(
        validate_v3_openai_chat_provider_response_payload(
            &json!({"choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}}]}),
            V3HubProviderWireProtocol::OpenAiChat,
            V3HubTransportIntent::Json,
        ),
        Ok(())
    );
    assert_eq!(
        validate_v3_openai_chat_provider_response_payload(
            &json!({"error": {"message": "limited"}}),
            V3HubProviderWireProtocol::OpenAiChat,
            V3HubTransportIntent::Json,
        ),
        Ok(())
    );
    assert_eq!(
        validate_v3_openai_chat_provider_response_payload(
            &json!({"choices": []}),
            V3HubProviderWireProtocol::Responses,
            V3HubTransportIntent::Json,
        ),
        Err(V3OpenAiChatCodecError::ProviderProtocolNotOpenAiChat)
    );
}
