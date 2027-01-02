//! Upstream SSE frame folders for all 4 wire protocols into canonical OpenAI Chat completion JSON.
//!
//! Allowlisted in `tools/v4-ast-gate/shell-allowlist.json`.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
struct FoldState {
    id: Option<String>,
    created: Option<Value>,
    model: Option<String>,
    role: String,
    content: String,
    reasoning: String,
    refusal: String,
    finish_reason: Option<String>,
    usage: Option<Value>,
    tool_calls: BTreeMap<usize, Map<String, Value>>,
    custom_tool_inputs: BTreeMap<usize, String>,
    block_to_tool_idx: BTreeMap<usize, usize>,
    item_id_to_tool_idx: BTreeMap<String, usize>,
}

impl FoldState {
    fn new() -> Self {
        Self {
            role: "assistant".to_owned(),
            ..Self::default()
        }
    }

    fn set_meta(&mut self, chunk: &Value) {
        if self.id.is_none() {
            self.id = chunk.get("id").and_then(Value::as_str).map(str::to_owned);
        }
        if self.created.is_none() {
            self.created = chunk.get("created").cloned();
        }
        if self.model.is_none() {
            self.model = chunk.get("model").and_then(Value::as_str).map(str::to_owned);
        }
        if let Some(u) = chunk.get("usage").filter(|v| !v.is_null()) {
            self.usage = Some(u.clone());
        }
    }

    fn ensure_tool(&mut self, idx: usize) -> &mut Map<String, Value> {
        self.tool_calls.entry(idx).or_insert_with(Map::new)
    }

    fn append_tool_args(&mut self, idx: usize, piece: &str) {
        let entry = self.ensure_tool(idx);
        let func_entry = entry
            .entry("function".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(func_obj) = func_entry.as_object_mut() {
            let prev = func_obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            func_obj.insert("arguments".to_owned(), json!(format!("{prev}{piece}")));
        }
    }

    fn set_tool_meta(&mut self, idx: usize, id: Option<&str>, name: Option<&str>) {
        let entry = self.ensure_tool(idx);
        if let Some(id_str) = id.filter(|s| !s.is_empty()) {
            entry.insert("id".to_owned(), json!(id_str));
        }
        entry.entry("type".to_owned()).or_insert_with(|| json!("function"));
        if let Some(name_str) = name.filter(|s| !s.is_empty()) {
            let func_entry = entry
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(func_obj) = func_entry.as_object_mut() {
                func_obj.insert("name".to_owned(), json!(name_str));
            }
        }
    }

    fn append_custom_tool_input(&mut self, idx: usize, piece: &str) {
        self.ensure_tool(idx);
        self.custom_tool_inputs
            .entry(idx)
            .or_default()
            .push_str(piece);
    }

    fn set_custom_tool_input(&mut self, idx: usize, input: &str, overwrite: bool) {
        self.ensure_tool(idx);
        let slot = self.custom_tool_inputs.entry(idx).or_default();
        if overwrite || slot.is_empty() {
            slot.clear();
            slot.push_str(input);
        }
    }

    fn into_completion(mut self, default_id: &str) -> Value {
        for (idx, input) in self.custom_tool_inputs {
            let entry = self.tool_calls.entry(idx).or_insert_with(Map::new);
            entry
                .entry("type".to_owned())
                .or_insert_with(|| json!("function"));
            let func_entry = entry
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(func_obj) = func_entry.as_object_mut() {
                func_obj.insert(
                    "arguments".to_owned(),
                    json!(json!({ "input": input }).to_string()),
                );
            }
        }
        let mut message = Map::new();
        message.insert("role".to_owned(), json!(self.role));
        let content_val = if !self.content.is_empty() {
            json!(self.content)
        } else {
            Value::Null
        };
        message.insert("content".to_owned(), content_val);
        if !self.reasoning.is_empty() {
            message.insert("reasoning_content".to_owned(), json!(self.reasoning));
        }
        if !self.refusal.is_empty() {
            message.insert("refusal".to_owned(), json!(self.refusal));
        }
        let has_tools = !self.tool_calls.is_empty();
        if has_tools {
            let calls: Vec<Value> = self.tool_calls.into_values().map(Value::Object).collect();
            message.insert("tool_calls".to_owned(), Value::Array(calls));
        }
        let finish = self
            .finish_reason
            .unwrap_or_else(|| if has_tools { "tool_calls" } else { "stop" }.to_owned());
        let mut root = json!({
            "id": self.id.unwrap_or_else(|| default_id.to_owned()),
            "object": "chat.completion",
            "created": self.created.unwrap_or_else(|| json!(0)),
            "model": self.model.unwrap_or_default(),
            "choices": [{
                "index": 0,
                "message": Value::Object(message),
                "finish_reason": finish,
            }]
        });
        if let (Some(u), Some(obj)) = (self.usage, root.as_object_mut()) {
            obj.insert("usage".to_owned(), u);
        }
        root
    }
}

pub(crate) fn parse_sse_events(raw_sse: &str) -> Result<Vec<(Option<String>, Value)>, String> {
    let mut events = Vec::new();
    let mut current_event: Option<String> = None;
    for line in raw_sse.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            current_event = None;
            continue;
        }
        if let Some(ev) = trimmed.strip_prefix("event:") {
            let name = ev.trim();
            if !name.is_empty() {
                current_event = Some(name.to_owned());
            }
            continue;
        }
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = data.trim();
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            break;
        }
        let chunk: Value =
            serde_json::from_str(payload).map_err(|err| format!("SSE_CHUNK_JSON_INVALID: {err}"))?;
        events.push((current_event.clone(), chunk));
    }
    Ok(events)
}

