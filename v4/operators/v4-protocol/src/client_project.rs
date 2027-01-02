// @chip:circuit-pure
//! 4-protocol client JSON/SSE projection dispatch over canonical OpenAI Chat
//! completions with reasoning/thinking, refusal, content_filter, and multi-part fidelity.

use crate::chat_settle::{
    is_non_empty_str, v4_protocol_settle_response_circuit, DeliverySettlementOutcome,
    RawResponseInput, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use crate::client_project_dialects::{emit_client_anthropic, emit_client_gemini};
use crate::client_project_responses::emit_client_responses;
use crate::content_parts::{extract_reasoning_text, parse_canonical_parts, CanonicalPart};
use crate::proto_tables::WireProtocol;
use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Value};

type ClientProjectorFn = fn(Value, bool, &str) -> DeliverySettlementOutcome;

const CLIENT_PROJECTORS: &[(WireProtocol, ClientProjectorFn)] = &[
    (WireProtocol::OpenAiChat, emit_client_chat),
    (WireProtocol::OpenAiResponses, emit_client_responses),
    (WireProtocol::AnthropicMessages, emit_client_anthropic),
    (WireProtocol::GeminiChat, emit_client_gemini),
];

pub(crate) const CHAT_TO_ANTHROPIC_STOP: &[(&str, &str)] = &[
    ("tool_calls", "tool_use"),
    ("stop", "end_turn"),
    ("length", "max_tokens"),
    ("content_filter", "refusal"),
    ("refusal", "refusal"),
];

pub(crate) const CHAT_TO_GEMINI_FINISH: &[(&str, &str)] = &[
    ("stop", "STOP"),
    ("tool_calls", "STOP"),
    ("length", "MAX_TOKENS"),
    ("content_filter", "SAFETY"),
    ("refusal", "SAFETY"),
];

pub(crate) struct CanonicalParts<'a> {
    pub(crate) id: &'a str,
    pub(crate) model: &'a str,
    pub(crate) text: String,
    pub(crate) parts: Vec<CanonicalPart>,
    pub(crate) reasoning: Option<String>,
    pub(crate) refusal: Option<String>,
    pub(crate) tool_calls: &'a [Value],
    pub(crate) finish_reason: &'a str,
    pub(crate) usage: Option<&'a Value>,
}

pub(crate) fn extract_canonical_parts<'a>(
    body: &'a Value,
    fallback_model: &'a str,
) -> CanonicalParts<'a> {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first());
    let msg = choice.and_then(|c| c.get("message"));
    let body_model = body
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .unwrap_or(fallback_model);
    let tool_calls = msg
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let content_val = msg.and_then(|m| m.get("content"));
    let parts = parse_canonical_parts(content_val);
    let text = content_val
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| crate::content_parts::join_canonical_text(&parts));
    let reasoning = msg.and_then(extract_reasoning_text);
    let refusal = msg
        .and_then(|m| m.get("refusal"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let default_finish = mux::mux2(cmp::gt(tool_calls.len(), 0), "tool_calls", "stop");
    CanonicalParts {
        id: body.get("id").and_then(Value::as_str).unwrap_or("resp_v4"),
        model: body_model,
        text,
        parts,
        reasoning,
        refusal,
        tool_calls,
        finish_reason: choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str)
            .unwrap_or(default_finish),
        usage: body.get("usage"),
    }
}

fn emit_client_chat(canonical: Value, want_stream: bool, model: &str) -> DeliverySettlementOutcome {
    v4_protocol_settle_response_circuit()
        .run(
            &DEFAULT_PROTOCOL_SETTLE_POLICY,
            RawResponseInput {
                body_json: canonical,
                want_stream,
                model: model.to_owned(),
            },
        )
        .unwrap_or(DeliverySettlementOutcome::Empty502 {
            reason: "SETTLEMENT_CIRCUIT_ERROR",
        })
}

