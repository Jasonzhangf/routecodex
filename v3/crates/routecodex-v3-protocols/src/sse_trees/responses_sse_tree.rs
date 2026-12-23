use crate::sse_trees::sse_table_engine::{
    collect_extensions_from_map, insert_extensions, insert_opt_str, insert_opt_u64,
    insert_opt_usize, json_str, json_u64, json_usize, lookup_key_by_val, lookup_sse_event_row,
    lookup_str_table, step_upstream_sse_phase, SseEventTableRow, V3SseExtension,
    V3SseTransportObject,
};
use crate::sse_trees::sse_terminal_fsm::{
    classify_responses_sse_terminal_event, V3UpstreamSseProtocol, V3UpstreamSseStreamOp,
};
use serde_json::Value;
use std::fmt;
use thiserror::Error;

pub type V3ResponsesSseTransportObject = V3SseTransportObject;
pub type V3ResponsesSseExtension = V3SseExtension;

// @table:decisions object=ResponsesOutputItemKind module=responses-sse
// @table:decisions object=ResponsesDocumentExtensionFields module=protocols-responses-sse
const RESPONSES_DOCUMENT_EXTENSION_FIELDS: &[(&str, bool)] = &[
    ("id", true),
    ("status", true),
    ("model", true),
    ("instructions", true),
    ("usage", true),
    ("error", true),
];

fn responses_sse_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

const RESPONSES_OUTPUT_ITEM_KIND_TABLE: &[(&str, V3ResponsesSseOutputItemKind)] = &[
    ("output_text", V3ResponsesSseOutputItemKind::OutputText),
    ("refusal", V3ResponsesSseOutputItemKind::Refusal),
    ("message", V3ResponsesSseOutputItemKind::Message),
    ("reasoning", V3ResponsesSseOutputItemKind::Reasoning),
    ("function_call", V3ResponsesSseOutputItemKind::FunctionCall),
    (
        "custom_tool_call",
        V3ResponsesSseOutputItemKind::CustomToolCall,
    ),
    (
        "function_call_output",
        V3ResponsesSseOutputItemKind::FunctionCallOutput,
    ),
    (
        "web_search_call",
        V3ResponsesSseOutputItemKind::WebSearchCall,
    ),
    (
        "file_search_call",
        V3ResponsesSseOutputItemKind::FileSearchCall,
    ),
    (
        "code_interpreter_call",
        V3ResponsesSseOutputItemKind::CodeInterpreterCall,
    ),
    ("computer_call", V3ResponsesSseOutputItemKind::ComputerCall),
    ("mcp_call", V3ResponsesSseOutputItemKind::McpCall),
    ("mcp_list_tools", V3ResponsesSseOutputItemKind::McpListTools),
    (
        "mcp_approval_request",
        V3ResponsesSseOutputItemKind::McpApprovalRequest,
    ),
    (
        "tool_search_call",
        V3ResponsesSseOutputItemKind::ToolSearchCall,
    ),
    (
        "apply_patch_call",
        V3ResponsesSseOutputItemKind::ApplyPatchCall,
    ),
];

// @table:decisions object=ResponsesContentKind module=responses-sse
const RESPONSES_CONTENT_KIND_TABLE: &[(&str, V3ResponsesSseContentKind)] = &[
    (
        "response.output_text.delta",
        V3ResponsesSseContentKind::OutputText,
    ),
    (
        "response.output_text.done",
        V3ResponsesSseContentKind::OutputText,
    ),
    ("response.refusal.delta", V3ResponsesSseContentKind::Refusal),
    ("response.refusal.done", V3ResponsesSseContentKind::Refusal),
    (
        "response.reasoning_text.delta",
        V3ResponsesSseContentKind::ReasoningText,
    ),
    (
        "response.reasoning_text.done",
        V3ResponsesSseContentKind::ReasoningText,
    ),
    (
        "response.reasoning_summary_text.delta",
        V3ResponsesSseContentKind::ReasoningSummary,
    ),
    (
        "response.reasoning_summary_text.done",
        V3ResponsesSseContentKind::ReasoningSummary,
    ),
    (
        "response.function_call_arguments.delta",
        V3ResponsesSseContentKind::FunctionArguments,
    ),
    (
        "response.function_call_arguments.done",
        V3ResponsesSseContentKind::FunctionArguments,
    ),
    (
        "response.custom_tool_call_input.delta",
        V3ResponsesSseContentKind::CustomToolInput,
    ),
    (
        "response.custom_tool_call_input.done",
        V3ResponsesSseContentKind::CustomToolInput,
    ),
];

#[derive(Clone, Copy)]
enum ResponsesReducerAction {
    ResponseContainer,
    OutputItem,
    ContentPart,
    OutputTextDelta,
    OutputTextDone,
    FunctionArgsDelta,
    FunctionArgsDone,
    CustomToolInputDelta,
    CustomToolInputDone,
    ReasoningSummaryPart,
    ReasoningSummaryTextDelta,
    ReasoningSummaryTextDone,
}

