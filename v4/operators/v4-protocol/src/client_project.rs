// @chip:circuit-pure
//! 4-protocol client JSON/SSE projection over canonical OpenAI Chat completions
//! with reasoning/thinking, refusal, content_filter, and multi-part fidelity.

use crate::chat_settle::{
    insert_if_present, is_non_empty_str, v4_protocol_settle_response_circuit,
    DeliverySettlementOutcome, RawResponseInput, SseFrame, DEFAULT_PROTOCOL_SETTLE_POLICY,
};
use crate::content_parts::{
    extract_reasoning_text, parse_canonical_parts, project_parts, CanonicalPart,
};
use crate::proto_tables::{json_str_or_empty, WireProtocol};
use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

type ClientProjectorFn = fn(Value, bool, &str) -> DeliverySettlementOutcome;

const CLIENT_PROJECTORS: &[(WireProtocol, ClientProjectorFn)] = &[
    (WireProtocol::OpenAiChat, emit_client_chat),
    (WireProtocol::OpenAiResponses, emit_client_responses),
    (WireProtocol::AnthropicMessages, emit_client_anthropic),
    (WireProtocol::GeminiChat, emit_client_gemini),
];

const CHAT_TO_ANTHROPIC_STOP: &[(&str, &str)] = &[
    ("tool_calls", "tool_use"),
    ("stop", "end_turn"),
    ("length", "max_tokens"),
    ("content_filter", "refusal"),
    ("refusal", "refusal"),
];

const CHAT_TO_GEMINI_FINISH: &[(&str, &str)] = &[
    ("stop", "STOP"),
    ("tool_calls", "STOP"),
    ("length", "MAX_TOKENS"),
    ("content_filter", "SAFETY"),
    ("refusal", "SAFETY"),
];

struct CanonicalParts<'a> {
    id: &'a str,
    model: &'a str,
    text: String,
    parts: Vec<CanonicalPart>,
    reasoning: Option<String>,
    refusal: Option<String>,
    tool_calls: &'a [Value],
    finish_reason: &'a str,
    usage: Option<&'a Value>,
}

