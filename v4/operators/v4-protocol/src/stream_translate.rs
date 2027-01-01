// @chip:circuit-pure
//! Table-driven incremental cross-protocol SSE translator across all 4 wire protocols.

use crate::chat_settle::{insert_if_present, is_non_empty_str, SseFrame};
use crate::client_project::{
    normalize_responses_usage, CHAT_TO_ANTHROPIC_STOP, CHAT_TO_GEMINI_FINISH,
};
use crate::proto_tables::{json_str_or_empty, WireProtocol};
use crate::resp_norm::{map_stop_reason, ANTHROPIC_STOP_MAP, GEMINI_FINISH_MAP};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Protocol-agnostic streaming delta emitted by upstream SSE decoders.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CanonicalDelta {
    pub id: Option<String>,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub text: Option<String>,
    pub refusal: Option<String>,
    pub tool_start: Option<(usize, String, String)>,
    pub tool_args: Option<(usize, String)>,
    pub usage: Option<Value>,
    pub finish: Option<String>,
}

type SseDecoderFn = fn(&mut DecodeState, Option<&str>, &Value) -> Vec<CanonicalDelta>;
type SseEncoderFn = fn(&mut EncodeState, CanonicalDelta) -> Vec<SseFrame>;
type SseFinishFn = fn(&mut EncodeState) -> Vec<SseFrame>;

const SSE_DECODERS: &[(WireProtocol, SseDecoderFn)] = &[
    (WireProtocol::OpenAiChat, decode_chat_chunk),
    (WireProtocol::OpenAiResponses, decode_responses_chunk),
    (WireProtocol::AnthropicMessages, decode_anthropic_chunk),
    (WireProtocol::GeminiChat, decode_gemini_chunk),
];

const SSE_ENCODERS: &[(WireProtocol, SseEncoderFn, SseFinishFn)] = &[
    (WireProtocol::OpenAiChat, encode_chat_delta, finish_chat),
    (
        WireProtocol::OpenAiResponses,
        encode_responses_delta,
        finish_responses,
    ),
    (
        WireProtocol::AnthropicMessages,
        encode_anthropic_delta,
        finish_anthropic,
    ),
    (WireProtocol::GeminiChat, encode_gemini_delta, finish_gemini),
];

#[derive(Debug, Default)]
struct DecodeState {
    item_to_tool_idx: BTreeMap<String, usize>,
    block_to_tool_idx: BTreeMap<usize, usize>,
    next_tool_idx: usize,
}

#[derive(Debug, Default)]
struct EncodeState {
    id: String,
    model: String,
    started: bool,
    finished: bool,
    next_idx: usize,
    saw_tool_calls: bool,
    sent_role: bool,
    open_reasoning: Option<(String, usize, String)>,
    open_message: Option<(String, usize, String, String)>,
    open_tool: Option<(usize, usize, String, String, String, String)>,
    open_ant_thinking: Option<usize>,
    open_ant_text: Option<usize>,
    open_ant_tool: Option<(usize, usize)>,
    completed_output: Vec<Value>,
    gemini_tools: Vec<(String, String)>,
    usage: Option<Value>,
    finish_reason: Option<String>,
}

impl EncodeState {
    fn new(default_id: String, default_model: String) -> Self {
        Self {
            id: default_id,
            model: default_model,
            ..Self::default()
        }
    }

    fn effective_finish(&self) -> &str {
        self.finish_reason
            .as_deref()
            .unwrap_or_else(|| mux::mux2(self.saw_tool_calls, "tool_calls", "stop"))
    }
}

/// Stateful incremental SSE translator converting one upstream protocol stream into another.
#[derive(Debug)]
pub struct StreamTranslator {
    upstream: WireProtocol,
    client: WireProtocol,
    current_event: Option<String>,
    decode: DecodeState,
    encode: EncodeState,
}

impl StreamTranslator {
    pub fn new(upstream: WireProtocol, client: WireProtocol, model: &str) -> Self {
        Self {
            upstream,
            client,
            current_event: None,
            decode: DecodeState::default(),
            encode: EncodeState::new("resp_v4_stream".to_owned(), model.to_owned()),
        }
    }

