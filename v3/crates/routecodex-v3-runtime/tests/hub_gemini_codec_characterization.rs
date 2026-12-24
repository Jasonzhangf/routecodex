use routecodex_v3_runtime::{
    validate_v3_gemini_client_input_payload, validate_v3_gemini_provider_response_payload,
    V3GeminiCodecError, V3HubEntryProtocol, V3HubProviderWireProtocol,
};
use serde_json::json;

#[test]
fn gemini_request_validation_accepts_contents_and_parts() {
    let request = json!({
        "contents": [{
            "role": "user",
            "parts": [{"text": "hello"}, {"inlineData": {"mimeType": "image/png", "data": "AA=="}}]
        }],
        "generationConfig": {"temperature": 0.2, "maxOutputTokens": 128}
    });
    assert_eq!(
        validate_v3_gemini_client_input_payload(&request, V3HubEntryProtocol::Gemini),
        Ok(())
    );
}

#[test]
fn gemini_request_validation_rejects_wrong_protocol_and_shape() {
    assert_eq!(
        validate_v3_gemini_client_input_payload(&json!({}), V3HubEntryProtocol::Responses),
        Err(V3GeminiCodecError::EntryProtocolNotGemini)
    );
    assert_eq!(
        validate_v3_gemini_client_input_payload(&json!({}), V3HubEntryProtocol::Gemini),
        Err(V3GeminiCodecError::ContentsNotArray)
    );
    assert_eq!(
        validate_v3_gemini_client_input_payload(
            &json!({"contents": [{"parts": "nope"}]}),
            V3HubEntryProtocol::Gemini,
        ),
        Err(V3GeminiCodecError::PartsNotArray)
    );
}

#[test]
fn gemini_response_validation_preserves_filter_terminal_rules() {
    assert_eq!(
        validate_v3_gemini_provider_response_payload(
            &json!({"candidates": [{"finishReason": "SAFETY"}]}),
            V3HubProviderWireProtocol::Gemini,
        ),
        Ok(())
    );
    assert_eq!(
        validate_v3_gemini_provider_response_payload(
            &json!({"candidates": [{"finishReason": "STOP"}]}),
            V3HubProviderWireProtocol::Gemini,
        ),
        Err(V3GeminiCodecError::PartsNotArray)
    );
    assert_eq!(
        validate_v3_gemini_provider_response_payload(
            &json!({"error": {"message": "limited"}}),
            V3HubProviderWireProtocol::Gemini,
        ),
        Ok(())
    );
    assert_eq!(
        validate_v3_gemini_provider_response_payload(
            &json!({"error": {}}),
            V3HubProviderWireProtocol::Gemini,
        ),
        Err(V3GeminiCodecError::MalformedProviderError)
    );
    assert_eq!(
        validate_v3_gemini_provider_response_payload(
            &json!({"candidates": []}),
            V3HubProviderWireProtocol::Responses,
        ),
        Err(V3GeminiCodecError::ProviderProtocolNotGemini)
    );
}
