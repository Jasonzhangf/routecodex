// @chip:circuit-pure
//! Client SSE frame encoders for OpenAI Chat, Responses, Anthropic, and Gemini.

use crate::chat_settle::{insert_if_present, SseFrame};
use crate::client_project::{
    normalize_responses_usage, CHAT_TO_ANTHROPIC_STOP, CHAT_TO_GEMINI_FINISH,
};
use crate::stream_translate::{apply_common_meta, CanonicalDelta, EncodeState};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

fn chat_chunk_frame(st: &EncodeState, delta: Value, finish_reason: Value) -> SseFrame {
    SseFrame {
        event: None,
        data: json!({
            "id": st.id,
            "object": "chat.completion.chunk",
            "model": st.model,
            "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }]
        })
        .to_string(),
    }
}

pub(crate) fn encode_chat_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    apply_common_meta(st, &d);
    let mut obj = Map::new();
    d.reasoning.into_iter().for_each(|s| {
        obj.insert("reasoning_content".to_owned(), json!(s));
    });
    d.text.into_iter().for_each(|s| {
        obj.insert("content".to_owned(), json!(s));
    });
    d.refusal.into_iter().for_each(|s| {
        obj.insert("refusal".to_owned(), json!(s));
    });
    d.tool_start.into_iter().for_each(|(idx, id, name)| {
        st.saw_tool_calls = true;
        obj.insert(
            "tool_calls".to_owned(),
            json!([{ "index": idx, "id": id, "type": "function", "function": { "name": name, "arguments": "" } }]),
        );
    });
    d.tool_args.into_iter().for_each(|(idx, args)| {
        st.saw_tool_calls = true;
        obj.insert(
            "tool_calls".to_owned(),
            json!([{ "index": idx, "function": { "arguments": args } }]),
        );
    });
    mux::gate_opt(logic::not(obj.is_empty()), obj)
        .map(|mut map| {
            let first = logic::not(st.sent_role);
            st.sent_role = true;
            insert_if_present(&mut map, "role", mux::gate_opt(first, json!("assistant")));
            vec![chat_chunk_frame(st, Value::Object(map), Value::Null)]
        })
        .unwrap_or_default()
}

pub(crate) fn finish_chat(st: &mut EncodeState) -> Vec<SseFrame> {
    let mut frames = vec![chat_chunk_frame(st, json!({}), json!(st.effective_finish()))];
    st.usage.as_ref().into_iter().for_each(|u| {
        frames.push(SseFrame {
            event: None,
            data: json!({
                "id": st.id,
                "object": "chat.completion.chunk",
                "model": st.model,
                "choices": [],
                "usage": u
            })
            .to_string(),
        });
    });
    frames.push(SseFrame {
        event: None,
        data: "[DONE]".to_owned(),
    });
    frames
}

fn ev_frame(event: &str, data: Value) -> SseFrame {
    SseFrame {
        event: Some(event.to_owned()),
        data: data.to_string(),
    }
}

fn plain_frame(data: Value) -> SseFrame {
    SseFrame {
        event: None,
        data: data.to_string(),
    }
}

fn ensure_started(
    st: &mut EncodeState,
    out: &mut Vec<SseFrame>,
    emit: impl FnOnce(&EncodeState) -> Vec<SseFrame>,
) {
    let need = logic::not(st.started);
    st.started = true;
    let () = mux::gate_opt(need, ()).map_or((), |()| out.extend(emit(st)));
}

fn close_resp_reasoning(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    st.open_reasoning.take().into_iter().for_each(|(rs_id, out_idx, buf)| {
        let part = json!({ "type": "summary_text", "text": buf });
        out.push(ev_frame("response.reasoning_summary_text.done", json!({ "type": "response.reasoning_summary_text.done", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "text": buf })));
        out.push(ev_frame("response.reasoning_summary_part.done", json!({ "type": "response.reasoning_summary_part.done", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "part": part })));
        let item = json!({ "id": rs_id, "type": "reasoning", "status": "completed", "summary": [part] });
        out.push(ev_frame("response.output_item.done", json!({ "type": "response.output_item.done", "output_index": out_idx, "item": item })));
        st.completed_output.push(item);
    });
}

