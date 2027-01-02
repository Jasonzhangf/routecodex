// @chip:circuit-pure
//! Upstream SSE frame parser, protocol dispatcher, and Chat chunk folder
//! into canonical OpenAI Chat completion JSON.

use crate::sse_fold_events::{fold_anthropic_event, fold_gemini_chunk, fold_responses_event};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub(crate) const ANTHROPIC_EVENTS: &[&str] = &[
    "message_start",
    "content_block_start",
    "content_block_delta",
    "content_block_stop",
    "message_delta",
    "message_stop",
];

type EventFolder = fn(&mut FoldState, Option<&str>, &Value);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FoldProtocol {
    Responses,
    Anthropic,
    Gemini,
    Chat,
}

const PROTOCOL_FOLDERS: &[(FoldProtocol, EventFolder)] = &[
    (FoldProtocol::Responses, fold_responses_event),
    (FoldProtocol::Anthropic, fold_anthropic_event),
    (FoldProtocol::Gemini, fold_gemini_chunk),
    (FoldProtocol::Chat, fold_chat_chunk),
];

#[derive(Debug, Default)]
pub(crate) struct FoldState {
    pub(crate) id: Option<String>,
    pub(crate) created: Option<Value>,
    pub(crate) model: Option<String>,
    pub(crate) role: String,
    pub(crate) content: String,
    pub(crate) reasoning: String,
    pub(crate) refusal: String,
    pub(crate) finish_reason: Option<String>,
    pub(crate) usage: Option<Value>,
    pub(crate) tool_calls: BTreeMap<usize, Map<String, Value>>,
    pub(crate) custom_tool_inputs: BTreeMap<usize, String>,
    pub(crate) block_to_tool_idx: BTreeMap<usize, usize>,
    pub(crate) item_id_to_tool_idx: BTreeMap<String, usize>,
}

impl FoldState {
    pub(crate) fn new() -> Self {
        Self {
            role: "assistant".to_owned(),
            ..Self::default()
        }
    }

    pub(crate) fn set_meta(&mut self, chunk: &Value) {
        self.id = self
            .id
            .take()
            .or_else(|| chunk.get("id").and_then(Value::as_str).map(str::to_owned));
        self.created = self.created.take().or_else(|| chunk.get("created").cloned());
        self.model = self
            .model
            .take()
            .or_else(|| chunk.get("model").and_then(Value::as_str).map(str::to_owned));
        chunk
            .get("usage")
            .filter(|v| logic::not(v.is_null()))
            .into_iter()
            .for_each(|u| {
                self.usage = Some(u.clone());
            });
    }

    pub(crate) fn ensure_tool(&mut self, idx: usize) -> &mut Map<String, Value> {
        self.tool_calls.entry(idx).or_insert_with(Map::new)
    }