fn extract_canonical_parts<'a>(body: &'a Value, fallback_model: &'a str) -> CanonicalParts<'a> {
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

fn emit_client_responses(
    canonical: Value,
    want_stream: bool,
    model: &str,
) -> DeliverySettlementOutcome {
    let p = extract_canonical_parts(&canonical, model);
    let mut output: Vec<Value> = p
        .reasoning
        .as_deref()
        .map(|r| {
            json!({
                "id": format!("rs_{}", p.id),
                "type": "reasoning",
                "summary": [{ "type": "summary_text", "text": r }]
            })
        })
        .into_iter()
        .collect();
    let mut msg_content: Vec<Value> = mux::gate_opt(is_non_empty_str(&p.text), ())
        .map(|_| json!({ "type": "output_text", "text": p.text }))
        .into_iter()
        .collect();
    msg_content.extend(
        p.refusal
            .as_deref()
            .map(|r| json!({ "type": "refusal", "refusal": r })),
    );
    let _ = mux::gate_opt(cmp::gt(msg_content.len(), 0), ()).map(|_| {
        output.push(json!({
            "id": format!("msg_{}", p.id),
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": msg_content
        }));
    });
    output.extend(p.tool_calls.iter().map(|tc| {
        let fn_obj = tc.get("function").unwrap_or(tc);
        json!({
            "type": "function_call",
            "call_id": json_str_or_empty(tc, "id"),
            "name": json_str_or_empty(fn_obj, "name"),
            "arguments": fn_obj.get("arguments").and_then(Value::as_str).unwrap_or("{}")
        })
    }));
    let is_cf = logic::or(
        cmp::eq(p.finish_reason, "content_filter"),
        cmp::eq(p.finish_reason, "refusal"),
    );
    let mut resp_obj = Map::new();
    resp_obj.insert("id".to_owned(), json!(p.id));
    resp_obj.insert("object".to_owned(), json!("response"));
    resp_obj.insert(
        "status".to_owned(),
        json!(mux::mux2(is_cf, "incomplete", "completed")),
    );
    resp_obj.insert("model".to_owned(), json!(p.model));
    resp_obj.insert("output".to_owned(), Value::Array(output));
    insert_if_present(
        &mut resp_obj,
        "incomplete_details",
        mux::gate_opt(is_cf, json!({ "reason": "content_filter" })),
    );
    insert_if_present(&mut resp_obj, "usage", p.usage.cloned());
    let resp_val = Value::Object(resp_obj);

    let mut frames = vec![SseFrame {
        event: Some("response.created".to_owned()),
        data: json!({ "type": "response.created", "response": { "id": p.id, "object": "response", "status": "in_progress", "model": p.model } }).to_string(),
    }];
    let _ = p.reasoning.as_deref().map(|r| {
        frames.push(SseFrame {
            event: Some("response.reasoning_summary_text.delta".to_owned()),
            data: json!({ "type": "response.reasoning_summary_text.delta", "delta": r }).to_string(),
        });
    });
    frames.push(SseFrame {
        event: Some("response.output_text.delta".to_owned()),
        data: json!({ "type": "response.output_text.delta", "delta": p.text }).to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.completed".to_owned()),
        data: json!({ "type": "response.completed", "response": resp_val }).to_string(),
    });
    mux::mux2_owned(
        want_stream,
        DeliverySettlementOutcome::Sse(frames),
        DeliverySettlementOutcome::Json(resp_val),
    )
}

fn emit_client_anthropic(
    canonical: Value,
    want_stream: bool,
    model: &str,
) -> DeliverySettlementOutcome {
    let p = extract_canonical_parts(&canonical, model);
    let mut content: Vec<Value> = p
        .reasoning
        .as_deref()
        .map(|r| json!({ "type": "thinking", "thinking": r }))
        .into_iter()
        .collect();
    let has_images = crate::content_parts::parts_contain_image(&p.parts);
    let _ = mux::gate_opt(has_images, ()).map(|_| {
        content.extend(project_parts(&p.parts, WireProtocol::AnthropicMessages));
    });
    let _ = mux::gate_opt(logic::and(logic::not(has_images), is_non_empty_str(&p.text)), ())
        .map(|_| content.push(json!({ "type": "text", "text": p.text })));
    content.extend(
        p.refusal
            .as_deref()
            .map(|r| json!({ "type": "text", "text": r })),
    );
    content.extend(p.tool_calls.iter().map(|tc| {
        let fn_obj = tc.get("function").unwrap_or(tc);
        let input_val: Value = fn_obj
            .get("arguments")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));
        json!({
            "type": "tool_use",
            "id": json_str_or_empty(tc, "id"),
            "name": json_str_or_empty(fn_obj, "name"),
            "input": input_val
        })
    }));
    let stop_reason = lut::lookup_unique(CHAT_TO_ANTHROPIC_STOP, |(k, _)| cmp::eq(*k, p.finish_reason))
        .map(|(_, v)| *v)
        .unwrap_or("end_turn");
    let mut msg_obj = Map::new();
    msg_obj.insert("id".to_owned(), json!(p.id));
    msg_obj.insert("type".to_owned(), json!("message"));
    msg_obj.insert("role".to_owned(), json!("assistant"));
    msg_obj.insert("model".to_owned(), json!(p.model));
    msg_obj.insert("content".to_owned(), Value::Array(content));
    msg_obj.insert("stop_reason".to_owned(), json!(stop_reason));
    msg_obj.insert("stop_sequence".to_owned(), Value::Null);
    insert_if_present(&mut msg_obj, "usage", p.usage.cloned());
    let msg_val = Value::Object(msg_obj);

    let mut frames = vec![SseFrame {
        event: Some("message_start".to_owned()),
        data: json!({ "type": "message_start", "message": { "id": p.id, "type": "message", "role": "assistant", "model": p.model, "content": [] } }).to_string(),
    }];
    let _ = p.reasoning.as_deref().map(|r| {
        frames.push(SseFrame {
            event: Some("content_block_start".to_owned()),
            data: json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } }).to_string(),
        });
        frames.push(SseFrame {
            event: Some("content_block_delta".to_owned()),
            data: json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": r } }).to_string(),
        });
    });
    let text_idx: usize = mux::mux2(cmp::is_some(&p.reasoning), 1, 0);
    frames.push(SseFrame {
        event: Some("content_block_start".to_owned()),
        data: json!({ "type": "content_block_start", "index": text_idx, "content_block": { "type": "text", "text": "" } }).to_string(),
    });
    frames.push(SseFrame {
        event: Some("content_block_delta".to_owned()),
        data: json!({ "type": "content_block_delta", "index": text_idx, "delta": { "type": "text_delta", "text": p.text } }).to_string(),
    });
    frames.push(SseFrame {
        event: Some("content_block_stop".to_owned()),
        data: json!({ "type": "content_block_stop", "index": text_idx }).to_string(),
    });
    frames.push(SseFrame {
        event: Some("message_delta".to_owned()),
        data: json!({ "type": "message_delta", "delta": { "stop_reason": stop_reason, "stop_sequence": Value::Null } }).to_string(),
    });
    frames.push(SseFrame {
        event: Some("message_stop".to_owned()),
        data: json!({ "type": "message_stop" }).to_string(),
    });
    mux::mux2_owned(
        want_stream,
        DeliverySettlementOutcome::Sse(frames),
        DeliverySettlementOutcome::Json(msg_val),
    )
}

fn emit_client_gemini(
    canonical: Value,
    want_stream: bool,
    model: &str,
) -> DeliverySettlementOutcome {
    let p = extract_canonical_parts(&canonical, model);
    let mut parts: Vec<Value> = p
        .reasoning
        .as_deref()
        .map(|r| json!({ "thought": true, "text": r }))
        .into_iter()
        .collect();
    let has_images = crate::content_parts::parts_contain_image(&p.parts);
    let _ = mux::gate_opt(has_images, ()).map(|_| {
        parts.extend(project_parts(&p.parts, WireProtocol::GeminiChat));
    });
    let _ = mux::gate_opt(logic::and(logic::not(has_images), is_non_empty_str(&p.text)), ())
        .map(|_| parts.push(json!({ "text": p.text })));
    parts.extend(p.refusal.as_deref().map(|r| json!({ "text": r })));
    parts.extend(p.tool_calls.iter().map(|tc| {
        let fn_obj = tc.get("function").unwrap_or(tc);
        let args: Value = fn_obj
            .get("arguments")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));
        json!({ "functionCall": { "name": json_str_or_empty(fn_obj, "name"), "args": args } })
    }));
    let finish = lut::lookup_unique(CHAT_TO_GEMINI_FINISH, |(k, _)| cmp::eq(*k, p.finish_reason))
        .map(|(_, v)| *v)
        .unwrap_or("STOP");
    let body = json!({
        "candidates": [{
            "content": { "role": "model", "parts": parts },
            "finishReason": finish
        }],
        "modelVersion": p.model
    });
    let frames = vec![SseFrame {
        event: None,
        data: body.to_string(),
    }];
    mux::mux2_owned(
        want_stream,
        DeliverySettlementOutcome::Sse(frames),
        DeliverySettlementOutcome::Json(body),
    )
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
}
