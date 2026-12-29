//! Anthropic Messages SSE event reducer backed by `ProtocolIrEngine` event classification.
use crate::anthropic_stopped_delta::{classify_stopped_block_delta, StoppedBlockDeltaAction};
use crate::engine::ProtocolIrEngine;
use crate::hooks::HookRegistry;
use crate::model::StreamEvent;
use crate::registry::ProtocolRegistry;
use crate::types::ProtocolId;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicSseExtension {
    pub name: String,
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnthropicSseEventAction {
    Ping,
    MessageStart,
    BlockStart,
    BlockDelta,
    BlockStop,
    MessageDelta,
    MessageStop,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamOp {
    Start,
    Delta,
    Ping,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnthropicSseTerminalKind {
    Completed,
    Failed,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum AnthropicSsePhase {
    #[default]
    AwaitingStart,
    Streaming,
    Terminal(AnthropicSseTerminalKind),
}

impl AnthropicSsePhase {
    fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal(_))
    }

    #[cfg(test)]
    fn terminal_kind(self) -> Option<AnthropicSseTerminalKind> {
        match self {
            Self::Terminal(kind) => Some(kind),
            Self::AwaitingStart | Self::Streaming => None,
        }
    }
}

use AnthropicSseEventAction as A;
use AnthropicSseTerminalKind as Term;
use StreamOp as Op;

type AnthropicEventRow = (&'static str, StreamOp, Option<Term>, A);

const fn row(
    event_type: &'static str,
    stream_op: StreamOp,
    terminal_kind: Option<Term>,
    action: AnthropicSseEventAction,
) -> AnthropicEventRow {
    (event_type, stream_op, terminal_kind, action)
}

const ANTHROPIC_SSE_EVENT_TABLE: &[AnthropicEventRow] = &[
    row("ping", Op::Ping, None, A::Ping),
    row("message_start", Op::Start, None, A::MessageStart),
    row("content_block_start", Op::Delta, None, A::BlockStart),
    row("content_block_delta", Op::Delta, None, A::BlockDelta),
    row("content_block_stop", Op::Delta, None, A::BlockStop),
    row("message_delta", Op::Delta, None, A::MessageDelta),
    row(
        "message_stop",
        Op::Terminal,
        Some(Term::Completed),
        A::MessageStop,
    ),
    row("error", Op::Terminal, Some(Term::Failed), A::Error),
];

struct EmbeddedEngine {
    hooks: HookRegistry,
    registry: ProtocolRegistry,
}

fn embedded_engine() -> Option<&'static EmbeddedEngine> {
    static INSTANCE: OnceLock<Option<EmbeddedEngine>> = OnceLock::new();
    INSTANCE
        .get_or_init(|| {
            let hooks = HookRegistry::new();
            let registry = ProtocolRegistry::load_embedded(&hooks).ok()?;
            Some(EmbeddedEngine { hooks, registry })
        })
        .as_ref()
}

pub(crate) fn classified_stream_event(event: &Value) -> Option<StreamEvent> {
    let state = embedded_engine()?;
    let bytes = serde_json::to_vec(event).ok()?;
    let engine = ProtocolIrEngine::new(&state.registry, &state.hooks);
    engine
        .decode_stream_event(ProtocolId::Anthropic, &bytes)
        .ok()
        .map(|outcome| outcome.value.event)
}

pub(crate) fn action_from_stream_event(event: &StreamEvent) -> Option<AnthropicSseEventAction> {
    match event {
        StreamEvent::ResponseStarted { .. } => Some(AnthropicSseEventAction::MessageStart),
        StreamEvent::ItemAdded { .. } => Some(AnthropicSseEventAction::BlockStart),
        StreamEvent::ContentDelta { .. }
        | StreamEvent::ReasoningDelta { .. }
        | StreamEvent::ToolCallDelta { .. } => Some(AnthropicSseEventAction::BlockDelta),
        StreamEvent::ItemDone { .. } => Some(AnthropicSseEventAction::BlockStop),
        StreamEvent::ResponseCompleted { .. } => Some(AnthropicSseEventAction::MessageDelta),
        StreamEvent::Error { .. } => Some(AnthropicSseEventAction::Error),
        StreamEvent::Extension { kind, .. } => lookup_sse_event_row(kind).map(|row| row.3),
        StreamEvent::Usage { .. } => None,
    }
}

fn lookup_sse_event_row(event_type: &str) -> Option<AnthropicEventRow> {
    ANTHROPIC_SSE_EVENT_TABLE
        .iter()
        .copied()
        .find(|row| row.0 == event_type)
}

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
            index: object
                .get("index")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok()),
            message_id: json_str(object, "message_id").or_else(|| {
                event
                    .pointer("/message/id")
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

impl V3AnthropicSseBlock {
    fn empty(index: usize, kind: V3AnthropicSseBlockKind, stopped: bool) -> Self {
        Self {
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
            stopped,
            extensions: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct V3AnthropicSseReducerState {
    pub message: Option<V3AnthropicSseMessage>,
    pub blocks: BTreeMap<usize, V3AnthropicSseBlock>,
    pub usage: Option<V3AnthropicSseUsage>,
    phase: AnthropicSsePhase,
    pub extensions: Vec<V3AnthropicSseExtension>,
}

impl V3AnthropicSseReducerState {
    pub fn is_message_stop(&self) -> bool {
        matches!(
            self.phase,
            AnthropicSsePhase::Terminal(AnthropicSseTerminalKind::Completed)
        )
    }

    pub fn apply_event(&mut self, event: &Value) -> Result<(), V3AnthropicSseTreeError> {
        let protocol = V3AnthropicSseProtocolMetadata::from_event(event)?;
        let row = lookup_sse_event_row(&protocol.event_type);
        let (stream_op, observed_terminal) = match row {
            Some((_, stream_op, terminal_kind, _)) => (stream_op, terminal_kind),
            None if self.phase.is_terminal() => (StreamOp::Delta, None),
            None => (StreamOp::Ping, None),
        };
        let classified = classified_stream_event(event);
        let action = classified
            .as_ref()
            .and_then(action_from_stream_event)
            .or_else(|| row.map(|row| row.3))
            .unwrap_or(AnthropicSseEventAction::Ping);
        let next_phase = evaluate_phase_transition(self.phase, stream_op, observed_terminal)
            .map_err(|_| {
                if self.phase.is_terminal() {
                    V3AnthropicSseTreeError::EventAfterMessageStop
                } else {
                    V3AnthropicSseTreeError::MessageStartRequired
                }
            })?;
        match action {
            AnthropicSseEventAction::Ping => {}
            AnthropicSseEventAction::Error => {
                self.phase = next_phase;
                return Err(V3AnthropicSseTreeError::ProviderError(
                    event
                        .pointer("/error/message")
                        .and_then(Value::as_str)
                        .unwrap_or("Anthropic stream error")
                        .to_owned(),
                ));
            }
            AnthropicSseEventAction::MessageStart => self.apply_message_start(event)?,
            AnthropicSseEventAction::BlockStart => self.apply_block_start(&protocol, event)?,
            AnthropicSseEventAction::BlockDelta => self.apply_block_delta(&protocol, event)?,
            AnthropicSseEventAction::BlockStop => self.apply_block_stop(&protocol)?,
            AnthropicSseEventAction::MessageDelta => self.apply_message_delta(event)?,
            AnthropicSseEventAction::MessageStop => {
                for block in self.blocks.values_mut() {
                    if block_kind_stops_on_message_stop(&block.kind) {
                        block.stopped = true;
                    }
                }
            }
        }
        if matches!(action, AnthropicSseEventAction::Ping)
            && row.is_none()
            && protocol.event_type.starts_with("response.")
        {
            return Err(V3AnthropicSseTreeError::CrossProtocolEvent(
                protocol.event_type,
            ));
        }
        if row.is_none()
            && !protocol.event_type.starts_with("response.")
            && action == AnthropicSseEventAction::Ping
            && !matches!(
                classified,
                Some(StreamEvent::Extension { kind, .. }) if kind == "ping"
            )
        {
            self.extensions.extend(collect_extensions_from_value(
                event,
                &["type", "index", "message_id", "sequence_number"],
            ));
        }
        self.phase = next_phase;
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

    fn protocol_index(
        &self,
        protocol: &V3AnthropicSseProtocolMetadata,
    ) -> Result<usize, V3AnthropicSseTreeError> {
        self.require_started()?;
        protocol.index.ok_or(V3AnthropicSseTreeError::IndexRequired)
    }

    fn apply_block_start(
        &mut self,
        protocol: &V3AnthropicSseProtocolMetadata,
        event: &Value,
    ) -> Result<(), V3AnthropicSseTreeError> {
        let index = self.protocol_index(protocol)?;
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
        let index = self.protocol_index(protocol)?;
        // Some Anthropic-compatible gateways emit a reasoning signature before
        // the corresponding content_block_start. It carries no standalone
        // business content; consume it without inventing a block, then keep
        // strict ordering for every delta that carries content.
        if !self.blocks.contains_key(&index)
            && event.pointer("/delta/type").and_then(Value::as_str) == Some("signature_delta")
        {
            return Ok(());
        }
        if let std::collections::btree_map::Entry::Vacant(entry) = self.blocks.entry(index) {
            let delta_type = event.pointer("/delta/type").and_then(Value::as_str);
            let kind = ANTHROPIC_DELTA_BLOCK_START_KINDS
                .iter()
                .find(|(row_type, _)| Some(*row_type) == delta_type)
                .map(|(_, kind)| kind.clone());
            if let Some(kind) = kind {
                entry.insert(V3AnthropicSseBlock::empty(index, kind, false));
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
            let is_empty_payload = ANTHROPIC_DELTA_FIELD_TABLE
                .iter()
                .find(|(row_type, _, _)| *row_type == delta_type)
                .is_some_and(|(_, field, empty_allowed)| {
                    *empty_allowed && delta_obj.get(*field).and_then(Value::as_str) == Some("")
                });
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
                    let mut synthetic = V3AnthropicSseBlock::empty(next_index, kind, true);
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
        let index = self.protocol_index(protocol)?;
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
        (!matches!(self.phase, AnthropicSsePhase::AwaitingStart))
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
            item.insert(
                "type".to_owned(),
                Value::String(block_kind_name(&block.kind)),
            );
            match &block.kind {
                V3AnthropicSseBlockKind::Text => {
                    item.insert("text".to_owned(), Value::String(block.text.clone()));
                }
                V3AnthropicSseBlockKind::Thinking => {
                    item.insert("thinking".to_owned(), Value::String(block.thinking.clone()));
                    if let Some(signature) = &block.signature {
                        item.insert("signature".to_owned(), Value::String(signature.clone()));
                    }
                }
                V3AnthropicSseBlockKind::RedactedThinking => {
                    item.insert(
                        "data".to_owned(),
                        Value::String(block.redacted_data.clone().unwrap_or_default()),
                    );
                }
                V3AnthropicSseBlockKind::ToolUse | V3AnthropicSseBlockKind::ServerToolUse => {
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

use AnthropicSsePhase as P;

fn evaluate_phase_transition(
    phase: AnthropicSsePhase,
    op: StreamOp,
    observed_terminal: Option<AnthropicSseTerminalKind>,
) -> Result<AnthropicSsePhase, ()> {
    match (op, phase) {
        (Op::Ping, _) => Ok(phase),
        (Op::Start, P::Terminal(_)) => Err(()),
        (Op::Start, _) => Ok(P::Streaming),
        (Op::Delta, P::Terminal(_) | P::AwaitingStart) => Err(()),
        (Op::Delta, _) => Ok(P::Streaming),
        (Op::Terminal, P::Terminal(_)) => Err(()),
        (Op::Terminal, P::AwaitingStart) if matches!(observed_terminal, Some(Term::Completed)) => {
            Err(())
        }
        (Op::Terminal, _) => observed_terminal.map(P::Terminal).ok_or(()),
    }
}

use V3AnthropicSseBlockKind as BlockKind;

fn block_kind_name(kind: &V3AnthropicSseBlockKind) -> String {
    ANTHROPIC_BLOCK_TABLE
        .iter()
        .find(|(_, row_kind, _, _)| row_kind == kind)
        .map(|(name, _, _, _)| (*name).to_owned())
        .unwrap_or_else(|| match kind {
            V3AnthropicSseBlockKind::Extension(value) => value.clone(),
            _ => String::new(),
        })
}

fn block_kind_stops_on_message_stop(kind: &V3AnthropicSseBlockKind) -> bool {
    ANTHROPIC_BLOCK_TABLE
        .iter()
        .find(|(_, row_kind, _, _)| row_kind == kind)
        .is_some_and(|(_, _, _, stops)| *stops)
}

const ANTHROPIC_BLOCK_TABLE: &[(&str, V3AnthropicSseBlockKind, &[&str], bool)] = &[
    ("text", BlockKind::Text, &["type", "text"], true),
    (
        "tool_use",
        BlockKind::ToolUse,
        &["type", "id", "name", "input"],
        false,
    ),
    (
        "server_tool_use",
        BlockKind::ServerToolUse,
        &["type", "id", "name", "input"],
        false,
    ),
    (
        "thinking",
        BlockKind::Thinking,
        &["type", "thinking", "signature"],
        true,
    ),
    (
        "redacted_thinking",
        BlockKind::RedactedThinking,
        &["type", "data"],
        true,
    ),
    (
        "web_search_tool_result",
        BlockKind::WebSearchToolResult,
        &["type"],
        false,
    ),
];

const ANTHROPIC_DELTA_BLOCK_START_KINDS: &[(&str, V3AnthropicSseBlockKind)] = &[
    ("thinking_delta", V3AnthropicSseBlockKind::Thinking),
    ("text_delta", V3AnthropicSseBlockKind::Text),
];

const ANTHROPIC_DELTA_FIELD_TABLE: &[(&str, &str, bool)] = &[
    ("text_delta", "text", true),
    ("thinking_delta", "thinking", true),
    ("input_json_delta", "partial_json", true),
    ("signature_delta", "signature", false),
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
    let (kind, native_fields): (V3AnthropicSseBlockKind, &[&str]) = ANTHROPIC_BLOCK_TABLE
        .iter()
        .find(|(row_type, _, _, _)| *row_type == content_type)
        .map(|(_, kind, fields, _)| (kind.clone(), *fields))
        .unwrap_or((BlockKind::Extension(content_type.to_owned()), &["type"]));
    let mut block = V3AnthropicSseBlock::empty(index, kind, false);
    block.id = json_str(object, "id");
    block.name = json_str(object, "name");
    block.text = json_str(object, "text").unwrap_or_default();
    block.input = object.get("input").cloned();
    block.thinking = json_str(object, "thinking").unwrap_or_default();
    block.signature = json_str(object, "signature");
    block.redacted_data = json_str(object, "data");
    block.extensions = collect_extensions_from_value(value, native_fields);
    Ok(block)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnthropicDeltaKind {
    Text,
    InputJson,
    Thinking,
    Signature,
}

const ANTHROPIC_DELTA_RULES: &[(&str, AnthropicDeltaKind)] = &[
    ("text_delta", AnthropicDeltaKind::Text),
    ("input_json_delta", AnthropicDeltaKind::InputJson),
    ("thinking_delta", AnthropicDeltaKind::Thinking),
    ("signature_delta", AnthropicDeltaKind::Signature),
];

fn required_str<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    error: V3AnthropicSseTreeError,
) -> Result<&'a str, V3AnthropicSseTreeError> {
    object.get(field).and_then(Value::as_str).ok_or(error)
}

fn project_anthropic_delta(
    block: &mut V3AnthropicSseBlock,
    object: &Map<String, Value>,
    kind: AnthropicDeltaKind,
) -> Result<(), V3AnthropicSseTreeError> {
    match kind {
        AnthropicDeltaKind::Text => {
            block.text.push_str(required_str(
                object,
                "text",
                V3AnthropicSseTreeError::TextDeltaRequired,
            )?);
        }
        AnthropicDeltaKind::InputJson => {
            block.input_json.push_str(required_str(
                object,
                "partial_json",
                V3AnthropicSseTreeError::InputJsonFragmentRequired,
            )?);
        }
        AnthropicDeltaKind::Thinking => {
            block.thinking.push_str(required_str(
                object,
                "thinking",
                V3AnthropicSseTreeError::ThinkingDeltaRequired,
            )?);
        }
        AnthropicDeltaKind::Signature => {
            block.signature = Some(
                required_str(
                    object,
                    "signature",
                    V3AnthropicSseTreeError::SignatureDeltaRequired,
                )?
                .to_owned(),
            );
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
    let rule = ANTHROPIC_DELTA_RULES
        .iter()
        .find(|(row_type, _)| *row_type == delta_type);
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

pub fn parse_message(value: &Value) -> Result<V3AnthropicSseMessage, V3AnthropicSseTreeError> {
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

pub fn parse_usage(value: &Value) -> Result<V3AnthropicSseUsage, V3AnthropicSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3AnthropicSseTreeError::UsageNotObject)?;
    let mut usage = V3AnthropicSseUsage {
        input_tokens: json_u64(object, "input_tokens"),
        output_tokens: json_u64(object, "output_tokens"),
        cache_read_input_tokens: json_u64(object, "cache_read_input_tokens"),
        cache_creation_input_tokens: json_u64(object, "cache_creation_input_tokens"),
        extensions: Vec::new(),
    };
    for (name, field_value) in object {
        if ![
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ]
        .contains(&name.as_str())
        {
            usage.extensions.push(V3AnthropicSseExtension {
                name: name.clone(),
                value: field_value.clone(),
            });
        }
    }
    Ok(usage)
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
        (previous, incoming) => previous.or(incoming),
    }
}

fn json_str(object: &Map<String, Value>, field: &str) -> Option<String> {
    object.get(field).and_then(Value::as_str).map(str::to_owned)
}

fn json_u64(object: &Map<String, Value>, field: &str) -> Option<u64> {
    object.get(field).and_then(Value::as_u64)
}

fn collect_extensions_from_value(value: &Value, known: &[&str]) -> Vec<V3AnthropicSseExtension> {
    value
        .as_object()
        .map(|object| {
            object
                .iter()
                .filter(|(name, _)| !known.contains(&name.as_str()))
                .map(|(name, value)| V3AnthropicSseExtension {
                    name: name.clone(),
                    value: value.clone(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn insert_opt_str(map: &mut Map<String, Value>, key: &str, value: &Option<String>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::String(value.clone()));
    }
}

fn insert_opt_u64(map: &mut Map<String, Value>, key: &str, value: Option<u64>) {
    if let Some(value) = value {
        map.insert(key.to_owned(), Value::from(value));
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
    fn unified_engine_classifies_anthropic_stream_events() {
        assert!(matches!(
            classified_stream_event(
                &json!({"type":"message_start","message":{"id":"m1","model":"claude"}})
            ),
            Some(StreamEvent::ResponseStarted { .. })
        ));
        assert!(matches!(
            classified_stream_event(
                &json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}})
            ),
            Some(StreamEvent::ContentDelta { index: 0, .. })
        ));
        assert!(matches!(
            classified_stream_event(&json!({"type":"content_block_stop","index":0})),
            Some(StreamEvent::ItemDone { index: 0, .. })
        ));
        assert!(matches!(
            classified_stream_event(
                &json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}})
            ),
            Some(StreamEvent::ResponseCompleted { .. })
        ));
        assert!(matches!(
            classified_stream_event(&json!({"type":"message_stop"})),
            Some(StreamEvent::Extension { ref kind, .. }) if kind == "message_stop"
        ));
    }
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
            Some(AnthropicSseTerminalKind::Failed)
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

    #[test]
    fn signature_delta_is_accepted_only_on_thinking() {
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::Thinking,
                "signature_delta",
                false
            ),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "signature_delta", false),
            StoppedBlockDeltaAction::Ignore
        );
    }

    #[test]
    fn empty_payload_deltas_are_ignored() {
        for delta_type in ["text_delta", "thinking_delta", "input_json_delta"] {
            assert_eq!(
                classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, delta_type, true),
                StoppedBlockDeltaAction::Ignore
            );
        }
    }

    #[test]
    fn non_empty_deltas_are_appended_synthetic_or_rejected() {
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "text_delta", false),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::Thinking,
                "thinking_delta",
                false
            ),
            StoppedBlockDeltaAction::ApplyInPlace
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::ToolUse, "text_delta", false),
            StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Text)
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "thinking_delta", false),
            StoppedBlockDeltaAction::AppendSyntheticStoppedBlock(V3AnthropicSseBlockKind::Thinking)
        );
        assert_eq!(
            classify_stopped_block_delta(
                &V3AnthropicSseBlockKind::ToolUse,
                "input_json_delta",
                false
            ),
            StoppedBlockDeltaAction::Reject
        );
        assert_eq!(
            classify_stopped_block_delta(&V3AnthropicSseBlockKind::Text, "other_delta", false),
            StoppedBlockDeltaAction::ApplyInPlace
        );
    }
}
