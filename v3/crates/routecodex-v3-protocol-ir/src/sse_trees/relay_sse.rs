//! Relay SSE mainchain backed by `ProtocolIrEngine` stream adapters and
//! `StreamAccumulator`.
//!
//! Every provider SSE event is decoded through
//! `ProtocolIrEngine::decode_stream_event`, folded through `StreamAccumulator`,
//! and re-encoded through `ProtocolIrEngine::encode_stream_event`. This module
//! owns the protocol-neutral mainchain and the client wire envelope completion
//! for cross-protocol streaming projection; runtime relay code keeps only SSE
//! framing, governance and observation as thin dispatch.

use crate::engine::ProtocolIrEngine;
use crate::model::{
    CanonicalResponse, CanonicalStreamEvent, FinishReason, Item, StreamEvent, Usage,
};
use crate::openai_chat_response_outbound::responses_as_chat_finish_reason;
use crate::registry::embedded_protocol_ir;
use crate::stream_accumulator::StreamAccumulator;
use crate::types::ProtocolId;
use crate::usage_normalization::project_v3_chat_usage_from_canonical;
use crate::wire::Extensions;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn engine() -> Result<ProtocolIrEngine<'static>, String> {
    embedded_protocol_ir()
        .map(|state| state.engine())
        .ok_or_else(|| "embedded protocol IR tables failed to load".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientPhase {
    AwaitingStart,
    Streaming,
    Completed,
}

#[derive(Debug, Default)]
struct ClientItemState {
    emitted_content: String,
    emitted_refusal: String,
    emitted_reasoning: String,
    tool_calls_emitted: bool,
    tool_meta_emitted: bool,
}

/// Protocol-neutral Relay SSE mainchain.
///
/// Feed provider SSE event JSON values in order through
/// [`RelaySseMainchain::push_provider_event`], then call
/// [`RelaySseMainchain::finish`] at provider EOF to validate the terminal
/// contract and finalize the accumulator.
pub struct RelaySseMainchain {
    provider_protocol: ProtocolId,
    client_protocol: ProtocolId,
    accumulator: StreamAccumulator,
    client_include_usage: bool,
    phase: ClientPhase,
    role_emitted: bool,
    message_id: Option<String>,
    model: Option<String>,
    terminal_finish_reason: Option<String>,
    items_state: BTreeMap<usize, ClientItemState>,
    tool_indices: BTreeMap<usize, usize>,
    next_tool_index: usize,
    active_blocks: BTreeMap<usize, String>,
    anthropic_usage: Option<Map<String, Value>>,
    usage_state: Option<Usage>,
    usage_emitted: bool,
    summary_part_indices: BTreeMap<usize, u64>,
    emitted_tool_call: bool,
    gemini_message_index: Option<usize>,
    gemini_reasoning_index: Option<usize>,
    gemini_next_index: usize,
}

impl RelaySseMainchain {
    pub fn new(provider_protocol: ProtocolId, client_protocol: ProtocolId) -> Self {
        Self {
            provider_protocol,
            client_protocol,
            accumulator: StreamAccumulator::new(),
            client_include_usage: true,
            phase: ClientPhase::AwaitingStart,
            role_emitted: false,
            message_id: None,
            model: None,
            terminal_finish_reason: None,
            items_state: BTreeMap::new(),
            tool_indices: BTreeMap::new(),
            next_tool_index: 0,
            active_blocks: BTreeMap::new(),
            anthropic_usage: None,
            usage_state: None,
            usage_emitted: false,
            summary_part_indices: BTreeMap::new(),
            emitted_tool_call: false,
            gemini_message_index: None,
            gemini_reasoning_index: None,
            gemini_next_index: 0,
        }
    }

    pub fn with_client_include_usage(mut self, client_include_usage: bool) -> Self {
        self.client_include_usage = client_include_usage;
        self
    }

    pub fn provider_protocol(&self) -> ProtocolId {
        self.provider_protocol
    }

    pub fn client_protocol(&self) -> ProtocolId {
        self.client_protocol
    }

    /// Decodes one provider SSE event through the unified engine.
    pub fn decode_provider_event(
        &self,
        event_bytes: &[u8],
    ) -> Result<CanonicalStreamEvent, String> {
        let engine = engine()?;
        engine
            .decode_stream_event(self.provider_protocol, event_bytes)
            .map(|outcome| outcome.value)
            .map_err(|error| error.to_string())
    }

    /// Pushes one provider SSE event (already parsed JSON) through the
    /// mainchain and returns zero or more client-protocol wire event values.
    pub fn push_provider_event(&mut self, event: &Value) -> Result<Vec<Value>, String> {
        let fragments = self.expand_provider_event(event)?;
        let mut output = Vec::new();
        for fragment in fragments {
            let bytes = serde_json::to_vec(&fragment).map_err(|error| error.to_string())?;
            let decoded = self.decode_provider_event(&bytes)?;
            let mut projected = self.consume_decoded(&fragment, decoded)?;
            output.append(&mut projected);
        }
        Ok(output)
    }

    /// Validates the terminal contract and finalizes the accumulator.
    pub fn finish(&mut self) -> Result<Vec<Value>, String> {
        if self.provider_protocol == self.client_protocol {
            let accumulator = std::mem::take(&mut self.accumulator);
            accumulator.finish().map_err(|error| error.to_string())?;
            return Ok(Vec::new());
        }
        let missing_terminal = match self.provider_protocol {
            ProtocolId::Responses => "Responses SSE ended without response.completed",
            ProtocolId::Anthropic => "Anthropic SSE ended without message_stop",
            ProtocolId::Gemini => "Gemini SSE ended without terminal finishReason",
            ProtocolId::OpenaiChat => "OpenAI Chat SSE ended without terminal finish_reason",
        };
        if self.phase != ClientPhase::Completed {
            return Err(missing_terminal.to_string());
        }
        let mut deferred = Vec::new();
        if !self.usage_emitted {
            let usage_json = if self.provider_protocol == ProtocolId::Anthropic {
                self.anthropic_usage
                    .as_ref()
                    .map(|usage| Value::Object(usage.clone()))
            } else {
                self.usage_state
                    .as_ref()
                    .and_then(|usage| self.usage_canonical_json(usage))
            };
            if let Some(usage_json) = usage_json {
                if let Some(chunk) = self.chat_usage_chunk(&usage_json) {
                    self.usage_emitted = true;
                    deferred.push(chunk);
                }
            }
        }
        let accumulator = std::mem::take(&mut self.accumulator);
        accumulator.finish().map_err(|error| error.to_string())?;
        Ok(deferred)
    }

    /// Consumes the mainchain and materializes the accumulated canonical
    /// response.
    pub fn into_accumulated_response(mut self) -> Result<CanonicalResponse, String> {
        std::mem::take(&mut self.accumulator)
            .finish()
            .map_err(|error| error.to_string())
    }

    fn expand_provider_event(&self, event: &Value) -> Result<Vec<Value>, String> {
        if self.provider_protocol == ProtocolId::Gemini {
            return Ok(expand_gemini_event(event));
        }
        Ok(vec![event.clone()])
    }

    fn consume_decoded(
        &mut self,
        raw: &Value,
        decoded: CanonicalStreamEvent,
    ) -> Result<Vec<Value>, String> {
        if let StreamEvent::Error { message, .. } = &decoded.event {
            let message = message.trim();
            return Err(if message.is_empty() {
                format!("{:?} SSE provider error", self.provider_protocol)
            } else {
                message.to_string()
            });
        }
        if let Some(accumulated) = self.accumulator_event(&decoded.event) {
            self.accumulator
                .apply_canonical(CanonicalStreamEvent {
                    event: accumulated,
                    extensions: decoded.extensions.clone(),
                })
                .map_err(|error| error.to_string())?;
        }
        if self.provider_protocol == self.client_protocol {
            return self.encode_same_protocol(decoded);
        }
        match self.client_protocol {
            ProtocolId::OpenaiChat => self.project_openai_chat(raw, decoded),
            other => Err(format!(
                "relay_sse client projection for protocol {other} is not implemented"
            )),
        }
    }

    /// Applies protocol accumulator shaping: skips opaque text block starts
    /// that precede canonical text deltas, and remaps Gemini candidate indices
    /// onto per-kind canonical item indices.
    fn accumulator_event(&mut self, event: &StreamEvent) -> Option<StreamEvent> {
        let mut event = event.clone();
        if self.provider_protocol == ProtocolId::Anthropic {
            if let StreamEvent::ItemAdded {
                item: Item::Opaque { kind, .. },
                ..
            } = &event
            {
                if kind == "text" {
                    return None;
                }
            }
        }
        if self.provider_protocol == ProtocolId::Gemini {
            match &mut event {
                StreamEvent::ContentDelta { index, .. } => {
                    let target = match self.gemini_message_index {
                        Some(target) => target,
                        None => {
                            let target = self.gemini_next_index;
                            self.gemini_next_index += 1;
                            self.gemini_message_index = Some(target);
                            target
                        }
                    };
                    *index = target;
                }
                StreamEvent::ReasoningDelta { index, .. } => {
                    let target = match self.gemini_reasoning_index {
                        Some(target) => target,
                        None => {
                            let target = self.gemini_next_index;
                            self.gemini_next_index += 1;
                            self.gemini_reasoning_index = Some(target);
                            target
                        }
                    };
                    *index = target;
                }
                StreamEvent::ToolCallDelta { index, .. } => {
                    let target = self.gemini_next_index;
                    self.gemini_next_index += 1;
                    *index = target;
                }
                _ => {}
            }
        }
        Some(event)
    }

    fn encode_same_protocol(&self, decoded: CanonicalStreamEvent) -> Result<Vec<Value>, String> {
        let engine = engine()?;
        let encoded = engine
            .encode_stream_event(self.client_protocol, decoded)
            .map_err(|error| error.to_string())?;
        let bytes = encoded.to_bytes().map_err(|error| error.to_string())?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        Ok(vec![value])
    }

    fn encode_chat_base(&self, event: StreamEvent) -> Result<Value, String> {
        let engine = engine()?;
        let encoded = engine
            .encode_stream_event(
                ProtocolId::OpenaiChat,
                CanonicalStreamEvent {
                    event,
                    extensions: Extensions::new(),
                },
            )
            .map_err(|error| error.to_string())?;
        let bytes = encoded.to_bytes().map_err(|error| error.to_string())?;
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())
    }

    fn chat_chunk(&self, delta: Value, finish_reason: Option<&str>) -> Value {
        let mut chunk = Map::new();
        chunk.insert(
            "id".to_string(),
            self.message_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        chunk.insert(
            "object".to_string(),
            Value::String("chat.completion.chunk".to_string()),
        );
        if let Some(model) = &self.model {
            chunk.insert("model".to_string(), Value::String(model.clone()));
        }
        chunk.insert(
            "choices".to_string(),
            json!([{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason.map(Value::from).unwrap_or(Value::Null)
            }]),
        );
        Value::Object(chunk)
    }

    fn chat_usage_chunk(&self, usage_json: &Value) -> Option<Value> {
        if !self.client_include_usage {
            return None;
        }
        let usage = project_v3_chat_usage_from_canonical(usage_json)?;
        let mut chunk = self.chat_chunk(json!({}), None);
        let object = chunk.as_object_mut()?;
        object.insert("choices".to_string(), Value::Array(Vec::new()));
        object.insert("usage".to_string(), usage);
        Some(chunk)
    }

    fn encoded_chat_delta(&self, base: &Value) -> Value {
        base.pointer("/choices/0/delta")
            .cloned()
            .unwrap_or_else(|| json!({}))
    }

    fn emit_encoded_delta(
        &self,
        event: StreamEvent,
        finish_reason: Option<&str>,
    ) -> Result<Value, String> {
        let base = self.encode_chat_base(event)?;
        let delta = self.encoded_chat_delta(&base);
        Ok(self.chat_chunk(delta, finish_reason))
    }

    fn ensure_role_emitted(
        &mut self,
        id: Option<String>,
        model: Option<String>,
        output: &mut Vec<Value>,
    ) -> Result<(), String> {
        if id.is_some() {
            self.message_id = id;
        }
        if model.is_some() {
            self.model = model;
        }
        if self.role_emitted {
            return Ok(());
        }
        self.role_emitted = true;
        if self.phase == ClientPhase::AwaitingStart {
            self.phase = ClientPhase::Streaming;
        }
        let base = self.encode_chat_base(StreamEvent::ResponseStarted {
            id: self.message_id.clone(),
            model: self.model.clone(),
        })?;
        let delta = self.encoded_chat_delta(&base);
        output.push(self.chat_chunk(delta, None));
        Ok(())
    }

    fn assign_tool_index(&mut self, item_index: usize) -> usize {
        if self.provider_protocol == ProtocolId::Anthropic {
            return item_index;
        }
        if let Some(index) = self.tool_indices.get(&item_index) {
            return *index;
        }
        let index = self.next_tool_index;
        self.next_tool_index += 1;
        self.tool_indices.insert(item_index, index);
        index
    }

    fn project_openai_chat(
        &mut self,
        raw: &Value,
        decoded: CanonicalStreamEvent,
    ) -> Result<Vec<Value>, String> {
        let CanonicalStreamEvent { event, extensions } = decoded;
        match self.provider_protocol {
            ProtocolId::Anthropic => self.project_chat_from_anthropic(raw, event, extensions),
            ProtocolId::Responses => self.project_chat_from_responses(raw, event, extensions),
            ProtocolId::Gemini => self.project_chat_from_gemini(raw, event, extensions),
            ProtocolId::OpenaiChat => {
                self.encode_same_protocol(CanonicalStreamEvent { event, extensions })
            }
        }
    }

    fn project_chat_from_anthropic(
        &mut self,
        _raw: &Value,
        event: StreamEvent,
        extensions: Extensions,
    ) -> Result<Vec<Value>, String> {
        let mut output = Vec::new();
        match event {
            StreamEvent::ResponseStarted { id, model } => {
                if self.phase != ClientPhase::AwaitingStart {
                    return Err("Anthropic SSE emitted duplicate message_start".to_string());
                }
                if let Some(message) = extensions.get("message") {
                    if let Ok(value) = serde_json::from_str::<Value>(message.get()) {
                        if let Some(usage) = value.get("usage").and_then(Value::as_object) {
                            self.capture_anthropic_usage(usage);
                        }
                    }
                }
                self.ensure_role_emitted(id, model, &mut output)?;
            }
            StreamEvent::ItemAdded { index, item } => {
                self.require_anthropic_started("content_block_start")?;
                if self.active_blocks.contains_key(&index) {
                    return Err(format!("Anthropic content block {index} started twice"));
                }
                match item {
                    Item::ToolCall(call) => {
                        self.active_blocks.insert(index, "tool_use".to_string());
                        let tool_index = self.assign_tool_index(index);
                        let state = self.items_state.entry(index).or_default();
                        state.tool_meta_emitted = true;
                        self.emitted_tool_call = true;
                        let delta = self.encode_chat_tool_delta(
                            tool_index,
                            Some(call.id.clone()),
                            Some(call.name.clone()),
                            String::new(),
                        )?;
                        output.push(self.chat_chunk(delta, None));
                    }
                    Item::Reasoning(_) => {
                        self.active_blocks.insert(index, "thinking".to_string());
                    }
                    Item::Opaque { kind, payload, .. } => {
                        self.active_blocks.insert(index, kind.clone());
                        if kind == "text" {
                            if let Ok(block) = serde_json::from_str::<Value>(payload.get()) {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    if !text.is_empty() {
                                        self.items_state
                                            .entry(index)
                                            .or_default()
                                            .emitted_content
                                            .push_str(text);
                                        output.push(self.emit_encoded_delta(
                                            StreamEvent::ContentDelta {
                                                index: 0,
                                                part_index: 0,
                                                delta: text.to_string(),
                                            },
                                            None,
                                        )?);
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        self.active_blocks.insert(index, "other".to_string());
                    }
                }
            }
            StreamEvent::ItemDone { index, .. } => {
                self.require_anthropic_started("content_block_stop")?;
                if self.active_blocks.remove(&index).is_none() {
                    return Err(format!(
                        "Anthropic content block {index} stopped without start"
                    ));
                }
            }
            StreamEvent::ContentDelta { index, delta, .. } => {
                self.require_anthropic_started("content_block_delta")?;
                match self.active_blocks.get(&index).map(String::as_str) {
                    Some("text") | None => {}
                    Some(_) => {
                        return Err(format!(
                            "Anthropic text delta does not match content block {index}"
                        ));
                    }
                }
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_content
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ContentDelta {
                        index: 0,
                        part_index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ReasoningDelta { index, delta } => {
                self.require_anthropic_started("content_block_delta")?;
                match self.active_blocks.get(&index).map(String::as_str) {
                    Some("thinking") => {}
                    Some(_) => {
                        return Err(format!(
                            "Anthropic thinking delta does not match content block {index}"
                        ));
                    }
                    None => {
                        return Err(format!("Anthropic content block {index} has no start"));
                    }
                }
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_reasoning
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ReasoningDelta {
                        index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ToolCallDelta {
                index,
                arguments_delta,
                ..
            } => {
                self.require_anthropic_started("content_block_delta")?;
                match self.active_blocks.get(&index).map(String::as_str) {
                    Some("tool_use") => {}
                    Some(_) => {
                        return Err(format!(
                            "Anthropic tool delta does not match content block {index}"
                        ));
                    }
                    None => {
                        return Err(format!("Anthropic content block {index} has no start"));
                    }
                }
                let tool_index = self.assign_tool_index(index);
                let delta =
                    self.encode_chat_tool_delta(tool_index, None, None, arguments_delta.clone())?;
                output.push(self.chat_chunk(delta, None));
            }
            StreamEvent::ResponseCompleted { response } => {
                self.require_anthropic_started("message_delta")?;
                if let Some(finish) = response.finish {
                    self.terminal_finish_reason = Some(finish.as_ir_name().to_string());
                }
                if let Some(usage) = response.usage {
                    self.merge_anthropic_usage(&usage);
                }
            }
            StreamEvent::Usage { usage } => {
                self.merge_anthropic_usage(&usage);
            }
            StreamEvent::Extension { kind, .. } => {
                output.extend(self.handle_extension(&kind)?);
            }
            StreamEvent::Error { .. } => {}
        }
        Ok(output)
    }

    fn require_anthropic_started(&self, event: &str) -> Result<(), String> {
        if self.phase == ClientPhase::AwaitingStart {
            Err(format!("Anthropic {event} arrived before message_start"))
        } else {
            Ok(())
        }
    }

    fn capture_anthropic_usage(&mut self, usage: &Map<String, Value>) {
        let target = self.anthropic_usage.get_or_insert_with(Map::new);
        for key in [
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ] {
            if let Some(value) = usage.get(key) {
                target.insert(key.to_string(), value.clone());
            }
        }
    }

    fn merge_anthropic_usage(&mut self, usage: &Usage) {
        let mut raw = Map::new();
        if let Some(value) = usage.input_tokens {
            raw.insert("input_tokens".to_string(), Value::from(value));
        }
        if let Some(value) = usage.output_tokens {
            raw.insert("output_tokens".to_string(), Value::from(value));
        }
        if let Some(value) = usage.cached_input_tokens {
            raw.insert("cache_read_input_tokens".to_string(), Value::from(value));
        }
        for (key, value) in usage.extensions.iter() {
            if let Ok(parsed) = serde_json::from_str::<Value>(value.get()) {
                if parsed.is_number() {
                    raw.insert(key.to_string(), parsed);
                }
            }
        }
        for (key, value) in raw {
            if self.anthropic_usage.is_none() {
                self.anthropic_usage = Some(Map::new());
            }
            if let Some(target) = self.anthropic_usage.as_mut() {
                target.insert(key, value);
            }
        }
    }

    fn project_chat_from_responses(
        &mut self,
        raw: &Value,
        event: StreamEvent,
        extensions: Extensions,
    ) -> Result<Vec<Value>, String> {
        let mut output = Vec::new();
        match event {
            StreamEvent::ResponseStarted { id, model } => {
                self.ensure_role_emitted(id, model, &mut output)?;
            }
            StreamEvent::ContentDelta { index, delta, .. } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_content
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ContentDelta {
                        index: 0,
                        part_index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ReasoningDelta { index, delta } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                let mut delta = delta;
                if raw.get("type").and_then(Value::as_str)
                    == Some("response.reasoning_summary_text.delta")
                {
                    let part = raw
                        .get("summary_index")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let previous = self.summary_part_indices.insert(index, part);
                    let emitted = self
                        .items_state
                        .get(&index)
                        .map(|state| state.emitted_reasoning.as_str())
                        .unwrap_or("");
                    if previous.is_some_and(|previous| previous != part) && !emitted.is_empty() {
                        delta.insert(0, '\n');
                    }
                }
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_reasoning
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ReasoningDelta {
                        index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ToolCallDelta { .. } => {}
            StreamEvent::ItemAdded { index, .. } => {
                self.items_state.entry(index).or_default();
                self.ensure_role_emitted(None, None, &mut output)?;
            }
            StreamEvent::ItemDone { index, item } => {
                if let Some(item) = item {
                    self.ensure_role_emitted(None, None, &mut output)?;
                    output.extend(self.project_chat_item_done(index, &item)?);
                }
            }
            StreamEvent::ResponseCompleted { response } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                let event_type = raw.get("type").and_then(Value::as_str).unwrap_or_default();
                let response_obj = raw.get("response").and_then(Value::as_object);
                let status = response_obj
                    .and_then(|response| response.get("status"))
                    .and_then(Value::as_str);
                let reason = response_obj
                    .and_then(|response| response.get("incomplete_details"))
                    .and_then(Value::as_object)
                    .and_then(|details| details.get("reason"))
                    .and_then(Value::as_str)
                    .or_else(|| {
                        raw.get("incomplete_details")
                            .and_then(Value::as_object)
                            .and_then(|details| details.get("reason"))
                            .and_then(Value::as_str)
                    });
                for (index, item) in response.items.iter().enumerate() {
                    output.extend(self.project_chat_item_done(index, item)?);
                }
                if let Some(usage) = response.usage {
                    self.usage_state = Some(usage);
                }
                let failed = matches!(status, Some("failed") | Some("cancelled"));
                if failed {
                    self.phase = ClientPhase::Completed;
                    return Ok(output);
                }
                let explicit_non_stop = status == Some("incomplete");
                let completed = event_type == "response.completed"
                    && !explicit_non_stop
                    && status != Some("in_progress")
                    && reason.is_none();
                let has_tool_calls = self.emitted_tool_call
                    || response
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::ToolCall(_)));
                let finish_reason =
                    responses_as_chat_finish_reason(has_tool_calls, completed, reason);
                self.terminal_finish_reason = finish_reason.map(str::to_owned);
                self.phase = ClientPhase::Completed;
                output.push(self.chat_chunk(json!({}), finish_reason));
                if let Some(usage) = self.usage_state.as_ref() {
                    if let Some(usage_json) = self.usage_canonical_json(usage) {
                        if let Some(chunk) = self.chat_usage_chunk(&usage_json) {
                            self.usage_emitted = true;
                            output.push(chunk);
                        }
                    }
                }
                let _ = extensions;
            }
            StreamEvent::Usage { usage } => {
                self.merge_usage_state(&usage);
            }
            StreamEvent::Extension { kind, .. } => {
                output.extend(self.handle_extension(&kind)?);
            }
            StreamEvent::Error { .. } => {}
        }
        Ok(output)
    }

    fn project_chat_from_gemini(
        &mut self,
        _raw: &Value,
        event: StreamEvent,
        extensions: Extensions,
    ) -> Result<Vec<Value>, String> {
        let mut output = Vec::new();
        let extension_id = extensions
            .get("responseId")
            .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok());
        let extension_model = extensions
            .get("modelVersion")
            .and_then(|raw| serde_json::from_str::<String>(raw.get()).ok());
        if self.message_id.is_none() {
            self.message_id = extension_id.clone();
        }
        if self.model.is_none() {
            self.model = extension_model.clone();
        }
        match event {
            StreamEvent::ResponseStarted { id, model } => {
                self.ensure_role_emitted(
                    id.or(extension_id),
                    model.or(extension_model),
                    &mut output,
                )?;
            }
            StreamEvent::ContentDelta { index, delta, .. } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_content
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ContentDelta {
                        index: 0,
                        part_index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ReasoningDelta { index, delta } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                self.items_state
                    .entry(index)
                    .or_default()
                    .emitted_reasoning
                    .push_str(&delta);
                output.push(self.emit_encoded_delta(
                    StreamEvent::ReasoningDelta {
                        index: 0,
                        delta: delta.clone(),
                    },
                    None,
                )?);
            }
            StreamEvent::ToolCallDelta {
                index,
                call_id,
                name,
                arguments_delta,
            } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                let tool_index = self.assign_tool_index(index);
                let state = self.items_state.entry(index).or_default();
                state.tool_meta_emitted = true;
                state.tool_calls_emitted = true;
                self.emitted_tool_call = true;
                let delta = self.encode_chat_tool_delta(
                    tool_index,
                    call_id.or_else(|| Some("call_gemini".to_string())),
                    name,
                    arguments_delta,
                )?;
                output.push(self.chat_chunk(delta, None));
            }
            StreamEvent::ResponseCompleted { response } => {
                self.ensure_role_emitted(None, None, &mut output)?;
                if let Some(usage) = response.usage {
                    self.merge_usage_state(&usage);
                }
                let has_tool_calls = self.emitted_tool_call;
                let finish = match response.finish {
                    Some(FinishReason::Stop) if has_tool_calls => Some("tool_calls".to_string()),
                    Some(finish) => Some(finish.as_ir_name().to_string()),
                    None if has_tool_calls => Some("tool_calls".to_string()),
                    None => None,
                };
                self.terminal_finish_reason = finish.clone();
                self.phase = ClientPhase::Completed;
                output.push(self.chat_chunk(json!({}), finish.as_deref()));
                if let Some(usage) = self.usage_state.as_ref() {
                    if let Some(usage_json) = self.usage_canonical_json(usage) {
                        if let Some(chunk) = self.chat_usage_chunk(&usage_json) {
                            self.usage_emitted = true;
                            output.push(chunk);
                        }
                    }
                }
            }
            StreamEvent::Usage { usage } => {
                self.merge_usage_state(&usage);
            }
            StreamEvent::Extension { kind, .. } => {
                output.extend(self.handle_extension(&kind)?);
            }
            StreamEvent::ItemAdded { .. } | StreamEvent::ItemDone { .. } => {}
            StreamEvent::Error { .. } => {}
        }
        Ok(output)
    }

    fn handle_extension(&mut self, kind: &str) -> Result<Vec<Value>, String> {
        match self.provider_protocol {
            ProtocolId::Anthropic if kind == "message_stop" => {
                self.require_anthropic_started("message_stop")?;
                if !self.active_blocks.is_empty() {
                    return Err(
                        "Anthropic message_stop arrived before content_block_stop".to_string()
                    );
                }
                self.phase = ClientPhase::Completed;
                let finish = self.terminal_finish_reason.clone();
                let mut output = vec![self.chat_chunk(json!({}), finish.as_deref())];
                if let Some(usage) = self.anthropic_usage.as_ref() {
                    if let Some(chunk) = self.chat_usage_chunk(&Value::Object(usage.clone())) {
                        self.usage_emitted = true;
                        output.push(chunk);
                    }
                }
                Ok(output)
            }
            ProtocolId::Anthropic if kind == "ping" => Ok(Vec::new()),
            _ => Ok(Vec::new()),
        }
    }

    fn encode_chat_tool_delta(
        &self,
        index: usize,
        call_id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    ) -> Result<Value, String> {
        let base = self.encode_chat_base(StreamEvent::ToolCallDelta {
            index,
            call_id,
            name,
            arguments_delta,
        })?;
        let mut delta = self.encoded_chat_delta(&base);
        if let Some(call) = delta
            .get_mut("tool_calls")
            .and_then(Value::as_array_mut)
            .and_then(|calls| calls.first_mut())
            .and_then(Value::as_object_mut)
        {
            call.insert("type".to_string(), Value::String("function".to_string()));
            call.insert("index".to_string(), Value::from(index));
        }
        Ok(delta)
    }

    fn project_chat_item_done(&mut self, index: usize, item: &Item) -> Result<Vec<Value>, String> {
        let mut output = Vec::new();
        match item {
            Item::Message(message) => {
                let mut full_content = String::new();
                let mut full_refusal = String::new();
                for part in &message.content {
                    match part.kind.as_ir_name() {
                        "refusal" => {
                            if let Some(text) = part.text.as_deref() {
                                full_refusal.push_str(text);
                            }
                        }
                        _ => {
                            if let Some(text) = part.text.as_deref() {
                                full_content.push_str(text);
                            }
                        }
                    }
                }
                if !full_content.is_empty() {
                    let state = self.items_state.entry(index).or_default();
                    let remaining = full_content
                        .strip_prefix(&state.emitted_content)
                        .unwrap_or(&full_content)
                        .to_string();
                    if !remaining.is_empty() {
                        state.emitted_content = full_content;
                        output.push(self.emit_encoded_delta(
                            StreamEvent::ContentDelta {
                                index: 0,
                                part_index: 0,
                                delta: remaining,
                            },
                            None,
                        )?);
                    }
                }
                if !full_refusal.is_empty() {
                    let state = self.items_state.entry(index).or_default();
                    let remaining = full_refusal
                        .strip_prefix(&state.emitted_refusal)
                        .unwrap_or(&full_refusal)
                        .to_string();
                    if !remaining.is_empty() {
                        state.emitted_refusal = full_refusal;
                        output.push(self.chat_chunk(json!({"refusal": remaining}), None));
                    }
                }
            }
            Item::Reasoning(reasoning) => {
                let full: String = reasoning.summary.concat();
                if !full.is_empty() {
                    let state = self.items_state.entry(index).or_default();
                    let remaining = full
                        .strip_prefix(&state.emitted_reasoning)
                        .unwrap_or(&full)
                        .to_string();
                    if !remaining.is_empty() {
                        state.emitted_reasoning = full;
                        output.push(self.emit_encoded_delta(
                            StreamEvent::ReasoningDelta {
                                index: 0,
                                delta: remaining,
                            },
                            None,
                        )?);
                    }
                }
            }
            Item::ToolCall(call) => {
                let state = self.items_state.entry(index).or_default();
                if state.tool_calls_emitted {
                    return Ok(output);
                }
                state.tool_calls_emitted = true;
                state.tool_meta_emitted = true;
                self.emitted_tool_call = true;
                let tool_index = self.assign_tool_index(index);
                let arguments = call
                    .arguments
                    .as_ref()
                    .map(|raw| raw_arguments_as_string(raw.get()))
                    .unwrap_or_default();
                let delta = self.encode_chat_tool_delta(
                    tool_index,
                    Some(call.id.clone()),
                    Some(call.name.clone()),
                    arguments,
                )?;
                output.push(self.chat_chunk(delta, None));
            }
            _ => {}
        }
        Ok(output)
    }

    fn merge_usage_state(&mut self, incoming: &Usage) {
        let target = self.usage_state.get_or_insert_with(Usage::default);
        if incoming.input_tokens.is_some() {
            target.input_tokens = incoming.input_tokens;
        }
        if incoming.output_tokens.is_some() {
            target.output_tokens = incoming.output_tokens;
        }
        if incoming.total_tokens.is_some() {
            target.total_tokens = incoming.total_tokens;
        }
        if incoming.reasoning_tokens.is_some() {
            target.reasoning_tokens = incoming.reasoning_tokens;
        }
        if incoming.cached_input_tokens.is_some() {
            target.cached_input_tokens = incoming.cached_input_tokens;
        }
        for (key, value) in incoming.extensions.iter() {
            target
                .extensions
                .insert_raw(key.to_string(), value.to_owned());
        }
    }

    fn usage_canonical_json(&self, usage: &Usage) -> Option<Value> {
        let mut map = Map::new();
        let mut has_tokens = false;
        if let Some(value) = usage.input_tokens {
            map.insert("input_tokens".to_string(), Value::from(value));
            has_tokens = true;
        }
        if let Some(value) = usage.output_tokens {
            map.insert("output_tokens".to_string(), Value::from(value));
            has_tokens = true;
        }
        if let Some(value) = usage.total_tokens {
            map.insert("total_tokens".to_string(), Value::from(value));
            has_tokens = true;
        }
        if let Some(value) = usage.cached_input_tokens {
            match self.provider_protocol {
                ProtocolId::Anthropic => {
                    map.insert("cache_read_input_tokens".to_string(), Value::from(value));
                }
                _ => {
                    map.insert(
                        "input_tokens_details".to_string(),
                        json!({"cached_tokens": value}),
                    );
                }
            }
            has_tokens = true;
        }
        if let Some(value) = usage.reasoning_tokens {
            map.insert(
                "output_tokens_details".to_string(),
                json!({"reasoning_tokens": value}),
            );
            has_tokens = true;
        }
        for (key, raw) in usage.extensions.iter() {
            if let Ok(value) = serde_json::from_str::<Value>(raw.get()) {
                map.insert(key.to_string(), value);
                has_tokens = true;
            }
        }
        if has_tokens {
            Some(Value::Object(map))
        } else {
            None
        }
    }
}

fn raw_arguments_as_string(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::String(text)) => text,
        _ => raw.trim().to_string(),
    }
}

/// Gemini streams may combine several content parts and the terminal
/// finishReason in one wire event. Split it into single-purpose events so each
/// one flows through the protocol IR stream adapter.
fn expand_gemini_event(event: &Value) -> Vec<Value> {
    let Some(object) = event.as_object() else {
        return vec![event.clone()];
    };
    let response_id = object.get("responseId").cloned();
    let model_version = object.get("modelVersion").cloned();
    let usage = object.get("usageMetadata").cloned();
    let Some(candidates) = object.get("candidates").and_then(Value::as_array) else {
        return vec![event.clone()];
    };
    if candidates.is_empty() {
        return vec![event.clone()];
    }
    let mut events = Vec::new();
    let mut terminal_candidates = Vec::new();
    for (ordinal, candidate) in candidates.iter().enumerate() {
        let index = candidate
            .get("index")
            .and_then(Value::as_u64)
            .unwrap_or(ordinal as u64);
        if let Some(parts) = candidate
            .pointer("/content/parts")
            .and_then(Value::as_array)
        {
            for part in parts {
                let mut fragment = Map::new();
                if let Some(id) = &response_id {
                    fragment.insert("responseId".to_string(), id.clone());
                }
                if let Some(model) = &model_version {
                    fragment.insert("modelVersion".to_string(), model.clone());
                }
                fragment.insert(
                    "candidates".to_string(),
                    json!([{
                        "index": index,
                        "content": {"role": "model", "parts": [part.clone()]}
                    }]),
                );
                events.push(Value::Object(fragment));
            }
        }
        if let Some(finish_reason) = candidate.get("finishReason") {
            let mut terminal = Map::new();
            if let Some(id) = &response_id {
                terminal.insert("responseId".to_string(), id.clone());
            }
            if let Some(model) = &model_version {
                terminal.insert("modelVersion".to_string(), model.clone());
            }
            terminal.insert(
                "candidates".to_string(),
                json!([{"index": index, "finishReason": finish_reason.clone()}]),
            );
            terminal_candidates.push(Value::Object(terminal));
        }
    }
    if terminal_candidates.is_empty() {
        if let Some(usage) = usage {
            if let Some(last) = events.last_mut().and_then(Value::as_object_mut) {
                last.insert("usageMetadata".to_string(), usage);
            } else if events.is_empty() {
                let mut fragment = Map::new();
                if let Some(id) = &response_id {
                    fragment.insert("responseId".to_string(), id.clone());
                }
                if let Some(model) = &model_version {
                    fragment.insert("modelVersion".to_string(), model.clone());
                }
                fragment.insert("usageMetadata".to_string(), usage);
                events.push(Value::Object(fragment));
            }
        }
        return events;
    }
    let last_terminal = terminal_candidates.len() - 1;
    for (position, mut terminal) in terminal_candidates.into_iter().enumerate() {
        if position == last_terminal {
            if let (Some(usage), Some(object)) = (usage.clone(), terminal.as_object_mut()) {
                object.insert("usageMetadata".to_string(), usage);
            }
        }
        events.push(terminal);
    }
    if events.is_empty() {
        vec![event.clone()]
    } else {
        events
    }
}
