// @chip:circuit-pure
//! Responses, Anthropic, and Gemini pure SSE event folders feeding `sse_fold::FoldState`.

use crate::sse_fold::FoldState;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};

type EventStep = fn(&mut FoldState, &str, &Value);

const ANTHROPIC_STOP_MAP: &[(&str, &str)] = &[
    ("tool_use", "tool_calls"),
    ("max_tokens", "length"),
    ("refusal", "content_filter"),
];

const GEMINI_FINISH_MAP: &[(&str, &str)] = &[
    ("MAX_TOKENS", "length"),
    ("SAFETY", "content_filter"),
    ("RECITATION", "content_filter"),
];

const RESPONSES_HANDLERS: &[(&str, EventStep)] = &[
    ("response.output_text.delta", fold_resp_text_delta),
    ("response.reasoning_summary_text.delta", fold_resp_reasoning_delta),
    ("response.reasoning_text.delta", fold_resp_reasoning_delta),
    ("response.refusal.delta", fold_resp_refusal_delta),
    ("response.output_item.added", fold_resp_item),
    ("response.output_item.done", fold_resp_item),
    ("response.function_call_arguments.delta", fold_resp_tool_delta),
    ("response.custom_tool_call_input.delta", fold_resp_tool_delta),
    ("response.custom_tool_call_input.done", fold_resp_custom_input_done),
    ("response.completed", fold_resp_terminal),
    ("response.incomplete", fold_resp_terminal),
];

const RESPONSES_ITEM_HANDLERS: &[(&str, fn(&mut FoldState, &Value, bool))] = &[
    ("function_call", upsert_responses_function_call),
    ("custom_tool_call", upsert_responses_custom_tool),
    ("message", upsert_responses_message),
];

const ANTHROPIC_HANDLERS: &[(&str, fn(&mut FoldState, usize, &Value))] = &[
    ("message_start", fold_ant_message_start),
    ("content_block_start", fold_ant_block_start),
    ("content_block_delta", fold_ant_block_delta),
    ("message_delta", fold_ant_message_delta),
];

const ANTHROPIC_BLOCK_START_HANDLERS: &[(&str, fn(&mut FoldState, usize, &Value))] = &[
    ("text", fold_ant_block_text),
    ("thinking", fold_ant_block_thinking),
    ("tool_use", fold_ant_block_tool_use),
];

const ANTHROPIC_BLOCK_DELTA_HANDLERS: &[(&str, fn(&mut FoldState, usize, &Value))] = &[
    ("text_delta", fold_ant_delta_text),
    ("thinking_delta", fold_ant_delta_thinking),
    ("input_json_delta", fold_ant_delta_input_json),
];

fn insert_str_val(obj: &mut Map<String, Value>, key: &str, val: &str) {
    let prev = obj.insert(key.to_owned(), json!(val));
    drop(prev);
}

fn push_delta_str(target: &mut String, chunk: &Value, key: &str) {
    chunk
        .get(key)
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|s| target.push_str(s));
}

fn register_responses_tool_item(state: &mut FoldState, item: &Value) -> usize {
    let item_key = item.get("id").and_then(Value::as_str).map(str::to_owned);
    let idx = item_key
        .as_ref()
        .and_then(|k| state.item_id_to_tool_idx.get(k).copied())
        .unwrap_or(state.tool_calls.len());
    item_key.into_iter().for_each(|k| {
        state.item_id_to_tool_idx.insert(k, idx);
    });
    let call_id = item
        .get("call_id")
        .or_else(|| item.get("id"))
        .and_then(Value::as_str);
    state.set_tool_meta(idx, call_id, item.get("name").and_then(Value::as_str));
    idx
}

fn resolve_responses_tool_idx(state: &FoldState, chunk: &Value) -> usize {
    chunk
        .get("item_id")
        .and_then(Value::as_str)
        .and_then(|k| state.item_id_to_tool_idx.get(k).copied())
        .or_else(|| {
            chunk
                .get("output_index")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
        })
        .unwrap_or_else(|| state.tool_calls.len().saturating_sub(1))
}

fn upsert_responses_function_call(state: &mut FoldState, item: &Value, overwrite_args: bool) {
    let idx = register_responses_tool_item(state, item);
    item.get("arguments")
        .and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .into_iter()
        .for_each(|args| {
            let func_entry = state
                .ensure_tool(idx)
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            func_entry.as_object_mut().into_iter().for_each(|func_obj| {
                let existing = func_obj
                    .get("arguments")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let should_write = logic::or(overwrite_args, existing.is_empty());
                mux::gate_opt(should_write, ()).into_iter().for_each(|()| {
                    insert_str_val(func_obj, "arguments", args);
                });
            });
        });
}

