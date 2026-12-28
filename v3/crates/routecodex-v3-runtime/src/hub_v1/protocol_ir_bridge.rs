use routecodex_v3_protocol_ir::{
    HookRegistry, ProtocolId, ProtocolIrEngine, ProtocolIrError, ProtocolRegistry,
};
use serde_json::Value;
use std::sync::OnceLock;

struct RuntimeProtocolIr {
    registry: ProtocolRegistry,
    hooks: HookRegistry,
}

fn runtime_protocol_ir() -> Result<&'static RuntimeProtocolIr, String> {
    static INSTANCE: OnceLock<Result<RuntimeProtocolIr, String>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            let hooks = HookRegistry::new();
            let registry = ProtocolRegistry::load_embedded(&hooks)
                .map_err(|error| format!("protocol IR registry load failed: {error}"))?;
            Ok(RuntimeProtocolIr { registry, hooks })
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) trait ProtocolIrJsonRoundtrip {
    const LABEL: &'static str;

    fn convert(engine: &ProtocolIrEngine, bytes: &[u8]) -> Result<Vec<u8>, ProtocolIrError>;
}

pub(crate) struct OpenAiChatRequestRoundtrip;

impl ProtocolIrJsonRoundtrip for OpenAiChatRequestRoundtrip {
    const LABEL: &'static str = "OpenAI Chat request";

    fn convert(engine: &ProtocolIrEngine, bytes: &[u8]) -> Result<Vec<u8>, ProtocolIrError> {
        let decoded = engine.decode_request(ProtocolId::OpenaiChat, bytes)?;
        let encoded = engine.encode_request(ProtocolId::OpenaiChat, decoded.value)?;
        encoded.to_bytes()
    }
}

pub(crate) struct ResponsesResponseRoundtrip;

impl ProtocolIrJsonRoundtrip for ResponsesResponseRoundtrip {
    const LABEL: &'static str = "Responses response";

    fn convert(engine: &ProtocolIrEngine, bytes: &[u8]) -> Result<Vec<u8>, ProtocolIrError> {
        let decoded = engine.decode_response(ProtocolId::Responses, bytes)?;
        let encoded = engine.encode_response(ProtocolId::Responses, decoded.value)?;
        encoded.to_bytes()
    }
}

/// Temporary runtime bridge for per-protocol production switches.
///
/// Decodes wire JSON into the protocol-ir typed node and encodes it back to the
/// canonical JSON shape consumed by the remaining runtime pipeline. This
/// preserves the runtime boundary while moving transformation ownership to the
/// unified conversion engine.
pub(crate) fn normalize_v3_json_via_protocol_ir<S: ProtocolIrJsonRoundtrip>(
    payload: &Value,
) -> Result<Value, String> {
    if !payload.is_object() {
        return Err(format!(
            "protocol IR {} payload must be an object",
            S::LABEL
        ));
    }
    let bytes = serde_json::to_vec(payload)
        .map_err(|error| format!("protocol IR {} serialization failed: {error}", S::LABEL))?;
    let state = runtime_protocol_ir()?;
    let engine = ProtocolIrEngine::new(&state.registry, &state.hooks);
    let output = match S::convert(&engine, &bytes) {
        Ok(output) => output,
        Err(_) => {
            // Client/provided field-type validation is owned by existing
            // downstream typed validation; keep malformed payloads intact so
            // that validation still projects its declared typed failure instead
            // of being narrowed into an inbound decode error.
            return Ok(payload.clone());
        }
    };
    serde_json::from_slice(&output)
        .map_err(|error| format!("protocol IR {} output parse failed: {error}", S::LABEL))
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_v3_json_via_protocol_ir, OpenAiChatRequestRoundtrip, ResponsesResponseRoundtrip,
    };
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
        let normalized = normalize_v3_json_via_protocol_ir::<OpenAiChatRequestRoundtrip>(&payload)
            .expect("roundtrip");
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
        let normalized = normalize_v3_json_via_protocol_ir::<OpenAiChatRequestRoundtrip>(&payload)
            .expect("passthrough");
        assert_eq!(normalized, payload);
    }

    #[test]
    fn openai_chat_roundtrip_rejects_non_object_payload() {
        let error = normalize_v3_json_via_protocol_ir::<OpenAiChatRequestRoundtrip>(&json!([]))
            .expect_err("non-object must fail");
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
        let normalized = normalize_v3_json_via_protocol_ir::<ResponsesResponseRoundtrip>(&payload)
            .expect("roundtrip");
        assert_eq!(normalized["id"], "resp_1");
        assert_eq!(normalized["status"], "completed");
        assert_eq!(normalized["output"][0]["content"][0]["text"], "hello");
        assert_eq!(normalized["usage"]["total_tokens"], 5);
        assert_eq!(normalized["x_provider"]["keep"], true);
    }
}