fn close_resp_message(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    st.open_message
        .take()
        .into_iter()
        .for_each(|(msg_id, out_idx, text_buf, ref_buf)| {
            let mut content = Vec::new();
            mux::gate_opt(logic::not(text_buf.is_empty()), ()).into_iter().for_each(|()| {
                let part = json!({ "type": "output_text", "text": text_buf, "annotations": [] });
                out.push(ev_frame("response.output_text.done", json!({ "type": "response.output_text.done", "item_id": msg_id, "output_index": out_idx, "content_index": 0, "text": text_buf })));
                out.push(ev_frame("response.content_part.done", json!({ "type": "response.content_part.done", "item_id": msg_id, "output_index": out_idx, "content_index": 0, "part": part })));
                content.push(part);
            });
            mux::gate_opt(logic::not(ref_buf.is_empty()), ()).into_iter().for_each(|()| {
                let ci = usize::from(logic::not(text_buf.is_empty()));
                out.push(ev_frame("response.refusal.done", json!({ "type": "response.refusal.done", "item_id": msg_id, "output_index": out_idx, "content_index": ci, "refusal": ref_buf })));
                content.push(json!({ "type": "refusal", "refusal": ref_buf }));
            });
            let item = json!({ "id": msg_id, "type": "message", "role": "assistant", "status": "completed", "content": content });
            out.push(ev_frame("response.output_item.done", json!({ "type": "response.output_item.done", "output_index": out_idx, "item": item })));
            st.completed_output.push(item);
        });
}

fn close_resp_tool(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    st.open_tool
        .take()
        .into_iter()
        .for_each(|(_, out_idx, fc_id, call_id, name, args_buf)| {
            let final_args = mux::mux2(args_buf.is_empty(), "{}", args_buf.as_str());
            out.push(ev_frame("response.function_call_arguments.done", json!({ "type": "response.function_call_arguments.done", "item_id": fc_id, "output_index": out_idx, "call_id": call_id, "name": name, "arguments": final_args })));
            let item = json!({ "id": fc_id, "type": "function_call", "call_id": call_id, "name": name, "arguments": final_args, "status": "completed" });
            out.push(ev_frame("response.output_item.done", json!({ "type": "response.output_item.done", "output_index": out_idx, "item": item })));
            st.completed_output.push(item);
        });
}

fn start_responses(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    ensure_started(st, out, |s| {
        let in_prog = json!({ "id": s.id, "object": "response", "status": "in_progress", "model": s.model, "output": [] });
        vec![
            ev_frame("response.created", json!({ "type": "response.created", "response": in_prog })),
            ev_frame("response.in_progress", json!({ "type": "response.in_progress", "response": in_prog })),
        ]
    });
}

fn ensure_resp_message(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    let need_open = logic::not(cmp::is_some(&st.open_message));
    mux::gate_opt(need_open, ()).into_iter().for_each(|()| {
        let out_idx = st.next_idx;
        st.next_idx += 1;
        let msg_id = format!("msg_{}_{out_idx}", st.id);
        out.push(ev_frame("response.output_item.added", json!({ "type": "response.output_item.added", "output_index": out_idx, "item": { "id": msg_id, "type": "message", "role": "assistant", "status": "in_progress", "content": [] } })));
        st.open_message = Some((msg_id, out_idx, String::new(), String::new()));
    });
}