    pub(crate) fn append_tool_args(&mut self, idx: usize, piece: &str) {
        let func_entry = self
            .ensure_tool(idx)
            .entry("function".to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        func_entry.as_object_mut().into_iter().for_each(|func_obj| {
            let prev = func_obj
                .get("arguments")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let _prev = func_obj.insert("arguments".to_owned(), json!(format!("{prev}{piece}")));
            drop(_prev);
        });
    }

    pub(crate) fn set_tool_meta(&mut self, idx: usize, id: Option<&str>, name: Option<&str>) {
        let entry = self.ensure_tool(idx);
        id.filter(|s| logic::not(s.is_empty()))
            .into_iter()
            .for_each(|id_str| {
                let prev = entry.insert("id".to_owned(), json!(id_str));
                drop(prev);
            });
        entry
            .entry("type".to_owned())
            .or_insert_with(|| json!("function"));
        name.filter(|s| logic::not(s.is_empty()))
            .into_iter()
            .for_each(|name_str| {
                let func_entry = entry
                    .entry("function".to_owned())
                    .or_insert_with(|| Value::Object(Map::new()));
                func_entry.as_object_mut().into_iter().for_each(|func_obj| {
                    let prev = func_obj.insert("name".to_owned(), json!(name_str));
                    drop(prev);
                });
            });
    }

    pub(crate) fn append_custom_tool_input(&mut self, idx: usize, piece: &str) {
        self.ensure_tool(idx);
        self.custom_tool_inputs
            .entry(idx)
            .or_default()
            .push_str(piece);
    }

    pub(crate) fn set_custom_tool_input(&mut self, idx: usize, input: &str, overwrite: bool) {
        self.ensure_tool(idx);
        let slot = self.custom_tool_inputs.entry(idx).or_default();
        let should_write = logic::or(overwrite, slot.is_empty());
        mux::gate_opt(should_write, ()).into_iter().for_each(|()| {
            slot.clear();
            slot.push_str(input);
        });
    }

    fn apply_custom_tool_inputs(&mut self) {
        let inputs = std::mem::take(&mut self.custom_tool_inputs);
        inputs.into_iter().for_each(|(idx, input)| {
            let entry = self.tool_calls.entry(idx).or_insert_with(Map::new);
            entry
                .entry("type".to_owned())
                .or_insert_with(|| json!("function"));
            let func_entry = entry
                .entry("function".to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            func_entry.as_object_mut().into_iter().for_each(|func_obj| {
                let args = json!(json!({ "input": input }).to_string());
                let prev = func_obj.insert("arguments".to_owned(), args);
                drop(prev);
            });
        });
    }

    fn build_message_map(&mut self) -> (Map<String, Value>, bool) {
        self.apply_custom_tool_inputs();
        let mut message = Map::new();
        drop(message.insert("role".to_owned(), json!(std::mem::take(&mut self.role))));
        let content = std::mem::take(&mut self.content);
        let content_val = mux::mux2_owned(logic::not(content.is_empty()), json!(content), Value::Null);
        drop(message.insert("content".to_owned(), content_val));
        let reasoning = std::mem::take(&mut self.reasoning);
        mux::gate_opt(logic::not(reasoning.is_empty()), reasoning)
            .into_iter()
            .for_each(|r| drop(message.insert("reasoning_content".to_owned(), json!(r))));
        let refusal = std::mem::take(&mut self.refusal);
        mux::gate_opt(logic::not(refusal.is_empty()), refusal)
            .into_iter()
            .for_each(|r| drop(message.insert("refusal".to_owned(), json!(r))));
        let tool_calls = std::mem::take(&mut self.tool_calls);
        let has_tools = logic::not(tool_calls.is_empty());
        mux::gate_opt(has_tools, tool_calls)
            .into_iter()
            .for_each(|calls_map| {
                let calls: Vec<Value> = calls_map.into_values().map(Value::Object).collect();
                drop(message.insert("tool_calls".to_owned(), Value::Array(calls)));
            });
        (message, has_tools)
    }

    pub(crate) fn into_completion(mut self, default_id: &str) -> Value {
        let (message, has_tools) = self.build_message_map();
        let default_finish = mux::mux2(has_tools, "tool_calls", "stop");
        let finish = self.finish_reason.unwrap_or_else(|| default_finish.to_owned());
        let mut root = json!({
            "id": self.id.unwrap_or_else(|| default_id.to_owned()),
            "object": "chat.completion",
            "created": self.created.unwrap_or_else(|| json!(0)),
            "model": self.model.unwrap_or_default(),
            "choices": [{ "index": 0, "message": Value::Object(message), "finish_reason": finish }]
        });
        self.usage
            .zip(root.as_object_mut())
            .into_iter()
            .for_each(|(u, obj)| drop(obj.insert("usage".to_owned(), u)));
        root
    }
}

fn fold_chat_chunk(state: &mut FoldState, _event_name: Option<&str>, chunk: &Value) {
    state.set_meta(chunk);
    chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .into_iter()
        .for_each(|choice| {
            choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .into_iter()
                .for_each(|reason| state.finish_reason = Some(reason.to_owned()));
            choice
                .get("delta")
                .and_then(Value::as_object)
                .into_iter()
                .for_each(|delta| fold_chat_delta(state, delta));
        });
}

fn fold_chat_delta(state: &mut FoldState, delta: &Map<String, Value>) {
    delta
        .get("role")
        .and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .into_iter()
        .for_each(|r| state.role = r.to_owned());
    delta
        .get("content")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|piece| state.content.push_str(piece));
    delta
        .get("reasoning_content")
        .or_else(|| delta.get("reasoning"))
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|rc| state.reasoning.push_str(rc));
    delta
        .get("refusal")
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|refusal| state.refusal.push_str(refusal));
    delta
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .for_each(|calls| {
            calls
                .iter()
                .filter_map(Value::as_object)
                .for_each(|obj| fold_chat_tool_call(state, obj));
        });
}