fn upsert_responses_custom_tool(state: &mut FoldState, item: &Value, overwrite_args: bool) {
    let idx = register_responses_tool_item(state, item);
    item.get("input")
        .and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .into_iter()
        .for_each(|input| state.set_custom_tool_input(idx, input, overwrite_args));
}

fn upsert_responses_message(state: &mut FoldState, item: &Value, overwrite_args: bool) {
    let should_fill = logic::and(overwrite_args, state.content.is_empty());
    mux::gate_opt(should_fill, item)
        .and_then(|it| it.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|parts| {
            parts
                .iter()
                .for_each(|p| push_delta_str(&mut state.content, p, "text"));
        });
}

fn upsert_responses_item(state: &mut FoldState, item: &Value, overwrite_args: bool) {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    lut::lookup_unique(RESPONSES_ITEM_HANDLERS, |(k, _)| cmp::eq(*k, kind))
        .ok()
        .into_iter()
        .for_each(|(_, handler)| handler(state, item, overwrite_args));
}

fn fold_resp_text_delta(state: &mut FoldState, _ev: &str, chunk: &Value) {
    push_delta_str(&mut state.content, chunk, "delta");
}

fn fold_resp_reasoning_delta(state: &mut FoldState, _ev: &str, chunk: &Value) {
    push_delta_str(&mut state.reasoning, chunk, "delta");
}

fn fold_resp_refusal_delta(state: &mut FoldState, _ev: &str, chunk: &Value) {
    push_delta_str(&mut state.refusal, chunk, "delta");
}

fn fold_resp_item(state: &mut FoldState, ev: &str, chunk: &Value) {
    let overwrite = cmp::eq(ev, "response.output_item.done");
    chunk
        .get("item")
        .into_iter()
        .for_each(|item| upsert_responses_item(state, item, overwrite));
}

fn fold_resp_tool_delta(state: &mut FoldState, ev: &str, chunk: &Value) {
    let idx = resolve_responses_tool_idx(state, chunk);
    let is_custom = cmp::eq(ev, "response.custom_tool_call_input.delta");
    chunk
        .get("delta")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|delta| {
            mux::mux2_lazy(
                is_custom,
                &mut *state,
                |s| s.append_custom_tool_input(idx, delta),
                |s| s.append_tool_args(idx, delta),
            );
        });
}

fn fold_resp_custom_input_done(state: &mut FoldState, _ev: &str, chunk: &Value) {
    let idx = resolve_responses_tool_idx(state, chunk);
    chunk
        .get("input")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|input| state.set_custom_tool_input(idx, input, true));
}

fn fold_resp_terminal(state: &mut FoldState, ev: &str, chunk: &Value) {
    chunk
        .get("response")
        .and_then(|r| r.get("output"))
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|output| {
            output
                .iter()
                .for_each(|item| upsert_responses_item(state, item, true));
        });
    let set_tool_calls = logic::and(
        cmp::eq(ev, "response.completed"),
        logic::and(
            state.finish_reason.is_none(),
            logic::not(state.tool_calls.is_empty()),
        ),
    );
    mux::gate_opt(set_tool_calls, ()).into_iter().for_each(|()| {
        state.finish_reason = Some("tool_calls".to_owned());
    });
}

pub(crate) fn fold_responses_event(state: &mut FoldState, event_name: Option<&str>, chunk: &Value) {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    state.set_meta(chunk);
    chunk
        .get("response")
        .into_iter()
        .for_each(|resp| state.set_meta(resp));
    lut::lookup_unique(RESPONSES_HANDLERS, |(name, _)| cmp::eq(*name, ev))
        .ok()
        .into_iter()
        .for_each(|(_, handler)| handler(state, ev, chunk));
}

fn fold_ant_message_start(state: &mut FoldState, _block_idx: usize, chunk: &Value) {
    chunk.get("message").into_iter().for_each(|msg| {
        state.set_meta(msg);
        msg.get("role")
            .and_then(Value::as_str)
            .filter(|s| logic::not(s.is_empty()))
            .into_iter()
            .for_each(|r| state.role = r.to_owned());
    });
}

fn fold_ant_block_text(state: &mut FoldState, _block_idx: usize, block: &Value) {
    push_delta_str(&mut state.content, block, "text");
}

fn fold_ant_block_thinking(state: &mut FoldState, _block_idx: usize, block: &Value) {
    push_delta_str(&mut state.reasoning, block, "thinking");
}