pub(crate) fn encode_responses_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    d.reasoning.into_iter().for_each(|piece| {
        start_responses(st, &mut out);
        close_resp_message(st, &mut out);
        close_resp_tool(st, &mut out);
        let need_open = logic::not(cmp::is_some(&st.open_reasoning));
        mux::gate_opt(need_open, ()).into_iter().for_each(|()| {
            let out_idx = st.next_idx;
            st.next_idx += 1;
            let rs_id = format!("rs_{}_{out_idx}", st.id);
            out.push(ev_frame("response.output_item.added", json!({ "type": "response.output_item.added", "output_index": out_idx, "item": { "id": rs_id, "type": "reasoning", "status": "in_progress", "summary": [] } })));
            out.push(ev_frame("response.reasoning_summary_part.added", json!({ "type": "response.reasoning_summary_part.added", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "part": { "type": "summary_text", "text": "" } })));
            st.open_reasoning = Some((rs_id, out_idx, String::new()));
        });
        st.open_reasoning.as_mut().into_iter().for_each(|(rs_id, out_idx, buf)| {
            buf.push_str(&piece);
            out.push(ev_frame("response.reasoning_summary_text.delta", json!({ "type": "response.reasoning_summary_text.delta", "item_id": rs_id, "output_index": *out_idx, "summary_index": 0, "delta": piece })));
        });
    });
    d.text.into_iter().for_each(|piece| {
        start_responses(st, &mut out);
        close_resp_reasoning(st, &mut out);
        close_resp_tool(st, &mut out);
        ensure_resp_message(st, &mut out);
        st.open_message.as_mut().into_iter().for_each(|(msg_id, out_idx, text_buf, _)| {
            let first_text = text_buf.is_empty();
            mux::gate_opt(first_text, ()).into_iter().for_each(|()| {
                out.push(ev_frame("response.content_part.added", json!({ "type": "response.content_part.added", "item_id": msg_id, "output_index": *out_idx, "content_index": 0, "part": { "type": "output_text", "text": "", "annotations": [] } })));
            });
            text_buf.push_str(&piece);
            out.push(ev_frame("response.output_text.delta", json!({ "type": "response.output_text.delta", "item_id": msg_id, "output_index": *out_idx, "content_index": 0, "delta": piece })));
        });
    });
    d.refusal.into_iter().for_each(|piece| {
        start_responses(st, &mut out);
        close_resp_reasoning(st, &mut out);
        close_resp_tool(st, &mut out);
        ensure_resp_message(st, &mut out);
        st.open_message.as_mut().into_iter().for_each(|(msg_id, out_idx, text_buf, ref_buf)| {
            let ci = usize::from(logic::not(text_buf.is_empty()));
            ref_buf.push_str(&piece);
            out.push(ev_frame("response.refusal.delta", json!({ "type": "response.refusal.delta", "item_id": msg_id, "output_index": *out_idx, "content_index": ci, "delta": piece })));
        });
    });
    d.tool_start.into_iter().for_each(|(src_idx, call_id, name)| {
        st.saw_tool_calls = true;
        start_responses(st, &mut out);
        close_resp_reasoning(st, &mut out);
        close_resp_message(st, &mut out);
        close_resp_tool(st, &mut out);
        let out_idx = st.next_idx;
        st.next_idx += 1;
        let fc_id = format!("fc_{}_{out_idx}", st.id);
        let eff_call = mux::mux2(call_id.is_empty(), fc_id.as_str(), call_id.as_str()).to_owned();
        out.push(ev_frame("response.output_item.added", json!({ "type": "response.output_item.added", "output_index": out_idx, "item": { "id": fc_id, "type": "function_call", "call_id": eff_call, "name": name, "arguments": "", "status": "in_progress" } })));
        st.open_tool = Some((src_idx, out_idx, fc_id, eff_call, name, String::new()));
    });
    d.tool_args.into_iter().for_each(|(src_idx, piece)| {
        st.saw_tool_calls = true;
        start_responses(st, &mut out);
        st.open_tool
            .as_mut()
            .filter(|(open_src, _, _, _, _, _)| cmp::eq(*open_src, src_idx))
            .into_iter()
            .for_each(|(_, out_idx, fc_id, _, _, args_buf)| {
                args_buf.push_str(&piece);
                out.push(ev_frame("response.function_call_arguments.delta", json!({ "type": "response.function_call_arguments.delta", "item_id": fc_id, "output_index": *out_idx, "delta": piece })));
            });
    });
    out
}

pub(crate) fn finish_responses(st: &mut EncodeState) -> Vec<SseFrame> {
    let mut out = Vec::new();
    start_responses(st, &mut out);
    close_resp_reasoning(st, &mut out);
    close_resp_message(st, &mut out);
    close_resp_tool(st, &mut out);
    let eff = st.effective_finish();
    let is_cf = logic::or(cmp::eq(eff, "content_filter"), cmp::eq(eff, "refusal"));
    let mut resp = Map::new();
    resp.insert("id".to_owned(), json!(st.id));
    resp.insert("object".to_owned(), json!("response"));
    resp.insert("status".to_owned(), json!(mux::mux2(is_cf, "incomplete", "completed")));
    resp.insert("model".to_owned(), json!(st.model));
    resp.insert("output".to_owned(), Value::Array(st.completed_output.clone()));
    insert_if_present(&mut resp, "incomplete_details", mux::gate_opt(is_cf, json!({ "reason": "content_filter" })));
    insert_if_present(&mut resp, "usage", st.usage.as_ref().map(normalize_responses_usage));
    let ev = mux::mux2(is_cf, "response.incomplete", "response.completed");
    out.push(ev_frame(ev, json!({ "type": ev, "response": Value::Object(resp) })));
    out
}

fn start_anthropic(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    ensure_started(st, out, |s| {
        vec![ev_frame("message_start", json!({ "type": "message_start", "message": { "id": s.id, "type": "message", "role": "assistant", "model": s.model, "content": [] } }))]
    });
}

fn close_ant_slot<T>(
    slot: &mut Option<T>,
    out: &mut Vec<SseFrame>,
    idx_of: impl FnOnce(T) -> usize,
) {
    let () = slot.take().map_or((), |val| {
        out.push(ev_frame("content_block_stop", json!({ "type": "content_block_stop", "index": idx_of(val) })));
    });
}

