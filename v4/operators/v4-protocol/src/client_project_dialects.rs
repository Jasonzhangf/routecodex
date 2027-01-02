// @chip:circuit-pure
//! Anthropic Messages and Gemini Chat JSON/SSE client projections.

use crate::chat_settle::{insert_if_present, is_non_empty_str, DeliverySettlementOutcome, SseFrame};
use crate::client_project::{
    extract_canonical_parts, CHAT_TO_ANTHROPIC_STOP, CHAT_TO_GEMINI_FINISH,
};
use crate::content_parts::project_parts;
use crate::proto_tables::{json_str_or_empty, WireProtocol};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

pub(crate) fn emit_client_anthropic(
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
    mux::gate_opt(has_images, ()).into_iter().for_each(|()| {
        content.extend(project_parts(&p.parts, WireProtocol::AnthropicMessages));
    });
    mux::gate_opt(logic::and(logic::not(has_images), is_non_empty_str(&p.text)), ())
        .into_iter()
        .for_each(|()| {
            content.push(json!({ "type": "text", "text": p.text }));
        });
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
    let stop_reason =
        lut::lookup_unique(CHAT_TO_ANTHROPIC_STOP, |(k, _)| cmp::eq(*k, p.finish_reason))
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
        data: json!({
            "type": "message_start",
            "message": { "id": p.id, "type": "message", "role": "assistant", "model": p.model, "content": [] }
        })
        .to_string(),
    }];
    let has_reasoning = cmp::is_some(&p.reasoning);
    p.reasoning.as_deref().into_iter().for_each(|r| {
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
    mux::gate_opt(has_text_block, ()).into_iter().for_each(|()| {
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
    msg_delta.insert("type".to_owned(), json!("message_delta"));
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

pub(crate) fn emit_client_gemini(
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
    mux::gate_opt(has_images, ()).into_iter().for_each(|()| {
        parts.extend(project_parts(&p.parts, WireProtocol::GeminiChat));
    });
    mux::gate_opt(logic::and(logic::not(has_images), is_non_empty_str(&p.text)), ())
        .into_iter()
        .for_each(|()| {
            parts.push(json!({ "text": p.text }));
        });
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
