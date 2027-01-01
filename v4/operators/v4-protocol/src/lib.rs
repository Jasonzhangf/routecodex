// @chip:circuit-pure
//! RouteCodex V4 protocol codec and response delivery settlement domain.
//!
//! Owns `ResponseDelivery` transitions, `CHAT_DELIVERABILITY_PLA`, and the
//! `routecodex.v4.protocol.settle_response` SESE settlement circuit.

pub mod chat_settle;

pub use chat_settle::{
    format_sse_frame, v4_protocol_settle_response_circuit, DeliverabilityKind,
    DeliverySettlementOutcome, RawResponseInput, SseFrame, V4ProtocolSettleColdPolicy,
    CHAT_DELIVERABILITY_PLA, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
pub use v4_ontology::states::{
    ResponseDeliveryAction, ResponseDeliveryEvent, ResponseDeliveryState,
    RESPONSE_DELIVERY_TRANSITIONS,
};

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use serde_json::json;

    #[test]
    fn settles_non_empty_text_json() {
        let body = json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "model": "gpt-4o-mini",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "hello world" },
                "finish_reason": "stop"
            }]
        });
        let out = v4_protocol_settle_response_circuit()
            .run(
                &DEFAULT_PROTOCOL_SETTLE_POLICY,
                RawResponseInput {
                    body_json: body.clone(),
                    want_stream: false,
                    model: "gpt-4o-mini".to_owned(),
                },
            )
            .expect("json settlement succeeds");
        assert_eq!(out, DeliverySettlementOutcome::Json(body));
    }

    #[test]
    fn settles_non_empty_text_sse_ending_with_done() {
        let body = json!({
            "id": "chatcmpl-2",
            "object": "chat.completion",
            "created": 123,
            "model": "gpt-4o-mini",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "stream hi" },
                "finish_reason": "stop"
            }]
        });
        let out = v4_protocol_settle_response_circuit()
            .run(
                &DEFAULT_PROTOCOL_SETTLE_POLICY,
                RawResponseInput {
                    body_json: body,
                    want_stream: true,
                    model: "gpt-4o-mini".to_owned(),
                },
            )
            .expect("sse settlement succeeds");
        match out {
            DeliverySettlementOutcome::Sse(frames) => {
                assert!(frames.len() >= 3);
                assert_eq!(frames.last().unwrap().data, "[DONE]");
                let first: serde_json::Value =
                    serde_json::from_str(&frames[0].data).expect("valid chunk json");
                assert_eq!(first["object"], "chat.completion.chunk");
                assert_eq!(first["choices"][0]["delta"]["content"], "stream hi");
                let wire = format_sse_frame(&SseFrame {
                    event: Some("message".to_owned()),
                    data: frames[0].data.clone(),
                });
                assert!(wire.starts_with("event: message\ndata: "));
                assert!(wire.ends_with("\n\n"));
                let plain_wire = format_sse_frame(frames.last().unwrap());
                assert_eq!(plain_wire, "data: [DONE]\n\n");
            }
            other => panic!("expected SSE outcome, got {other:?}"),
        }
    }

    #[test]
    fn whitespace_only_200_yields_empty502() {
        let body = json!({
            "id": "chatcmpl-empty",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "   \n\t  " },
                "finish_reason": "stop"
            }]
        });
        let out = v4_protocol_settle_response_circuit()
            .run(
                &DEFAULT_PROTOCOL_SETTLE_POLICY,
                RawResponseInput {
                    body_json: body,
                    want_stream: false,
                    model: "gpt-4o-mini".to_owned(),
                },
            )
            .expect("empty settlement returns Empty502");
        assert_eq!(
            out,
            DeliverySettlementOutcome::Empty502 {
                reason: "EMPTY_MODEL_RESPONSE"
            }
        );
    }

    #[test]
    fn structured_tool_calls_with_null_content_are_deliverable() {
        let body = json!({
            "id": "chatcmpl-tool",
            "object": "chat.completion",
            "model": "gpt-4o-mini",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "ping", "arguments": "{}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        });
        let json_out = v4_protocol_settle_response_circuit()
            .run(
                &DEFAULT_PROTOCOL_SETTLE_POLICY,
                RawResponseInput {
                    body_json: body.clone(),
                    want_stream: false,
                    model: "gpt-4o-mini".to_owned(),
                },
            )
            .expect("tool call json deliverable");
        assert_eq!(json_out, DeliverySettlementOutcome::Json(body.clone()));

        let sse_out = v4_protocol_settle_response_circuit()
            .run(
                &DEFAULT_PROTOCOL_SETTLE_POLICY,
                RawResponseInput {
                    body_json: body,
                    want_stream: true,
                    model: "gpt-4o-mini".to_owned(),
                },
            )
            .expect("tool call sse deliverable");
        match sse_out {
            DeliverySettlementOutcome::Sse(frames) => {
                let first: serde_json::Value =
                    serde_json::from_str(&frames[0].data).expect("chunk json");
                assert_eq!(first["choices"][0]["delta"]["tool_calls"][0]["index"], 0);
                assert_eq!(first["choices"][0]["delta"]["tool_calls"][0]["id"], "call_1");
                assert_eq!(frames.last().unwrap().data, "[DONE]");
            }
            other => panic!("expected SSE outcome, got {other:?}"),
        }
    }
}
