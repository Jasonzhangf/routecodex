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

fn push_responses_reasoning_frames(
    frames: &mut Vec<SseFrame>,
    rs_id: &str,
    output_index: usize,
    reasoning: &str,
) {
    frames.push(SseFrame {
        event: Some("response.output_item.added".to_owned()),
        data: json!({
            "type": "response.output_item.added",
            "output_index": output_index,
            "item": { "id": rs_id, "type": "reasoning", "status": "in_progress", "summary": [] }
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.reasoning_summary_part.added".to_owned()),
        data: json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": rs_id,
            "output_index": output_index,
            "summary_index": 0,
            "part": { "type": "summary_text", "text": "" }
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.reasoning_summary_text.delta".to_owned()),
        data: json!({
            "type": "response.reasoning_summary_text.delta",
            "item_id": rs_id,
            "output_index": output_index,
            "summary_index": 0,
            "delta": reasoning
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.reasoning_summary_text.done".to_owned()),
        data: json!({
            "type": "response.reasoning_summary_text.done",
            "item_id": rs_id,
            "output_index": output_index,
            "summary_index": 0,
            "text": reasoning
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.reasoning_summary_part.done".to_owned()),
        data: json!({
            "type": "response.reasoning_summary_part.done",
            "item_id": rs_id,
            "output_index": output_index,
            "summary_index": 0,
            "part": { "type": "summary_text", "text": reasoning }
        })
        .to_string(),
    });
    frames.push(SseFrame {
        event: Some("response.output_item.done".to_owned()),
        data: json!({
            "type": "response.output_item.done",
            "output_index": output_index,
            "item": {
                "id": rs_id,
                "type": "reasoning",
                "status": "completed",
                "summary": [{ "type": "summary_text", "text": reasoning }]
            }
        })
        .to_string(),
    });
}

fn push_responses_message_frames(
    frames: &mut Vec<SseFrame>,
    msg_id: &str,
    output_index: usize,
    text: &str,
    refusal: Option<&str>,
    msg_content: &[Value],
) {
    frames.push(SseFrame {
        event: Some("response.output_item.added".to_owned()),
        data: json!({
            "type": "response.output_item.added",
            "output_index": output_index,
            "item": {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "status": "in_progress",
                "content": []
            }
        })
        .to_string(),
    });
    let has_text = is_non_empty_str(text);
    let _ = mux::gate_opt(has_text, ()).map(|_| {
        frames.push(SseFrame {
            event: Some("response.content_part.added".to_owned()),
            data: json!({
                "type": "response.content_part.added",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": 0,
                "part": { "type": "output_text", "text": "", "annotations": [] }
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.output_text.delta".to_owned()),
            data: json!({
                "type": "response.output_text.delta",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": 0,
                "delta": text
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.output_text.done".to_owned()),
            data: json!({
                "type": "response.output_text.done",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": 0,
                "text": text
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.content_part.done".to_owned()),
            data: json!({
                "type": "response.content_part.done",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": 0,
                "part": { "type": "output_text", "text": text, "annotations": [] }
            })
            .to_string(),
        });
    });
    let ref_idx: usize = mux::mux2(has_text, 1, 0);
    let _ = refusal.map(|r| {
        frames.push(SseFrame {
            event: Some("response.content_part.added".to_owned()),
            data: json!({
                "type": "response.content_part.added",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": ref_idx,
                "part": { "type": "refusal", "refusal": "" }
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.refusal.delta".to_owned()),
            data: json!({
                "type": "response.refusal.delta",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": ref_idx,
                "delta": r
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.refusal.done".to_owned()),
            data: json!({
                "type": "response.refusal.done",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": ref_idx,
                "refusal": r
            })
            .to_string(),
        });
        frames.push(SseFrame {
            event: Some("response.content_part.done".to_owned()),
            data: json!({
                "type": "response.content_part.done",
                "item_id": msg_id,
                "output_index": output_index,
                "content_index": ref_idx,
                "part": { "type": "refusal", "refusal": r }
            })
            .to_string(),
        });
    });
    frames.push(SseFrame {
        event: Some("response.output_item.done".to_owned()),
        data: json!({
            "type": "response.output_item.done",
            "output_index": output_index,
            "item": {
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": msg_content
            }
        })
        .to_string(),
    });
}

fn emit_client_responses(
    canonical: Value,
    want_stream: bool,
    model: &str,
) -> DeliverySettlementOutcome {
    let p = extract_canonical_parts(&canonical, model);
    let rs_id = format!("rs_{}", p.id);
    let msg_id = format!("msg_{}", p.id);
    let mut output: Vec<Value> = p
        .reasoning
        .as_deref()
        .map(|r| {
            json!({
                "id": rs_id,
                "type": "reasoning",
                "status": "completed",
                "summary": [{ "type": "summary_text", "text": r }]
            })
        })
        .into_iter()
        .collect();
    let mut msg_content: Vec<Value> = mux::gate_opt(is_non_empty_str(&p.text), ())
        .map(|_| json!({ "type": "output_text", "text": p.text, "annotations": [] }))
        .into_iter()
        .collect();
    msg_content.extend(
        p.refusal
            .as_deref()
            .map(|r| json!({ "type": "refusal", "refusal": r })),
    );
    let has_msg = cmp::gt(msg_content.len(), 0);
    let _ = mux::gate_opt(has_msg, ()).map(|_| {
        output.push(json!({
            "id": msg_id,
            "type": "message",
            "role": "assistant",
            "status": "completed",
            "content": msg_content
        }));
    });
    let fc_items: Vec<(String, String, String, String)> = p
        .tool_calls
        .iter()
        .enumerate()
        .map(|(idx, tc)| {
            let fn_obj = tc.get("function").unwrap_or(tc);
            let fc_id = format!("fc_{}_{idx}", p.id);
            let call_id = json_str_or_empty(tc, "id");
            let name = json_str_or_empty(fn_obj, "name");
            let args = fn_obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("{}")
                .to_owned();
            (fc_id, call_id, name, args)
        })
        .collect();
    output.extend(fc_items.iter().map(|(fc_id, call_id, name, args)| {
        json!({
            "id": fc_id,
            "type": "function_call",
            "status": "completed",
            "call_id": call_id,
            "name": name,
            "arguments": args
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
    insert_if_present(&mut resp_obj, "usage", p.usage.map(normalize_responses_usage));
    let resp_val = Value::Object(resp_obj);

    let in_progress_resp = json!({
        "id": p.id,
        "object": "response",
        "status": "in_progress",
        "model": p.model,
        "output": []
    });
    let mut frames = vec![
        SseFrame {
            event: Some("response.created".to_owned()),
            data: json!({ "type": "response.created", "response": in_progress_resp }).to_string(),
        },
        SseFrame {
            event: Some("response.in_progress".to_owned()),
            data: json!({ "type": "response.in_progress", "response": in_progress_resp }).to_string(),
        },
    ];
    let _ = p.reasoning.as_deref().map(|r| {
        push_responses_reasoning_frames(&mut frames, &rs_id, 0, r);
    });
    let msg_out_idx: usize = usize::from(cmp::is_some(&p.reasoning));
    let _ = mux::gate_opt(has_msg, ()).map(|_| {
        push_responses_message_frames(
            &mut frames,
            &msg_id,
            msg_out_idx,
            &p.text,
            p.refusal.as_deref(),
            &msg_content,
        );
    });
    let fc_base_idx: usize = msg_out_idx + usize::from(has_msg);
    frames.extend(fc_items.iter().enumerate().flat_map(|(offset, (fc_id, call_id, name, args))| {
        let out_idx = fc_base_idx + offset;
        vec![
            SseFrame {
                event: Some("response.output_item.added".to_owned()),
                data: json!({
                    "type": "response.output_item.added",
                    "output_index": out_idx,
                    "item": {
                        "id": fc_id,
                        "type": "function_call",
                        "call_id": call_id,
                        "name": name,
                        "arguments": "",
                        "status": "in_progress"
                    }
                })
                .to_string(),
            },
            SseFrame {
                event: Some("response.function_call_arguments.delta".to_owned()),
                data: json!({
                    "type": "response.function_call_arguments.delta",
                    "item_id": fc_id,
                    "output_index": out_idx,
                    "delta": args
                })
                .to_string(),
            },
            SseFrame {
                event: Some("response.function_call_arguments.done".to_owned()),
                data: json!({
                    "type": "response.function_call_arguments.done",
                    "item_id": fc_id,
                    "output_index": out_idx,
                    "call_id": call_id,
                    "name": name,
                    "arguments": args
                })
                .to_string(),
            },
            SseFrame {
                event: Some("response.output_item.done".to_owned()),
                data: json!({
                    "type": "response.output_item.done",
                    "output_index": out_idx,
                    "item": {
                        "id": fc_id,
                        "type": "function_call",
                        "call_id": call_id,
                        "name": name,
                        "arguments": args,
                        "status": "completed"
                    }
                })
                .to_string(),
            },
        ]
    }));
    let terminal_ev = mux::mux2(is_cf, "response.incomplete", "response.completed");
    frames.push(SseFrame {
        event: Some(terminal_ev.to_owned()),
        data: json!({ "type": terminal_ev, "response": resp_val }).to_string(),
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
    let has_reasoning = cmp::is_some(&p.reasoning);
    let _ = p.reasoning.as_deref().map(|r| {
        frames.push(SseFrame {
            event: Some("content_block_start".to_owned()),
            data: json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "" } }).to_string(),
        });
        frames.push(SseFrame {
            event: Some("content_block_delta".to_owned()),
            data: json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "thinking_delta", "thinking": r } }).to_string(),
        });
        frames.push(SseFrame {
            event: Some("content_block_stop".to_owned()),
            data: json!({ "type": "content_block_stop", "index": 0 }).to_string(),
        });
    });
    let text_payload = mux::mux2_owned(
        is_non_empty_str(&p.text),
        p.text.clone(),
        p.refusal.clone().unwrap_or_default(),
    );
    let has_text_block = is_non_empty_str(&text_payload);
    let text_idx: usize = usize::from(has_reasoning);
    let _ = mux::gate_opt(has_text_block, ()).map(|_| {
        frames.push(SseFrame {
            event: Some("content_block_start".to_owned()),
            data: json!({ "type": "content_block_start", "index": text_idx, "content_block": { "type": "text", "text": "" } }).to_string(),
        });
        frames.push(SseFrame {
            event: Some("content_block_delta".to_owned()),
            data: json!({ "type": "content_block_delta", "index": text_idx, "delta": { "type": "text_delta", "text": text_payload } }).to_string(),
        });
        frames.push(SseFrame {
            event: Some("content_block_stop".to_owned()),
            data: json!({ "type": "content_block_stop", "index": text_idx }).to_string(),
        });
    });
    let tool_base_idx: usize = text_idx + usize::from(has_text_block);
    frames.extend(p.tool_calls.iter().enumerate().flat_map(|(offset, tc)| {
        let block_idx = tool_base_idx + offset;
        let fn_obj = tc.get("function").unwrap_or(tc);
        let args = fn_obj
            .get("arguments")
            .and_then(Value::as_str)
            .unwrap_or("{}");
        vec![
            SseFrame {
                event: Some("content_block_start".to_owned()),
                data: json!({
                    "type": "content_block_start",
                    "index": block_idx,
                    "content_block": {
                        "type": "tool_use",
                        "id": json_str_or_empty(tc, "id"),
                        "name": json_str_or_empty(fn_obj, "name"),
                        "input": {}
                    }
                })
                .to_string(),
            },
            SseFrame {
                event: Some("content_block_delta".to_owned()),
                data: json!({
                    "type": "content_block_delta",
                    "index": block_idx,
                    "delta": { "type": "input_json_delta", "partial_json": args }
                })
                .to_string(),
            },
            SseFrame {
                event: Some("content_block_stop".to_owned()),
                data: json!({ "type": "content_block_stop", "index": block_idx }).to_string(),
            },
        ]
    }));
    let mut msg_delta = Map::new();
    msg_delta.insert(
        "type".to_owned(),
        json!("message_delta"),
    );
    msg_delta.insert(
        "delta".to_owned(),
        json!({ "stop_reason": stop_reason, "stop_sequence": Value::Null }),
    );
    insert_if_present(&mut msg_delta, "usage", p.usage.cloned());
    frames.push(SseFrame {
        event: Some("message_delta".to_owned()),
        data: Value::Object(msg_delta).to_string(),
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