pub(crate) fn normalize_responses_usage(raw: &Value) -> Value {
    let input_tokens = raw
        .get("input_tokens")
        .or_else(|| raw.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = raw
        .get("output_tokens")
        .or_else(|| raw.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let total_tokens = raw
        .get("total_tokens")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| input_tokens.saturating_add(output_tokens));
    let mut obj = raw.as_object().cloned().unwrap_or_default();
    obj.insert("input_tokens".to_owned(), json!(input_tokens));
    obj.insert("output_tokens".to_owned(), json!(output_tokens));
    obj.insert("total_tokens".to_owned(), json!(total_tokens));
    Value::Object(obj)
}

/// Project a canonical OpenAI Chat completion into any client wire protocol (JSON or SSE).
pub fn project_client_response(
    client: WireProtocol,
    canonical: Value,
    want_stream: bool,
    model: &str,
) -> DeliverySettlementOutcome {
    let settled = emit_client_chat(canonical.clone(), want_stream, model);
    let is_empty = logic::or(
        cmp::eq(
            &settled,
            &DeliverySettlementOutcome::Empty502 {
                reason: "EMPTY_MODEL_RESPONSE",
            },
        ),
        cmp::eq(
            &settled,
            &DeliverySettlementOutcome::Empty502 {
                reason: "SETTLEMENT_CIRCUIT_ERROR",
            },
        ),
    );
    let is_chat = cmp::eq(client, WireProtocol::OpenAiChat);
    mux::mux2_lazy(
        logic::or(is_empty, is_chat),
        settled,
        |s| s,
        |_| {
            lut::lookup_unique(CLIENT_PROJECTORS, |(p, _)| cmp::eq(*p, client))
                .map(|(_, f)| f(canonical, want_stream, model))
                .unwrap_or(DeliverySettlementOutcome::Empty502 {
                    reason: "CLIENT_PROJECTOR_MISSING",
                })
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resp_norm::normalize_upstream_response;

    #[test]
    fn normalizes_and_projects_all_four_protocols_json_and_sse() {
        let resp_up = json!({
            "id": "resp_1",
            "model": "gpt-4o",
            "output": [{ "type": "message", "content": [{ "type": "output_text", "text": "hello all" }] }]
        });
        let canonical = normalize_upstream_response(WireProtocol::OpenAiResponses, resp_up);
        assert_eq!(canonical["choices"][0]["message"]["content"], "hello all");

        let ant_canon = normalize_upstream_response(
            WireProtocol::AnthropicMessages,
            json!({
                "id": "msg_1",
                "model": "claude-3",
                "content": [{ "type": "tool_use", "id": "tu_1", "name": "fn_a", "input": { "x": 1 } }],
                "stop_reason": "tool_use"
            }),
        );
        assert_eq!(ant_canon["choices"][0]["finish_reason"], "tool_calls");

        let gem_canon = normalize_upstream_response(
            WireProtocol::GeminiChat,
            json!({
                "candidates": [{ "content": { "parts": [{ "text": "gem hi" }] }, "finishReason": "STOP" }],
                "modelVersion": "gemini-2.0"
            }),
        );
        assert_eq!(gem_canon["choices"][0]["message"]["content"], "gem hi");

        match project_client_response(WireProtocol::OpenAiResponses, canonical.clone(), true, "gpt-4o") {
            DeliverySettlementOutcome::Sse(frames) => {
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("response.completed")));
            }
            other => panic!("expected Responses SSE, got {other:?}"),
        }
        match project_client_response(WireProtocol::AnthropicMessages, canonical.clone(), true, "claude-3") {
            DeliverySettlementOutcome::Sse(frames) => {
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("message_start")));
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("content_block_delta")));
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("message_stop")));
            }
            other => panic!("expected Anthropic SSE, got {other:?}"),
        }
        match project_client_response(WireProtocol::GeminiChat, canonical.clone(), false, "gemini-2.0") {
            DeliverySettlementOutcome::Json(body) => {
                assert_eq!(body["candidates"][0]["content"]["role"], "model");
                assert_eq!(body["candidates"][0]["finishReason"], "STOP");
            }
            other => panic!("expected Gemini JSON, got {other:?}"),
        }
        match project_client_response(WireProtocol::GeminiChat, canonical.clone(), true, "gemini-2.0") {
            DeliverySettlementOutcome::Sse(frames) => assert!(frames[0].data.contains("candidates")),
            other => panic!("expected Gemini SSE, got {other:?}"),
        }
        match project_client_response(WireProtocol::OpenAiChat, canonical, true, "gpt-4o") {
            DeliverySettlementOutcome::Sse(frames) => assert_eq!(frames.last().unwrap().data, "[DONE]"),
            other => panic!("expected Chat SSE, got {other:?}"),
        }
    }

    #[test]
    fn responses_and_anthropic_sse_emit_complete_tool_call_and_thinking_blocks() {
        let canonical = json!({
            "id": "cmp_tc_1",
            "model": "gpt-6.1-sol",
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "reasoning_content": "plan step",
                    "tool_calls": [{
                        "id": "call_abc",
                        "type": "function",
                        "function": { "name": "shell", "arguments": "{\"cmd\":\"ls\"}" }
                    }]
                }
            }],
            "usage": { "prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20 }
        });

        match project_client_response(WireProtocol::OpenAiResponses, canonical.clone(), true, "gpt-6.1-sol") {
            DeliverySettlementOutcome::Sse(frames) => {
                let events: Vec<&str> = frames.iter().filter_map(|f| f.event.as_deref()).collect();
                assert!(!events.contains(&"response.output_text.delta"), "{events:?}");
                assert!(events.contains(&"response.in_progress"), "{events:?}");
                assert!(events.contains(&"response.reasoning_summary_text.delta"), "{events:?}");
                assert!(events.contains(&"response.function_call_arguments.delta"), "{events:?}");
                assert!(events.contains(&"response.function_call_arguments.done"), "{events:?}");
                assert!(events.contains(&"response.output_item.done"), "{events:?}");
                let done_data: Value = serde_json::from_str(&frames.last().unwrap().data).unwrap();
                let fc = done_data["response"]["output"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|it| it["type"] == "function_call")
                    .expect("function_call item");
                assert_eq!(fc["id"], "fc_cmp_tc_1_0");
                assert_eq!(fc["status"], "completed");
                assert_eq!(done_data["response"]["usage"]["input_tokens"], 12);
                assert_eq!(done_data["response"]["usage"]["output_tokens"], 8);
            }
            other => panic!("expected Responses SSE, got {other:?}"),
        }

        match project_client_response(WireProtocol::AnthropicMessages, canonical, true, "claude") {
            DeliverySettlementOutcome::Sse(frames) => {
                let stops = frames.iter().filter(|f| f.event.as_deref() == Some("content_block_stop")).count();
                assert_eq!(stops, 2, "thinking + tool_use stops expected: {frames:?}");
                assert!(!frames.iter().any(|f| f.data.contains("text_delta")), "{frames:?}");
                assert!(frames.iter().any(|f| f.data.contains("input_json_delta")), "{frames:?}");
                assert!(frames.iter().any(|f| f.event.as_deref() == Some("message_delta") && f.data.contains("tool_use")), "{frames:?}");
            }
            other => panic!("expected Anthropic SSE, got {other:?}"),
        }
    }
}