fn fold_ant_block_tool_use(state: &mut FoldState, block_idx: usize, block: &Value) {
    let tool_idx = state.tool_calls.len();
    state.block_to_tool_idx.insert(block_idx, tool_idx);
    state.set_tool_meta(
        tool_idx,
        block.get("id").and_then(Value::as_str),
        block.get("name").and_then(Value::as_str),
    );
}

fn fold_ant_block_start(state: &mut FoldState, block_idx: usize, chunk: &Value) {
    chunk.get("content_block").into_iter().for_each(|block| {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        lut::lookup_unique(ANTHROPIC_BLOCK_START_HANDLERS, |(k, _)| cmp::eq(*k, kind))
            .ok()
            .into_iter()
            .for_each(|(_, handler)| handler(state, block_idx, block));
    });
}

fn fold_ant_delta_text(state: &mut FoldState, _block_idx: usize, delta: &Value) {
    push_delta_str(&mut state.content, delta, "text");
}

fn fold_ant_delta_thinking(state: &mut FoldState, _block_idx: usize, delta: &Value) {
    push_delta_str(&mut state.reasoning, delta, "thinking");
}

fn fold_ant_delta_input_json(state: &mut FoldState, block_idx: usize, delta: &Value) {
    delta
        .get("partial_json")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|piece| {
            let tool_idx = state
                .block_to_tool_idx
                .get(&block_idx)
                .copied()
                .unwrap_or(block_idx);
            state.append_tool_args(tool_idx, piece);
        });
}

fn fold_ant_block_delta(state: &mut FoldState, block_idx: usize, chunk: &Value) {
    chunk.get("delta").into_iter().for_each(|delta| {
        let kind = delta.get("type").and_then(Value::as_str).unwrap_or("");
        lut::lookup_unique(ANTHROPIC_BLOCK_DELTA_HANDLERS, |(k, _)| cmp::eq(*k, kind))
            .ok()
            .into_iter()
            .for_each(|(_, handler)| handler(state, block_idx, delta));
    });
}

fn fold_ant_message_delta(state: &mut FoldState, _block_idx: usize, chunk: &Value) {
    chunk
        .get("usage")
        .filter(|v| logic::not(v.is_null()))
        .into_iter()
        .for_each(|u| state.usage = Some(u.clone()));
    chunk
        .get("delta")
        .and_then(|d| d.get("stop_reason"))
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|stop| {
            let mapped = lut::lookup_unique(ANTHROPIC_STOP_MAP, |(k, _)| cmp::eq(*k, stop))
                .map(|(_, v)| *v)
                .unwrap_or("stop");
            state.finish_reason = Some(mapped.to_owned());
        });
}

pub(crate) fn fold_anthropic_event(state: &mut FoldState, event_name: Option<&str>, chunk: &Value) {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    let block_idx = chunk.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    lut::lookup_unique(ANTHROPIC_HANDLERS, |(name, _)| cmp::eq(*name, ev))
        .ok()
        .into_iter()
        .for_each(|(_, handler)| handler(state, block_idx, chunk));
}

fn fold_gemini_part(state: &mut FoldState, part: &Value) {
    let is_thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);
    part.get("text")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|t| {
            mux::mux2_lazy(
                is_thought,
                &mut *state,
                |s| s.reasoning.push_str(t),
                |s| s.content.push_str(t),
            );
        });
    part.get("functionCall").into_iter().for_each(|fc| {
        let idx = state.tool_calls.len();
        let name = fc.get("name").and_then(Value::as_str);
        let args = fc
            .get("args")
            .cloned()
            .unwrap_or_else(|| json!({}))
            .to_string();
        let id = format!("call_gemini_{idx}");
        state.set_tool_meta(idx, Some(&id), name);
        state.append_tool_args(idx, &args);
    });
}

pub(crate) fn fold_gemini_chunk(state: &mut FoldState, _event_name: Option<&str>, chunk: &Value) {
    state.model = state.model.take().or_else(|| {
        chunk
            .get("modelVersion")
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    chunk
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .into_iter()
        .for_each(|cand| {
            cand.get("content")
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
                .into_iter()
                .for_each(|parts| {
                    parts.iter().for_each(|part| fold_gemini_part(state, part));
                });
            cand.get("finishReason")
                .and_then(Value::as_str)
                .into_iter()
                .for_each(|reason| {
                    let mapped = lut::lookup_unique(GEMINI_FINISH_MAP, |(k, _)| cmp::eq(*k, reason))
                        .map(|(_, v)| *v)
                        .unwrap_or("stop");
                    state.finish_reason = Some(mapped.to_owned());
                });
        });
}
