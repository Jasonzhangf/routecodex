//! Protocol-neutral accumulator over canonical stream events.
//!
//! The unified engine decodes each protocol wire event into a
//! [`CanonicalStreamEvent`]. This module owns the next shared stage: folding a
//! sequence of canonical events into one [`CanonicalResponse`] using the same
//! typed item/content/tool/reasoning model as non-streaming conversion. It has
//! no transport, retry, buffering or client commit authority; callers retain
//! complete-attempt buffering and error transparency outside this crate.

use crate::model::{
    CanonicalResponse, CanonicalStreamEvent, ContentPart, ContentPartKind, FinishReason, Item,
    Message, Reasoning, Role, StreamEvent, ToolCall, Usage,
};
use crate::wire::Extensions;
use serde_json::value::RawValue;
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StreamAccumulatorError {
    #[error("response start id changed from {existing:?} to {incoming:?}")]
    ResponseStartIdMismatch {
        existing: Option<String>,
        incoming: Option<String>,
    },
    #[error("response start model changed from {existing:?} to {incoming:?}")]
    ResponseStartModelMismatch {
        existing: Option<String>,
        incoming: Option<String>,
    },
    #[error("stream item {index} was already added")]
    DuplicateItem { index: usize },
    #[error("stream item {index} is missing")]
    MissingItem { index: usize },
    #[error("stream item {index} is already closed")]
    ClosedItem { index: usize },
    #[error("stream event kind {actual} does not match stream item {index}")]
    ItemKindMismatch { index: usize, actual: &'static str },
    #[error("stream terminal error: {message}")]
    TerminalError { message: String },
}

#[derive(Debug, Clone)]
struct AccumulatedItem {
    item: Item,
    closed: bool,
    pending_tool_arguments: Option<String>,
}

/// Folds canonical stream events into a canonical response.
#[derive(Debug, Clone, Default)]
pub struct StreamAccumulator {
    started: bool,
    id: Option<String>,
    model: Option<String>,
    items: BTreeMap<usize, AccumulatedItem>,
    items_present: bool,
    finish: Option<FinishReason>,
    usage: Option<Usage>,
    status: Option<crate::model::ResponseStatus>,
    status_present: bool,
    extensions: Extensions,
    completed: bool,
    terminal_error: Option<String>,
}

impl StreamAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn is_completed(&self) -> bool {
        self.completed
    }

    pub fn terminal_error(&self) -> Option<&str> {
        self.terminal_error.as_deref()
    }

    pub fn has_tool_calls(&self) -> bool {
        self.items
            .values()
            .any(|item| matches!(item.item, Item::ToolCall(_)))
    }

    pub fn apply_canonical(
        &mut self,
        event: CanonicalStreamEvent,
    ) -> Result<(), StreamAccumulatorError> {
        let CanonicalStreamEvent { event, extensions } = event;
        match &event {
            StreamEvent::ResponseStarted { .. } | StreamEvent::ResponseCompleted { .. } => {
                self.merge_response_extensions(extensions);
            }
            _ => {}
        }
        self.apply_event(event)
    }

    pub fn apply_event(&mut self, event: StreamEvent) -> Result<(), StreamAccumulatorError> {
        match event {
            StreamEvent::ResponseStarted { id, model } => self.apply_response_started(id, model),
            StreamEvent::ItemAdded { index, item } => self.apply_item_added(index, item),
            StreamEvent::ContentDelta {
                index,
                part_index,
                delta,
            } => self.apply_content_delta(index, part_index, delta),
            StreamEvent::ReasoningDelta { index, delta } => {
                self.apply_reasoning_delta(index, delta)
            }
            StreamEvent::ToolCallDelta {
                index,
                call_id,
                name,
                arguments_delta,
            } => self.apply_tool_call_delta(index, call_id, name, arguments_delta),
            StreamEvent::ItemDone { index, item } => self.apply_item_done(index, item),
            StreamEvent::Usage { usage } => {
                self.merge_usage(usage);
                Ok(())
            }
            StreamEvent::ResponseCompleted { response } => self.apply_response_completed(response),
            StreamEvent::Error { message, .. } => {
                self.terminal_error = Some(message.clone());
                Err(StreamAccumulatorError::TerminalError { message })
            }
            StreamEvent::Extension { .. } => Ok(()),
        }
    }

    /// Materializes the accumulated canonical response.
    ///
    /// Callers retain terminal authority: non-terminal snapshots are supported
    /// for diagnostics, while any recorded terminal error is surfaced here.
    pub fn finish(self) -> Result<CanonicalResponse, StreamAccumulatorError> {
        if let Some(message) = self.terminal_error {
            return Err(StreamAccumulatorError::TerminalError { message });
        }
        let items_present = self.items_present || !self.items.is_empty();
        let mut items = Vec::with_capacity(self.items.len());
        for (_, accumulated) in self.items {
            items.push(finalize_item(
                accumulated.item,
                accumulated.pending_tool_arguments,
            ));
        }
        let status = self
            .status
            .unwrap_or(crate::model::ResponseStatus::Completed);
        Ok(CanonicalResponse {
            id: self.id,
            model: self.model,
            status,
            status_present: self.status_present,
            items,
            items_present,
            finish: self.finish,
            usage: self.usage,
            extensions: self.extensions,
        })
    }

    fn merge_response_extensions(&mut self, extensions: Extensions) {
        for (key, raw) in extensions.into_entries() {
            self.extensions.insert_raw(key, raw);
        }
    }

    fn apply_response_started(
        &mut self,
        id: Option<String>,
        model: Option<String>,
    ) -> Result<(), StreamAccumulatorError> {
        if self.started {
            if id.is_some() && self.id.is_some() && id != self.id {
                return Err(StreamAccumulatorError::ResponseStartIdMismatch {
                    existing: self.id.clone(),
                    incoming: id,
                });
            }
            if model.is_some() && self.model.is_some() && model != self.model {
                return Err(StreamAccumulatorError::ResponseStartModelMismatch {
                    existing: self.model.clone(),
                    incoming: model,
                });
            }
        }
        self.started = true;
        if self.id.is_none() {
            self.id = id;
        }
        if self.model.is_none() {
            self.model = model;
        }
        Ok(())
    }

    fn apply_item_added(&mut self, index: usize, item: Item) -> Result<(), StreamAccumulatorError> {
        if self.items.contains_key(&index) {
            return Err(StreamAccumulatorError::DuplicateItem { index });
        }
        self.items.insert(
            index,
            AccumulatedItem {
                item,
                closed: false,
                pending_tool_arguments: None,
            },
        );
        self.items_present = true;
        Ok(())
    }

    fn apply_content_delta(
        &mut self,
        index: usize,
        part_index: usize,
        delta: String,
    ) -> Result<(), StreamAccumulatorError> {
        let accumulated = self.items.entry(index).or_insert_with(|| AccumulatedItem {
            item: Item::Message(Message {
                role: Role::Assistant,
                ..Message::default()
            }),
            closed: false,
            pending_tool_arguments: None,
        });
        if accumulated.closed {
            return Err(StreamAccumulatorError::ClosedItem { index });
        }
        let Item::Message(message) = &mut accumulated.item else {
            return Err(StreamAccumulatorError::ItemKindMismatch {
                index,
                actual: "content_delta",
            });
        };
        while message.content.len() <= part_index {
            message.content.push(ContentPart {
                kind: ContentPartKind::Text,
                ..ContentPart::default()
            });
        }
        let part = &mut message.content[part_index];
        part.text.get_or_insert_with(String::new).push_str(&delta);
        self.items_present = true;
        Ok(())
    }

    fn apply_reasoning_delta(
        &mut self,
        index: usize,
        delta: String,
    ) -> Result<(), StreamAccumulatorError> {
        let accumulated = self.items.entry(index).or_insert_with(|| AccumulatedItem {
            item: Item::Reasoning(Reasoning::default()),
            closed: false,
            pending_tool_arguments: None,
        });
        if accumulated.closed {
            return Err(StreamAccumulatorError::ClosedItem { index });
        }
        let Item::Reasoning(reasoning) = &mut accumulated.item else {
            return Err(StreamAccumulatorError::ItemKindMismatch {
                index,
                actual: "reasoning_delta",
            });
        };
        if let Some(summary) = reasoning.summary.last_mut() {
            summary.push_str(&delta);
        } else {
            reasoning.summary.push(delta);
        }
        self.items_present = true;
        Ok(())
    }

    fn apply_tool_call_delta(
        &mut self,
        index: usize,
        call_id: Option<String>,
        name: Option<String>,
        arguments_delta: String,
    ) -> Result<(), StreamAccumulatorError> {
        let accumulated = self.items.entry(index).or_insert_with(|| AccumulatedItem {
            item: Item::ToolCall(ToolCall::default()),
            closed: false,
            pending_tool_arguments: None,
        });
        if accumulated.closed {
            return Err(StreamAccumulatorError::ClosedItem { index });
        }
        let Item::ToolCall(tool_call) = &mut accumulated.item else {
            return Err(StreamAccumulatorError::ItemKindMismatch {
                index,
                actual: "tool_call_delta",
            });
        };
        if let Some(call_id) = call_id.filter(|value| !value.trim().is_empty()) {
            tool_call.id = call_id;
        }
        if let Some(name) = name.filter(|value| !value.trim().is_empty()) {
            tool_call.name = name;
        }
        accumulated
            .pending_tool_arguments
            .get_or_insert_with(String::new)
            .push_str(&arguments_delta);
        self.items_present = true;
        Ok(())
    }

    fn apply_item_done(
        &mut self,
        index: usize,
        item: Option<Item>,
    ) -> Result<(), StreamAccumulatorError> {
        let Some(accumulated) = self.items.get_mut(&index) else {
            if item.is_some() {
                self.items.insert(
                    index,
                    AccumulatedItem {
                        item: item.expect("checked above"),
                        closed: true,
                        pending_tool_arguments: None,
                    },
                );
                self.items_present = true;
                return Ok(());
            }
            return Err(StreamAccumulatorError::MissingItem { index });
        };
        if accumulated.closed {
            return Err(StreamAccumulatorError::ClosedItem { index });
        }
        if let Some(item) = item {
            accumulated.item = item;
            accumulated.pending_tool_arguments = None;
        }
        accumulated.closed = true;
        self.items_present = true;
        Ok(())
    }

    fn apply_response_completed(
        &mut self,
        response: CanonicalResponse,
    ) -> Result<(), StreamAccumulatorError> {
        if response.id.is_some() {
            self.id = response.id;
        }
        if response.model.is_some() {
            self.model = response.model;
        }
        if response.finish.is_some() {
            self.finish = response.finish;
        }
        if let Some(usage) = response.usage {
            self.merge_usage(usage);
        }
        self.status = Some(response.status);
        self.status_present = response.status_present;
        self.merge_response_extensions(response.extensions);
        if !response.items.is_empty() {
            self.items.clear();
            for (index, item) in response.items.into_iter().enumerate() {
                self.items.insert(
                    index,
                    AccumulatedItem {
                        item,
                        closed: true,
                        pending_tool_arguments: None,
                    },
                );
            }
        }
        self.items_present |= response.items_present || !self.items.is_empty();
        self.completed = true;
        Ok(())
    }

    fn merge_usage(&mut self, incoming: Usage) {
        let usage = self.usage.get_or_insert_with(Usage::default);
        if incoming.input_tokens.is_some() {
            usage.input_tokens = incoming.input_tokens;
        }
        if incoming.output_tokens.is_some() {
            usage.output_tokens = incoming.output_tokens;
        }
        if incoming.total_tokens.is_some() {
            usage.total_tokens = incoming.total_tokens;
        }
        if incoming.reasoning_tokens.is_some() {
            usage.reasoning_tokens = incoming.reasoning_tokens;
        }
        if incoming.cached_input_tokens.is_some() {
            usage.cached_input_tokens = incoming.cached_input_tokens;
        }
        for (key, raw) in incoming.extensions.into_entries() {
            usage.extensions.insert_raw(key, raw);
        }
    }
}