    /// Consume one upstream SSE line (with or without trailing newline) and return client frames.
    pub fn push_line(&mut self, line: &str) -> Vec<SseFrame> {
        let trimmed = line.trim();
        let _ = mux::gate_opt(trimmed.is_empty(), ()).map(|_| {
            self.current_event = None;
        });
        let _ = trimmed
            .strip_prefix("event:")
            .map(str::trim)
            .filter(|s| is_non_empty_str(s))
            .map(|name| {
                self.current_event = Some(name.to_owned());
            });
        trimmed
            .strip_prefix("data:")
            .map(str::trim)
            .filter(|s| logic::and(is_non_empty_str(s), cmp::ne(*s, "[DONE]")))
            .and_then(|payload| serde_json::from_str::<Value>(payload).ok())
            .map(|chunk| self.translate_chunk(&chunk))
            .unwrap_or_default()
    }

    /// Flush any open output blocks/items and emit terminal protocol frames idempotently.
    pub fn finish(&mut self) -> Vec<SseFrame> {
        let already = self.encode.finished;
        self.encode.finished = true;
        mux::gate_opt(logic::not(already), ())
            .and_then(|_| lut::lookup_unique(SSE_ENCODERS, |(p, _, _)| cmp::eq(*p, self.client)).ok())
            .map(|(_, _, finish_fn)| finish_fn(&mut self.encode))
            .unwrap_or_default()
    }

