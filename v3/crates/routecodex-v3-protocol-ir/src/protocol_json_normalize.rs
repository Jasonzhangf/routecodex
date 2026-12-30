//! Embedded protocol IR JSON roundtrip normalization.

use crate::registry::{roundtrip_embedded_protocol_json, IrJsonSurface};
use crate::types::ProtocolId;
use serde_json::Value;

/// Normalize an OpenAI Chat request payload through the unified IR engine.
pub fn normalize_v3_openai_chat_request_json(payload: &Value) -> Result<Value, String> {
    roundtrip_embedded_protocol_json(
        payload,
        ProtocolId::OpenaiChat,
        IrJsonSurface::Request,
        "OpenAI Chat request",
        "OpenAI Chat",
    )
}

/// Normalize a Responses response payload through the unified IR engine.
pub fn normalize_v3_responses_response_json(payload: &Value) -> Result<Value, String> {
    crate::responses_response_outbound::normalize_v3_responses_response_via_protocol_ir(payload)
}

#[cfg(test)]
mod tests {
    use super::{normalize_v3_openai_chat_request_json, normalize_v3_responses_response_json};
    use serde_json::json;

    #[test]
    fn openai_chat_roundtrip_preserves_unknown_and_control_fields() {
        let payload = json!({
            "model": "gpt-4.1",
            "stream": false,
            "temperature": 0.2,
            "max_tokens": 256,
            "messages": [
                {"role": "user", "content": "hello", "x_provider": {"keep": true}}
            ],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "lookup",
                    "description": "lookup value",
                    "parameters": {"type": "object", "properties": {"q": {"type": "string"}}}
                }
            }],
            "tool_choice": {"type": "function", "function": {"name": "lookup"}},
            "response_format": {"type": "json_object"},
            "reasoning_effort": "high",
            "routecodex_chat_extension": {"preserve": "yes"},
            "unknown_root": [1, 2, 3]
        });
        let normalized = normalize_v3_openai_chat_request_json(&payload).expect("roundtrip");
        assert_eq!(normalized["model"], "gpt-4.1");
        assert_eq!(normalized["stream"], false);
        assert_eq!(normalized["temperature"], 0.2);
        assert_eq!(normalized["max_tokens"], 256);
        assert_eq!(normalized["messages"][0]["content"], "hello");
        assert_eq!(normalized["messages"][0]["x_provider"]["keep"], true);
        assert_eq!(normalized["tool_choice"]["function"]["name"], "lookup");
        assert_eq!(normalized["response_format"]["type"], "json_object");
        assert_eq!(normalized["reasoning_effort"], "high");
        assert_eq!(normalized["routecodex_chat_extension"]["preserve"], "yes");
        assert_eq!(normalized["unknown_root"], json!([1, 2, 3]));
    }

    #[test]
    fn openai_chat_malformed_stream_passes_through_to_outbound_typed_validation() {
        let payload = json!({
            "model": "gpt-4.1",
            "stream": "yes",
            "messages": [{"role": "user", "content": "hello"}]
        });
        let normalized = normalize_v3_openai_chat_request_json(&payload).expect("passthrough");
        assert_eq!(normalized, payload);
    }

    #[test]
    fn openai_chat_roundtrip_rejects_non_object_payload() {
        let error =
            normalize_v3_openai_chat_request_json(&json!([])).expect_err("non-object must fail");
        assert!(error.contains("must be an object"));
    }

    #[test]
    fn responses_response_roundtrip_preserves_unknown_and_output_fields() {
        let payload = json!({
            "id": "resp_1",
            "object": "response",
            "status": "completed",
            "model": "gpt-5",
            "output": [{
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "hello"}]
            }],
            "usage": {"input_tokens": 3, "output_tokens": 2, "total_tokens": 5},
            "x_provider": {"keep": true}
        });
        let normalized = normalize_v3_responses_response_json(&payload).expect("roundtrip");
        assert_eq!(normalized["id"], "resp_1");
        assert_eq!(normalized["status"], "completed");
        assert_eq!(normalized["output"][0]["content"][0]["text"], "hello");
        assert_eq!(normalized["usage"]["total_tokens"], 5);
        assert_eq!(normalized["x_provider"]["keep"], true);
    }
}
