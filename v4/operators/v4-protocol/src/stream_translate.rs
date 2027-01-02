// @chip:circuit-pure
//! Table-driven incremental cross-protocol SSE translator across all 4 wire protocols.

use crate::chat_settle::{is_non_empty_str, SseFrame};
use crate::proto_tables::WireProtocol;
use crate::stream_decode::{
    decode_anthropic_chunk, decode_chat_chunk, decode_gemini_chunk, decode_responses_chunk,
};
use crate::stream_encode::{
    encode_anthropic_delta, encode_chat_delta, encode_gemini_delta, encode_responses_delta,
    finish_anthropic, finish_chat, finish_gemini, finish_responses,
};
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::Value;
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
pub(crate) struct DecodeState {
    pub(crate) item_to_tool_idx: BTreeMap<String, usize>,
    pub(crate) block_to_tool_idx: BTreeMap<usize, usize>,
    pub(crate) next_tool_idx: usize,
}

#[derive(Debug, Default)]
pub(crate) struct EncodeState {
    pub(crate) id: String,
    pub(crate) model: String,
    pub(crate) started: bool,
    pub(crate) finished: bool,
    pub(crate) next_idx: usize,
    pub(crate) saw_tool_calls: bool,
    pub(crate) sent_role: bool,
    pub(crate) open_reasoning: Option<(String, usize, String)>,
    pub(crate) open_message: Option<(String, usize, String, String)>,
    pub(crate) open_tool: Option<(usize, usize, String, String, String, String)>,
    pub(crate) open_ant_thinking: Option<usize>,
    pub(crate) open_ant_text: Option<usize>,
    pub(crate) open_ant_tool: Option<(usize, usize)>,
    pub(crate) completed_output: Vec<Value>,
    pub(crate) gemini_tools: Vec<(String, String)>,
    pub(crate) usage: Option<Value>,
    pub(crate) finish_reason: Option<String>,
}

impl EncodeState {
    fn new(default_id: String, default_model: String) -> Self {
        Self {
            id: default_id,
            model: default_model,
            ..Self::default()
        }
    }

    pub(crate) fn effective_finish(&self) -> &str {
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

    /// Return the target client wire protocol emitted by this translator.
    pub fn client_protocol(&self) -> WireProtocol {
        self.client
    }

    /// Consume one upstream SSE line (with or without trailing newline) and return client frames.
    pub fn push_line(&mut self, line: &str) -> Vec<SseFrame> {
        let trimmed = line.trim();
        mux::gate_opt(trimmed.is_empty(), ()).into_iter().for_each(|()| {
            self.current_event = None;
        });
        trimmed
            .strip_prefix("event:")
            .map(str::trim)
            .filter(|s| is_non_empty_str(s))
            .into_iter()
            .for_each(|name| {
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
            .and_then(|()| {
                lut::lookup_unique(SSE_ENCODERS, |(p, _, _)| cmp::eq(*p, self.client)).ok()
            })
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

pub(crate) fn non_empty_owned(val: Option<&Value>) -> Option<String> {
    val.and_then(Value::as_str)
        .filter(|s| logic::not(s.is_empty()))
        .map(str::to_owned)
}

pub(crate) fn push_meta_delta(out: &mut Vec<CanonicalDelta>, obj: &Value) {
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
    let () = mux::gate_opt(logic::or(cmp::is_some(&id), cmp::is_some(&model)), ()).map_or(
        (),
        |()| {
            out.push(CanonicalDelta {
                id,
                model,
                ..CanonicalDelta::default()
            });
        },
    );
}

pub(crate) fn apply_common_meta(st: &mut EncodeState, d: &CanonicalDelta) {
    d.id.as_deref().into_iter().for_each(|v| st.id = v.to_owned());
    d.model
        .as_deref()
        .into_iter()
        .for_each(|v| st.model = v.to_owned());
    d.usage
        .as_ref()
        .into_iter()
        .for_each(|u| st.usage = Some(u.clone()));
    d.finish
        .as_deref()
        .into_iter()
        .for_each(|r| st.finish_reason = Some(r.to_owned()));
}

#[cfg(test)]
#[path = "stream_translate_tests.rs"]
mod stream_translate_tests;
