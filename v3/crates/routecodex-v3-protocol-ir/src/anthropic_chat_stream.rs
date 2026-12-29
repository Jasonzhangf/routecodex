//! Anthropic Messages SSE -> OpenAI Chat client SSE projection.
//!
//! Event classification goes through the unified `ProtocolIrEngine` decoder;
//! this module owns only Anthropic wire field interpretation and incremental
//! Chat chunk projection.

use crate::anthropic_stream::{
    action_from_stream_event, classified_stream_event, AnthropicSseEventAction,
};
use crate::protocol_maps::{map_value, V3TableDirection, V3TableKind};
use crate::usage_normalization::project_v3_chat_usage_from_canonical;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
enum ChatProjectionPhase {
    #[default]
    AwaitingStart,
    Streaming,
    Completed,
}

#[derive(Debug, Default)]
pub struct V3OpenAiChatAnthropicSseTransducer {
    phase: ChatProjectionPhase,
    message_id: Option<String>,
    model: Option<String>,
    active_blocks: BTreeMap<usize, String>,
    terminal_finish_reason: Option<String>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
}

impl V3OpenAiChatAnthropicSseTransducer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_event(&mut self, event: Value) -> Result<Vec<Value>, String> {
        let object = event
            .as_object()
            .ok_or_else(|| "Anthropic SSE event must be an object".to_string())?;
        let event_type = object
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "Anthropic SSE event is missing type".to_string())?;
        if matches!(self.phase, ChatProjectionPhase::Completed) && event_type != "ping" {
            return Err("Anthropic SSE emitted data after message_stop".to_string());
        }
        let action = classified_stream_event(&event)
            .as_ref()
            .and_then(action_from_stream_event);
        match action {
            Some(AnthropicSseEventAction::Ping) => Ok(Vec::new()),
            Some(AnthropicSseEventAction::MessageStart) => self.message_start(object),
            Some(AnthropicSseEventAction::BlockStart) => self.content_block_start(object),
            Some(AnthropicSseEventAction::BlockDelta) => self.content_block_delta(object),
            Some(AnthropicSseEventAction::BlockStop) => self.content_block_stop(object),
            Some(AnthropicSseEventAction::MessageDelta) => self.message_delta(object),
            Some(AnthropicSseEventAction::MessageStop) => self.message_stop(),
            Some(AnthropicSseEventAction::Error) => Err(object
                .get("error")
                .and_then(Value::as_object)
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("Anthropic SSE provider error")
                .to_string()),
            None if event_type.starts_with("response.") => Err(format!(
                "Anthropic SSE stream received cross-protocol event {event_type:?}"
            )),
            None => {
                eprintln!(
                    "[v3-sse-warning] protocol=anthropic stage=openai_chat_anthropic_sse_transducer event_type={event_type:?} reason=unregistered_event_ignored"
                );
                Ok(Vec::new())
            }
        }
    }

    pub fn finish(&self) -> Result<(), String> {
        if !matches!(self.phase, ChatProjectionPhase::Completed) {
            return Err("Anthropic SSE ended without message_stop".to_string());
        }
        Ok(())
    }

    fn message_start(&mut self, object: &Map<String, Value>) -> Result<Vec<Value>, String> {
        if !matches!(self.phase, ChatProjectionPhase::AwaitingStart) {
            return Err("Anthropic SSE emitted duplicate message_start".to_string());
        }
        let message = object
            .get("message")
            .and_then(Value::as_object)
            .ok_or_else(|| "Anthropic message_start is missing message".to_string())?;
        self.phase = ChatProjectionPhase::Streaming;
        self.message_id = message.get("id").and_then(Value::as_str).map(str::to_owned);
        self.model = message
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let usage = message.get("usage").and_then(Value::as_object);
        self.input_tokens = usage
            .and_then(|usage| usage.get("input_tokens"))
            .and_then(Value::as_u64);
        self.cache_read_input_tokens = usage
            .and_then(|usage| usage.get("cache_read_input_tokens"))
            .and_then(Value::as_u64);
        self.cache_creation_input_tokens = usage
            .and_then(|usage| usage.get("cache_creation_input_tokens"))
            .and_then(Value::as_u64);
        Ok(vec![self.chunk(json!({"role":"assistant"}), None, false)])
    }

    fn content_block_start(&mut self, object: &Map<String, Value>) -> Result<Vec<Value>, String> {
        self.require_started("content_block_start")?;
        let index = object
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| "Anthropic content_block_start is missing index".to_string())?
            as usize;
        if self.active_blocks.contains_key(&index) {
            return Err(format!("Anthropic content block {index} started twice"));
        }
        let block = object
            .get("content_block")
            .and_then(Value::as_object)
            .ok_or_else(|| "Anthropic content_block_start is missing content_block".to_string())?;
        let kind = block
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "Anthropic content block is missing type".to_string())?;
        self.active_blocks.insert(index, kind.to_string());
        if kind == "text" {
            return match block.get("text").and_then(Value::as_str) {
                Some(text) if !text.is_empty() => {
                    Ok(vec![self.chunk(json!({"content": text}), None, false)])
                }
                _ => Ok(Vec::new()),
            };
        }
        if kind != "tool_use" {
            return Ok(Vec::new());
        }
        let name = block
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| "Anthropic tool_use is missing name".to_string())?;
        let id = block
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| "Anthropic tool_use is missing id".to_string())?;
        Ok(vec![self.chunk(
            json!({"tool_calls":[{"index":index,"id":id,"type":"function","function":{"name":name,"arguments":""}}]}),
            None,
            false,
        )])
    }

    fn content_block_delta(&mut self, object: &Map<String, Value>) -> Result<Vec<Value>, String> {
        self.require_started("content_block_delta")?;
        let index = object
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| "Anthropic content_block_delta is missing index".to_string())?
            as usize;
        let delta = object
            .get("delta")
            .and_then(Value::as_object)
            .ok_or_else(|| "Anthropic content_block_delta is missing delta".to_string())?;
        let delta_type = delta.get("type").and_then(Value::as_str);
        if !self.active_blocks.contains_key(&index) && delta_type == Some("signature_delta") {
            return Ok(Vec::new());
        }
        let kind = match self.active_blocks.get(&index) {
            Some(kind) => kind.as_str(),
            None if delta_type == Some("text_delta") => "text",
            None => return Err(format!("Anthropic content block {index} has no start")),
        };
        match (kind, delta_type) {
            ("text", Some("text_delta")) => Ok(vec![self.chunk(
                json!({"content": delta.get("text").and_then(Value::as_str).ok_or("Anthropic text_delta is missing text")?}),
                None,
                false,
            )]),
            ("thinking", Some("thinking_delta")) => Ok(vec![self.chunk(
                json!({"reasoning_content": delta.get("thinking").and_then(Value::as_str).ok_or("Anthropic thinking_delta is missing thinking")?}),
                None,
                false,
            )]),
            ("tool_use", Some("input_json_delta")) => Ok(vec![self.chunk(
                json!({"tool_calls":[{"index":index,"function":{"arguments":delta.get("partial_json").and_then(Value::as_str).ok_or("Anthropic input_json_delta is missing partial_json")?}}]}),
                None,
                false,
            )]),
            ("thinking", Some("signature_delta")) => Ok(Vec::new()),
            (_, Some("citations_delta")) => Ok(Vec::new()),
            (kind, delta_type) => Err(format!(
                "Anthropic delta {delta_type:?} does not match content block {kind}"
            )),
        }
    }

    fn content_block_stop(&mut self, object: &Map<String, Value>) -> Result<Vec<Value>, String> {
        self.require_started("content_block_stop")?;
        let index = object
            .get("index")
            .and_then(Value::as_u64)
            .ok_or_else(|| "Anthropic content_block_stop is missing index".to_string())?
            as usize;
        self.active_blocks
            .remove(&index)
            .map(|_| Vec::new())
            .ok_or_else(|| format!("Anthropic content block {index} stopped without start"))
    }

    fn message_delta(&mut self, object: &Map<String, Value>) -> Result<Vec<Value>, String> {
        self.require_started("message_delta")?;
        if let Some(reason) = object
            .get("delta")
            .and_then(Value::as_object)
            .and_then(|delta| delta.get("stop_reason"))
            .and_then(Value::as_str)
        {
            self.terminal_finish_reason = Some(
                map_value(
                    V3TableKind::FinishReason,
                    "anthropic",
                    reason,
                    V3TableDirection::Inbound,
                )
                .map_err(|error| error.to_string())?
                .map(|hub| {
                    map_value(
                        V3TableKind::FinishReason,
                        "openai_chat",
                        hub,
                        V3TableDirection::Outbound,
                    )
                })
                .transpose()
                .map_err(|error| error.to_string())?
                .flatten()
                .unwrap_or(reason)
                .to_string(),
            );
        }
        if let Some(usage) = object.get("usage").and_then(Value::as_object) {
            if let Some(input) = usage.get("input_tokens").and_then(Value::as_u64) {
                self.input_tokens = Some(input);
            }
            if let Some(output) = usage.get("output_tokens").and_then(Value::as_u64) {
                self.output_tokens = Some(output);
            }
            if let Some(read) = usage.get("cache_read_input_tokens").and_then(Value::as_u64) {
                self.cache_read_input_tokens = Some(read);
            }
            if let Some(creation) = usage
                .get("cache_creation_input_tokens")
                .and_then(Value::as_u64)
            {
                self.cache_creation_input_tokens = Some(creation);
            }
        }
        Ok(Vec::new())
    }

    fn message_stop(&mut self) -> Result<Vec<Value>, String> {
        self.require_started("message_stop")?;
        if !self.active_blocks.is_empty() {
            return Err("Anthropic message_stop arrived before content_block_stop".to_string());
        }
        self.phase = ChatProjectionPhase::Completed;
        let finish_reason = self.terminal_finish_reason.clone();
        let mut output = vec![self.chunk(json!({}), finish_reason.as_deref(), false)];
        if self.canonical_usage().is_some() {
            output.push(self.chunk(json!({}), None, true));
        }
        Ok(output)
    }

    fn require_started(&self, event: &str) -> Result<(), String> {
        if matches!(self.phase, ChatProjectionPhase::AwaitingStart) {
            Err(format!("Anthropic {event} arrived before message_start"))
        } else {
            Ok(())
        }
    }

    fn chunk(&self, delta: Value, finish_reason: Option<&str>, choices_empty: bool) -> Value {
        let mut chunk = Map::new();
        chunk.insert(
            "id".to_string(),
            self.message_id
                .as_ref()
                .map(|value| Value::String(value.clone()))
                .unwrap_or(Value::Null),
        );
        chunk.insert(
            "object".to_string(),
            Value::String("chat.completion.chunk".to_string()),
        );
        if let Some(model) = &self.model {
            chunk.insert("model".to_string(), Value::String(model.clone()));
        }
        let finish = finish_reason
            .map(|reason| Value::String(reason.to_string()))
            .unwrap_or(Value::Null);
        if choices_empty {
            chunk.insert("choices".to_string(), Value::Array(Vec::new()));
        } else {
            chunk.insert(
                "choices".to_string(),
                json!([{"index":0,"delta":delta,"finish_reason":finish}]),
            );
        }
        if choices_empty {
            if let Some(usage) = self.canonical_usage() {
                chunk.insert("usage".to_string(), usage);
            }
        }
        Value::Object(chunk)
    }

    fn canonical_usage(&self) -> Option<Value> {
        if self.input_tokens.is_none()
            && self.output_tokens.is_none()
            && self.cache_read_input_tokens.is_none()
            && self.cache_creation_input_tokens.is_none()
        {
            return None;
        }
        let mut usage = Map::new();
        if let Some(value) = self.input_tokens {
            usage.insert("input_tokens".to_string(), Value::from(value));
        }
        if let Some(value) = self.output_tokens {
            usage.insert("output_tokens".to_string(), Value::from(value));
        }
        if let Some(value) = self.cache_read_input_tokens {
            usage.insert("cache_read_input_tokens".to_string(), Value::from(value));
        }
        if let Some(value) = self.cache_creation_input_tokens {
            usage.insert(
                "cache_creation_input_tokens".to_string(),
                Value::from(value),
            );
        }
        project_v3_chat_usage_from_canonical(&Value::Object(usage))
    }
}
