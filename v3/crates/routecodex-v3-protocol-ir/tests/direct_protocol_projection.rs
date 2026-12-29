use routecodex_v3_protocol_ir::gemini_request_inbound::{
    gemini_direct_endpoint_binding, gemini_model_from_endpoint_path,
};
use routecodex_v3_protocol_ir::provider_responses_classifier::{
    classify_provider_responses_sse_json_event, ResponsesProviderSseContentProbe,
};
use routecodex_v3_protocol_ir::provider_sse_json_codec::{
    classify_provider_sse_first_frame_fields, ProviderSseCodecProbe, ProviderSseFirstFrameDecision,
    ProviderSseProtocol,
};
use routecodex_v3_protocol_ir::provider_sse_outcome::ProviderSseFrameOutcome;
use routecodex_v3_sse::SseField;
use serde_json::Value;

struct TestProbe;

impl ResponsesProviderSseContentProbe for TestProbe {
    fn terminal_has_client_output(&self, event: &Value) -> Result<bool, String> {
        Ok(event
            .pointer("/response/output")
            .and_then(Value::as_array)
            .is_some_and(|output| !output.is_empty()))
    }

    fn output_item_has_client_output(&self, _item: &Value) -> Result<bool, String> {
        Ok(true)
    }

    fn message_part_has_client_output(&self, _part: &Value) -> Result<bool, String> {
        Ok(true)
    }
}

impl ProviderSseCodecProbe for TestProbe {
    fn gemini_prompt_feedback_terminal(&self, _event: &Value) -> bool {
        false
    }

    fn classify_responses_event(&self, event: &Value) -> Result<ProviderSseFrameOutcome, String> {
        classify_provider_responses_sse_json_event(event, self)
    }
}

fn data_field(data: &str) -> Vec<SseField> {
    vec![SseField::Named {
        name: "data".to_string(),
        value: data.to_string(),
    }]
}

#[test]
fn first_frame_keeps_buffering_on_keepalive_and_done() {
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::OpenAiChat,
            &data_field("[DONE]"),
            false,
            false,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::ContinueBuffering
    );
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &data_field(r#"{"type":"ping"}"#),
            false,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::ContinueBuffering
    );
}

#[test]
fn first_frame_starts_chat_stream_on_text_delta() {
    let fields = data_field(
        r#"{"object":"chat.completion.chunk","choices":[{"index":0,"delta":{"content":"hi"}}]}"#,
    );
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::OpenAiChat,
            &fields,
            false,
            false,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::StartClientStream
    );
}

#[test]
fn first_frame_validates_responses_event_and_starts_on_text_delta() {
    let fields = data_field(r#"{"type":"response.output_text.delta","delta":"hi"}"#);
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &fields,
            false,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::StartClientStream
    );
}

#[test]
fn first_frame_rejects_malformed_responses_event_when_validation_enabled() {
    let fields = data_field(r#"{"type":"response.output_item.done"}"#);
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &fields,
            false,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::InvalidEvent {
            code: "provider_response_sse_event_invalid",
            message: "response.output_item.done requires an item object".to_owned(),
        }
    );
}

#[test]
fn first_frame_accepts_incomplete_terminal_when_allowed() {
    let fields = data_field(
        r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#,
    );
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &fields,
            true,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::StartClientStream
    );
}

#[test]
fn first_frame_distinguishes_application_error_envelope_from_flat_failure() {
    let envelope = data_field(
        r#"{"type":"response.failed","response":{"error":{"code":"overloaded","message":"busy"}}}"#,
    );
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &envelope,
            false,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::ProviderFailure {
            application_event: true,
            code: "overloaded".to_owned(),
            message: "busy".to_owned(),
        }
    );

    let flat = data_field(r#"{"type":"error","code":"boom","message":"bad"}"#);
    assert_eq!(
        classify_provider_sse_first_frame_fields(
            ProviderSseProtocol::Responses,
            &flat,
            false,
            true,
            &TestProbe,
        ),
        ProviderSseFirstFrameDecision::ProviderFailure {
            application_event: false,
            code: "boom".to_owned(),
            message: "bad".to_owned(),
        }
    );
}

#[test]
fn gemini_direct_endpoint_binding_resolves_model_and_stream_intent() {
    assert_eq!(
        gemini_direct_endpoint_binding(
            "/v1beta/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
        ),
        Ok(("gemini-2.5-pro".to_owned(), true))
    );
    assert_eq!(
        gemini_direct_endpoint_binding("/v1beta/models/gemini-2.5-pro:generateContent"),
        Ok(("gemini-2.5-pro".to_owned(), false))
    );
    assert_eq!(
        gemini_model_from_endpoint_path("/v1beta/models/gemini-2.5-pro/generateContent"),
        Ok("gemini-2.5-pro".to_owned())
    );
    assert!(gemini_direct_endpoint_binding("/v1/models/gemini-2.5-pro").is_err());
}