fn fold_chat_chunk(state: &mut FoldState, chunk: &Value) {
    state.set_meta(chunk);
    let Some(choice) = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        return;
    };
    if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
        state.finish_reason = Some(reason.to_owned());
    }
    let Some(delta) = choice.get("delta").and_then(Value::as_object) else {
        return;
    };
    if let Some(r) = delta.get("role").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        state.role = r.to_owned();
    }
    if let Some(piece) = delta.get("content").and_then(Value::as_str) {
        state.content.push_str(piece);
    }
    if let Some(rc) = delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(Value::as_str)
    {
        state.reasoning.push_str(rc);
    }
    if let Some(refusal) = delta.get("refusal").and_then(Value::as_str) {
        state.refusal.push_str(refusal);
    }
    if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
        for item in calls {
            let Some(obj) = item.as_object() else { continue };
            let idx = obj
                .get("index")
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .unwrap_or(state.tool_calls.len());
            let func = obj.get("function").and_then(Value::as_object);
            state.set_tool_meta(
                idx,
                obj.get("id").and_then(Value::as_str),
                func.and_then(|f| f.get("name")).and_then(Value::as_str),
            );
            if let Some(args) = func.and_then(|f| f.get("arguments")).and_then(Value::as_str) {
                state.append_tool_args(idx, args);
            }
        }
    }
}

fn register_responses_tool_item(state: &mut FoldState, item: &Value) -> usize {
    let item_key = item.get("id").and_then(Value::as_str).map(str::to_owned);
    let idx = item_key
        .as_ref()
        .and_then(|k| state.item_id_to_tool_idx.get(k).copied())
        .unwrap_or(state.tool_calls.len());
    if let Some(k) = item_key {
        state.item_id_to_tool_idx.insert(k, idx);
    }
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

fn upsert_responses_item(state: &mut FoldState, item: &Value, overwrite_args: bool) {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    if kind == "function_call" {
        let idx = register_responses_tool_item(state, item);
        if let Some(args) = item.get("arguments").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            let entry = state.ensure_tool(idx);
            let func_entry = entry
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(func_obj) = func_entry.as_object_mut() {
                let existing = func_obj.get("arguments").and_then(Value::as_str).unwrap_or("");
                if overwrite_args || existing.is_empty() {
                    func_obj.insert("arguments".to_owned(), json!(args));
                }
            }
        }
    } else if kind == "custom_tool_call" {
        let idx = register_responses_tool_item(state, item);
        if let Some(input) = item.get("input").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            state.set_custom_tool_input(idx, input, overwrite_args);
        }
    } else if overwrite_args && kind == "message" && state.content.is_empty() {
        if let Some(parts) = item.get("content").and_then(Value::as_array) {
            for p in parts {
                if let Some(t) = p.get("text").and_then(Value::as_str) {
                    state.content.push_str(t);
                }
            }
        }
    }
}

fn fold_responses_event(state: &mut FoldState, event_name: Option<&str>, chunk: &Value) {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    state.set_meta(chunk);
    if let Some(resp) = chunk.get("response") {
        state.set_meta(resp);
    }
    match ev {
        "response.output_text.delta" => {
            if let Some(delta) = chunk.get("delta").and_then(Value::as_str) {
                state.content.push_str(delta);
            }
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
            if let Some(delta) = chunk.get("delta").and_then(Value::as_str) {
                state.reasoning.push_str(delta);
            }
        }
        "response.refusal.delta" => {
            if let Some(delta) = chunk.get("delta").and_then(Value::as_str) {
                state.refusal.push_str(delta);
            }
        }
        "response.output_item.added" => {
            if let Some(item) = chunk.get("item") {
                upsert_responses_item(state, item, false);
            }
        }
        "response.output_item.done" => {
            if let Some(item) = chunk.get("item") {
                upsert_responses_item(state, item, true);
            }
        }
        "response.function_call_arguments.delta" => {
            let idx = resolve_responses_tool_idx(state, chunk);
            if let Some(delta) = chunk.get("delta").and_then(Value::as_str) {
                state.append_tool_args(idx, delta);
            }
        }
        "response.custom_tool_call_input.delta" => {
            let idx = resolve_responses_tool_idx(state, chunk);
            if let Some(delta) = chunk.get("delta").and_then(Value::as_str) {
                state.append_custom_tool_input(idx, delta);
            }
        }
        "response.custom_tool_call_input.done" => {
            let idx = resolve_responses_tool_idx(state, chunk);
            if let Some(input) = chunk.get("input").and_then(Value::as_str) {
                state.set_custom_tool_input(idx, input, true);
            }
        }
        "response.completed" | "response.incomplete" => {
            if let Some(output) = chunk
                .get("response")
                .and_then(|r| r.get("output"))
                .and_then(Value::as_array)
            {
                for item in output {
                    upsert_responses_item(state, item, true);
                }
            }
            if ev == "response.completed"
                && state.finish_reason.is_none()
                && !state.tool_calls.is_empty()
            {
                state.finish_reason = Some("tool_calls".to_owned());
            }
        }
        _ => {}
    }
}