// @table:decisions object=ResponsesReducerEvent module=responses-sse
const RESPONSES_REDUCER_EVENT_TABLE: &[SseEventTableRow<ResponsesReducerAction>] = &[
    SseEventTableRow {
        event_type: "response.created",
        fsm_op: V3UpstreamSseStreamOp::ReceiveStart,
        terminal_kind: None,
        action: ResponsesReducerAction::ResponseContainer,
    },
    SseEventTableRow {
        event_type: "response.in_progress",
        fsm_op: V3UpstreamSseStreamOp::ReceiveStart,
        terminal_kind: None,
        action: ResponsesReducerAction::ResponseContainer,
    },
    SseEventTableRow {
        event_type: "response.output_item.added",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::OutputItem,
    },
    SseEventTableRow {
        event_type: "response.output_item.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::OutputItem,
    },
    SseEventTableRow {
        event_type: "response.content_part.added",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ContentPart,
    },
    SseEventTableRow {
        event_type: "response.content_part.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ContentPart,
    },
    SseEventTableRow {
        event_type: "response.output_text.delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::OutputTextDelta,
    },
    SseEventTableRow {
        event_type: "response.output_text.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::OutputTextDone,
    },
    SseEventTableRow {
        event_type: "response.function_call_arguments.delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::FunctionArgsDelta,
    },
    SseEventTableRow {
        event_type: "response.function_call_arguments.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::FunctionArgsDone,
    },
    SseEventTableRow {
        event_type: "response.custom_tool_call_input.delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::CustomToolInputDelta,
    },
    SseEventTableRow {
        event_type: "response.custom_tool_call_input.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::CustomToolInputDone,
    },
    SseEventTableRow {
        event_type: "response.reasoning_summary_part.added",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ReasoningSummaryPart,
    },
    SseEventTableRow {
        event_type: "response.reasoning_summary_part.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ReasoningSummaryPart,
    },
    SseEventTableRow {
        event_type: "response.reasoning_summary_text.delta",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ReasoningSummaryTextDelta,
    },
    SseEventTableRow {
        event_type: "response.reasoning_summary_text.done",
        fsm_op: V3UpstreamSseStreamOp::ReceiveDelta,
        terminal_kind: None,
        action: ResponsesReducerAction::ReasoningSummaryTextDone,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseProtocolMetadata {
    pub event_type: String,
    pub response_id: Option<String>,
    pub output_index: Option<usize>,
    pub item_id: Option<String>,
    pub content_index: Option<usize>,
    pub sequence_number: Option<u64>,
}

impl V3ResponsesSseProtocolMetadata {
    pub fn from_event(event: &Value) -> Result<Self, V3ResponsesSseTreeError> {
        let object = event
            .as_object()
            .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
        let event_type = object
            .get("type")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or(V3ResponsesSseTreeError::MissingEventType)?
            .to_owned();
        Ok(Self {
            event_type,
            response_id: json_str(object, "response_id"),
            output_index: json_usize(object, "output_index"),
            item_id: json_str(object, "item_id"),
            content_index: json_usize(object, "content_index"),
            sequence_number: json_u64(object, "sequence_number"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseHookInput<'a> {
    pub transport: &'a V3ResponsesSseTransportObject,
    pub protocol: &'a V3ResponsesSseProtocolMetadata,
    pub semantic: &'a V3ResponsesSseSemanticObject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseSemanticObject {
    pub item: Option<V3ResponsesSseOutputItemKind>,
    pub content: Option<V3ResponsesSseContentKind>,
    item_object: Option<V3ResponsesSseOutputItem>,
    pub protocol: V3ResponsesSseProtocolMetadata,
    pub content_value: Option<String>,
    pub content_field: Option<String>,
    pub response: Option<V3ResponsesSseResponseContainer>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

pub trait V3ResponsesSseSemanticHook {
    fn notify(&mut self, input: &V3ResponsesSseHookInput<'_>) -> Result<(), String>;

    fn rewrite(
        &mut self,
        semantic: &mut V3ResponsesSseSemanticObject,
    ) -> Result<(), V3ResponsesSseTreeError>;
}

pub fn apply_v3_responses_sse_semantic_hook_with_observation(
    semantic: &mut V3ResponsesSseSemanticObject,
    transport: &V3ResponsesSseTransportObject,
    protocol: &V3ResponsesSseProtocolMetadata,
    hook: &mut impl V3ResponsesSseSemanticHook,
    observation: Option<&dyn crate::SseObservationErrorSink>,
) -> Result<(), V3ResponsesSseTreeError> {
    let input = V3ResponsesSseHookInput {
        transport,
        protocol,
        semantic,
    };
    if let Err(error) = hook.notify(&input) {
        if let Some(observation) = observation {
            observation
                .record_observation_error(&format!("responses SSE semantic hook: {error}"))
                .map_err(V3ResponsesSseTreeError::Projection)?;
        } else {
            return Err(V3ResponsesSseTreeError::Projection(error));
        }
    }
    hook.rewrite(semantic)
}

impl V3ResponsesSseSemanticObject {
    pub fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert(
            "type".to_owned(),
            Value::String(self.protocol.event_type.clone()),
        );
        insert_opt_str(&mut value, "response_id", &self.protocol.response_id);
        insert_opt_usize(&mut value, "output_index", self.protocol.output_index);
        insert_opt_str(&mut value, "item_id", &self.protocol.item_id);
        insert_opt_usize(&mut value, "content_index", self.protocol.content_index);
        insert_opt_u64(&mut value, "sequence_number", self.protocol.sequence_number);
        if let Some(item) = &self.item_object {
            value.insert("item".to_owned(), item.to_normalized_value());
        }
        if let (Some(field), Some(content)) = (&self.content_field, &self.content_value) {
            value.insert(field.clone(), Value::String(content.clone()));
        }
        if let Some(response) = &self.response {
            value.insert("response".to_owned(), response.to_normalized_value());
        }
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }

    pub fn item(&self) -> Option<&V3ResponsesSseOutputItem> {
        self.item_object.as_ref()
    }

    pub fn rewrite_item_content(
        &mut self,
        rewrite: V3ResponsesSseContentRewrite,
    ) -> Result<(), V3ResponsesSseTreeError> {
        let item = self
            .item_object
            .take()
            .ok_or_else(|| V3ResponsesSseTreeError::Projection("missing typed item".to_owned()))?;
        self.item_object = Some(rewrite_v3_responses_sse_content(item, rewrite)?);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsesSseContentKind {
    OutputText,
    Refusal,
    ReasoningText,
    ReasoningSummary,
    FunctionArguments,
    CustomToolInput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsesSseOutputItemKind {
    /// Explicit compatibility node for legacy provider projections that
    /// expose output text as an output item instead of message content.
    OutputText,
    Refusal,
    Message,
    Reasoning,
    FunctionCall,
    CustomToolCall,
    FunctionCallOutput,
    WebSearchCall,
    FileSearchCall,
    CodeInterpreterCall,
    ComputerCall,
    McpCall,
    McpListTools,
    McpApprovalRequest,
    ToolSearchCall,
    ApplyPatchCall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseResponseError {
    pub error_type: Option<String>,
    pub code: Option<String>,
    pub message: Option<String>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseResponseContainer {
    pub id: Option<String>,
    pub status: Option<String>,
    pub model: Option<String>,
    pub instructions: Option<Value>,
    pub output: Option<Vec<V3ResponsesSseOutputItem>>,
    pub usage: Option<V3ResponsesSseUsage>,
    pub error: Option<V3ResponsesSseResponseError>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

impl V3ResponsesSseResponseContainer {
    pub fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        insert_opt_str(&mut value, "id", &self.id);
        insert_opt_str(&mut value, "status", &self.status);
        insert_opt_str(&mut value, "model", &self.model);
        if let Some(instructions) = &self.instructions {
            value.insert("instructions".to_owned(), instructions.clone());
        }
        if let Some(output) = &self.output {
            value.insert(
                "output".to_owned(),
                Value::Array(
                    output
                        .iter()
                        .map(V3ResponsesSseOutputItem::to_normalized_value)
                        .collect(),
                ),
            );
        }
        if let Some(usage) = &self.usage {
            let mut usage_value = serde_json::Map::new();
            insert_opt_u64(&mut usage_value, "input_tokens", usage.input_tokens);
            insert_opt_u64(&mut usage_value, "output_tokens", usage.output_tokens);
            insert_opt_u64(&mut usage_value, "total_tokens", usage.total_tokens);
            insert_extensions(&mut usage_value, &usage.extensions);
            value.insert("usage".to_owned(), Value::Object(usage_value));
        }
        if let Some(error) = &self.error {
            let mut error_value = serde_json::Map::new();
            insert_opt_str(&mut error_value, "type", &error.error_type);
            insert_opt_str(&mut error_value, "code", &error.code);
            insert_opt_str(&mut error_value, "message", &error.message);
            insert_extensions(&mut error_value, &error.extensions);
            value.insert("error".to_owned(), Value::Object(error_value));
        }
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ResponsesSseTypedOutputItem {
    OutputText(V3ResponsesSseOutputItem),
    Refusal(V3ResponsesSseOutputItem),
    Message(V3ResponsesSseOutputItem),
    Reasoning(V3ResponsesSseOutputItem),
    FunctionCall(V3ResponsesSseOutputItem),
    CustomToolCall(V3ResponsesSseOutputItem),
    FunctionCallOutput(V3ResponsesSseOutputItem),
    WebSearchCall(V3ResponsesSseOutputItem),
    FileSearchCall(V3ResponsesSseOutputItem),
    CodeInterpreterCall(V3ResponsesSseOutputItem),
    ComputerCall(V3ResponsesSseOutputItem),
    McpCall(V3ResponsesSseOutputItem),
    McpListTools(V3ResponsesSseOutputItem),
    McpApprovalRequest(V3ResponsesSseOutputItem),
    ToolSearchCall(V3ResponsesSseOutputItem),
    ApplyPatchCall(V3ResponsesSseOutputItem),
}

impl V3ResponsesSseTypedOutputItem {
    pub fn from_item(item: V3ResponsesSseOutputItem) -> Self {
        match item.kind() {
            V3ResponsesSseOutputItemKind::OutputText => Self::OutputText(item),
            V3ResponsesSseOutputItemKind::Refusal => Self::Refusal(item),
            V3ResponsesSseOutputItemKind::Message => Self::Message(item),
            V3ResponsesSseOutputItemKind::Reasoning => Self::Reasoning(item),
            V3ResponsesSseOutputItemKind::FunctionCall => Self::FunctionCall(item),
            V3ResponsesSseOutputItemKind::CustomToolCall => Self::CustomToolCall(item),
            V3ResponsesSseOutputItemKind::FunctionCallOutput => Self::FunctionCallOutput(item),
            V3ResponsesSseOutputItemKind::WebSearchCall => Self::WebSearchCall(item),
            V3ResponsesSseOutputItemKind::FileSearchCall => Self::FileSearchCall(item),
            V3ResponsesSseOutputItemKind::CodeInterpreterCall => Self::CodeInterpreterCall(item),
            V3ResponsesSseOutputItemKind::ComputerCall => Self::ComputerCall(item),
            V3ResponsesSseOutputItemKind::McpCall => Self::McpCall(item),
            V3ResponsesSseOutputItemKind::McpListTools => Self::McpListTools(item),
            V3ResponsesSseOutputItemKind::McpApprovalRequest => Self::McpApprovalRequest(item),
            V3ResponsesSseOutputItemKind::ToolSearchCall => Self::ToolSearchCall(item),
            V3ResponsesSseOutputItemKind::ApplyPatchCall => Self::ApplyPatchCall(item),
        }
    }

    pub fn item(&self) -> &V3ResponsesSseOutputItem {
        match self {
            Self::OutputText(item)
            | Self::Refusal(item)
            | Self::Message(item)
            | Self::Reasoning(item)
            | Self::FunctionCall(item)
            | Self::CustomToolCall(item)
            | Self::FunctionCallOutput(item)
            | Self::WebSearchCall(item)
            | Self::FileSearchCall(item)
            | Self::CodeInterpreterCall(item)
            | Self::ComputerCall(item)
            | Self::McpCall(item)
            | Self::McpListTools(item)
            | Self::McpApprovalRequest(item)
            | Self::ToolSearchCall(item)
            | Self::ApplyPatchCall(item) => item,
        }
    }

    fn item_mut(&mut self) -> &mut V3ResponsesSseOutputItem {
        match self {
            Self::OutputText(item)
            | Self::Refusal(item)
            | Self::Message(item)
            | Self::Reasoning(item)
            | Self::FunctionCall(item)
            | Self::CustomToolCall(item)
            | Self::FunctionCallOutput(item)
            | Self::WebSearchCall(item)
            | Self::FileSearchCall(item)
            | Self::CodeInterpreterCall(item)
            | Self::ComputerCall(item)
            | Self::McpCall(item)
            | Self::McpListTools(item)
            | Self::McpApprovalRequest(item)
            | Self::ToolSearchCall(item)
            | Self::ApplyPatchCall(item) => item,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct V3ResponsesSseReducerState {
    pub response: Option<V3ResponsesSseResponseContainer>,
    pub response_output_slots: Vec<usize>,
    pub items: Vec<V3ResponsesSseTypedOutputItem>,
    pub output_text: String,
    pub phase: crate::sse_trees::sse_terminal_fsm::V3UpstreamSseStreamPhase,
    pub sequence_number: Option<u64>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

/// Typed representation of a non-streaming Responses JSON document.
///
/// JSON and SSE share the same response container and output-item nodes. The
/// JSON boundary may use `Value` while decoding, but the projected document is
/// rebuilt exclusively from typed container/items and explicit extensions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesJsonDocument {
    pub object: Option<String>,
    pub response: V3ResponsesSseResponseContainer,
    pub output_present: bool,
    pub items: Vec<V3ResponsesSseTypedOutputItem>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

impl V3ResponsesJsonDocument {
    pub fn from_json(value: &Value) -> Result<Self, V3ResponsesSseTreeError> {
        let object = value
            .as_object()
            .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
        let mut response = parse_response_container(value)?;
        response.extensions.retain(|extension| {
            responses_sse_table_contains(
                RESPONSES_DOCUMENT_EXTENSION_FIELDS,
                extension.name.as_str(),
            )
        });
        let output_present = object.contains_key("output");
        let items = match object.get("output") {
            None => Vec::new(),
            Some(output) => output
                .as_array()
                .ok_or(V3ResponsesSseTreeError::OutputNotArray)?
                .iter()
                .map(|item| {
                    classify_v3_responses_sse_output_item(item)
                        .map(V3ResponsesSseTypedOutputItem::from_item)
                })
                .collect::<Result<Vec<_>, _>>()?,
        };
        let extensions = collect_extensions_from_map(
            object,
            &[
                "object",
                "id",
                "status",
                "model",
                "instructions",
                "usage",
                "error",
                "output",
            ],
        );
        Ok(Self {
            object: json_str(object, "object"),
            response,
            output_present,
            items,
            extensions,
        })
    }

    pub fn to_normalized_value(&self) -> Value {
        let mut value = self.response.to_normalized_value();
        let Some(value_object) = value.as_object_mut() else {
            return value;
        };
        if let Some(object) = &self.object {
            value_object.insert("object".to_owned(), Value::String(object.clone()));
        }
        if self.output_present {
            value_object.insert(
                "output".to_owned(),
                Value::Array(
                    self.items
                        .iter()
                        .map(|item| item.item().to_normalized_value())
                        .collect(),
                ),
            );
        }
        for extension in &self.extensions {
            value_object.insert(extension.name.clone(), extension.value.clone());
        }
        value
    }
}

impl V3ResponsesSseReducerState {
    pub fn apply_event(&mut self, event: &Value) -> Result<(), V3ResponsesSseTreeError> {
        let metadata = V3ResponsesSseProtocolMetadata::from_event(event)?;
        self.sequence_number = metadata.sequence_number.or(self.sequence_number);
        let row = lookup_sse_event_row(RESPONSES_REDUCER_EVENT_TABLE, &metadata.event_type);
        match row.map(|r| r.action) {
            Some(ResponsesReducerAction::ResponseContainer) => {
                if let Some(response) = event.get("response") {
                    self.response = Some(parse_response_container(response)?);
                    self.response_output_slots.clear();
                }
            }
            Some(ResponsesReducerAction::OutputItem) => {
                let item = event
                    .get("item")
                    .ok_or(V3ResponsesSseTreeError::MissingOutputItem)?;
                let mut typed = V3ResponsesSseTypedOutputItem::from_item(
                    classify_v3_responses_sse_output_item(item)?,
                );
                if typed.item().identity().output_index.is_none() {
                    typed.item_mut().identity.output_index = metadata.output_index;
                }
                let identity = typed.item().identity().clone();
                if let Some(existing) = self.items.iter_mut().find(|existing| {
                    let current = existing.item().identity();
                    (identity.item_id.is_some() && current.item_id == identity.item_id)
                        || (identity.output_index.is_some()
                            && current.output_index == identity.output_index)
                }) {
                    *existing = typed;
                } else {
                    self.items.push(typed);
                }
            }
            Some(ResponsesReducerAction::ContentPart) => {
                if let Some(item) = self.item_mut_for_event(&metadata) {
                    if let Some(part) = event.get("part").or_else(|| event.get("content_part")) {
                        item.set_message_content_part(part)?;
                    }
                }
            }
            Some(ResponsesReducerAction::OutputTextDelta) => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    self.output_text.push_str(delta);
                }
            }
            Some(ResponsesReducerAction::OutputTextDone) => {
                if let Some(text) = event.get("text").and_then(Value::as_str) {
                    self.output_text = text.to_owned();
                }
            }
            Some(ResponsesReducerAction::FunctionArgsDelta) => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.append_function_arguments(delta);
                    }
                }
            }
            Some(ResponsesReducerAction::FunctionArgsDone) => {
                if let Some(arguments) = event.get("arguments") {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.set_function_arguments(arguments);
                    }
                }
            }
            Some(ResponsesReducerAction::CustomToolInputDelta) => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.append_custom_tool_input(delta);
                    }
                }
            }
            Some(ResponsesReducerAction::CustomToolInputDone) => {
                if let Some(input) = event.get("input") {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.set_custom_tool_input(input);
                    }
                }
            }
            Some(ResponsesReducerAction::ReasoningSummaryPart) => {
                if let Some(summary_index) = event
                    .as_object()
                    .and_then(|o| json_usize(o, "summary_index"))
                {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        if let Some(part) = event.get("part") {
                            item.set_reasoning_summary_part(summary_index, part)?;
                        }
                    }
                }
            }
            Some(ResponsesReducerAction::ReasoningSummaryTextDelta) => {
                if let (Some(summary_index), Some(delta)) = (
                    event
                        .as_object()
                        .and_then(|o| json_usize(o, "summary_index")),
                    event.get("delta").and_then(Value::as_str),
                ) {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.append_reasoning_summary_text(summary_index, delta);
                    }
                }
            }
            Some(ResponsesReducerAction::ReasoningSummaryTextDone) => {
                if let (Some(summary_index), Some(text)) = (
                    event
                        .as_object()
                        .and_then(|o| json_usize(o, "summary_index")),
                    event.get("text").and_then(Value::as_str),
                ) {
                    if let Some(item) = self.item_mut_for_event(&metadata) {
                        item.set_reasoning_summary_text(summary_index, text);
                    }
                }
            }
            None => {
                if let Some(kind) = classify_responses_sse_terminal_event(&metadata.event_type) {
                    let _ = step_upstream_sse_phase(
                        &mut self.phase,
                        V3UpstreamSseProtocol::Responses,
                        V3UpstreamSseStreamOp::ObserveTerminal,
                        Some(kind),
                    );
                }
            }
        }
        if !self.phase.is_terminal() {
            let op = row
                .map(|r| r.fsm_op)
                .unwrap_or(V3UpstreamSseStreamOp::ReceiveDelta);
            let _ = step_upstream_sse_phase(
                &mut self.phase,
                V3UpstreamSseProtocol::Responses,
                op,
                None,
            );
        }
        Ok(())
    }

    fn item_mut_for_event(
        &mut self,
        metadata: &V3ResponsesSseProtocolMetadata,
    ) -> Option<&mut V3ResponsesSseOutputItem> {
        self.items
            .iter_mut()
            .enumerate()
            .find_map(|(position, item)| {
                let candidate = item.item_mut();
                let identity = candidate.identity();
                if metadata.item_id.as_deref() == identity.item_id.as_deref()
                    || metadata.output_index == identity.output_index
                    || metadata.output_index == Some(position)
                {
                    Some(candidate)
                } else {
                    None
                }
            })
    }
}

impl V3ResponsesSseOutputItemKind {
    fn parse(value: &str) -> Result<Self, V3ResponsesSseTreeError> {
        lookup_str_table(RESPONSES_OUTPUT_ITEM_KIND_TABLE, value).ok_or_else(|| {
            V3ResponsesSseTreeError::UnsupportedItemType {
                item_type: value.to_owned(),
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseItemIdentity {
    pub item_id: Option<String>,
    pub output_index: Option<usize>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseMessageContentPart {
    pub part_type: String,
    pub text: Option<String>,
    pub refusal: Option<String>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseReasoningSummary {
    pub summary_type: String,
    pub text: Option<String>,
    pub extensions: Vec<V3ResponsesSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ResponsesSseItemPayload {
    OutputText {
        text: Option<String>,
    },
    Refusal {
        refusal: Option<String>,
    },
    Message {
        content: Vec<V3ResponsesSseMessageContentPart>,
        content_present: bool,
    },
    Reasoning {
        summary: Vec<V3ResponsesSseReasoningSummary>,
        summary_present: bool,
        content: Option<Value>,
    },
    FunctionCall {
        call_id: Option<String>,
        name: Option<String>,
        arguments: Option<Value>,
    },
    CustomToolCall {
        call_id: Option<String>,
        name: Option<String>,
        input: Option<Value>,
    },
    StructuredExtensions(Vec<V3ResponsesSseExtension>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ResponsesSseOutputItem {
    kind: V3ResponsesSseOutputItemKind,
    identity: V3ResponsesSseItemIdentity,
    payload: V3ResponsesSseItemPayload,
    extensions: Vec<V3ResponsesSseExtension>,
    rewritten_content: Option<String>,
}

impl V3ResponsesSseOutputItem {
    pub fn kind(&self) -> V3ResponsesSseOutputItemKind {
        self.kind
    }

    pub fn identity(&self) -> &V3ResponsesSseItemIdentity {
        &self.identity
    }

    pub fn rewritten_content(&self) -> Option<&str> {
        self.rewritten_content.as_deref()
    }

    pub fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("type".to_owned(), Value::String(self.kind.to_string()));
        if let Some(id) = &self.identity.item_id {
            value.insert("id".to_owned(), Value::String(id.clone()));
        }
        if let Some(output_index) = self.identity.output_index {
            value.insert("output_index".to_owned(), Value::from(output_index));
        }
        if let Some(status) = &self.identity.status {
            value.insert("status".to_owned(), Value::String(status.clone()));
        }
        match &self.payload {
            V3ResponsesSseItemPayload::OutputText { text } => {
                if let Some(text) = text {
                    value.insert("text".to_owned(), Value::String(text.clone()));
                }
            }
            V3ResponsesSseItemPayload::Refusal { refusal } => {
                if let Some(refusal) = refusal {
                    value.insert("refusal".to_owned(), Value::String(refusal.clone()));
                }
            }
            V3ResponsesSseItemPayload::Message {
                content,
                content_present,
            } => {
                if *content_present {
                    value.insert(
                        "content".to_owned(),
                        Value::Array(content.iter().map(message_content_part_value).collect()),
                    );
                }
            }
            V3ResponsesSseItemPayload::Reasoning {
                summary,
                summary_present,
                content,
            } => {
                if *summary_present {
                    value.insert(
                        "summary".to_owned(),
                        Value::Array(summary.iter().map(reasoning_summary_value).collect()),
                    );
                }
                if let Some(content) = content {
                    value.insert("content".to_owned(), content.clone());
                }
            }
            V3ResponsesSseItemPayload::FunctionCall {
                call_id,
                name,
                arguments,
            } => {
                if let Some(call_id) = call_id {
                    value.insert("call_id".to_owned(), Value::String(call_id.clone()));
                }
                if let Some(name) = name {
                    value.insert("name".to_owned(), Value::String(name.clone()));
                }
                if let Some(arguments) = arguments {
                    value.insert("arguments".to_owned(), arguments.clone());
                }
            }
            V3ResponsesSseItemPayload::CustomToolCall {
                call_id,
                name,
                input,
            } => {
                if let Some(call_id) = call_id {
                    value.insert("call_id".to_owned(), Value::String(call_id.clone()));
                }
                if let Some(name) = name {
                    value.insert("name".to_owned(), Value::String(name.clone()));
                }
                if let Some(input) = input {
                    value.insert("input".to_owned(), input.clone());
                }
            }
            V3ResponsesSseItemPayload::StructuredExtensions(extensions) => {
                for extension in extensions {
                    value.insert(extension.name.clone(), extension.value.clone());
                }
            }
        }
        let mut value = Value::Object(value);
        if let Some(rewritten) = &self.rewritten_content {
            apply_typed_content_rewrite(&mut value, self.kind, rewritten);
        }
        let Some(value_object) = value.as_object_mut() else {
            return value;
        };
        for extension in &self.extensions {
            value_object.insert(extension.name.clone(), extension.value.clone());
        }
        value
    }

    fn set_message_content_part(&mut self, part: &Value) -> Result<(), V3ResponsesSseTreeError> {
        let V3ResponsesSseItemPayload::Message { content, .. } = &mut self.payload else {
            return Ok(());
        };
        let parsed = parse_message_content_part(part)?;
        if let Some(index) = part
            .get("index")
            .and_then(Value::as_u64)
            .and_then(|value| usize::try_from(value).ok())
        {
            while content.len() <= index {
                content.push(V3ResponsesSseMessageContentPart {
                    part_type: "output_text".to_owned(),
                    text: Some(String::new()),
                    refusal: None,
                    extensions: Vec::new(),
                });
            }
            content[index] = parsed;
        } else {
            content.push(parsed);
        }
        Ok(())
    }

    fn append_function_arguments(&mut self, delta: &str) {
        if let V3ResponsesSseItemPayload::FunctionCall { arguments, .. } = &mut self.payload {
            append_tool_text(arguments, delta);
        }
    }

    fn set_function_arguments(&mut self, arguments: &Value) {
        if let V3ResponsesSseItemPayload::FunctionCall {
            arguments: current, ..
        } = &mut self.payload
        {
            *current = Some(arguments.clone());
        }
    }

    fn append_custom_tool_input(&mut self, delta: &str) {
        if let V3ResponsesSseItemPayload::CustomToolCall { input, .. } = &mut self.payload {
            append_tool_text(input, delta);
        }
    }

    fn set_custom_tool_input(&mut self, input: &Value) {
        if let V3ResponsesSseItemPayload::CustomToolCall { input: current, .. } = &mut self.payload
        {
            *current = Some(input.clone());
        }
    }

    fn set_reasoning_summary_part(
        &mut self,
        index: usize,
        part: &Value,
    ) -> Result<(), V3ResponsesSseTreeError> {
        let V3ResponsesSseItemPayload::Reasoning { summary, .. } = &mut self.payload else {
            return Ok(());
        };
        let parsed = parse_reasoning_summary_part(part)?;
        while summary.len() <= index {
            summary.push(V3ResponsesSseReasoningSummary {
                summary_type: "summary_text".to_owned(),
                text: Some(String::new()),
                extensions: Vec::new(),
            });
        }
        summary[index] = parsed;
        Ok(())
    }

    fn append_reasoning_summary_text(&mut self, index: usize, delta: &str) {
        if let V3ResponsesSseItemPayload::Reasoning { summary, .. } = &mut self.payload {
            while summary.len() <= index {
                summary.push(V3ResponsesSseReasoningSummary {
                    summary_type: "summary_text".to_owned(),
                    text: Some(String::new()),
                    extensions: Vec::new(),
                });
            }
            summary[index]
                .text
                .get_or_insert_with(String::new)
                .push_str(delta);
        }
    }

    fn set_reasoning_summary_text(&mut self, index: usize, text: &str) {
        self.append_reasoning_summary_text(index, "");
        if let V3ResponsesSseItemPayload::Reasoning { summary, .. } = &mut self.payload {
            if let Some(entry) = summary.get_mut(index) {
                entry.text = Some(text.to_owned());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3ResponsesSseContentRewrite {
    Text(String),
    Refusal(String),
    Reasoning(String),
    FunctionArguments(String),
    CustomToolInput(String),
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum V3ResponsesSseTreeError {
    #[error(
        "Responses semantic SSE event payload must be a JSON object with a string 'type' field"
    )]
    EventNotObject,
    #[error("Responses SSE event is missing type")]
    MissingEventType,
    #[error("Responses SSE output item event is missing item")]
    MissingOutputItem,
    #[error("Responses JSON output must be an array")]
    OutputNotArray,
    #[error("unsupported Responses output item type: {item_type}")]
    UnsupportedItemType { item_type: String },
    #[error("Responses SSE content rewrite {content} is incompatible with item type {item_type}")]
    IncompatibleContentRewrite { content: String, item_type: String },
    #[error("Responses SSE projection failed: {0}")]
    Projection(String),
}

impl fmt::Display for V3ResponsesSseOutputItemKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            lookup_key_by_val(RESPONSES_OUTPUT_ITEM_KIND_TABLE, *self).unwrap_or("unknown"),
        )
    }
}

// @table:decisions object=ResponsesSseOutputItemPayloadField module=responses-sse
const RESPONSES_OUTPUT_ITEM_PAYLOAD_FIELDS: &[(V3ResponsesSseOutputItemKind, &[&str])] = &[
    (V3ResponsesSseOutputItemKind::OutputText, &["text"]),
    (V3ResponsesSseOutputItemKind::Refusal, &["refusal"]),
    (V3ResponsesSseOutputItemKind::Message, &["content"]),
    (
        V3ResponsesSseOutputItemKind::Reasoning,
        &["summary", "content"],
    ),
    (
        V3ResponsesSseOutputItemKind::FunctionCall,
        &["call_id", "name", "arguments"],
    ),
    (
        V3ResponsesSseOutputItemKind::CustomToolCall,
        &["call_id", "name", "input"],
    ),
];

// @table:decisions object=ResponsesSseOutputItemRewriteField module=responses-sse
const RESPONSES_OUTPUT_ITEM_REWRITE_FIELDS: &[(V3ResponsesSseOutputItemKind, &str)] = &[
    (V3ResponsesSseOutputItemKind::OutputText, "text"),
    (V3ResponsesSseOutputItemKind::FunctionCall, "arguments"),
    (V3ResponsesSseOutputItemKind::CustomToolCall, "input"),
];

pub fn classify_v3_responses_sse_output_item(
    item: &Value,
) -> Result<V3ResponsesSseOutputItem, V3ResponsesSseTreeError> {
    let object = item
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    let item_type = object
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or(V3ResponsesSseTreeError::MissingEventType)?;
    let kind = V3ResponsesSseOutputItemKind::parse(item_type)?;
    let payload = match kind {
        V3ResponsesSseOutputItemKind::OutputText => V3ResponsesSseItemPayload::OutputText {
            text: json_str(object, "text"),
        },
        V3ResponsesSseOutputItemKind::Refusal => V3ResponsesSseItemPayload::Refusal {
            refusal: json_str(object, "refusal"),
        },
        V3ResponsesSseOutputItemKind::Message => V3ResponsesSseItemPayload::Message {
            content: parse_message_content(object.get("content"))?,
            content_present: object.contains_key("content"),
        },
        V3ResponsesSseOutputItemKind::Reasoning => V3ResponsesSseItemPayload::Reasoning {
            summary: parse_reasoning_summary(object.get("summary"))?,
            summary_present: object.contains_key("summary"),
            content: object.get("content").cloned(),
        },
        V3ResponsesSseOutputItemKind::FunctionCall => V3ResponsesSseItemPayload::FunctionCall {
            call_id: json_str(object, "call_id"),
            name: json_str(object, "name"),
            arguments: object.get("arguments").cloned(),
        },
        V3ResponsesSseOutputItemKind::CustomToolCall => V3ResponsesSseItemPayload::CustomToolCall {
            call_id: json_str(object, "call_id"),
            name: json_str(object, "name"),
            input: object.get("input").cloned(),
        },
        _ => V3ResponsesSseItemPayload::StructuredExtensions(collect_extensions_from_map(
            object,
            &["type", "id", "output_index", "status"],
        )),
    };
    let payload_fields: &[&str] =
        routecodex_v3_config::table_fsm::select(RESPONSES_OUTPUT_ITEM_PAYLOAD_FIELDS, |row| {
            row.0 == kind
        })
        .map(|row| row.1)
        .unwrap_or(&[]);
    let mut consumed_fields = vec!["type", "id", "output_index", "status"];
    consumed_fields.extend_from_slice(payload_fields);
    let extensions = collect_extensions_from_map(object, &consumed_fields);
    Ok(V3ResponsesSseOutputItem {
        kind,
        identity: V3ResponsesSseItemIdentity {
            item_id: json_str(object, "id"),
            output_index: json_usize(object, "output_index"),
            status: json_str(object, "status"),
        },
        payload,
        extensions,
        rewritten_content: None,
    })
}

pub fn classify_v3_responses_sse_event(
    event: &Value,
) -> Result<V3ResponsesSseSemanticObject, V3ResponsesSseTreeError> {
    let metadata = V3ResponsesSseProtocolMetadata::from_event(event)?;
    let item_object = event
        .get("item")
        .filter(|value| !value.is_null())
        .map(classify_v3_responses_sse_output_item)
        .transpose()?;
    let item = item_object.as_ref().map(|item| item.kind());
    let content = lookup_str_table(RESPONSES_CONTENT_KIND_TABLE, &metadata.event_type);
    let (content_field, content_value) = ["delta", "text", "refusal"]
        .iter()
        .find_map(|field| {
            event
                .get(*field)
                .and_then(Value::as_str)
                .map(|value| (Some((*field).to_owned()), Some(value.to_owned())))
        })
        .unwrap_or((None, None));
    let extensions = collect_extensions_from_map(
        event
            .as_object()
            .ok_or(V3ResponsesSseTreeError::EventNotObject)?,
        &[
            "type",
            "response_id",
            "output_index",
            "item_id",
            "content_index",
            "sequence_number",
            "item",
            "delta",
            "text",
            "refusal",
            "response",
        ],
    );
    Ok(V3ResponsesSseSemanticObject {
        item,
        content,
        item_object,
        protocol: metadata,
        content_value,
        content_field,
        response: event
            .get("response")
            .filter(|value| !value.is_null())
            .map(parse_response_container)
            .transpose()?,
        extensions,
    })
}

fn apply_typed_content_rewrite(
    item: &mut Value,
    kind: V3ResponsesSseOutputItemKind,
    rewritten: &str,
) {
    if let Some(field) =
        routecodex_v3_config::table_fsm::select(RESPONSES_OUTPUT_ITEM_REWRITE_FIELDS, |row| {
            row.0 == kind
        })
        .map(|row| row.1)
    {
        if let Some(object) = item.as_object_mut() {
            object.insert(field.to_owned(), Value::String(rewritten.to_owned()));
        }
        return;
    }
    match kind {
        V3ResponsesSseOutputItemKind::Message => {
            if let Some(content) = item.get_mut("content").and_then(Value::as_array_mut) {
                for part in content {
                    let Some(part_object) = part.as_object_mut() else {
                        continue;
                    };
                    if part_object.get("type").and_then(Value::as_str) == Some("refusal") {
                        part_object
                            .insert("refusal".to_owned(), Value::String(rewritten.to_owned()));
                        return;
                    }
                    if part_object.get("type").and_then(Value::as_str) == Some("output_text") {
                        part_object.insert("text".to_owned(), Value::String(rewritten.to_owned()));
                        return;
                    }
                }
            }
        }
        V3ResponsesSseOutputItemKind::Reasoning => {
            if let Some(summary) = item.get_mut("summary").and_then(Value::as_array_mut) {
                if let Some(summary_object) = summary.first_mut().and_then(Value::as_object_mut) {
                    summary_object.insert("text".to_owned(), Value::String(rewritten.to_owned()));
                }
            }
        }
        _ => {}
    }
}

fn parse_message_content(
    value: Option<&Value>,
) -> Result<Vec<V3ResponsesSseMessageContentPart>, V3ResponsesSseTreeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let parts = value
        .as_array()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    parts.iter().map(parse_message_content_part).collect()
}

fn parse_message_content_part(
    value: &Value,
) -> Result<V3ResponsesSseMessageContentPart, V3ResponsesSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    let part_type = json_str(object, "type").ok_or(V3ResponsesSseTreeError::MissingEventType)?;
    Ok(V3ResponsesSseMessageContentPart {
        part_type,
        text: json_str(object, "text"),
        refusal: json_str(object, "refusal"),
        extensions: collect_extensions_from_map(object, &["type", "text", "refusal"]),
    })
}

fn parse_reasoning_summary(
    value: Option<&Value>,
) -> Result<Vec<V3ResponsesSseReasoningSummary>, V3ResponsesSseTreeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let parts = value
        .as_array()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    parts.iter().map(parse_reasoning_summary_part).collect()
}

fn parse_reasoning_summary_part(
    value: &Value,
) -> Result<V3ResponsesSseReasoningSummary, V3ResponsesSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    Ok(V3ResponsesSseReasoningSummary {
        summary_type: json_str(object, "type").ok_or(V3ResponsesSseTreeError::MissingEventType)?,
        text: json_str(object, "text"),
        extensions: collect_extensions_from_map(object, &["type", "text"]),
    })
}

fn message_content_part_value(part: &V3ResponsesSseMessageContentPart) -> Value {
    let mut value = serde_json::Map::new();
    value.insert("type".to_owned(), Value::String(part.part_type.clone()));
    insert_opt_str(&mut value, "text", &part.text);
    insert_opt_str(&mut value, "refusal", &part.refusal);
    insert_extensions(&mut value, &part.extensions);
    Value::Object(value)
}

fn reasoning_summary_value(summary: &V3ResponsesSseReasoningSummary) -> Value {
    let mut value = serde_json::Map::new();
    value.insert(
        "type".to_owned(),
        Value::String(summary.summary_type.clone()),
    );
    insert_opt_str(&mut value, "text", &summary.text);
    insert_extensions(&mut value, &summary.extensions);
    Value::Object(value)
}

fn append_tool_text(value: &mut Option<Value>, delta: &str) {
    // Text fragments require the string representation of any preceding value.
    match value {
        Some(Value::String(current)) => current.push_str(delta),
        Some(current) => *current = Value::String(format!("{current}{delta}")),
        None => *value = Some(Value::String(delta.to_owned())),
    }
}

pub fn parse_response_container(
    response: &Value,
) -> Result<V3ResponsesSseResponseContainer, V3ResponsesSseTreeError> {
    let object = response
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    let extensions = collect_extensions_from_map(
        object,
        &[
            "id",
            "status",
            "model",
            "instructions",
            "output",
            "usage",
            "error",
        ],
    );
    let usage = object
        .get("usage")
        .filter(|value| !value.is_null())
        .map(parse_usage)
        .transpose()?;
    let error = object
        .get("error")
        .filter(|value| !value.is_null())
        .map(parse_response_error)
        .transpose()?;
    let output = object
        .get("output")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_array()
                .ok_or(V3ResponsesSseTreeError::OutputNotArray)?
                .iter()
                .map(classify_v3_responses_sse_output_item)
                .collect()
        })
        .transpose()?;
    Ok(V3ResponsesSseResponseContainer {
        id: json_str(object, "id"),
        status: json_str(object, "status"),
        model: json_str(object, "model"),
        instructions: object
            .get("instructions")
            .filter(|value| !value.is_null())
            .cloned(),
        output,
        usage,
        error,
        extensions,
    })
}

fn parse_usage(value: &Value) -> Result<V3ResponsesSseUsage, V3ResponsesSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    Ok(V3ResponsesSseUsage {
        input_tokens: json_u64(object, "input_tokens"),
        output_tokens: json_u64(object, "output_tokens"),
        total_tokens: json_u64(object, "total_tokens"),
        extensions: collect_extensions_from_map(
            object,
            &["input_tokens", "output_tokens", "total_tokens"],
        ),
    })
}

fn parse_response_error(
    value: &Value,
) -> Result<V3ResponsesSseResponseError, V3ResponsesSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3ResponsesSseTreeError::EventNotObject)?;
    Ok(V3ResponsesSseResponseError {
        error_type: json_str(object, "type"),
        code: json_str(object, "code"),
        message: json_str(object, "message"),
        extensions: collect_extensions_from_map(object, &["type", "code", "message"]),
    })
}

#[path = "responses_sse_tree_projection.rs"]
mod responses_sse_tree_projection;
pub use responses_sse_tree_projection::{
    project_v3_responses_sse_event_json, rewrite_v3_responses_sse_content,
};

#[cfg(test)]
#[path = "responses_sse_tree_tests.rs"]
mod tests;
