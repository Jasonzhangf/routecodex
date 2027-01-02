// @chip:circuit-pure
//! RouteCodex V4 protocol codec, request projection, tool harvest, and response settlement.
//!
//! Owns `ResponseDelivery` transitions, 4-protocol wire tables, cross-protocol
//! Direct/Relay request projection, leaked `<tool_call>` harvesting, and
//! client JSON/SSE response projection.

pub mod chat_settle;
pub mod client_project;
mod client_project_dialects;
mod client_project_responses;
pub mod content_parts;
mod content_project;
pub mod continuation_circuit;
#[cfg(test)]
mod depth_tests;
pub mod proto_tables;
pub mod relay_codec;
pub mod relay_emit;
pub mod request_project;
pub mod resp_norm;
mod stream_decode;
mod stream_encode;
pub mod stream_translate;
pub mod tool_harvest;

pub use chat_settle::{
    format_sse_frame, v4_protocol_settle_response_circuit, DeliverabilityKind,
    DeliverySettlementOutcome, RawResponseInput, SseFrame, V4ProtocolSettleColdPolicy,
    CHAT_DELIVERABILITY_PLA, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
pub use client_project::project_client_response;
pub use content_parts::{project_history_images_to_text, HISTORICAL_IMAGE_PLACEHOLDER};
pub use continuation_circuit::{
    should_refill_attempt, v4_protocol_continuation_bind_circuit, ContinuationBindDecision,
    ContinuationBindInput, ContinuationBindOutcome, V4ContinuationBindColdPolicy,
    CONTINUATION_BIND_PLA, DEFAULT_CONTINUATION_BIND_POLICY,
};
pub use proto_tables::{
    ExecutionMode, WireProtocol, WireProtocolSpec, EXECUTION_MODE_PLA, WIRE_PROTOCOLS,
};
pub use request_project::{
    v4_protocol_project_request_circuit, ProjectedWireRequest, RequestProjectInput,
    V4ProtocolProjectColdPolicy, DEFAULT_PROTOCOL_PROJECT_POLICY,
};
pub use resp_norm::normalize_upstream_response;
pub use stream_translate::{CanonicalDelta, StreamTranslator};
pub use tool_harvest::{
    v4_protocol_harvest_tools_circuit, HarvestDecision, ToolHarvestInput, ToolHarvestOutcome,
    V4ProtocolHarvestColdPolicy, DEFAULT_PROTOCOL_HARVEST_POLICY, TOOL_HARVEST_PLA,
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

    #[test]
    fn wire_protocol_table_roundtrip_and_paths() {
        for (label, expected, path) in [
            ("openai-chat", WireProtocol::OpenAiChat, "/v1/chat/completions"),
            ("openai-responses", WireProtocol::OpenAiResponses, "/v1/responses"),
            ("anthropic-messages", WireProtocol::AnthropicMessages, "/v1/messages"),
            ("gemini-chat", WireProtocol::GeminiChat, "/v1beta/models/m1:generateContent"),
        ] {
            let parsed = WireProtocol::from_label(label).expect("label parses");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.as_str(), label);
            assert_eq!(parsed.upstream_path("m1", false), path);
        }
        assert_eq!(
            WireProtocol::GeminiChat.upstream_path("gemini-2.0", true),
            "/v1beta/models/gemini-2.0:streamGenerateContent"
        );
        assert!(WireProtocol::from_label("unknown-proto").is_err());
    }

    #[test]
    fn harvest_tools_extracts_parameter_and_json_invokes_and_rejects_malformed() {
        let param_leak = json!({
            "id": "c1",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "Checking.\n<tool_call><invoke name=\"get_weather\"><parameter name=\"city\">SF</parameter><parameter name=\"days\">3</parameter></invoke></tool_call>"
                },
                "finish_reason": "stop"
            }]
        });
        match v4_protocol_harvest_tools_circuit()
            .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: param_leak })
            .expect("harvest runs")
        {
            ToolHarvestOutcome::Harvested(body) => {
                assert_eq!(body["choices"][0]["finish_reason"], "tool_calls");
                assert_eq!(body["choices"][0]["message"]["content"], "Checking.");
                let tc = &body["choices"][0]["message"]["tool_calls"][0];
                assert_eq!(tc["function"]["name"], "get_weather");
                let args: serde_json::Value =
                    serde_json::from_str(tc["function"]["arguments"].as_str().unwrap()).unwrap();
                assert_eq!(args, json!({ "city": "SF", "days": 3 }));
            }
            other => panic!("expected Harvested, got {other:?}"),
        }

        let json_leak = json!({
            "id": "c2",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "<tool_call><invoke name=\"ping\">{\"ok\":true}</invoke></tool_call>"
                },
                "finish_reason": "stop"
            }]
        });
        match v4_protocol_harvest_tools_circuit()
            .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: json_leak })
            .expect("json invoke harvest runs")
        {
            ToolHarvestOutcome::Harvested(body) => {
                assert_eq!(body["choices"][0]["message"]["content"], serde_json::Value::Null);
                assert_eq!(body["choices"][0]["message"]["tool_calls"][0]["function"]["name"], "ping");
            }
            other => panic!("expected Harvested, got {other:?}"),
        }

        let bad_leak = json!({
            "id": "c3",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "<tool_call><invoke name=\"broken\">oops" },
                "finish_reason": "stop"
            }]
        });
        assert_eq!(
            v4_protocol_harvest_tools_circuit()
                .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: bad_leak })
                .expect("malformed returns Empty502"),
            ToolHarvestOutcome::MalformedLeakEmpty502 {
                reason: "MALFORMED_TOOL_CALL_LEAK"
            }
        );

        let clean = json!({
            "id": "c4",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "plain answer" },
                "finish_reason": "stop"
            }]
        });
        assert_eq!(
            v4_protocol_harvest_tools_circuit()
                .run(&DEFAULT_PROTOCOL_HARVEST_POLICY, ToolHarvestInput { body_json: clean.clone() })
                .expect("clean runs"),
            ToolHarvestOutcome::Clean(clean)
        );
    }
}