    fn translate_chunk(&mut self, chunk: &Value) -> Vec<SseFrame> {
        let deltas = lut::lookup_unique(SSE_DECODERS, |(p, _)| cmp::eq(*p, self.upstream))
            .map(|(_, dec)| dec(&mut self.decode, self.current_event.as_deref(), chunk))
            .unwrap_or_default();
        lut::lookup_unique(SSE_ENCODERS, |(p, _, _)| cmp::eq(*p, self.client))
            .map(|(_, enc, _)| {
                deltas
                    .into_iter()
                    .flat_map(|delta| enc(&mut self.encode, delta))
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn non_empty_owned(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .map(str::to_owned)
}

fn push_meta_delta(out: &mut Vec<CanonicalDelta>, obj: &Value) {
    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let model = obj
        .get("model")
        .or_else(|| obj.get("modelVersion"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(str::to_owned);
    let _ = mux::gate_opt(logic::or(cmp::is_some(&id), cmp::is_some(&model)), ()).map(|_| {
        out.push(CanonicalDelta {
            id,
            model,
            ..CanonicalDelta::default()
        });
    });
}

fn apply_common_meta(st: &mut EncodeState, d: &CanonicalDelta) {
    let _ = d.id.as_deref().map(|v| st.id = v.to_owned());
    let _ = d.model.as_deref().map(|v| st.model = v.to_owned());
    let _ = d.usage.as_ref().map(|u| st.usage = Some(u.clone()));
    let _ = d.finish.as_deref().map(|r| st.finish_reason = Some(r.to_owned()));
}

fn decode_chat_chunk(_st: &mut DecodeState, _ev: Option<&str>, chunk: &Value) -> Vec<CanonicalDelta> {
    let mut out = Vec::new();
    push_meta_delta(&mut out, chunk);
    let _ = chunk
        .get("usage")
        .filter(|v| v.is_object())
        .map(|u| out.push(CanonicalDelta { usage: Some(u.clone()), ..CanonicalDelta::default() }));
    let choice = chunk
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());
    let delta = choice.and_then(|c| c.get("delta"));
    let reasoning = delta.and_then(|d| non_empty_owned(d.get("reasoning_content").or_else(|| d.get("reasoning"))));
    let text = delta.and_then(|d| non_empty_owned(d.get("content")));
    let refusal = delta.and_then(|d| non_empty_owned(d.get("refusal")));
    let has_textish = logic::or(cmp::is_some(&reasoning), logic::or(cmp::is_some(&text), cmp::is_some(&refusal)));
    let _ = mux::gate_opt(has_textish, ()).map(|_| {
        out.push(CanonicalDelta { reasoning, text, refusal, ..CanonicalDelta::default() });
    });
    let _ = delta
        .and_then(|d| d.get("tool_calls"))
        .and_then(Value::as_array)
        .map(|calls| {
            calls.iter().for_each(|tc| {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let func = tc.get("function");
                let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
                let name = func.and_then(|f| f.get("name")).and_then(Value::as_str).unwrap_or("");
                let _ = mux::gate_opt(logic::or(is_non_empty_str(id), is_non_empty_str(name)), ()).map(|_| {
                    out.push(CanonicalDelta {
                        tool_start: Some((idx, id.to_owned(), name.to_owned())),
                        ..CanonicalDelta::default()
                    });
                });
                let _ = func.and_then(|f| non_empty_owned(f.get("arguments"))).map(|args| {
                    out.push(CanonicalDelta {
                        tool_args: Some((idx, args)),
                        ..CanonicalDelta::default()
                    });
                });
            });
        });
    let _ = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(|r| out.push(CanonicalDelta { finish: Some(r.to_owned()), ..CanonicalDelta::default() }));
    out
}

fn decode_responses_chunk(
    st: &mut DecodeState,
    ev_name: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let ev = chunk.get("type").and_then(Value::as_str).or(ev_name).unwrap_or("");
    let mut out = Vec::new();
    let _ = chunk.get("response").map(|resp| push_meta_delta(&mut out, resp));
    let _ = mux::gate_opt(
        logic::or(
            cmp::eq(ev, "response.reasoning_summary_text.delta"),
            cmp::eq(ev, "response.reasoning_text.delta"),
        ),
        (),
    )
    .and_then(|_| non_empty_owned(chunk.get("delta")))
    .map(|d| out.push(CanonicalDelta { reasoning: Some(d), ..CanonicalDelta::default() }));
    let _ = mux::gate_opt(cmp::eq(ev, "response.output_text.delta"), ())
        .and_then(|_| non_empty_owned(chunk.get("delta")))
        .map(|d| out.push(CanonicalDelta { text: Some(d), ..CanonicalDelta::default() }));
    let _ = mux::gate_opt(cmp::eq(ev, "response.refusal.delta"), ())
        .and_then(|_| non_empty_owned(chunk.get("delta")))
        .map(|d| out.push(CanonicalDelta { refusal: Some(d), ..CanonicalDelta::default() }));
    let _ = mux::gate_opt(cmp::eq(ev, "response.output_item.added"), ())
        .and_then(|_| chunk.get("item"))
        .filter(|it| {
            let kind = it.get("type").and_then(Value::as_str).unwrap_or("");
            logic::or(cmp::eq(kind, "function_call"), cmp::eq(kind, "custom_tool_call"))
        })
        .map(|it| {
            let idx = st.next_tool_idx;
            st.next_tool_idx += 1;
            let _ = it
                .get("id")
                .and_then(Value::as_str)
                .map(|item_id| st.item_to_tool_idx.insert(item_id.to_owned(), idx));
            let call_id = it
                .get("call_id")
                .or_else(|| it.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            out.push(CanonicalDelta {
                tool_start: Some((idx, call_id, json_str_or_empty(it, "name"))),
                ..CanonicalDelta::default()
            });
        });
    let _ = mux::gate_opt(
        logic::or(
            cmp::eq(ev, "response.function_call_arguments.delta"),
            cmp::eq(ev, "response.custom_tool_call_input.delta"),
        ),
        (),
    )
    .and_then(|_| non_empty_owned(chunk.get("delta")))
    .map(|d| {
        let idx = chunk
            .get("item_id")
            .and_then(Value::as_str)
            .and_then(|k| st.item_to_tool_idx.get(k).copied())
            .unwrap_or_else(|| st.next_tool_idx.saturating_sub(1));
        out.push(CanonicalDelta {
            tool_args: Some((idx, d)),
            ..CanonicalDelta::default()
        });
    });
    let _ = mux::gate_opt(
        logic::or(cmp::eq(ev, "response.completed"), cmp::eq(ev, "response.incomplete")),
        (),
    )
    .and_then(|_| chunk.get("response"))
    .map(|resp| {
        let reason = mux::mux2(
            cmp::eq(ev, "response.incomplete"),
            "content_filter",
            mux::mux2(cmp::gt(st.next_tool_idx, 0), "tool_calls", "stop"),
        );
        out.push(CanonicalDelta {
            usage: resp.get("usage").filter(|v| v.is_object()).cloned(),
            finish: Some(reason.to_owned()),
            ..CanonicalDelta::default()
        });
    });
    out
}

fn decode_anthropic_chunk(
    st: &mut DecodeState,
    ev_name: Option<&str>,
    chunk: &Value,
) -> Vec<CanonicalDelta> {
    let ev = chunk.get("type").and_then(Value::as_str).or(ev_name).unwrap_or("");
    let block_idx = chunk.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let mut out = Vec::new();
    let _ = mux::gate_opt(cmp::eq(ev, "message_start"), ())
        .and_then(|_| chunk.get("message"))
        .map(|m| push_meta_delta(&mut out, m));
    let _ = mux::gate_opt(cmp::eq(ev, "content_block_start"), ())
        .and_then(|_| chunk.get("content_block"))
        .map(|b| {
            let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
            let _ = mux::gate_opt(cmp::eq(kind, "text"), ())
                .and_then(|_| non_empty_owned(b.get("text")))
                .map(|t| out.push(CanonicalDelta { text: Some(t), ..CanonicalDelta::default() }));
            let _ = mux::gate_opt(cmp::eq(kind, "thinking"), ())
                .and_then(|_| non_empty_owned(b.get("thinking")))
                .map(|t| out.push(CanonicalDelta { reasoning: Some(t), ..CanonicalDelta::default() }));
            let _ = mux::gate_opt(cmp::eq(kind, "tool_use"), ()).map(|_| {
                let idx = st.next_tool_idx;
                st.next_tool_idx += 1;
                st.block_to_tool_idx.insert(block_idx, idx);
                out.push(CanonicalDelta {
                    tool_start: Some((idx, json_str_or_empty(b, "id"), json_str_or_empty(b, "name"))),
                    ..CanonicalDelta::default()
                });
            });
        });
    let _ = mux::gate_opt(cmp::eq(ev, "content_block_delta"), ())
        .and_then(|_| chunk.get("delta"))
        .map(|d| {
            let dtype = d.get("type").and_then(Value::as_str).unwrap_or("");
            let _ = mux::gate_opt(cmp::eq(dtype, "text_delta"), ())
                .and_then(|_| non_empty_owned(d.get("text")))
                .map(|t| out.push(CanonicalDelta { text: Some(t), ..CanonicalDelta::default() }));
            let _ = mux::gate_opt(cmp::eq(dtype, "thinking_delta"), ())
                .and_then(|_| non_empty_owned(d.get("thinking")))
                .map(|t| out.push(CanonicalDelta { reasoning: Some(t), ..CanonicalDelta::default() }));
            let _ = mux::gate_opt(cmp::eq(dtype, "input_json_delta"), ())
                .and_then(|_| non_empty_owned(d.get("partial_json")))
                .map(|p| {
                    let idx = st.block_to_tool_idx.get(&block_idx).copied().unwrap_or(block_idx);
                    out.push(CanonicalDelta {
                        tool_args: Some((idx, p)),
                        ..CanonicalDelta::default()
                    });
                });
        });
    let _ = mux::gate_opt(cmp::eq(ev, "message_delta"), ()).map(|_| {
        let usage = chunk.get("usage").filter(|v| v.is_object()).cloned();
        let finish = chunk
            .get("delta")
            .and_then(|d| d.get("stop_reason"))
            .and_then(Value::as_str)
            .filter(|s| is_non_empty_str(s))
            .map(|raw| map_stop_reason(ANTHROPIC_STOP_MAP, raw).to_owned());
        let _ = mux::gate_opt(logic::or(cmp::is_some(&usage), cmp::is_some(&finish)), ()).map(|_| {
            out.push(CanonicalDelta { usage, finish, ..CanonicalDelta::default() });
        });
    });
    out
}

fn decode_gemini_chunk(st: &mut DecodeState, _ev: Option<&str>, chunk: &Value) -> Vec<CanonicalDelta> {
    let mut out = Vec::new();
    push_meta_delta(&mut out, chunk);
    let _ = chunk
        .get("usageMetadata")
        .filter(|v| v.is_object())
        .map(|u| out.push(CanonicalDelta { usage: Some(u.clone()), ..CanonicalDelta::default() }));
    let cand = chunk.get("candidates").and_then(Value::as_array).and_then(|c| c.first());
    let _ = cand
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .map(|parts| {
            parts.iter().for_each(|p| {
                let is_thought = p.get("thought").and_then(Value::as_bool).unwrap_or(false);
                let _ = non_empty_owned(p.get("text")).map(|t| {
                    out.push(CanonicalDelta {
                        reasoning: mux::gate_opt(is_thought, t.clone()),
                        text: mux::gate_opt(logic::not(is_thought), t),
                        ..CanonicalDelta::default()
                    });
                });
                let _ = p.get("functionCall").map(|fc| {
                    let idx = st.next_tool_idx;
                    st.next_tool_idx += 1;
                    let args = fc.get("args").cloned().unwrap_or_else(|| json!({})).to_string();
                    out.push(CanonicalDelta {
                        tool_start: Some((idx, format!("call_gemini_{idx}"), json_str_or_empty(fc, "name"))),
                        tool_args: Some((idx, args)),
                        ..CanonicalDelta::default()
                    });
                });
            });
        });
    let _ = cand
        .and_then(|c| c.get("finishReason"))
        .and_then(Value::as_str)
        .filter(|s| is_non_empty_str(s))
        .map(|raw| {
            let mapped = map_stop_reason(GEMINI_FINISH_MAP, raw);
            let reason = mux::mux2(
                cmp::eq(mapped, "content_filter"),
                "content_filter",
                mux::mux2(cmp::gt(st.next_tool_idx, 0), "tool_calls", mapped),
            );
            out.push(CanonicalDelta { finish: Some(reason.to_owned()), ..CanonicalDelta::default() });
        });
    out
}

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

fn encode_chat_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    apply_common_meta(st, &d);
    let mut obj = Map::new();
    let _ = d.reasoning.map(|s| obj.insert("reasoning_content".to_owned(), json!(s)));
    let _ = d.text.map(|s| obj.insert("content".to_owned(), json!(s)));
    let _ = d.refusal.map(|s| obj.insert("refusal".to_owned(), json!(s)));
    let _ = d.tool_start.map(|(idx, id, name)| {
        st.saw_tool_calls = true;
        obj.insert(
            "tool_calls".to_owned(),
            json!([{ "index": idx, "id": id, "type": "function", "function": { "name": name, "arguments": "" } }]),
        );
    });
    let _ = d.tool_args.map(|(idx, args)| {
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

fn finish_chat(st: &mut EncodeState) -> Vec<SseFrame> {
    let mut frames = vec![chat_chunk_frame(st, json!({}), json!(st.effective_finish()))];
    let _ = st.usage.as_ref().map(|u| {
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
    frames.push(SseFrame { event: None, data: "[DONE]".to_owned() });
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

fn ensure_started(st: &mut EncodeState, out: &mut Vec<SseFrame>, emit: impl FnOnce(&EncodeState) -> Vec<SseFrame>) {
    let need = logic::not(st.started);
    st.started = true;
    let _ = mux::gate_opt(need, ()).map(|_| out.extend(emit(st)));
}

fn close_resp_reasoning(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    let _ = st.open_reasoning.take().map(|(rs_id, out_idx, buf)| {
        let part = json!({ "type": "summary_text", "text": buf });
        out.push(ev_frame("response.reasoning_summary_text.done", json!({ "type": "response.reasoning_summary_text.done", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "text": buf })));
        out.push(ev_frame("response.reasoning_summary_part.done", json!({ "type": "response.reasoning_summary_part.done", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "part": part })));
        let item = json!({ "id": rs_id, "type": "reasoning", "status": "completed", "summary": [part] });
        out.push(ev_frame("response.output_item.done", json!({ "type": "response.output_item.done", "output_index": out_idx, "item": item })));
        st.completed_output.push(item);
    });
}

fn close_resp_message(st: &mut EncodeState, out: &mut Vec<SseFrame>) {
    let _ = st.open_message.take().map(|(msg_id, out_idx, text_buf, ref_buf)| {
        let mut content = Vec::new();
        let _ = mux::gate_opt(logic::not(text_buf.is_empty()), ()).map(|_| {
            let part = json!({ "type": "output_text", "text": text_buf, "annotations": [] });
            out.push(ev_frame("response.output_text.done", json!({ "type": "response.output_text.done", "item_id": msg_id, "output_index": out_idx, "content_index": 0, "text": text_buf })));
            out.push(ev_frame("response.content_part.done", json!({ "type": "response.content_part.done", "item_id": msg_id, "output_index": out_idx, "content_index": 0, "part": part })));
            content.push(part);
        });
        let _ = mux::gate_opt(logic::not(ref_buf.is_empty()), ()).map(|_| {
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
    let _ = st.open_tool.take().map(|(_, out_idx, fc_id, call_id, name, args_buf)| {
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
    let _ = mux::gate_opt(need_open, ()).map(|_| {
        let out_idx = st.next_idx;
        st.next_idx += 1;
        let msg_id = format!("msg_{}_{out_idx}", st.id);
        out.push(ev_frame("response.output_item.added", json!({ "type": "response.output_item.added", "output_index": out_idx, "item": { "id": msg_id, "type": "message", "role": "assistant", "status": "in_progress", "content": [] } })));
        st.open_message = Some((msg_id, out_idx, String::new(), String::new()));
    });
}

fn encode_responses_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    let _ = d.reasoning.map(|piece| {
        start_responses(st, &mut out);
        close_resp_message(st, &mut out);
        close_resp_tool(st, &mut out);
        let need_open = logic::not(cmp::is_some(&st.open_reasoning));
        let _ = mux::gate_opt(need_open, ()).map(|_| {
            let out_idx = st.next_idx;
            st.next_idx += 1;
            let rs_id = format!("rs_{}_{out_idx}", st.id);
            out.push(ev_frame("response.output_item.added", json!({ "type": "response.output_item.added", "output_index": out_idx, "item": { "id": rs_id, "type": "reasoning", "status": "in_progress", "summary": [] } })));
            out.push(ev_frame("response.reasoning_summary_part.added", json!({ "type": "response.reasoning_summary_part.added", "item_id": rs_id, "output_index": out_idx, "summary_index": 0, "part": { "type": "summary_text", "text": "" } })));
            st.open_reasoning = Some((rs_id, out_idx, String::new()));
        });
        let _ = st.open_reasoning.as_mut().map(|(rs_id, out_idx, buf)| {
            buf.push_str(&piece);
            out.push(ev_frame("response.reasoning_summary_text.delta", json!({ "type": "response.reasoning_summary_text.delta", "item_id": rs_id, "output_index": *out_idx, "summary_index": 0, "delta": piece })));
        });
    });
    let _ = d.text.map(|piece| {
        start_responses(st, &mut out);
        close_resp_reasoning(st, &mut out);
        close_resp_tool(st, &mut out);
        ensure_resp_message(st, &mut out);
        let _ = st.open_message.as_mut().map(|(msg_id, out_idx, text_buf, _)| {
            let first_text = text_buf.is_empty();
            let _ = mux::gate_opt(first_text, ()).map(|_| {
                out.push(ev_frame("response.content_part.added", json!({ "type": "response.content_part.added", "item_id": msg_id, "output_index": *out_idx, "content_index": 0, "part": { "type": "output_text", "text": "", "annotations": [] } })));
            });
            text_buf.push_str(&piece);
            out.push(ev_frame("response.output_text.delta", json!({ "type": "response.output_text.delta", "item_id": msg_id, "output_index": *out_idx, "content_index": 0, "delta": piece })));
        });
    });
    let _ = d.refusal.map(|piece| {
        start_responses(st, &mut out);
        close_resp_reasoning(st, &mut out);
        close_resp_tool(st, &mut out);
        ensure_resp_message(st, &mut out);
        let _ = st.open_message.as_mut().map(|(msg_id, out_idx, text_buf, ref_buf)| {
            let ci = usize::from(logic::not(text_buf.is_empty()));
            ref_buf.push_str(&piece);
            out.push(ev_frame("response.refusal.delta", json!({ "type": "response.refusal.delta", "item_id": msg_id, "output_index": *out_idx, "content_index": ci, "delta": piece })));
        });
    });
    let _ = d.tool_start.map(|(src_idx, call_id, name)| {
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
    let _ = d.tool_args.map(|(src_idx, piece)| {
        st.saw_tool_calls = true;
        start_responses(st, &mut out);
        let _ = st
            .open_tool
            .as_mut()
            .filter(|(open_src, _, _, _, _, _)| cmp::eq(*open_src, src_idx))
            .map(|(_, out_idx, fc_id, _, _, args_buf)| {
                args_buf.push_str(&piece);
                out.push(ev_frame("response.function_call_arguments.delta", json!({ "type": "response.function_call_arguments.delta", "item_id": fc_id, "output_index": *out_idx, "delta": piece })));
            });
    });
    out
}

fn finish_responses(st: &mut EncodeState) -> Vec<SseFrame> {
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

fn close_ant_slot<T>(slot: &mut Option<T>, out: &mut Vec<SseFrame>, idx_of: impl FnOnce(T) -> usize) {
    let _ = slot.take().map(|val| {
        out.push(ev_frame("content_block_stop", json!({ "type": "content_block_stop", "index": idx_of(val) })));
    });
}

fn encode_anthropic_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    let _ = d.reasoning.map(|piece| {
        start_anthropic(st, &mut out);
        close_ant_slot(&mut st.open_ant_text, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
        let need = logic::not(cmp::is_some(&st.open_ant_thinking));
        let _ = mux::gate_opt(need, ()).map(|_| {
            let idx = st.next_idx;
            st.next_idx += 1;
            out.push(ev_frame("content_block_start", json!({ "type": "content_block_start", "index": idx, "content_block": { "type": "thinking", "thinking": "" } })));
            st.open_ant_thinking = Some(idx);
        });
        let _ = st.open_ant_thinking.map(|idx| {
            out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "thinking_delta", "thinking": piece } })));
        });
    });
    let _ = d.text.or(d.refusal).map(|piece| {
        start_anthropic(st, &mut out);
        close_ant_slot(&mut st.open_ant_thinking, &mut out, |i| i);
        close_ant_slot(&mut st.open_ant_tool, &mut out, |(_, i)| i);
        let need = logic::not(cmp::is_some(&st.open_ant_text));
        let _ = mux::gate_opt(need, ()).map(|_| {
            let idx = st.next_idx;
            st.next_idx += 1;
            out.push(ev_frame("content_block_start", json!({ "type": "content_block_start", "index": idx, "content_block": { "type": "text", "text": "" } })));
            st.open_ant_text = Some(idx);
        });
        let _ = st.open_ant_text.map(|idx| {
            out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "text_delta", "text": piece } })));
        });
    });
    let _ = d.tool_start.map(|(src_idx, id, name)| {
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
    let _ = d.tool_args.map(|(src_idx, piece)| {
        st.saw_tool_calls = true;
        start_anthropic(st, &mut out);
        let _ = st
            .open_ant_tool
            .filter(|(open_src, _)| cmp::eq(*open_src, src_idx))
            .map(|(_, idx)| {
                out.push(ev_frame("content_block_delta", json!({ "type": "content_block_delta", "index": idx, "delta": { "type": "input_json_delta", "partial_json": piece } })));
            });
    });
    out
}

fn finish_anthropic(st: &mut EncodeState) -> Vec<SseFrame> {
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

fn encode_gemini_delta(st: &mut EncodeState, d: CanonicalDelta) -> Vec<SseFrame> {
    let mut out = Vec::new();
    apply_common_meta(st, &d);
    let _ = d.reasoning.map(|t| {
        out.push(plain_frame(json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "thought": true, "text": t }] } }], "modelVersion": st.model })));
    });
    let _ = d.text.or(d.refusal).map(|t| {
        out.push(plain_frame(json!({ "candidates": [{ "content": { "role": "model", "parts": [{ "text": t }] } }], "modelVersion": st.model })));
    });
    let _ = d.tool_start.map(|(_, _, name)| {
        st.saw_tool_calls = true;
        st.gemini_tools.push((name, String::new()));
    });
    let _ = d.tool_args.map(|(_, piece)| {
        st.saw_tool_calls = true;
        let _ = st.gemini_tools.last_mut().map(|(_, buf)| buf.push_str(&piece));
    });
    out
}

fn finish_gemini(st: &mut EncodeState) -> Vec<SseFrame> {
    let parts: Vec<Value> = st
        .gemini_tools
        .drain(..)
        .map(|(name, args_raw)| {
            let args: Value = serde_json::from_str(&args_raw).unwrap_or_else(|_| json!({}));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_to_responses_streams_reasoning_text_and_tool_calls_incrementally() {
        let mut tr = StreamTranslator::new(
            WireProtocol::OpenAiChat,
            WireProtocol::OpenAiResponses,
            "m-test",
        );
        let f1 = tr.push_line(
            r#"data: {"id":"c1","model":"m-real","choices":[{"delta":{"reasoning_content":"Think"}}]}"#,
        );
        assert!(f1.iter().any(|f| f.event.as_deref() == Some("response.created")));
        assert!(f1.iter().any(|f| f.event.as_deref() == Some("response.reasoning_summary_text.delta")));

        let f2 = tr.push_line(r#"data: {"choices":[{"delta":{"content":"Hel"}}]}"#);
        assert!(f2.iter().any(|f| f.event.as_deref() == Some("response.output_text.delta")));
        let f3 = tr.push_line(r#"data: {"choices":[{"delta":{"content":"lo"}}]}"#);
        assert!(f3.iter().any(|f| f.event.as_deref() == Some("response.output_text.delta")));

        let f4 = tr.push_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"ping","arguments":"{\"a\":"}}]}}]}"#,
        );
        assert!(f4.iter().any(|f| f.event.as_deref() == Some("response.output_item.added")));
        assert!(f4.iter().any(|f| f.event.as_deref() == Some("response.function_call_arguments.delta")));

        let f5 = tr.push_line(
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
        );
        assert!(f5.iter().any(|f| f.event.as_deref() == Some("response.function_call_arguments.delta")));

        let done = tr.finish();
        let completed = done
            .iter()
            .find(|f| f.event.as_deref() == Some("response.completed"))
            .expect("completed event emitted");
        let parsed: Value = serde_json::from_str(&completed.data).unwrap();
        assert_eq!(parsed["response"]["model"], "m-real");
        assert_eq!(parsed["response"]["usage"]["input_tokens"], 10);
        assert_eq!(parsed["response"]["output"].as_array().unwrap().len(), 3);
        assert!(tr.finish().is_empty(), "finish is idempotent");
    }

    #[test]
    fn responses_to_chat_and_chat_to_anthropic_translate_cleanly() {
        let mut r2c = StreamTranslator::new(
            WireProtocol::OpenAiResponses,
            WireProtocol::OpenAiChat,
            "m-r",
        );
        let c1 = r2c.push_line(
            r#"data: {"type":"response.output_text.delta","delta":"world"}"#,
        );
        assert_eq!(c1.len(), 1);
        let v1: Value = serde_json::from_str(&c1[0].data).unwrap();
        assert_eq!(v1["choices"][0]["delta"]["content"], "world");
        let c_done = r2c.finish();
        assert_eq!(c_done.last().unwrap().data, "[DONE]");

        let mut c2a = StreamTranslator::new(
            WireProtocol::OpenAiChat,
            WireProtocol::AnthropicMessages,
            "m-a",
        );
        let a1 = c2a.push_line(r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#);
        assert!(a1.iter().any(|f| f.event.as_deref() == Some("message_start")));
        assert!(a1.iter().any(|f| f.event.as_deref() == Some("content_block_delta")));
        let a_done = c2a.finish();
        assert!(a_done.iter().any(|f| f.event.as_deref() == Some("content_block_stop")));
        assert!(a_done.iter().any(|f| f.event.as_deref() == Some("message_stop")));
    }

    #[test]
    fn anthropic_to_gemini_streams_text_and_finish() {
        let mut a2g = StreamTranslator::new(
            WireProtocol::AnthropicMessages,
            WireProtocol::GeminiChat,
            "gem-1",
        );
        let g1 = a2g.push_line(
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
        );
        assert_eq!(g1.len(), 1);
        let parsed: Value = serde_json::from_str(&g1[0].data).unwrap();
        assert_eq!(parsed["candidates"][0]["content"]["parts"][0]["text"], "ok");
        let _ = a2g.push_line(
            r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
        );
        let g_done = a2g.finish();
        let fin: Value = serde_json::from_str(&g_done[0].data).unwrap();
        assert_eq!(fin["candidates"][0]["finishReason"], "STOP");
    }
}