fn finalize_item(item: Item, pending_tool_arguments: Option<String>) -> Item {
    let Item::ToolCall(mut tool_call) = item else {
        return item;
    };
    if let Some(arguments) = pending_tool_arguments {
        if tool_call.arguments.is_none() && !arguments.is_empty() {
            tool_call.arguments = Some(raw_json_or_string(&arguments));
        }
    }
    Item::ToolCall(tool_call)
}

fn raw_json_or_string(arguments: &str) -> Box<RawValue> {
    serde_json::from_str::<Box<RawValue>>(arguments)
        .unwrap_or_else(|_| raw_string_raw_value(arguments))
}

fn raw_string_raw_value(value: &str) -> Box<RawValue> {
    serde_json::to_string(value)
        .map(|encoded| {
            serde_json::from_str::<Box<RawValue>>(&encoded)
                .expect("serialized JSON string is valid raw JSON")
        })
        .expect("JSON string serialization cannot fail")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_message_chunk(text: &str) -> CanonicalStreamEvent {
        CanonicalStreamEvent {
            event: StreamEvent::ContentDelta {
                index: 0,
                part_index: 0,
                delta: text.to_owned(),
            },
            extensions: Extensions::new(),
        }
    }

    #[test]
    fn accumulates_text_reasoning_tool_and_usage() {
        let mut accumulator = StreamAccumulator::new();
        accumulator
            .apply_event(StreamEvent::ResponseStarted {
                id: Some("resp_1".to_owned()),
                model: Some("model_1".to_owned()),
            })
            .unwrap();
        accumulator
            .apply_canonical(text_message_chunk("hel"))
            .unwrap();
        accumulator
            .apply_canonical(text_message_chunk("lo"))
            .unwrap();
        accumulator
            .apply_event(StreamEvent::ReasoningDelta {
                index: 1,
                delta: "thin".to_owned(),
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::ReasoningDelta {
                index: 1,
                delta: "king".to_owned(),
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::ToolCallDelta {
                index: 2,
                call_id: Some("call_1".to_owned()),
                name: Some("lookup".to_owned()),
                arguments_delta: "{\"q\":".to_owned(),
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::ToolCallDelta {
                index: 2,
                call_id: None,
                name: None,
                arguments_delta: "\"x\"}".to_owned(),
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::Usage {
                usage: Usage {
                    input_tokens: Some(3),
                    output_tokens: Some(4),
                    total_tokens: Some(7),
                    ..Usage::default()
                },
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::Usage {
                usage: Usage {
                    output_tokens: Some(5),
                    ..Usage::default()
                },
            })
            .unwrap();
        accumulator
            .apply_event(StreamEvent::ResponseCompleted {
                response: CanonicalResponse {
                    finish: Some(FinishReason::Stop),
                    ..CanonicalResponse::default()
                },
            })
            .unwrap();

        let response = accumulator.finish().unwrap();
        assert_eq!(response.id.as_deref(), Some("resp_1"));
        assert_eq!(response.model.as_deref(), Some("model_1"));
        assert_eq!(response.finish, Some(FinishReason::Stop));
        assert_eq!(response.usage.as_ref().unwrap().input_tokens, Some(3));
        assert_eq!(response.usage.as_ref().unwrap().output_tokens, Some(5));
        assert_eq!(response.usage.as_ref().unwrap().total_tokens, Some(7));
        assert_eq!(response.items.len(), 3);
        match &response.items[0] {
            Item::Message(message) => {
                assert_eq!(message.role, Role::Assistant);
                assert_eq!(message.content[0].text.as_deref(), Some("hello"));
            }
            other => panic!("expected message, got {other:?}"),
        }
        match &response.items[1] {
            Item::Reasoning(reasoning) => assert_eq!(reasoning.summary, vec!["thinking"]),
            other => panic!("expected reasoning, got {other:?}"),
        }
        match &response.items[2] {
            Item::ToolCall(call) => {
                assert_eq!(call.id, "call_1");
                assert_eq!(call.name, "lookup");
                assert_eq!(
                    call.arguments.as_ref().map(|raw| raw.get()),
                    Some("{\"q\":\"x\"}")
                );
            }
            other => panic!("expected tool call, got {other:?}"),
        }
    }

    #[test]
    fn closes_items_and_preserves_terminal_items() {
        let mut accumulator = StreamAccumulator::new();
        accumulator
            .apply_event(StreamEvent::ItemDone {
                index: 0,
                item: Some(Item::Message(Message {
                    role: Role::Assistant,
                    content: vec![ContentPart {
                        kind: ContentPartKind::Text,
                        text: Some("final".to_owned()),
                        ..ContentPart::default()
                    }],
                    ..Message::default()
                })),
            })
            .unwrap();
        assert_eq!(
            accumulator.apply_canonical(text_message_chunk("late")),
            Err(StreamAccumulatorError::ClosedItem { index: 0 })
        );
        let response = accumulator.finish().unwrap();
        assert!(response.items_present);
        assert_eq!(response.items.len(), 1);
    }

    #[test]
    fn terminal_error_is_reported_on_finish() {
        let mut accumulator = StreamAccumulator::new();
        let error = accumulator
            .apply_event(StreamEvent::Error {
                code: Some("overloaded".to_owned()),
                message: "try later".to_owned(),
                error_type: Some("server_error".to_owned()),
            })
            .unwrap_err();
        assert_eq!(
            error,
            StreamAccumulatorError::TerminalError {
                message: "try later".to_owned()
            }
        );
        assert_eq!(accumulator.terminal_error(), Some("try later"));
        assert!(matches!(
            accumulator.finish(),
            Err(StreamAccumulatorError::TerminalError { .. })
        ));
    }
}