fn map_anthropic_stop(raw: &str) -> &'static str {
    match raw {
        "tool_use" => "tool_calls",
        "max_tokens" => "length",
        "refusal" => "content_filter",
        _ => "stop",
    }
}

fn fold_anthropic_event(state: &mut FoldState, event_name: Option<&str>, chunk: &Value) {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    let block_idx = chunk.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    match ev {
        "message_start" => {
            if let Some(msg) = chunk.get("message") {
                state.set_meta(msg);
                if let Some(r) = msg.get("role").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    state.role = r.to_owned();
                }
            }
        }
        "content_block_start" => {
            if let Some(block) = chunk.get("content_block") {
                match block.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            state.content.push_str(t);
                        }
                    }
                    "thinking" => {
                        if let Some(t) = block.get("thinking").and_then(Value::as_str) {
                            state.reasoning.push_str(t);
                        }
                    }
                    "tool_use" => {
                        let tool_idx = state.tool_calls.len();
                        state.block_to_tool_idx.insert(block_idx, tool_idx);
                        state.set_tool_meta(
                            tool_idx,
                            block.get("id").and_then(Value::as_str),
                            block.get("name").and_then(Value::as_str),
                        );
                    }
                    _ => {}
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = chunk.get("delta") {
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str) {
                            state.content.push_str(t);
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str) {
                            state.reasoning.push_str(t);
                        }
                    }
                    "input_json_delta" => {
                        if let Some(p) = delta.get("partial_json").and_then(Value::as_str) {
                            let tool_idx = state
                                .block_to_tool_idx
                                .get(&block_idx)
                                .copied()
                                .unwrap_or(block_idx);
                            state.append_tool_args(tool_idx, p);
                        }
                    }
                    _ => {}
                }
            }
        }
        "message_delta" => {
            if let Some(u) = chunk.get("usage").filter(|v| !v.is_null()) {
                state.usage = Some(u.clone());
            }
            if let Some(stop) = chunk
                .get("delta")
                .and_then(|d| d.get("stop_reason"))
                .and_then(Value::as_str)
            {
                state.finish_reason = Some(map_anthropic_stop(stop).to_owned());
            }
        }
        _ => {}
    }
}

fn fold_gemini_chunk(state: &mut FoldState, chunk: &Value) {
    if state.model.is_none() {
        state.model = chunk
            .get("modelVersion")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }
    let Some(cand) = chunk
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        return;
    };
    if let Some(parts) = cand
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let is_thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);
            if let Some(t) = part.get("text").and_then(Value::as_str) {
                if is_thought {
                    state.reasoning.push_str(t);
                } else {
                    state.content.push_str(t);
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let idx = state.tool_calls.len();
                let name = fc.get("name").and_then(Value::as_str);
                let args = fc.get("args").cloned().unwrap_or_else(|| json!({})).to_string();
                let id = format!("call_gemini_{idx}");
                state.set_tool_meta(idx, Some(&id), name);
                state.append_tool_args(idx, &args);
            }
        }
    }
    if let Some(reason) = cand.get("finishReason").and_then(Value::as_str) {
        state.finish_reason = Some(
            match reason {
                "MAX_TOKENS" => "length",
                "SAFETY" | "RECITATION" => "content_filter",
                _ => "stop",
            }
            .to_owned(),
        );
    }
}

/// Fold buffered SSE frames from OpenAI Chat, OpenAI Responses, Anthropic Messages,
/// or Gemini into canonical OpenAI Chat completion JSON.
pub fn fold_sse_to_completion_json(raw_sse: &str) -> Result<Value, String> {
    fold_sse_events_to_completion_json(&parse_sse_events(raw_sse)?)
}

pub(crate) fn fold_sse_events_to_completion_json(events: &[(Option<String>, Value)]) -> Result<Value, String> {
    let mut state = FoldState::new();
    for (ev_name, chunk) in events {
        let ev_type = chunk
            .get("type")
            .and_then(Value::as_str)
            .or(ev_name.as_deref())
            .unwrap_or("");
        if ev_type.starts_with("response.") {
            fold_responses_event(&mut state, ev_name.as_deref(), chunk);
        } else if matches!(
            ev_type,
            "message_start"
                | "content_block_start"
                | "content_block_delta"
                | "content_block_stop"
                | "message_delta"
                | "message_stop"
        ) {
            fold_anthropic_event(&mut state, ev_name.as_deref(), chunk);
        } else if chunk.get("candidates").is_some() {
            fold_gemini_chunk(&mut state, chunk);
        } else {
            fold_chat_chunk(&mut state, chunk);
        }
    }
    Ok(state.into_completion("chatcmpl-v4-folded"))
}
