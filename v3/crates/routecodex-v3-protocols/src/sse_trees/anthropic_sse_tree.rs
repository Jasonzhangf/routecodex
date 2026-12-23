use crate::sse_trees::sse_table_engine::{
    collect_extensions_from_value, insert_extensions, insert_opt_str, insert_opt_u64, json_str,
    json_u64, json_usize, lookup_sse_event_row, SseEventTableRow, V3SseExtension,
};
use crate::sse_trees::sse_terminal_fsm::{
    apply_upstream_sse_transition, evaluate_upstream_sse_transition, V3UpstreamSseOpContext,
    V3UpstreamSseProtocol, V3UpstreamSseStreamOp, V3UpstreamSseStreamPhase,
    V3UpstreamSseTerminalKind,
};
use routecodex_v3_config::table_fsm;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use thiserror::Error;

pub type V3AnthropicSseExtension = V3SseExtension;

#[derive(Clone, Copy)]
enum AnthropicSseEventAction {
    Ping,
    MessageStart,
    BlockStart,
    BlockDelta,
    BlockStop,
    MessageDelta,
    MessageStop,
    Error,
}

// @table:decisions object=AnthropicSseEvent module=anthropic-sse
const ANTHROPIC_SSE_EVENT_TABLE: &[SseEventTableRow<AnthropicSseEventAction>] = &[
    SseEventTableRow {
        event_type: "ping",
        fsm_op: V3UpstreamSseStreamOp::ReceivePing,
        terminal_kind: None,
        action: AnthropicSseEventAction::Ping,
    },
    SseEventTableRow {
        event_type: "message_start",
        fsm_op: V3UpstreamSseStreamOp::ReceiveStart,
        terminal_kind: None,
        action: AnthropicSseEventAction::MessageStart,
    },
    SseEventTableRow {
        event_type: "content_block_start",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: AnthropicSseEventAction::BlockStart,
    },
    SseEventTableRow {
        event_type: "content_block_delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: AnthropicSseEventAction::BlockDelta,
    },
    SseEventTableRow {
        event_type: "content_block_stop",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: AnthropicSseEventAction::BlockStop,
    },
    SseEventTableRow {
        event_type: "message_delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: AnthropicSseEventAction::MessageDelta,
    },
    SseEventTableRow {
        event_type: "message_stop",
        fsm_op: V3UpstreamSseStreamOp::ObserveTerminal,
        terminal_kind: Some(V3UpstreamSseTerminalKind::Completed),
        action: AnthropicSseEventAction::MessageStop,
    },
    SseEventTableRow {
        event_type: "error",
        fsm_op: V3UpstreamSseStreamOp::ObserveTerminal,
        terminal_kind: Some(V3UpstreamSseTerminalKind::Failed),
        action: AnthropicSseEventAction::Error,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicSseProtocolMetadata {
    pub event_type: String,
    pub index: Option<usize>,
    pub message_id: Option<String>,
    pub sequence_number: Option<u64>,
}

impl V3AnthropicSseProtocolMetadata {
    pub fn from_event(event: &Value) -> Result<Self, V3AnthropicSseTreeError> {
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
            index: json_usize(object, "index"),
            message_id: json_str(object, "message_id").or_else(|| {
                object
                    .get("message")
                    .and_then(|message| message.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }),
            sequence_number: json_u64(object, "sequence_number"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicSseUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
    pub extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicSseMessage {
    pub id: Option<String>,
    pub model: Option<String>,
    pub role: Option<String>,
    pub stop_reason: Option<String>,
    pub stop_sequence: Option<String>,
    pub usage: Option<V3AnthropicSseUsage>,
    pub extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3AnthropicSseBlockKind {
    Text,
    ToolUse,
    Thinking,
    RedactedThinking,
    ServerToolUse,
    WebSearchToolResult,
    Extension(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicSseBlock {
    pub index: usize,
    pub kind: V3AnthropicSseBlockKind,
    pub id: Option<String>,
    pub name: Option<String>,
    pub text: String,
    pub input_json: String,
    pub input: Option<Value>,
    pub thinking: String,
    pub signature: Option<String>,
    pub redacted_data: Option<String>,
    pub stopped: bool,
    pub extensions: Vec<V3AnthropicSseExtension>,
}

#[derive(Debug, Default, Clone)]
pub struct V3AnthropicSseReducerState {
    pub message: Option<V3AnthropicSseMessage>,
    pub blocks: BTreeMap<usize, V3AnthropicSseBlock>,
    pub usage: Option<V3AnthropicSseUsage>,
    pub phase: crate::sse_trees::sse_terminal_fsm::V3UpstreamSseStreamPhase,
    pub extensions: Vec<V3AnthropicSseExtension>,
}

use super::anthropic_stopped_delta_policy::StoppedBlockDeltaAction;

fn classify_stopped_block_delta(
    block_kind: &V3AnthropicSseBlockKind,
    delta_type: &str,
    is_empty_payload: bool,
) -> StoppedBlockDeltaAction {
    super::anthropic_stopped_delta_policy::classify_stopped_block_delta(
        block_kind,
        delta_type,
        is_empty_payload,
    )
}

impl V3AnthropicSseReducerState {
    pub fn is_message_stop(&self) -> bool {
        matches!(
            self.phase.terminal_kind(),
            Some(crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind::Completed)
        )
    }

    pub fn apply_event(&mut self, event: &Value) -> Result<(), V3AnthropicSseTreeError> {
        let protocol = V3AnthropicSseProtocolMetadata::from_event(event)?;
        let row = lookup_sse_event_row(ANTHROPIC_SSE_EVENT_TABLE, &protocol.event_type);
        let (op, observed_terminal) = match row {
            Some(row) => (row.fsm_op, row.terminal_kind),
            None if self.phase.is_terminal() => (V3UpstreamSseStreamOp::ReceiveDelta, None),
            None => (V3UpstreamSseStreamOp::ReceivePing, None),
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
        match row.map(|r| r.action) {
            Some(AnthropicSseEventAction::Ping) => {}
            Some(AnthropicSseEventAction::Error) => {
                self.phase = apply_upstream_sse_transition(self.phase, &plan);
                return Err(V3AnthropicSseTreeError::ProviderError(
                    event
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Anthropic stream error")
                        .to_owned(),
                ));
            }
            Some(AnthropicSseEventAction::MessageStart) => self.apply_message_start(event)?,
            Some(AnthropicSseEventAction::BlockStart) => {
                self.apply_block_start(&protocol, event)?
            }
            Some(AnthropicSseEventAction::BlockDelta) => {
                self.apply_block_delta(&protocol, event)?
            }
            Some(AnthropicSseEventAction::BlockStop) => self.apply_block_stop(&protocol)?,
            Some(AnthropicSseEventAction::MessageDelta) => self.apply_message_delta(event)?,
            Some(AnthropicSseEventAction::MessageStop) => {
                for block in self.blocks.values_mut() {
                    if block_kind_stops_on_message_stop(&block.kind) {
                        block.stopped = true;
                    }
                }
            }
            None if protocol.event_type.starts_with("response.") => {
                return Err(V3AnthropicSseTreeError::CrossProtocolEvent(
                    protocol.event_type,
                ));
            }
            None => {
                self.extensions.extend(collect_extensions_from_value(
                    event,
                    &["type", "index", "message_id", "sequence_number"],
                ));
            }
        }
        self.phase = apply_upstream_sse_transition(self.phase, &plan);
        Ok(())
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
            let delta_type = event.pointer("/delta/type").and_then(Value::as_str);
            let kind =
                routecodex_v3_config::table_fsm::select(ANTHROPIC_DELTA_BLOCK_START_KINDS, |row| {
                    Some(row.0) == delta_type
                })
                .map(|row| row.1.clone());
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
        let is_stopped = self.blocks.get(&index).is_some_and(|block| block.stopped);
        if is_stopped {
            let delta = event
                .get("delta")
                .ok_or(V3AnthropicSseTreeError::DeltaRequired)?;
            let delta_obj = delta
                .as_object()
                .ok_or(V3AnthropicSseTreeError::DeltaNotObject)?;
            let delta_type = delta_obj
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let is_empty_payload = routecodex_v3_config::table_fsm::select(
                ANTHROPIC_DELTA_EMPTY_PAYLOAD_FIELDS,
                |row| row.0 == delta_type,
            )
            .is_some_and(|row| delta_obj.get(row.1).and_then(Value::as_str) == Some(""));
            let block_kind = self.blocks[&index].kind.clone();
            return match classify_stopped_block_delta(&block_kind, delta_type, is_empty_payload) {
                StoppedBlockDeltaAction::Ignore => Ok(()),
                StoppedBlockDeltaAction::ApplyInPlace => {
                    let block = self
                        .blocks
                        .get_mut(&index)
                        .ok_or(V3AnthropicSseTreeError::BlockNotStarted(index))?;
                    apply_delta(block, delta)
                }
                StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(kind) => {
                    let next_index = self.blocks.keys().next_back().map_or(0, |k| k + 1);
                    let mut synthetic = V3AnthropicSseBlock {
                        index: next_index,
                        kind,
                        id: None,
                        name: None,
                        text: String::new(),
                        input_json: String::new(),
                        input: None,
                        thinking: String::new(),
                        signature: None,
                        redacted_data: None,
                        stopped: true,
                        extensions: Vec::new(),
                    };
                    apply_delta(&mut synthetic, delta)?;
                    self.blocks.insert(next_index, synthetic);
                    Ok(())
                }
                StoppedBlockDeltaAction::Reject => {
                    Err(V3AnthropicSseTreeError::BlockAlreadyStopped(index))
                }
            };
        }
        let block = self
            .blocks
            .get_mut(&index)
            .ok_or(V3AnthropicSseTreeError::BlockNotStarted(index))?;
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
        (!matches!(self.phase, V3UpstreamSseStreamPhase::AwaitingStart))
            .then_some(())
            .ok_or(V3AnthropicSseTreeError::MessageStartRequired)
    }

    pub fn to_message_value(&self) -> Result<Value, V3AnthropicSseTreeError> {
        let message = self
            .message
            .as_ref()
            .ok_or(V3AnthropicSseTreeError::MessageStartRequired)?;
        let mut value = Map::new();
        insert_opt_str(&mut value, "id", &message.id);
        value.insert("type".to_owned(), Value::String("message".to_owned()));
        insert_opt_str(&mut value, "role", &message.role);
        insert_opt_str(&mut value, "model", &message.model);
        insert_opt_str(&mut value, "stop_reason", &message.stop_reason);
        insert_opt_str(&mut value, "stop_sequence", &message.stop_sequence);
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
    table_fsm::select(ANTHROPIC_BLOCK_KINDS, |row| {
        std::mem::discriminant(&row.1) == std::mem::discriminant(kind)
    })
    .map(|row| row.0.to_owned())
    .unwrap_or_else(|| match kind {
        V3AnthropicSseBlockKind::Extension(value) => value.to_owned(),
        _ => String::new(),
    })
}

fn block_kind_stops_on_message_stop(kind: &V3AnthropicSseBlockKind) -> bool {
    table_fsm::select(ANTHROPIC_BLOCK_KINDS, |row| {
        std::mem::discriminant(&row.1) == std::mem::discriminant(kind)
    })
    .is_some_and(|row| row.2)
}

impl V3AnthropicSseUsage {
    fn to_value(&self) -> Value {
        let mut value = Map::new();
        insert_opt_u64(&mut value, "input_tokens", self.input_tokens);
        insert_opt_u64(&mut value, "output_tokens", self.output_tokens);
        insert_opt_u64(
            &mut value,
            "cache_read_input_tokens",
            self.cache_read_input_tokens,
        );
        insert_opt_u64(
            &mut value,
            "cache_creation_input_tokens",
            self.cache_creation_input_tokens,
        );
        insert_extensions(&mut value, &self.extensions);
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
        id: json_str(object, "id"),
        model: json_str(object, "model"),
        role: json_str(object, "role"),
        stop_reason: json_str(object, "stop_reason"),
        stop_sequence: json_str(object, "stop_sequence"),
        usage: object.get("usage").map(parse_usage).transpose()?,
        extensions: collect_extensions_from_value(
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
        input_tokens: json_u64(object, "input_tokens"),
        output_tokens: json_u64(object, "output_tokens"),
        cache_read_input_tokens: json_u64(object, "cache_read_input_tokens"),
        cache_creation_input_tokens: json_u64(object, "cache_creation_input_tokens"),
        extensions: collect_extensions_from_value(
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

// @table:decisions object=AnthropicSseBlockKind module=anthropic-sse
// Columns: wire type, block kind, stops when message_stop arrives.
const ANTHROPIC_BLOCK_KINDS: &[(&str, V3AnthropicSseBlockKind, bool)] = &[
    ("text", V3AnthropicSseBlockKind::Text, true),
    ("tool_use", V3AnthropicSseBlockKind::ToolUse, false),
    ("thinking", V3AnthropicSseBlockKind::Thinking, true),
    (
        "redacted_thinking",
        V3AnthropicSseBlockKind::RedactedThinking,
        true,
    ),
    (
        "server_tool_use",
        V3AnthropicSseBlockKind::ServerToolUse,
        false,
    ),
    (
        "web_search_tool_result",
        V3AnthropicSseBlockKind::WebSearchToolResult,
        false,
    ),
];

// @table:decisions object=AnthropicDeltaBlockStartKind module=anthropic-sse
const ANTHROPIC_DELTA_BLOCK_START_KINDS: &[(&str, V3AnthropicSseBlockKind)] = &[
    ("thinking_delta", V3AnthropicSseBlockKind::Thinking),
    ("text_delta", V3AnthropicSseBlockKind::Text),
];

// @table:decisions object=AnthropicDeltaEmptyPayloadField module=anthropic-sse
const ANTHROPIC_DELTA_EMPTY_PAYLOAD_FIELDS: &[(&str, &str)] = &[
    ("text_delta", "text"),
    ("thinking_delta", "thinking"),
    ("input_json_delta", "partial_json"),
];

// @table:decisions object=AnthropicBlockNativeField module=anthropic-sse
const ANTHROPIC_BLOCK_NATIVE_FIELDS: &[(V3AnthropicSseBlockKind, &[&str])] = &[
    (V3AnthropicSseBlockKind::Text, &["type", "text"]),
    (
        V3AnthropicSseBlockKind::ToolUse,
        &["type", "id", "name", "input"],
    ),
    (
        V3AnthropicSseBlockKind::ServerToolUse,
        &["type", "id", "name", "input"],
    ),
    (
        V3AnthropicSseBlockKind::Thinking,
        &["type", "thinking", "signature"],
    ),
    (V3AnthropicSseBlockKind::RedactedThinking, &["type", "data"]),
    (V3AnthropicSseBlockKind::WebSearchToolResult, &["type"]),
];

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
    let kind =
        routecodex_v3_config::table_fsm::select(ANTHROPIC_BLOCK_KINDS, |row| row.0 == content_type)
            .map(|row| row.1.clone())
            .unwrap_or_else(|| V3AnthropicSseBlockKind::Extension(content_type.to_owned()));
    // Reasoning blocks carry provider-defined extension fields (for example
    // `cache_control`). They are business data a compatible target can carry,
    // so fields outside the block's native shape are preserved as opaque
    // extensions instead of rejecting the whole stream. Required reasoning
    // content stays a typed error in the canonical projection.
    let native_fields: &[&str] = table_fsm::select(ANTHROPIC_BLOCK_NATIVE_FIELDS, |row| {
        std::mem::discriminant(&row.0) == std::mem::discriminant(&kind)
    })
    .map(|row| row.1)
    .unwrap_or(&["type"]);
    Ok(V3AnthropicSseBlock {
        index,
        kind,
        id: json_str(object, "id"),
        name: json_str(object, "name"),
        text: json_str(object, "text").unwrap_or_default(),
        input_json: String::new(),
        input: object.get("input").cloned(),
        thinking: json_str(object, "thinking").unwrap_or_default(),
        signature: json_str(object, "signature"),
        redacted_data: json_str(object, "data"),
        stopped: false,
        extensions: collect_extensions_from_value(value, native_fields),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnthropicDeltaKind {
    Text,
    InputJson,
    Thinking,
    Signature,
}

// @table:decisions object=AnthropicDeltaProjector module=anthropic-sse
const ANTHROPIC_DELTA_RULES: &[(&str, AnthropicDeltaKind)] = &[
    ("text_delta", AnthropicDeltaKind::Text),
    ("input_json_delta", AnthropicDeltaKind::InputJson),
    ("thinking_delta", AnthropicDeltaKind::Thinking),
    ("signature_delta", AnthropicDeltaKind::Signature),
];

fn project_anthropic_delta(
    block: &mut V3AnthropicSseBlock,
    object: &Map<String, Value>,
    kind: AnthropicDeltaKind,
) -> Result<(), V3AnthropicSseTreeError> {
    match kind {
        AnthropicDeltaKind::Text => {
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::TextDeltaRequired)?;
            block.text.push_str(text);
        }
        AnthropicDeltaKind::InputJson => {
            let partial_json = object
                .get("partial_json")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::InputJsonFragmentRequired)?;
            block.input_json.push_str(partial_json);
        }
        AnthropicDeltaKind::Thinking => {
            let thinking = object
                .get("thinking")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::ThinkingDeltaRequired)?;
            block.thinking.push_str(thinking);
        }
        AnthropicDeltaKind::Signature => {
            let signature = object
                .get("signature")
                .and_then(Value::as_str)
                .ok_or(V3AnthropicSseTreeError::SignatureDeltaRequired)?;
            block.signature = Some(signature.to_owned());
        }
    }
    Ok(())
}

fn apply_delta(
    block: &mut V3AnthropicSseBlock,
    delta: &Value,
) -> Result<(), V3AnthropicSseTreeError> {
    let object = delta
        .as_object()
        .ok_or(V3AnthropicSseTreeError::DeltaNotObject)?;
    let delta_type = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let rule = table_fsm::select(ANTHROPIC_DELTA_RULES, |(row_type, _)| {
        *row_type == delta_type
    });
    match rule {
        Some((_, kind)) => project_anthropic_delta(block, object, *kind),
        None => {
            block
                .extensions
                .extend(collect_extensions_from_value(delta, &["type"]));
            Ok(())
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum V3AnthropicSseTreeError {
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
            Some(crate::sse_trees::sse_terminal_fsm::V3UpstreamSseTerminalKind::Failed)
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

    #[test]
    fn signature_delta_after_stopped_thinking_block_is_preserved() {
        let mut state = V3AnthropicSseReducerState::default();
        for event in [
            json!({"type": "message_start", "message": {"id": "msg_sig", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "reason"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "signature_delta", "signature": "sig_late"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
            json!({"type": "message_stop"}),
        ] {
            state.apply_event(&event).unwrap();
        }
        let message = state.to_message_value().unwrap();
        assert_eq!(message["content"][0]["thinking"], "reason");
        assert_eq!(message["content"][0]["signature"], "sig_late");
    }

    #[test]
    fn empty_text_delta_after_stop_is_ignored() {
        let mut state = V3AnthropicSseReducerState::default();
        for event in [
            json!({"type": "message_start", "message": {"id": "msg_empty", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": "hello"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": ""}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
            json!({"type": "message_stop"}),
        ] {
            state.apply_event(&event).unwrap();
        }
        let message = state.to_message_value().unwrap();
        assert_eq!(
            message["content"],
            json!([{"type": "text", "text": "hello"}])
        );
    }

    #[test]
    fn text_delta_after_stopped_thinking_block_preserves_both_blocks() {
        let mut state = V3AnthropicSseReducerState::default();
        for event in [
            json!({"type": "message_start", "message": {"id": "msg_mix", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "thinking", "thinking": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "step 1"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "answer"}}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}}),
            json!({"type": "message_stop"}),
        ] {
            state.apply_event(&event).unwrap();
        }
        let message = state.to_message_value().unwrap();
        let content = message["content"].as_array().unwrap();
        assert_eq!(content.len(), 2);
        assert_eq!(content[0]["type"], "thinking");
        assert_eq!(content[0]["thinking"], "step 1");
        assert_eq!(content[1]["type"], "text");
        assert_eq!(content[1]["text"], "answer");
    }

    #[test]
    fn input_json_delta_after_stopped_tool_use_block_is_rejected() {
        let mut state = V3AnthropicSseReducerState::default();
        for event in [
            json!({"type": "message_start", "message": {"id": "msg_tool", "type": "message", "role": "assistant", "content": []}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "tu_1", "name": "lookup", "input": {}}}),
            json!({"type": "content_block_stop", "index": 0}),
        ] {
            state.apply_event(&event).unwrap();
        }
        let err = state
            .apply_event(&json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": "{\"a\":1}"}}))
            .unwrap_err();
        assert!(
            matches!(err, V3AnthropicSseTreeError::BlockAlreadyStopped(0)),
            "{err:?}"
        );
    }
}
