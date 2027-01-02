// @chip:circuit-pure
//! OpenAI Responses JSON/SSE client projection over canonical Chat completions.

use crate::chat_settle::{insert_if_present, is_non_empty_str, DeliverySettlementOutcome, SseFrame};
use crate::client_project::{extract_canonical_parts, normalize_responses_usage};
use crate::proto_tables::json_str_or_empty;
use pipeline_runtime::operators::{cmp, logic, mux};
use serde_json::{json, Map, Value};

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
    mux::gate_opt(has_text, ()).into_iter().for_each(|()| {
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
    refusal.into_iter().for_each(|r| {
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

fn push_fc_frames(
    frames: &mut Vec<SseFrame>,
    fc_items: &[(String, String, String, String)],
    fc_base_idx: usize,
) {
    frames.extend(
        fc_items
            .iter()
            .enumerate()
            .flat_map(|(offset, (fc_id, call_id, name, args))| {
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
            }),
    );
}

pub(crate) fn emit_client_responses(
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
        .map(|()| json!({ "type": "output_text", "text": p.text, "annotations": [] }))
        .into_iter()
        .collect();
    msg_content.extend(
        p.refusal
            .as_deref()
            .map(|r| json!({ "type": "refusal", "refusal": r })),
    );
    let has_msg = cmp::gt(msg_content.len(), 0);
    mux::gate_opt(has_msg, ()).into_iter().for_each(|()| {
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
    p.reasoning.as_deref().into_iter().for_each(|r| {
        push_responses_reasoning_frames(&mut frames, &rs_id, 0, r);
    });
    let msg_out_idx: usize = usize::from(cmp::is_some(&p.reasoning));
    mux::gate_opt(has_msg, ()).into_iter().for_each(|()| {
        push_responses_message_frames(
            &mut frames,
            &msg_id,
            msg_out_idx,
            &p.text,
            p.refusal.as_deref(),
            &msg_content,
        );
    });
    push_fc_frames(&mut frames, &fc_items, msg_out_idx + usize::from(has_msg));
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
