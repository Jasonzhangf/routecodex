//! Pure provider response inbound normalization: source-terminal facts and the
//! Anthropic JSON → Responses canonical projection context.

use crate::anthropic_codec::{
    project_v3_anthropic_message_as_responses_response_with_context,
    V3AnthropicResponsesProjectionContext,
};
use serde_json::Value;

/// Source `stop_reason` carried by an Anthropic-style provider response payload.
pub fn source_stop_reason(payload: &Value) -> Option<String> {
    payload
        .get("stop_reason")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Genuine original Responses `status=completed` witness only.
pub fn is_completed_responses_payload(payload: &Value) -> bool {
    payload.get("status").and_then(Value::as_str) == Some("completed")
}

/// Gemini `finishReason` fallback terminal fact.
pub fn gemini_finish_reason(payload: &Value) -> Option<String> {
    payload
        .get("finishReason")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Build the Anthropic → Responses projection context from the canonical chat request.
pub fn build_anthropic_projection_context(
    chat_request: Option<&Value>,
) -> Result<Option<V3AnthropicResponsesProjectionContext>, String> {
    match chat_request {
        Some(request) => Ok(Some(
            V3AnthropicResponsesProjectionContext::from_chat_canonical_request(request)
                .map_err(|error| error.to_string())?,
        )),
        None => Ok(None),
    }
}

/// Enable native search blocks only when entry and source are both Anthropic.
pub fn select_anthropic_projection_context(
    context: &V3AnthropicResponsesProjectionContext,
    entry_is_anthropic: bool,
    source_is_anthropic: bool,
) -> V3AnthropicResponsesProjectionContext {
    if entry_is_anthropic && source_is_anthropic {
        context.clone().with_native_search_blocks()
    } else {
        context.clone()
    }
}

/// Project an Anthropic JSON response onto the Responses canonical shape.
pub fn project_anthropic_json_response(
    payload: &Value,
    context: &V3AnthropicResponsesProjectionContext,
) -> Result<Value, String> {
    project_v3_anthropic_message_as_responses_response_with_context(payload, context)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_stop_reason_when_present() {
        let payload = json!({"stop_reason": "end_turn", "other": "stop_sequence"});
        assert_eq!(source_stop_reason(&payload).as_deref(), Some("end_turn"));
        assert!(source_stop_reason(&json!({"stop_reason": 3})).is_none());
    }

    #[test]
    fn completed_witness_only_accepts_responses_status_completed() {
        assert!(is_completed_responses_payload(
            &json!({"status": "completed"})
        ));
        assert!(!is_completed_responses_payload(
            &json!({"status": "incomplete"})
        ));
        assert!(!is_completed_responses_payload(&json!({"status": null})));
    }

    #[test]
    fn gemini_finish_reason_fallback() {
        let payload = json!({"finishReason": "STOP"});
        assert_eq!(gemini_finish_reason(&payload).as_deref(), Some("STOP"));
    }

    #[test]
    fn project_anthropic_json_response_to_responses_canonical() {
        let request = json!({
            "model": "gpt-5",
            "messages": [],
            "routecodex_chat_extension": {"responses_request": {"metadata": {"trace_id": "ctx"}}}
        });
        let context = build_anthropic_projection_context(Some(&request))
            .unwrap()
            .unwrap();
        let native = select_anthropic_projection_context(&context, true, true);
        let projected = project_anthropic_json_response(
            &json!({
                "id": "msg_sdk",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "text", "text": "anthropic sdk"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 3, "output_tokens": 2}
            }),
            &native,
        )
        .unwrap();
        assert_eq!(projected["metadata"]["trace_id"], json!("ctx"));
        assert_eq!(
            projected["output"][0]["content"][0]["text"],
            json!("anthropic sdk")
        );
    }
}