pub(crate) fn encode_anthropic_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    d.reasoning.into_iter().for_each(|piece| {
        start_anthropic(st, &mut out);
        close_ant_slot(&mut st.open_ant_text, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
        let need = logic::not(cmp::is_some(&st.open_ant_thinking));
        mux::gate_opt(need, ()).into_iter().for_each(|()| {
            let idx = st.next_idx;
            st.next_idx += 1;
            out.push(ev_frame("content_block_start", json!({ "type": "content_block_start", "index": idx, "content_block": { "type": "thinking", "thinking": "" } })));
            st.open_ant_thinking = Some(idx);
        });
        st.open_ant_thinking.into_iter().for_each(|idx| {
            out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "thinking_delta", "thinking": piece } })));
        });
    });
    d.text.or(d.refusal).into_iter().for_each(|piece| {
        start_anthropic(st, &mut out);
        close_ant_slot(&mut st.open_ant_thinking, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
        let need = logic::not(cmp::is_some(&st.open_ant_text));
        mux::gate_opt(need, ()).into_iter().for_each(|()| {
            let idx = st.next_idx;
            st.next_idx += 1;
            out.push(ev_frame("content_block_start", json!({ "type": "content_block_start", "index": idx, "content_block": { "type": "text", "text": "" } })));
            st.open_ant_text = Some(idx);
        });
        st.open_ant_text.into_iter().for_each(|idx| {
            out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "text_delta", "text": piece } })));
        });
    });
    d.tool_start.into_iter().for_each(|(src_idx, id, name)| {
        st.saw_tool_calls = true;
        start_anthropic(st, &mut out);
        close_ant_slot(&mut st.open_ant_thinking, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_text, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
        let idx = st.next_idx;
        st.next_idx += 1;
        out.push(ev_frame("content_block_start", json!({ "type": "content_block_start", "index": idx, "content_block": { "type": "tool_use", "id": id, "name": name, "input": {} } })));
        st.open_ant_tool = Some((src_idx, idx));
    });
    d.tool_args.into_iter().for_each(|(src_idx, piece)| {
        st.saw_tool_calls = true;
        start_anthropic(st, &mut out);
        st.open_ant_tool
            .filter(|(open_src, _)| cmp::eq(*open_src, src_idx))
            .into_iter()
            .for_each(|(_, idx)| {
                out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "input_json_delta", "partial_json": piece } })));
            });
    });
    out
}

pub(crate) fn finish_anthropic(st: &mut EncodeState) -> Vec<SseFrame> {
    let mut out = Vec::new();
    start_anthropic(st, &mut out);
    close_ant_slot(&mut st.open_ant_thinking, &mut out, |i| i);
    close_ant_slot(&mut st.open_ant_text, &mut out, |i| i);
    close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
    let stop_reason = lut::lookup_unique(CHAT_TO_ANTHROPIC_STOP, |(k, _)| cmp::eq(*k, st.effective_finish()))
        .map(|(_, v)| *v)
        .unwrap_or("end_turn");
    let mut msg_delta = Map::new();
    msg_delta.insert("type".to_owned(), json!("message_delta"));
    msg_delta.insert("delta".to_owned(), json!({ "stop_reason": stop_reason, "stop_sequence": Value::Null }));
    insert_if_present(&mut msg_delta, "usage", st.usage.clone());
    out.push(ev_frame("message_delta", Value::Object(msg_delta)));
    out.push(ev_frame("message_stop", json!({ "type": "message_stop" })));
    out
}

pub(crate) fn encode_gemini_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    d.reasoning.into_iter().for_each(|t| {
        out.push(plain_frame(json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "thought": true, "text": t }] } }], "modelVersion": st.model })));
    });
    d.text.or(d.refusal).into_iter().for_each(|t| {
        out.push(plain_frame(json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": t }] } }], "modelVersion": st.model })));
    });
    d.tool_start.into_iter().for_each(|(_, _, name)| {
        st.saw_tool_calls = true;
        st.gemini_tools.push((name, String::new()));
    });
    d.tool_args.into_iter().for_each(|(_, piece)| {
        st.saw_tool_calls = true;
        st.gemini_tools
            .last_mut()
            .into_iter()
            .for_each(|(_, buf)| buf.push_str(&piece));
    });
    out
}

pub(crate) fn finish_gemini(st: &mut EncodeState) -> Vec<SseFrame> {
    let parts: Vec<Value> = st
        .gemini_tools
        .drain(..)
        .map(|(name, args_raw)| {
            let args: Value = crate::proto_tables::parse_tool_args_object(Some(args_raw.as_str()));
            json!({ "functionCall": { "name": name, "args": args } })
        })
        .collect();
    let finish = lut::lookup_unique(CHAT_TO_GEMINI_FINISH, |(k, _)| cmp::eq(*k, st.effective_finish()))
        .map(|(_, v)| *v)
        .unwrap_or("STOP");
    vec![plain_frame(json!({
        "candidates": [{ "content": { "role": "model", "parts": parts }, "finishReason": finish }],
        "modelVersion": st.model
    }))]
}
