use routecodex_v3_protocol_ir::{HookRegistry, ProtocolId, ProtocolIrEngine, ProtocolRegistry};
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

/// Temporary runtime bridge for the first production switch slice.
///
/// Decodes OpenAI Chat client JSON into the protocol-ir typed request and
/// encodes it back to the canonical Chat JSON shape consumed by the remaining
/// runtime pipeline. This preserves the runtime boundary while moving the
/// request transformation owner to the unified conversion engine.
pub(crate) fn normalize_v3_openai_chat_request_via_protocol_ir(
    payload: &Value,
) -> Result<Value, String> {
    if !payload.is_object() {
        return Err("protocol IR OpenAI Chat request payload must be an object".to_owned());
    }
    let bytes = serde_json::to_vec(payload).map_err(|error| {
        format!("protocol IR OpenAI Chat request serialization failed: {error}")
    })?;
    let state = runtime_protocol_ir()?;
    let engine = ProtocolIrEngine::new(&state.registry, &state.hooks);
    let decoded = match engine.decode_request(ProtocolId::OpenaiChat, &bytes) {
        Ok(decoded) => decoded,
        Err(_) => {
            // Client field-type validation is owned by the existing outbound
            // typed validation path; keep malformed payloads intact so that
            // validation still projects its declared typed failure instead of
            // being narrowed into an inbound decode error.
            return Ok(payload.clone());
        }
    };
    let encoded = match engine.encode_request(ProtocolId::OpenaiChat, decoded.value) {
        Ok(encoded) => encoded,
        Err(_) => return Ok(payload.clone()),
    };
    let output = match encoded.to_bytes() {
        Ok(output) => output,
        Err(_) => return Ok(payload.clone()),
    };
    serde_json::from_slice(&output)
        .map_err(|error| format!("protocol IR OpenAI Chat request output parse failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::normalize_v3_openai_chat_request_via_protocol_ir;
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
        let normalized =
            normalize_v3_openai_chat_request_via_protocol_ir(&payload).expect("roundtrip");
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
        let normalized =
            normalize_v3_openai_chat_request_via_protocol_ir(&payload).expect("passthrough");
        assert_eq!(normalized, payload);
    }

    #[test]
    fn openai_chat_roundtrip_rejects_non_object_payload() {
        let error = normalize_v3_openai_chat_request_via_protocol_ir(&json!([]))
            .expect_err("non-object must fail");
        assert!(error.contains("must be an object"));
    }
}