fn fold_chat_tool_call(state: &mut FoldState, obj: &Map<String, Value>) {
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
    func.and_then(|f| f.get("arguments"))
        .and_then(Value::as_str)
        .into_iter()
        .for_each(|args| state.append_tool_args(idx, args));
}

struct ParseAcc {
    events: Vec<(Option<String>, Value)>,
    current_event: Option<String>,
    done: bool,
}

fn parse_sse_line(mut acc: ParseAcc, line: &str) -> Result<ParseAcc, String> {
    let trimmed = line.trim();
    let is_empty = trimmed.is_empty();
    let ev_prefix = trimmed.strip_prefix("event:");
    let data_prefix = trimmed.strip_prefix("data:");
    let skip_all = logic::or(acc.done, is_empty);
    acc.current_event = mux::mux2_lazy(
        is_empty,
        acc.current_event,
        |_| None,
        |curr| {
            ev_prefix
                .map(str::trim)
                .filter(|n| logic::not(n.is_empty()))
                .map(str::to_owned)
                .or(curr)
        },
    );
    mux::mux2_lazy(
        logic::or(skip_all, cmp::is_some(&ev_prefix)),
        Ok(acc),
        |res| res,
        |res| parse_sse_data_field(res?, data_prefix),
    )
}

fn parse_sse_data_field(mut acc: ParseAcc, data_prefix: Option<&str>) -> Result<ParseAcc, String> {
    let payload = data_prefix.map(str::trim).unwrap_or("");
    let is_done = cmp::eq(payload, "[DONE]");
    let is_skip = logic::or(payload.is_empty(), is_done);
    acc.done = logic::or(acc.done, is_done);
    mux::mux2_lazy(is_skip, acc, Ok, |mut state| {
        let chunk: Value = serde_json::from_str(payload)
            .map_err(|err| format!("SSE_CHUNK_JSON_INVALID: {err}"))?;
        state.events.push((state.current_event.clone(), chunk));
        Ok(state)
    })
}

pub(crate) fn parse_sse_events(raw_sse: &str) -> Result<Vec<(Option<String>, Value)>, String> {
    let init = ParseAcc {
        events: Vec::new(),
        current_event: None,
        done: false,
    };
    raw_sse
        .lines()
        .try_fold(init, parse_sse_line)
        .map(|acc| acc.events)
}

fn classify_fold_protocol(ev_type: &str, chunk: &Value) -> FoldProtocol {
    let is_responses = ev_type.starts_with("response.");
    let is_anthropic =
        lut::lookup_unique(ANTHROPIC_EVENTS, |candidate| cmp::eq(*candidate, ev_type)).is_ok();
    let is_gemini = cmp::is_some(&chunk.get("candidates"));
    mux::mux2(
        is_responses,
        FoldProtocol::Responses,
        mux::mux2(
            is_anthropic,
            FoldProtocol::Anthropic,
            mux::mux2(is_gemini, FoldProtocol::Gemini, FoldProtocol::Chat),
        ),
    )
}

/// Fold buffered SSE frames from OpenAI Chat, OpenAI Responses, Anthropic Messages,
/// or Gemini into canonical OpenAI Chat completion JSON.
pub fn fold_sse_to_completion_json(raw_sse: &str) -> Result<Value, String> {
    fold_sse_events_to_completion_json(&parse_sse_events(raw_sse)?)
}

pub(crate) fn fold_sse_events_to_completion_json(
    events: &[(Option<String>, Value)],
) -> Result<Value, String> {
    let state = events
        .iter()
        .try_fold(FoldState::new(), |mut acc, (ev_name, chunk)| {
            let ev_type = chunk
                .get("type")
                .and_then(Value::as_str)
                .or(ev_name.as_deref())
                .unwrap_or("");
            let proto = classify_fold_protocol(ev_type, chunk);
            let (_, handler) = lut::lookup_unique(PROTOCOL_FOLDERS, |(p, _)| cmp::eq(*p, proto))
                .map_err(str::to_owned)?;
            handler(&mut acc, ev_name.as_deref(), chunk);
            Ok::<FoldState, String>(acc)
        })?;
    Ok(state.into_completion("chatcmpl-v4-folded"))
}
