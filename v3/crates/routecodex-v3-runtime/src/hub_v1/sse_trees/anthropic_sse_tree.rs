use serde_json::{Map, Value};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AnthropicSseProtocolMetadata {
    pub(crate) event_type: String,
    pub(crate) index: Option<usize>,
    pub(crate) message_id: Option<String>,
    pub(crate) sequence_number: Option<u64>,
}

impl V3AnthropicSseProtocolMetadata {
    pub(crate) fn from_event(event: &Value) -> Result<Self, V3AnthropicSseTreeError> {
        let object = event
            .as_object()
            .ok_or(V3AnthropicSseTreeError::EventNotObject)?;
        let event_type = object
            .get("type")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(V3AnthropicSseTreeError::MissingEventType)?
            .to_owned();
        Ok(Self {
            event_type,
            index: object
                .get("index")
                .and_then(Value::as_u64)
                .map(|value| value as usize),
            message_id: object
                .get("message_id")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    object
                        .get("message")
                        .and_then(|message| message.get("id"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                }),
            sequence_number: object.get("sequence_number").and_then(Value::as_u64),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AnthropicSseExtension {
    pub(crate) name: String,
    pub(crate) value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AnthropicSseUsage {
    pub(crate) input_tokens: Option<u64>,
    pub(crate) output_tokens: Option<u64>,
    pub(crate) cache_read_input_tokens: Option<u64>,
    pub(crate) cache_creation_input_tokens: Option<u64>,
    pub(crate) extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AnthropicSseMessage {
    pub(crate) id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) role: Option<String>,
    pub(crate) stop_reason: Option<String>,
    pub(crate) stop_sequence: Option<String>,
    pub(crate) usage: Option<V3AnthropicSseUsage>,
    pub(crate) extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum V3AnthropicSseBlockKind {
    Text,
    ToolUse,
    Thinking,
    RedactedThinking,
    ServerToolUse,
    WebSearchToolResult,
    Extension(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3AnthropicSseBlock {
    pub(crate) index: usize,
    pub(crate) kind: V3AnthropicSseBlockKind,
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) text: String,
    pub(crate) input_json: String,
    pub(crate) input: Option<Value>,
    pub(crate) thinking: String,
    pub(crate) signature: Option<String>,
    pub(crate) redacted_data: Option<String>,
    pub(crate) stopped: bool,
    pub(crate) extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct V3AnthropicSseReducerState {
    pub(crate) message: Option<V3AnthropicSseMessage>,
    pub(crate) blocks: BTreeMap<usize, V3AnthropicSseBlock>,
    pub(crate) usage: Option<V3AnthropicSseUsage>,
    pub(crate) phase: crate::hub_v1::sse_terminal_fsm::V3UpstreamSseStreamPhase,
    pub(crate) extensions: Vec<V3AnthropicSseExtension>,
}

impl V3AnthropicSseReducerState {
    pub(crate) fn is_message_stop(&self) -> bool {
        matches!(
            self.phase.terminal_kind(),
            Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Completed)
        )
    }

    pub(crate) fn apply_event(&mut self, event: &Value) -> Result<(), V3AnthropicSseTreeError> {
        use crate::hub_v1::sse_terminal_fsm::{
            apply_upstream_sse_transition, evaluate_upstream_sse_transition,
            V3UpstreamSseOpContext, V3UpstreamSseProtocol, V3UpstreamSseStreamOp,
            V3UpstreamSseTerminalKind,
        };
        let protocol = V3AnthropicSseProtocolMetadata::from_event(event)?;
        let (op, observed_terminal) = match protocol.event_type.as_str() {
            "ping" => (V3UpstreamSseStreamOp::ReceivePing, None),
            "message_start" => (V3UpstreamSseStreamOp::ReceiveStart, None),
            "message_stop" => (
                V3UpstreamSseStreamOp::ObserveTerminal,
                Some(V3UpstreamSseTerminalKind::Completed),
            ),
            "error" => (
                V3UpstreamSseStreamOp::ObserveTerminal,
                Some(V3UpstreamSseTerminalKind::Failed),
            ),
            "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta" => (V3UpstreamSseStreamOp::ReceiveDelta, None),
            _ if self.phase.is_terminal() => (V3UpstreamSseStreamOp::ReceiveDelta, None),
            _ => (V3UpstreamSseStreamOp::ReceivePing, None),
        };
        let fsm_ctx = V3UpstreamSseOpContext {
            protocol: V3UpstreamSseProtocol::Anthropic,
            observed_terminal,
        };
        let plan = evaluate_upstream_sse_transition(self.phase, op, &fsm_ctx).map_err(|_| {
            if self.phase.is_terminal() {
                V3AnthropicSseTreeError::EventAfterMessageStop
            } else {
                V3AnthropicSseTreeError::MessageStartRequired
            }
        })?;
        match protocol.event_type.as_str() {
            "ping" => {
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "error" => {
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Err(V3AnthropicSseTreeError::ProviderError(
                    event
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Anthropic stream error")
                        .to_owned(),
                ))
            }
            "message_start" => {
                self.apply_message_start(event)?;
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "content_block_start" => {
                self.apply_block_start(&protocol, event)?;
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "content_block_delta" => {
                self.apply_block_delta(&protocol, event)?;
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "content_block_stop" => {
                self.apply_block_stop(&protocol)?;
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "message_delta" => {
                self.apply_message_delta(event)?;
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            "message_stop" => {
                for block in self.blocks.values_mut() {
                    if matches!(
                        block.kind,
                        V3AnthropicSseBlockKind::Text
                            | V3AnthropicSseBlockKind::Thinking
                            | V3AnthropicSseBlockKind::RedactedThinking
                    ) {
                        block.stopped = true;
                    }
                }
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
            _ if protocol.event_type.starts_with("response.") => Err(
                V3AnthropicSseTreeError::CrossProtocolEvent(protocol.event_type),
            ),
            _ => {
                self.extensions.extend(object_extensions(
                    event,
                    &["type", "index", "message_id", "sequence_number"],
                ));
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                Ok(())
            }
        }
    }

    fn apply_message_start(&mut self, event: &Value) -> Result<(), V3AnthropicSseTreeError> {
        let message = event
            .get("message")
            .ok_or(V3AnthropicSseTreeError::MessageRequired)?;
        let parsed = parse_message(message)?;
        if let Some(existing) = self.message.as_mut() {
            if !self.blocks.is_empty() {
                return Err(V3AnthropicSseTreeError::DuplicateMessageAfterBlock);
            }
            if existing.id != parsed.id
                || existing.role != parsed.role
                || existing.model != parsed.model
            {
                return Err(V3AnthropicSseTreeError::DuplicateMessageMismatch);
            }
            if parsed.model.is_some() {
                existing.model = parsed.model;
            }
            if parsed.usage.is_some() {
                existing.usage = merge_usage(existing.usage.take(), parsed.usage);
            }
            existing.extensions.extend(parsed.extensions);
        } else {
            self.message = Some(parsed);
        }
        Ok(())
    }

    fn apply_block_start(
        &mut self,
        protocol: &V3AnthropicSseProtocolMetadata,
        event: &Value,
    ) -> Result<(), V3AnthropicSseTreeError> {
        self.require_started()?;
        let index = protocol
            .index
            .ok_or(V3AnthropicSseTreeError::IndexRequired)?;
        if self.blocks.contains_key(&index) {
            return Err(V3AnthropicSseTreeError::DuplicateBlock(index));
        }
        let block = event
            .get("content_block")
            .ok_or(V3AnthropicSseTreeError::ContentBlockRequired)?;
        self.blocks.insert(index, parse_block(index, block)?);
        Ok(())
    }

    fn apply_block_delta(
        &mut self,
        protocol: &V3AnthropicSseProtocolMetadata,
        event: &Value,
    ) -> Result<(), V3AnthropicSseTreeError> {
        self.require_started()?;
        let index = protocol
            .index
            .ok_or(V3AnthropicSseTreeError::IndexRequired)?;
        // Some Anthropic-compatible gateways emit a reasoning signature before
        // the corresponding content_block_start. It carries no standalone
        // business content; consume it without inventing a block, then keep
        // strict ordering for every delta that carries content.
        if !self.blocks.contains_key(&index)
            && event.pointer("/delta/type").and_then(Value::as_str) == Some("signature_delta")
        {
            return Ok(());
        }
        if let std::collections::btree_map::Entry::Vacant(e) = self.blocks.entry(index) {
            let kind = match event.pointer("/delta/type").and_then(Value::as_str) {
                Some("thinking_delta") => Some(V3AnthropicSseBlockKind::Thinking),
                Some("text_delta") => Some(V3AnthropicSseBlockKind::Text),
                _ => None,
            };
            if let Some(kind) = kind {
                e.insert(V3AnthropicSseBlock {
                    index,
                    kind,
                    id: None,
                    name: None,
                    text: String::new(),
                    input_json: String::new(),
                    input: None,
                    thinking: String::new(),
                    signature: None,
                    redacted_data: None,
                    stopped: false,
                    extensions: Vec::new(),
                });
            }
        }
        let block = self
            .blocks
            .get_mut(&index)
            .ok_or(V3AnthropicSseTreeError::BlockNotStarted(index))?;
        if block.stopped {
            return Err(V3AnthropicSseTreeError::BlockAlreadyStopped(index));
        }
        let delta = event
            .get("delta")
            .ok_or(V3AnthropicSseTreeError::DeltaRequired)?;
        apply_delta(block, delta)
    }

    fn apply_block_stop(
        &mut self,
        protocol: &V3AnthropicSseProtocolMetadata,
    ) -> Result<(), V3AnthropicSseTreeError> {
        self.require_started()?;
        let index = protocol
            .index
            .ok_or(V3AnthropicSseTreeError::IndexRequired)?;
        let block = self
            .blocks
            .get_mut(&index)
            .ok_or(V3AnthropicSseTreeError::BlockNotStarted(index))?;
        block.stopped = true;
        Ok(())
    }

    fn apply_message_delta(&mut self, event: &Value) -> Result<(), V3AnthropicSseTreeError> {
        self.require_started()?;
        if let Some(delta) = event.get("delta") {
            if let Some(message) = &mut self.message {
                message.stop_reason = delta
                    .get("stop_reason")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| message.stop_reason.take());
                message.stop_sequence = delta
                    .get("stop_sequence")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| message.stop_sequence.take());
                if let Some(details) = delta.get("stop_details") {
                    message.extensions.push(V3AnthropicSseExtension {
                        name: "stop_details".to_owned(),
                        value: details.clone(),
                    });
                }
            }
        }
        if let Some(usage) = event.get("usage") {
            let incoming = parse_usage(usage)?;
            let baseline = self.usage.take().or_else(|| {
                self.message
                    .as_ref()
                    .and_then(|message| message.usage.clone())
            });
            self.usage = merge_usage(baseline, Some(incoming));
        }
        Ok(())
    }

    fn require_started(&self) -> Result<(), V3AnthropicSseTreeError> {
        (!matches!(
            self.phase,
            crate::hub_v1::sse_terminal_fsm::V3UpstreamSseStreamPhase::AwaitingStart
        ))
        .then_some(())
        .ok_or(V3AnthropicSseTreeError::MessageStartRequired)
    }

    pub(crate) fn to_message_value(&self) -> Result<Value, V3AnthropicSseTreeError> {
        let message = self
            .message
            .as_ref()
            .ok_or(V3AnthropicSseTreeError::MessageStartRequired)?;
        let mut value = Map::new();
        if let Some(id) = &message.id {
            value.insert("id".to_owned(), Value::String(id.clone()));
        }
        value.insert("type".to_owned(), Value::String("message".to_owned()));
        if let Some(role) = &message.role {
            value.insert("role".to_owned(), Value::String(role.clone()));
        }
        if let Some(model) = &message.model {
            value.insert("model".to_owned(), Value::String(model.clone()));
        }
        if let Some(reason) = &message.stop_reason {
            value.insert("stop_reason".to_owned(), Value::String(reason.clone()));
        }
        if let Some(sequence) = &message.stop_sequence {
            value.insert("stop_sequence".to_owned(), Value::String(sequence.clone()));
        }
        let mut content = Vec::new();
        for block in self.blocks.values() {
            if !block.stopped {
                return Err(V3AnthropicSseTreeError::BlockNotStopped(block.index));
            }
            let mut item = Map::new();
            match &block.kind {
                V3AnthropicSseBlockKind::Text => {
                    item.insert("type".to_owned(), Value::String("text".to_owned()));
                    item.insert("text".to_owned(), Value::String(block.text.clone()));
                }
                V3AnthropicSseBlockKind::Thinking => {
                    item.insert("type".to_owned(), Value::String("thinking".to_owned()));
                    item.insert("thinking".to_owned(), Value::String(block.thinking.clone()));
                    if let Some(signature) = &block.signature {
                        item.insert("signature".to_owned(), Value::String(signature.clone()));
                    }
                }
                V3AnthropicSseBlockKind::RedactedThinking => {
                    item.insert(
                        "type".to_owned(),
                        Value::String("redacted_thinking".to_owned()),
                    );
                    item.insert(
                        "data".to_owned(),
                        Value::String(block.redacted_data.clone().unwrap_or_default()),
                    );
                }
                V3AnthropicSseBlockKind::ToolUse | V3AnthropicSseBlockKind::ServerToolUse => {
                    let kind_name = match &block.kind {
                        V3AnthropicSseBlockKind::ServerToolUse => "server_tool_use",
                        _ => "tool_use",
                    };
                    item.insert("type".to_owned(), Value::String(kind_name.to_owned()));
                    if let Some(id) = &block.id {
                        item.insert("id".to_owned(), Value::String(id.clone()));
                    }
                    if let Some(name) = &block.name {
                        item.insert("name".to_owned(), Value::String(name.clone()));
                    }
                    let input = if !block.input_json.is_empty() {
                        serde_json::from_str(&block.input_json)
                            .map_err(|_| V3AnthropicSseTreeError::MalformedToolInput)?
                    } else if let Some(input) = block.input.clone() {
                        input
                    } else {
                        Value::Object(Map::new())
                    };
                    item.insert("input".to_owned(), input);
                }
                V3AnthropicSseBlockKind::WebSearchToolResult
                | V3AnthropicSseBlockKind::Extension(_) => {
                    item.insert(
                        "type".to_owned(),
                        Value::String(block_kind_name(&block.kind)),
                    );
                    if !block.text.is_empty()
                        && !block.extensions.iter().any(|ext| ext.name == "text")
                    {
                        item.insert("text".to_owned(), Value::String(block.text.clone()));
                    }
                }
            }
            for extension in &block.extensions {
                item.insert(extension.name.clone(), extension.value.clone());
            }
            content.push(Value::Object(item));
        }
        value.insert("content".to_owned(), Value::Array(content));
        if let Some(usage) = self.usage.clone().or_else(|| message.usage.clone()) {
            value.insert("usage".to_owned(), usage.to_value());
        }
        for extension in &message.extensions {
            value.insert(extension.name.clone(), extension.value.clone());
        }
        Ok(Value::Object(value))
    }
}

fn block_kind_name(kind: &V3AnthropicSseBlockKind) -> String {
    match kind {
        V3AnthropicSseBlockKind::Text => "text",
        V3AnthropicSseBlockKind::ToolUse => "tool_use",
        V3AnthropicSseBlockKind::Thinking => "thinking",
        V3AnthropicSseBlockKind::RedactedThinking => "redacted_thinking",
        V3AnthropicSseBlockKind::ServerToolUse => "server_tool_use",
        V3AnthropicSseBlockKind::WebSearchToolResult => "web_search_tool_result",
        V3AnthropicSseBlockKind::Extension(value) => value,
    }
    .to_owned()
}

impl V3AnthropicSseUsage {
    fn to_value(&self) -> Value {
        let mut value = Map::new();
        if let Some(tokens) = self.input_tokens {
            value.insert("input_tokens".to_owned(), Value::from(tokens));
        }
        if let Some(tokens) = self.output_tokens {
            value.insert("output_tokens".to_owned(), Value::from(tokens));
        }
        if let Some(tokens) = self.cache_read_input_tokens {
            value.insert("cache_read_input_tokens".to_owned(), Value::from(tokens));
        }
        if let Some(tokens) = self.cache_creation_input_tokens {
            value.insert(
                "cache_creation_input_tokens".to_owned(),
                Value::from(tokens),
            );
        }
        for extension in &self.extensions {
            value.insert(extension.name.clone(), extension.value.clone());
        }
        Value::Object(value)
    }
}

fn merge_usage(
    previous: Option<V3AnthropicSseUsage>,
    incoming: Option<V3AnthropicSseUsage>,
) -> Option<V3AnthropicSseUsage> {
    match (previous, incoming) {
        (None, None) => None,
        (Some(previous), None) => Some(previous),
        (None, Some(incoming)) => Some(incoming),
        (Some(mut previous), Some(incoming)) => {
            previous.input_tokens = incoming.input_tokens.or(previous.input_tokens);
            previous.output_tokens = incoming.output_tokens.or(previous.output_tokens);
            previous.cache_read_input_tokens = incoming
                .cache_read_input_tokens
                .or(previous.cache_read_input_tokens);
            previous.cache_creation_input_tokens = incoming
                .cache_creation_input_tokens
                .or(previous.cache_creation_input_tokens);
            previous.extensions.extend(incoming.extensions);
            Some(previous)
        }
    }
}

fn parse_message(value: &Value) -> Result<V3AnthropicSseMessage, V3AnthropicSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3AnthropicSseTreeError::MessageNotObject)?;
    Ok(V3AnthropicSseMessage {
        id: string(object, "id"),
        model: string(object, "model"),
        role: string(object, "role"),
        stop_reason: string(object, "stop_reason"),
        stop_sequence: string(object, "stop_sequence"),
        usage: object.get("usage").map(parse_usage).transpose()?,
        extensions: object_extensions(
            value,
            &[
                "id",
                "model",
                "type",
                "role",
                "content",
                "stop_reason",
                "stop_sequence",
                "usage",
            ],
        ),
    })
}

fn parse_usage(value: &Value) -> Result<V3AnthropicSseUsage, V3AnthropicSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3AnthropicSseTreeError::UsageNotObject)?;
    Ok(V3AnthropicSseUsage {
        input_tokens: u64_field(object, "input_tokens"),
        output_tokens: u64_field(object, "output_tokens"),
        cache_read_input_tokens: u64_field(object, "cache_read_input_tokens"),
        cache_creation_input_tokens: u64_field(object, "cache_creation_input_tokens"),
        extensions: object_extensions(
            value,
            &[
                "input_tokens",
                "output_tokens",
                "cache_read_input_tokens",
                "cache_creation_input_tokens",
            ],
        ),
    })
}

fn parse_block(
    index: usize,
    value: &Value,
) -> Result<V3AnthropicSseBlock, V3AnthropicSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3AnthropicSseTreeError::ContentBlockNotObject)?;
    let content_type = object
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(V3AnthropicSseTreeError::MissingContentBlockType(index))?;
    let kind = match content_type {
        "text" => V3AnthropicSseBlockKind::Text,
        "tool_use" => V3AnthropicSseBlockKind::ToolUse,
        "thinking" => V3AnthropicSseBlockKind::Thinking,
        "redacted_thinking" => V3AnthropicSseBlockKind::RedactedThinking,
        "server_tool_use" => V3AnthropicSseBlockKind::ServerToolUse,
        "web_search_tool_result" => V3AnthropicSseBlockKind::WebSearchToolResult,
        other => V3AnthropicSseBlockKind::Extension(other.to_owned()),
    };
    // Reasoning blocks carry provider-defined extension fields (for example
    // `cache_control`). They are business data a compatible target can carry,
    // so fields outside the block's native shape are preserved as opaque
    // extensions instead of rejecting the whole stream. Required reasoning
    // content stays a typed error in the canonical projection.
    let native_fields: &[&str] = match kind {
        V3AnthropicSseBlockKind::Text => &["type", "text"],
        V3AnthropicSseBlockKind::ToolUse | V3AnthropicSseBlockKind::ServerToolUse => {
            &["type", "id", "name", "input"]
        }
        V3AnthropicSseBlockKind::Thinking => &["type", "thinking", "signature"],
        V3AnthropicSseBlockKind::RedactedThinking => &["type", "data"],
        V3AnthropicSseBlockKind::WebSearchToolResult | V3AnthropicSseBlockKind::Extension(_) => {
            &["type"]
        }
    };
    Ok(V3AnthropicSseBlock {
        index,
        kind,
        id: string(object, "id"),
        name: string(object, "name"),
        text: string(object, "text").unwrap_or_default(),
        input_json: String::new(),
        input: object.get("input").cloned(),
        thinking: string(object, "thinking").unwrap_or_default(),
        signature: string(object, "signature"),
        redacted_data: string(object, "data"),
        stopped: false,
        extensions: object_extensions(value, native_fields),
    })
}

fn apply_delta(
    block: &mut V3AnthropicSseBlock,
    delta: &Value,
) -> Result<(), V3AnthropicSseTreeError> {
    let object = delta
        .as_object()
        .ok_or(V3AnthropicSseTreeError::DeltaNotObject)?;
    match object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "text_delta" => block.text.push_str(
            object
                .get("text")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::TextDeltaRequired)?,
        ),
        "input_json_delta" => block.input_json.push_str(
            object
                .get("partial_json")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::InputJsonFragmentRequired)?,
        ),
        "thinking_delta" => block.thinking.push_str(
            object
                .get("thinking")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::ThinkingDeltaRequired)?,
        ),
        "signature_delta" => {
            let signature = object
                .get("signature")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::SignatureDeltaRequired)?;
            block.signature = Some(signature.to_owned());
        }
        _delta_type => block.extensions.extend(object_extensions(delta, &["type"])),
    }
    Ok(())
}

fn string(object: &Map<String, Value>, field: &str) -> Option<String> {
    object.get(field).and_then(Value::as_str).map(str::to_owned)
}
fn u64_field(object: &Map<String, Value>, field: &str) -> Option<u64> {
    object.get(field).and_then(Value::as_u64)
}
fn object_extensions(value: &Value, known: &[&str]) -> Vec<V3AnthropicSseExtension> {
    value
        .as_object()
        .into_iter()
        .flat_map(|object| object.iter())
        .filter(|(key, _)| !known.contains(&key.as_str()))
        .map(|(name, value)| V3AnthropicSseExtension {
            name: name.clone(),
            value: value.clone(),
        })
        .collect()
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub(crate) enum V3AnthropicSseTreeError {
    #[error("Anthropic SSE event must be an object")]
    EventNotObject,
    #[error("Anthropic SSE event type is missing")]
    MissingEventType,
    #[error("Anthropic message_start requires a message object")]
    MessageRequired,
    #[error("Anthropic message must be an object")]
    MessageNotObject,
    #[error("Anthropic usage must be an object")]
    UsageNotObject,
    #[error("Anthropic content block must be an object")]
    ContentBlockNotObject,
    #[error("Anthropic delta must be an object")]
    DeltaNotObject,
    #[error("Anthropic stream requires message_start before content/message delta")]
    MessageStartRequired,
    #[error("Anthropic content block index is required")]
    IndexRequired,
    #[error("Anthropic content block {0} was not started")]
    BlockNotStarted(usize),
    #[error("Anthropic content block {0} was already stopped")]
    BlockAlreadyStopped(usize),
    #[error("Anthropic content block {0} ended without content_block_stop")]
    BlockNotStopped(usize),
    #[error("Anthropic content block {0} was started more than once")]
    DuplicateBlock(usize),
    #[error("Anthropic message_start repeated with different identity")]
    DuplicateMessageMismatch,
    #[error(
        "Anthropic provider event stream emitted duplicate message_start after content_block_start"
    )]
    DuplicateMessageAfterBlock,
    #[error("Anthropic tool input JSON is malformed")]
    MalformedToolInput,
    #[error("Anthropic stream emitted an event after message_stop")]
    EventAfterMessageStop,
    #[error("Anthropic content_block_start requires content_block")]
    ContentBlockRequired,
    #[error("Anthropic content_block_delta requires delta")]
    DeltaRequired,
    #[error("Anthropic text_delta requires text")]
    TextDeltaRequired,
    #[error("Anthropic input_json_delta requires partial_json fragment")]
    InputJsonFragmentRequired,
    #[error("Anthropic thinking_delta requires thinking")]
    ThinkingDeltaRequired,
    #[error("Anthropic signature_delta requires signature")]
    SignatureDeltaRequired,
    #[error("Anthropic content_block[{0}] is missing non-empty string type")]
    MissingContentBlockType(usize),
    #[error("Anthropic SSE stream received cross-protocol event '{0}'")]
    CrossProtocolEvent(String),
    #[error("Anthropic provider error: {0}")]
    ProviderError(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn indexed_blocks_accumulate_and_usage_replaces() {
        let mut state = V3AnthropicSseReducerState::default();
        for event in [
            json!({"type":"message_start","message":{"id":"m1","type":"message","role":"assistant","model":"claude","content":[],"usage":{"input_tokens":3}}}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1","name":"exec","input":{}}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"x\":"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"1}"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":1}}),
            json!({"type":"message_delta","delta":{},"usage":{"output_tokens":2}}),
        ] {
            state.apply_event(&event).unwrap();
        }
        assert_eq!(state.blocks[&1].input_json, "{\"x\":1}");
        assert_eq!(state.usage.as_ref().unwrap().output_tokens, Some(2));
    }

    #[test]
    fn signature_delta_before_block_start_is_ignored_as_compatibility_tail() {
        let mut state = V3AnthropicSseReducerState::default();
        state
            .apply_event(&json!({
                "type":"message_start",
                "message":{"id":"m1","role":"assistant","content":[]}
            }))
            .unwrap();
        state
            .apply_event(&json!({
                "type":"content_block_delta",
                "index":0,
                "delta":{"type":"signature_delta","signature":"sig"}
            }))
            .unwrap();
        assert!(state.blocks.is_empty());
    }

    #[test]
    fn text_and_thinking_delta_before_block_start_create_compatibility_block() {
        let mut state = V3AnthropicSseReducerState::default();
        state
            .apply_event(&json!({
                "type":"message_start",
                "message":{"id":"m1","role":"assistant","content":[]}
            }))
            .unwrap();
        state
            .apply_event(&json!({
                "type":"content_block_delta",
                "index":0,
                "delta":{"type":"thinking_delta","thinking":"working"}
            }))
            .unwrap();
        assert_eq!(state.blocks[&0].thinking, "working");
        assert!(matches!(
            state.blocks[&0].kind,
            V3AnthropicSseBlockKind::Thinking
        ));
    }
    #[test]
    fn lifecycle_and_error_are_explicit() {
        let mut state = V3AnthropicSseReducerState::default();
        assert!(state.apply_event(&json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"x"}})).is_err());
        state.apply_event(&json!({"type":"message_start","message":{"id":"m","type":"message","role":"assistant","content":[]}})).unwrap();
        assert!(matches!(
            state.apply_event(&json!({"type":"error","error":{"message":"bad"}})),
            Err(V3AnthropicSseTreeError::ProviderError(_))
        ));
        assert_eq!(
            state.phase.terminal_kind(),
            Some(crate::hub_v1::sse_terminal_fsm::V3UpstreamSseTerminalKind::Failed)
        );
    }

    #[test]
    fn missing_content_block_type_and_cross_protocol_event_are_rejected() {
        let mut missing_type_state = V3AnthropicSseReducerState::default();
        missing_type_state
            .apply_event(&json!({
                "type": "message_start",
                "message": {"id": "m1", "type": "message", "role": "assistant", "content": []}
            }))
            .unwrap();
        missing_type_state
            .apply_event(&json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": {"type": "text", "text": "valid"}
            }))
            .unwrap();
        let err = missing_type_state
            .apply_event(&json!({
                "type": "content_block_start",
                "index": 1,
                "content_block": {"text": "missing type"}
            }))
            .expect_err("content_block without non-empty string type must fail SSE reducer");
        assert!(matches!(
            err,
            V3AnthropicSseTreeError::MissingContentBlockType(1)
        ));

        let cross_err = missing_type_state
            .apply_event(&json!({
                "type": "response.output_text.delta",
                "delta": "foreign frame"
            }))
            .expect_err("cross-protocol response.* event must fail Anthropic SSE reducer");
        assert!(matches!(
            cross_err,
            V3AnthropicSseTreeError::CrossProtocolEvent(_)
        ));
    }

    #[test]
    fn server_tool_use_web_search_and_extension_blocks_preserve_fields_without_fake_text() {
        let mut state = V3AnthropicSseReducerState::default();
        let events = [
            json!({
                "type": "message_start",
                "message": {"id": "msg_ws_1", "type": "message", "role": "assistant", "content": []}
            }),
            json!({
                "type": "content_block_start",
                "index": 0,
                "content_block": {
                    "type": "server_tool_use",
                    "id": "srvtoolu_1",
                    "name": "web_search",
                    "input": {}
                }
            }),
            json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": {"type": "input_json_delta", "partial_json": "{\"query\":\"rust proxy\"}"}
            }),
            json!({"type": "content_block_stop", "index": 0}),
            json!({
                "type": "content_block_start",
                "index": 1,
                "content_block": {
                    "type": "web_search_tool_result",
                    "tool_use_id": "srvtoolu_1",
                    "content": [{"type": "web_search_result", "url": "https://example.com"}]
                }
            }),
            json!({"type": "content_block_stop", "index": 1}),
            json!({
                "type": "content_block_start",
                "index": 2,
                "content_block": {
                    "type": "container_upload",
                    "id": "cu_1",
                    "name": "artifact",
                    "input": {"path": "/tmp/a.txt"},
                    "file_id": "file_123"
                }
            }),
            json!({"type": "content_block_stop", "index": 2}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
            json!({"type": "message_stop"}),
        ];
        for event in &events {
            state.apply_event(event).unwrap();
        }
        let message = state.to_message_value().unwrap();
        let content = message["content"].as_array().unwrap();
        assert_eq!(content.len(), 3);
        assert_eq!(
            content[0],
            json!({
                "type": "server_tool_use",
                "id": "srvtoolu_1",
                "name": "web_search",
                "input": {"query": "rust proxy"}
            })
        );
        assert_eq!(
            content[1],
            json!({
                "type": "web_search_tool_result",
                "tool_use_id": "srvtoolu_1",
                "content": [{"type": "web_search_result", "url": "https://example.com"}]
            })
        );
        assert_eq!(
            content[2],
            json!({
                "type": "container_upload",
                "id": "cu_1",
                "name": "artifact",
                "input": {"path": "/tmp/a.txt"},
                "file_id": "file_123"
            })
        );
    }
}
