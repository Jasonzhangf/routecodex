use super::openai_chat_delta_policy as openai_delta_policy;
use crate::sse_trees::sse_table_engine::{
    collect_extensions_from_map, insert_extensions, insert_opt_str, insert_opt_u64, json_str,
    json_u64, step_upstream_sse_phase, V3SseExtension, V3SseTransportObject,
};
use crate::sse_trees::sse_terminal_fsm::{resolve_chat_finish_reason, ChatFinishRule, CHAT_FINISH};
use serde_json::Value;
use std::collections::BTreeMap;
use thiserror::Error;

// @table:decisions object=OpenAiChatSseKnownFieldSet module=openai-chat-sse
const OPENAI_CHAT_SSE_KNOWN_FIELD_SETS: &[(&str, &[&str])] = &[
    (
        "chunk",
        &[
            "object",
            "id",
            "created",
            "model",
            "system_fingerprint",
            "choices",
            "usage",
        ],
    ),
    (
        "usage",
        &["prompt_tokens", "completion_tokens", "total_tokens"],
    ),
    ("choice_delta", &["index", "delta", "finish_reason"]),
    ("tool_call", &["index", "id", "function"]),
    ("json_choice", &["index", "message", "finish_reason"]),
    (
        "json_message",
        &["role", "content", "refusal", "tool_calls"],
    ),
    ("json_content_part", &["type", "text", "refusal"]),
    ("json_tool_call", &["id", "type", "function"]),
];

fn openai_chat_sse_known_fields(scope: &str) -> &'static [&'static str] {
    routecodex_v3_config::table_fsm::lookup_value(OPENAI_CHAT_SSE_KNOWN_FIELD_SETS, scope)
        .unwrap_or(&[])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiChatSseChoiceExtensionAccumulation {
    FirstWins,
    MergeLogprobs,
}

// @table:decisions object=OpenAiChatSseChoiceExtensionAccumulation module=openai-chat-sse
const OPENAI_CHAT_SSE_CHOICE_EXTENSION_ACCUMULATION: &[(
    &str,
    OpenAiChatSseChoiceExtensionAccumulation,
)] = &[(
    "logprobs",
    OpenAiChatSseChoiceExtensionAccumulation::MergeLogprobs,
)];

fn choice_extension_accumulation(name: &str) -> OpenAiChatSseChoiceExtensionAccumulation {
    routecodex_v3_config::table_fsm::lookup_value(
        OPENAI_CHAT_SSE_CHOICE_EXTENSION_ACCUMULATION,
        name,
    )
    .unwrap_or(OpenAiChatSseChoiceExtensionAccumulation::FirstWins)
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiChatSseDeltaClass {
    Empty,
    Role,
    Text,
    Reasoning,
    Refusal,
    ToolCall,
    ToolCalls,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenAiChatSseRewriteClass {
    Text,
    Reasoning,
    Refusal,
    FunctionArguments,
}

#[cfg(test)]
// @table:decisions object=OpenAiChatSseContentRewriteCompatibility module=openai-chat-sse
const OPENAI_CHAT_SSE_CONTENT_REWRITE_COMPATIBILITY: &[(
    OpenAiChatSseDeltaClass,
    OpenAiChatSseRewriteClass,
    bool,
)] = &[
    (
        OpenAiChatSseDeltaClass::Text,
        OpenAiChatSseRewriteClass::Text,
        true,
    ),
    (
        OpenAiChatSseDeltaClass::Reasoning,
        OpenAiChatSseRewriteClass::Reasoning,
        true,
    ),
    (
        OpenAiChatSseDeltaClass::Refusal,
        OpenAiChatSseRewriteClass::Refusal,
        true,
    ),
    (
        OpenAiChatSseDeltaClass::ToolCall,
        OpenAiChatSseRewriteClass::FunctionArguments,
        true,
    ),
    (
        OpenAiChatSseDeltaClass::ToolCalls,
        OpenAiChatSseRewriteClass::FunctionArguments,
        true,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeltaExtensionTarget {
    Content,
    Reasoning,
    Refusal,
    Role,
}

#[cfg(test)]
fn delta_class(delta: &V3OpenAiChatSseDelta) -> OpenAiChatSseDeltaClass {
    match delta {
        V3OpenAiChatSseDelta::Empty => OpenAiChatSseDeltaClass::Empty,
        V3OpenAiChatSseDelta::Role(_) => OpenAiChatSseDeltaClass::Role,
        V3OpenAiChatSseDelta::Text(_) => OpenAiChatSseDeltaClass::Text,
        V3OpenAiChatSseDelta::Reasoning(_) => OpenAiChatSseDeltaClass::Reasoning,
        V3OpenAiChatSseDelta::Refusal(_) => OpenAiChatSseDeltaClass::Refusal,
        V3OpenAiChatSseDelta::ToolCall(_) => OpenAiChatSseDeltaClass::ToolCall,
        V3OpenAiChatSseDelta::ToolCalls(_) => OpenAiChatSseDeltaClass::ToolCalls,
    }
}

#[cfg(test)]
fn rewrite_class(rewrite: &V3OpenAiChatSseContentRewrite) -> OpenAiChatSseRewriteClass {
    match rewrite {
        V3OpenAiChatSseContentRewrite::Text(_) => OpenAiChatSseRewriteClass::Text,
        V3OpenAiChatSseContentRewrite::Reasoning(_) => OpenAiChatSseRewriteClass::Reasoning,
        V3OpenAiChatSseContentRewrite::Refusal(_) => OpenAiChatSseRewriteClass::Refusal,
        V3OpenAiChatSseContentRewrite::FunctionArguments(_) => {
            OpenAiChatSseRewriteClass::FunctionArguments
        }
    }
}

#[cfg(test)]
fn content_rewrite_compatible(
    delta: OpenAiChatSseDeltaClass,
    rewrite: OpenAiChatSseRewriteClass,
) -> bool {
    OPENAI_CHAT_SSE_CONTENT_REWRITE_COMPATIBILITY
        .iter()
        .find(|(row_delta, row_rewrite, _)| *row_delta == delta && *row_rewrite == rewrite)
        .is_some_and(|(_, _, allowed)| *allowed)
}

pub type V3OpenAiChatSseTransportObject = V3SseTransportObject;
pub type V3OpenAiChatSseExtension = V3SseExtension;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseProtocolMetadata {
    pub object: String,
    pub id: Option<String>,
    pub created: Option<u64>,
    pub model: Option<String>,
    pub system_fingerprint: Option<String>,
}

impl V3OpenAiChatSseProtocolMetadata {
    pub fn from_chunk(chunk: &Value) -> Result<Self, V3OpenAiChatSseTreeError> {
        let object = chunk
            .as_object()
            .ok_or(V3OpenAiChatSseTreeError::ChunkNotObject)?;
        let object_type = object
            .get("object")
            .and_then(Value::as_str)
            .filter(|value| *value == "chat.completion.chunk")
            .ok_or(V3OpenAiChatSseTreeError::WrongObjectType)?
            .to_owned();
        Ok(Self {
            object: object_type,
            id: json_str(object, "id"),
            created: json_u64(object, "created"),
            model: json_str(object, "model"),
            system_fingerprint: json_str(object, "system_fingerprint"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseHookInput<'a> {
    pub transport: &'a V3OpenAiChatSseTransportObject,
    pub protocol: &'a V3OpenAiChatSseProtocolMetadata,
    pub semantic: &'a V3OpenAiChatSseSemanticObject,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseSemanticObject {
    pub choices: Vec<V3OpenAiChatSseChoice>,
    pub protocol: V3OpenAiChatSseProtocolMetadata,
    pub usage: Option<V3OpenAiChatSseUsage>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct V3OpenAiChatSseReducerState {
    pub id: Option<String>,
    pub model: Option<String>,
    pub created: Option<u64>,
    pub system_fingerprint: Option<String>,
    pub choices: Vec<V3OpenAiChatSseChoice>,
    pub usage: Option<V3OpenAiChatSseUsage>,
    pub phase: crate::sse_trees::sse_terminal_fsm::V3UpstreamSseStreamPhase,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3OpenAiChatSseMaterializedToolCall {
    pub call_id: Option<String>,
    pub kind: Option<String>,
    pub function_name: Option<String>,
    pub function_arguments: Option<String>,
    pub extensions: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V3OpenAiChatSseMaterializedChoice {
    pub role: Option<String>,
    pub content: String,
    pub reasoning_content: String,
    pub refusal: String,
    pub finish_reason: Option<String>,
    pub tool_calls: BTreeMap<usize, V3OpenAiChatSseMaterializedToolCall>,
    /// Choice-level fields other than `index`/`delta`/`finish_reason`, for
    /// example `logprobs`, preserved on the materialized choice object.
    pub extensions: BTreeMap<String, Value>,
    /// Delta-level fields that are not consumed as Chat semantics, preserved
    /// on the materialized message object.
    pub message_extensions: BTreeMap<String, Value>,
    pub active_tool_call_by_wire_index: BTreeMap<usize, usize>,
    pub tool_call_by_wire_index_and_id: BTreeMap<(usize, String), usize>,
}

impl V3OpenAiChatSseMaterializedChoice {
    fn record_tool_call_for_wire_index(
        &mut self,
        wire_index: usize,
        incoming_id: Option<&str>,
    ) -> usize {
        let active_index = self
            .active_tool_call_by_wire_index
            .get(&wire_index)
            .copied();
        let active_id_is_empty = active_index
            .and_then(|index| self.tool_calls.get(&index))
            .and_then(|call| call.call_id.as_deref())
            .is_none_or(str::is_empty);
        let materialized_index = if let Some(id) = incoming_id {
            let identity = (wire_index, id.to_string());
            if let Some(&index) = self.tool_call_by_wire_index_and_id.get(&identity) {
                index
            } else if let Some(index) = active_index.filter(|_| active_id_is_empty) {
                self.tool_call_by_wire_index_and_id.insert(identity, index);
                index
            } else {
                let index = self.tool_calls.len();
                self.tool_calls
                    .insert(index, V3OpenAiChatSseMaterializedToolCall::default());
                self.tool_call_by_wire_index_and_id.insert(identity, index);
                index
            }
        } else if let Some(index) = active_index {
            index
        } else {
            let index = self.tool_calls.len();
            self.tool_calls
                .insert(index, V3OpenAiChatSseMaterializedToolCall::default());
            index
        };
        self.active_tool_call_by_wire_index
            .insert(wire_index, materialized_index);
        materialized_index
    }

    fn apply_tool_call(&mut self, call: &V3OpenAiChatSseToolCall) {
        let incoming_id = call
            .call_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let materialized_index = self.record_tool_call_for_wire_index(call.position, incoming_id);
        let tool_call = self
            .tool_calls
            .get_mut(&materialized_index)
            .expect("materialized call slot must exist");
        if let Some(id) = incoming_id {
            tool_call.call_id = Some(id.to_string());
        }
        if call
            .name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty())
        {
            tool_call.function_name = call.name.clone();
        }
        if let Some(arguments) = &call.arguments {
            tool_call
                .function_arguments
                .get_or_insert_with(String::new)
                .push_str(arguments);
        }
        if tool_call.kind.is_none() {
            tool_call.kind = Some("function".to_owned());
        }
        for extension in &call.extensions {
            tool_call
                .extensions
                .insert(extension.name.clone(), extension.value.clone());
        }
    }

    fn apply_delta(
        &mut self,
        choice: &V3OpenAiChatSseChoice,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        if let Some(finish_reason) = &choice.finish_reason {
            self.finish_reason = Some(finish_reason.clone());
        }
        for extension in &choice.extensions {
            accumulate_choice_extension(&mut self.extensions, extension);
        }
        match &choice.delta {
            V3OpenAiChatSseDelta::Empty => {}
            V3OpenAiChatSseDelta::Role(role) => self.role = Some(role.clone()),
            V3OpenAiChatSseDelta::Text(text) => self.content.push_str(text),
            V3OpenAiChatSseDelta::Reasoning(text) => self.reasoning_content.push_str(text),
            V3OpenAiChatSseDelta::Refusal(text) => self.refusal.push_str(text),
            V3OpenAiChatSseDelta::ToolCall(call) => self.apply_tool_call(call),
            V3OpenAiChatSseDelta::ToolCalls(calls) => {
                for call in calls {
                    self.apply_tool_call(call);
                }
            }
        }
        // @table:decisions object=OpenAiChatSseDeltaExtensionTarget module=openai-chat-sse
        const DELTA_EXTENSION_TARGETS: &[(&str, DeltaExtensionTarget)] = &[
            ("content", DeltaExtensionTarget::Content),
            ("reasoning_content", DeltaExtensionTarget::Reasoning),
            ("reasoning", DeltaExtensionTarget::Reasoning),
            ("refusal", DeltaExtensionTarget::Refusal),
            ("role", DeltaExtensionTarget::Role),
        ];
        for extension in &choice.delta_extensions {
            if let Some(text) = extension.value.as_str() {
                let target = routecodex_v3_config::table_fsm::select(
                    DELTA_EXTENSION_TARGETS,
                    |(name, _)| *name == extension.name.as_str(),
                )
                .map(|(_, target)| *target);
                match target {
                    Some(DeltaExtensionTarget::Content) => {
                        self.content.push_str(text);
                        continue;
                    }
                    Some(DeltaExtensionTarget::Reasoning) => {
                        self.reasoning_content.push_str(text);
                        continue;
                    }
                    Some(DeltaExtensionTarget::Refusal) => {
                        self.refusal.push_str(text);
                        continue;
                    }
                    Some(DeltaExtensionTarget::Role) => {
                        self.role = Some(text.to_owned());
                        continue;
                    }
                    None => {}
                }
            }
            accumulate_extension(&mut self.message_extensions, extension);
        }
        Ok(())
    }

    fn to_message_value(&self, index: usize) -> Result<Value, V3OpenAiChatSseTreeError> {
        let mut message = serde_json::Map::new();
        message.insert(
            "role".to_owned(),
            Value::String(self.role.clone().unwrap_or_else(|| "assistant".to_owned())),
        );
        message.insert("content".to_owned(), Value::String(self.content.clone()));
        if !self.reasoning_content.is_empty() {
            message.insert(
                "reasoning_content".to_owned(),
                Value::String(self.reasoning_content.clone()),
            );
        }
        if !self.refusal.is_empty() {
            message.insert("refusal".to_owned(), Value::String(self.refusal.clone()));
        }
        if !self.tool_calls.is_empty() {
            let mut calls = Vec::new();
            for (position, call) in &self.tool_calls {
                let id = call.call_id.clone().ok_or_else(|| {
                    V3OpenAiChatSseTreeError::Projection(format!(
                        "Chat tool call[{position}] at choice[{index}] is missing id"
                    ))
                })?;
                let name = call.function_name.clone().ok_or_else(|| {
                    V3OpenAiChatSseTreeError::Projection(format!(
                        "Chat tool call[{position}] at choice[{index}] is missing function name"
                    ))
                })?;
                let mut function = serde_json::json!({"name": name});
                if let Some(arguments) = &call.function_arguments {
                    function["arguments"] = Value::String(arguments.clone());
                }
                let mut projected = serde_json::json!({
                    "id": id,
                    "type": call.kind.clone().unwrap_or_else(|| "function".to_owned()),
                    "function": function
                });
                for (name, value) in &call.extensions {
                    projected[name] = value.clone();
                }
                calls.push(projected);
            }
            message.insert("tool_calls".to_owned(), Value::Array(calls));
        }
        for (name, value) in &self.message_extensions {
            message.entry(name.clone()).or_insert_with(|| value.clone());
        }
        let mut choice = serde_json::Map::new();
        choice.insert("index".to_owned(), Value::from(index));
        choice.insert("message".to_owned(), Value::Object(message));
        choice.insert(
            "finish_reason".to_owned(),
            self.finish_reason
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        for (name, value) in &self.extensions {
            choice.entry(name.clone()).or_insert_with(|| value.clone());
        }
        Ok(Value::Object(choice))
    }
}

impl V3OpenAiChatSseReducerState {
    pub fn has_tool_calls(&self) -> bool {
        self.choices.iter().any(|choice| {
            matches!(
                choice.delta,
                V3OpenAiChatSseDelta::ToolCall(_) | V3OpenAiChatSseDelta::ToolCalls(_)
            )
        })
    }

    pub fn apply_chunk(&mut self, chunk: &Value) -> Result<(), V3OpenAiChatSseTreeError> {
        self.apply_chunk_with_finish_rules(chunk, CHAT_FINISH)
    }

    fn apply_chunk_with_finish_rules(
        &mut self,
        chunk: &Value,
        rules: &[ChatFinishRule],
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        use crate::sse_trees::sse_terminal_fsm::{V3UpstreamSseProtocol, V3UpstreamSseStreamOp};
        // Commit the chunk only after every choice has a valid transition.
        let mut semantic = classify_v3_openai_chat_sse_chunk(chunk)?;
        let mut phase = self.phase;
        for choice in &mut semantic.choices {
            if let Some(reason) = choice
                .finish_reason
                .as_deref()
                .filter(|reason| !reason.trim().is_empty())
            {
                let (normalized, canonical_kind) = resolve_chat_finish_reason(reason, rules)
                    .map_err(|error| V3OpenAiChatSseTreeError::Projection(error.into()))?;
                step_upstream_sse_phase(
                    &mut phase,
                    V3UpstreamSseProtocol::OpenAiChat,
                    V3UpstreamSseStreamOp::ObserveTerminal,
                    Some(canonical_kind),
                )
                .map_err(V3OpenAiChatSseTreeError::Projection)?;
                choice.finish_reason = Some(normalized);
            } else {
                step_upstream_sse_phase(
                    &mut phase,
                    V3UpstreamSseProtocol::OpenAiChat,
                    V3UpstreamSseStreamOp::ReceiveDelta,
                    None,
                )
                .map_err(V3OpenAiChatSseTreeError::Projection)?;
            }
        }
        let metadata = semantic.protocol;
        self.id = metadata.id.or(self.id.take());
        self.model = metadata.model.or(self.model.take());
        self.created = metadata.created.or(self.created);
        self.system_fingerprint = metadata
            .system_fingerprint
            .or(self.system_fingerprint.take());
        self.phase = phase;
        self.extensions.extend(semantic.extensions);
        self.choices.extend(semantic.choices);
        self.usage = semantic.usage.or(self.usage.take());
        Ok(())
    }

    pub fn materialize_completion(&self) -> Result<Value, V3OpenAiChatSseTreeError> {
        let mut choices: BTreeMap<usize, V3OpenAiChatSseMaterializedChoice> = BTreeMap::new();
        for choice in &self.choices {
            choices
                .entry(choice.index)
                .or_default()
                .apply_delta(choice)?;
        }
        if choices.is_empty() {
            return Err(V3OpenAiChatSseTreeError::Projection(
                "Chat stream response did not contain choices".to_owned(),
            ));
        }
        let mut response = serde_json::Map::new();
        response.insert(
            "id".to_owned(),
            Value::String(
                self.id
                    .clone()
                    .unwrap_or_else(|| "chatcmpl_openai_chat_stream".to_owned()),
            ),
        );
        response.insert(
            "object".to_owned(),
            Value::String("chat.completion".to_owned()),
        );
        response.insert(
            "choices".to_owned(),
            Value::Array(
                choices
                    .iter()
                    .map(|(index, choice)| choice.to_message_value(*index))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        );
        if let Some(model) = &self.model {
            response.insert("model".to_owned(), Value::String(model.clone()));
        }
        if let Some(created) = self.created {
            response.insert("created".to_owned(), Value::from(created));
        }
        if let Some(fingerprint) = &self.system_fingerprint {
            response.insert(
                "system_fingerprint".to_owned(),
                Value::String(fingerprint.clone()),
            );
        }
        for extension in &self.extensions {
            response
                .entry(extension.name.clone())
                .or_insert_with(|| extension.value.clone());
        }
        if let Some(usage) = &self.usage {
            let mut usage_value = serde_json::Map::new();
            if let Some(tokens) = usage.prompt_tokens {
                usage_value.insert("prompt_tokens".to_owned(), Value::from(tokens));
            }
            if let Some(tokens) = usage.completion_tokens {
                usage_value.insert("completion_tokens".to_owned(), Value::from(tokens));
            }
            if let Some(tokens) = usage.total_tokens {
                usage_value.insert("total_tokens".to_owned(), Value::from(tokens));
            }
            for extension in &usage.extensions {
                usage_value.insert(extension.name.clone(), extension.value.clone());
            }
            response.insert("usage".to_owned(), Value::Object(usage_value));
        }
        Ok(Value::Object(response))
    }
}

pub trait V3OpenAiChatSseSemanticHook {
    fn notify(&mut self, input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String>;

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError>;
}

pub fn apply_v3_openai_chat_sse_semantic_hook_with_observation(
    semantic: &mut V3OpenAiChatSseSemanticObject,
    transport: &V3OpenAiChatSseTransportObject,
    protocol: &V3OpenAiChatSseProtocolMetadata,
    hook: &mut impl V3OpenAiChatSseSemanticHook,
    observation: Option<&dyn crate::SseObservationErrorSink>,
) -> Result<(), V3OpenAiChatSseTreeError> {
    let input = V3OpenAiChatSseHookInput {
        transport,
        protocol,
        semantic,
    };
    if let Err(error) = hook.notify(&input) {
        if let Some(observation) = observation {
            observation
                .record_observation_error(&format!("OpenAI Chat SSE semantic hook: {error}"))
                .map_err(V3OpenAiChatSseTreeError::Projection)?;
        } else {
            return Err(V3OpenAiChatSseTreeError::Projection(error));
        }
    }
    hook.rewrite(semantic)
}

impl V3OpenAiChatSseSemanticObject {
    pub fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert(
            "object".to_owned(),
            Value::String(self.protocol.object.clone()),
        );
        if let Some(id) = &self.protocol.id {
            value.insert("id".to_owned(), Value::String(id.clone()));
        }
        if let Some(created) = self.protocol.created {
            value.insert("created".to_owned(), Value::from(created));
        }
        if let Some(model) = &self.protocol.model {
            value.insert("model".to_owned(), Value::String(model.clone()));
        }
        if let Some(fingerprint) = &self.protocol.system_fingerprint {
            value.insert(
                "system_fingerprint".to_owned(),
                Value::String(fingerprint.clone()),
            );
        }
        value.insert(
            "choices".to_owned(),
            Value::Array(
                self.choices
                    .iter()
                    .map(V3OpenAiChatSseChoice::to_normalized_value)
                    .collect(),
            ),
        );
        if let Some(usage) = &self.usage {
            let mut usage_value = serde_json::Map::new();
            if let Some(tokens) = usage.prompt_tokens {
                usage_value.insert("prompt_tokens".to_owned(), Value::from(tokens));
            }
            if let Some(tokens) = usage.completion_tokens {
                usage_value.insert("completion_tokens".to_owned(), Value::from(tokens));
            }
            if let Some(tokens) = usage.total_tokens {
                usage_value.insert("total_tokens".to_owned(), Value::from(tokens));
            }
            for extension in &usage.extensions {
                usage_value.insert(extension.name.clone(), extension.value.clone());
            }
            value.insert("usage".to_owned(), Value::Object(usage_value));
        }
        for extension in &self.extensions {
            value.insert(extension.name.clone(), extension.value.clone());
        }
        Value::Object(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseChoice {
    pub index: usize,
    pub delta: V3OpenAiChatSseDelta,
    pub finish_reason: Option<String>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
    pub delta_extensions: Vec<V3OpenAiChatSseExtension>,
}

impl V3OpenAiChatSseToolCall {
    fn to_value(&self) -> Value {
        let mut function = serde_json::Map::new();
        if let Some(name) = &self.name {
            function.insert("name".to_owned(), Value::String(name.clone()));
        }
        if let Some(arguments) = &self.arguments {
            function.insert("arguments".to_owned(), Value::String(arguments.clone()));
        }
        let mut tool_call = serde_json::Map::new();
        tool_call.insert("index".to_owned(), Value::from(self.position));
        if let Some(id) = &self.call_id {
            tool_call.insert("id".to_owned(), Value::String(id.clone()));
        }
        tool_call.insert("function".to_owned(), Value::Object(function));
        for extension in &self.extensions {
            tool_call.insert(extension.name.clone(), extension.value.clone());
        }
        Value::Object(tool_call)
    }
}

impl V3OpenAiChatSseChoice {
    pub fn to_normalized_value(&self) -> Value {
        let mut delta = serde_json::Map::new();
        match &self.delta {
            V3OpenAiChatSseDelta::Text(text) => {
                delta.insert("content".to_owned(), Value::String(text.clone()));
            }
            V3OpenAiChatSseDelta::Reasoning(text) => {
                delta.insert("reasoning_content".to_owned(), Value::String(text.clone()));
            }
            V3OpenAiChatSseDelta::Refusal(refusal) => {
                delta.insert("refusal".to_owned(), Value::String(refusal.clone()));
            }
            V3OpenAiChatSseDelta::ToolCall(call) => {
                delta.insert("tool_calls".to_owned(), Value::Array(vec![call.to_value()]));
            }
            V3OpenAiChatSseDelta::ToolCalls(calls) => {
                delta.insert(
                    "tool_calls".to_owned(),
                    Value::Array(
                        calls
                            .iter()
                            .map(V3OpenAiChatSseToolCall::to_value)
                            .collect(),
                    ),
                );
            }
            V3OpenAiChatSseDelta::Empty | V3OpenAiChatSseDelta::Role(_) => {}
        }
        if let V3OpenAiChatSseDelta::Role(role) = &self.delta {
            delta.insert("role".to_owned(), Value::String(role.clone()));
        }
        for extension in &self.delta_extensions {
            delta.insert(extension.name.clone(), extension.value.clone());
        }
        let mut value = serde_json::Map::new();
        value.insert("index".to_owned(), Value::from(self.index));
        value.insert("delta".to_owned(), Value::Object(delta));
        if let Some(finish_reason) = &self.finish_reason {
            value.insert(
                "finish_reason".to_owned(),
                Value::String(finish_reason.clone()),
            );
        } else {
            value.insert("finish_reason".to_owned(), Value::Null);
        }
        for extension in &self.extensions {
            value.insert(extension.name.clone(), extension.value.clone());
        }
        Value::Object(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3OpenAiChatSseDelta {
    Empty,
    Role(String),
    Text(String),
    Reasoning(String),
    Refusal(String),
    ToolCall(V3OpenAiChatSseToolCall),
    ToolCalls(Vec<V3OpenAiChatSseToolCall>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatSseToolCall {
    pub position: usize,
    pub call_id: Option<String>,
    pub name: Option<String>,
    pub arguments: Option<String>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3OpenAiChatSseContentRewrite {
    Text(String),
    Reasoning(String),
    Refusal(String),
    FunctionArguments(String),
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum V3OpenAiChatSseTreeError {
    #[error("OpenAI Chat SSE chunk must be a JSON object")]
    ChunkNotObject,
    #[error("OpenAI Chat SSE chunk object must be chat.completion.chunk")]
    WrongObjectType,
    #[error("OpenAI Chat SSE chunk choices must be an array")]
    ChoicesNotArray,
    #[error("OpenAI Chat SSE choice must be a JSON object")]
    ChoiceNotObject,
    #[error("OpenAI Chat SSE choice index is missing or invalid")]
    ChoiceIndexInvalid,
    #[error("OpenAI Chat SSE delta must be an object")]
    DeltaNotObject,
    #[error("OpenAI Chat SSE tool call must be an object")]
    ToolCallNotObject,
    #[error("OpenAI Chat SSE usage must be an object")]
    UsageNotObject,
    #[error("OpenAI Chat SSE finish reason must be a string or null")]
    FinishReasonNotString,
    #[error("OpenAI Chat SSE content rewrite is incompatible with the delta")]
    IncompatibleContentRewrite,
    #[error("OpenAI Chat SSE projection failed: {0}")]
    Projection(String),
}

pub fn classify_v3_openai_chat_sse_chunk(
    chunk: &Value,
) -> Result<V3OpenAiChatSseSemanticObject, V3OpenAiChatSseTreeError> {
    let object = chunk
        .as_object()
        .ok_or(V3OpenAiChatSseTreeError::ChunkNotObject)?;
    let choices = object
        .get("choices")
        .and_then(Value::as_array)
        .ok_or(V3OpenAiChatSseTreeError::ChoicesNotArray)?;
    let protocol = V3OpenAiChatSseProtocolMetadata::from_chunk(chunk)?;
    let usage = object
        .get("usage")
        .filter(|value| !value.is_null())
        .map(parse_chat_usage)
        .transpose()?;
    let extensions = collect_extensions_from_map(object, openai_chat_sse_known_fields("chunk"));
    choices
        .iter()
        .map(classify_choice)
        .collect::<Result<Vec<_>, _>>()
        .map(|choices| V3OpenAiChatSseSemanticObject {
            choices,
            protocol,
            usage,
            extensions,
        })
}

#[cfg(test)]
pub fn rewrite_v3_openai_chat_sse_content(
    choice: &mut V3OpenAiChatSseChoice,
    rewrite: V3OpenAiChatSseContentRewrite,
) -> Result<(), V3OpenAiChatSseTreeError> {
    if !content_rewrite_compatible(delta_class(&choice.delta), rewrite_class(&rewrite)) {
        return Err(V3OpenAiChatSseTreeError::IncompatibleContentRewrite);
    }
    match (&mut choice.delta, rewrite) {
        (V3OpenAiChatSseDelta::Text(value), V3OpenAiChatSseContentRewrite::Text(rewritten))
        | (
            V3OpenAiChatSseDelta::Reasoning(value),
            V3OpenAiChatSseContentRewrite::Reasoning(rewritten),
        )
        | (
            V3OpenAiChatSseDelta::Refusal(value),
            V3OpenAiChatSseContentRewrite::Refusal(rewritten),
        )
        | (
            V3OpenAiChatSseDelta::ToolCall(V3OpenAiChatSseToolCall {
                arguments: Some(value),
                ..
            }),
            V3OpenAiChatSseContentRewrite::FunctionArguments(rewritten),
        ) => {
            *value = rewritten;
            Ok(())
        }
        (
            V3OpenAiChatSseDelta::ToolCalls(calls),
            V3OpenAiChatSseContentRewrite::FunctionArguments(rewritten),
        ) => {
            if let Some(call) = calls.iter_mut().find(|call| call.arguments.is_some()) {
                call.arguments = Some(rewritten);
                Ok(())
            } else {
                Err(V3OpenAiChatSseTreeError::IncompatibleContentRewrite)
            }
        }
        _ => Err(V3OpenAiChatSseTreeError::IncompatibleContentRewrite),
    }
}

pub fn project_v3_openai_chat_sse_chunk_json(semantic: &V3OpenAiChatSseSemanticObject) -> Value {
    semantic.to_normalized_value()
}

fn classify_choice(choice: &Value) -> Result<V3OpenAiChatSseChoice, V3OpenAiChatSseTreeError> {
    let object = choice
        .as_object()
        .ok_or(V3OpenAiChatSseTreeError::ChoiceNotObject)?;
    let index = object
        .get("index")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .ok_or(V3OpenAiChatSseTreeError::ChoiceIndexInvalid)?;
    let delta = object
        .get("delta")
        .ok_or(V3OpenAiChatSseTreeError::DeltaNotObject)?;
    let delta_object = delta
        .as_object()
        .ok_or(V3OpenAiChatSseTreeError::DeltaNotObject)?;
    let has_tool_calls = delta_object
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| !calls.is_empty());
    let has_content = delta_object
        .get("content")
        .and_then(Value::as_str)
        .is_some();
    let has_reasoning = delta_object
        .get("reasoning_content")
        .or_else(|| delta_object.get("reasoning"))
        .and_then(Value::as_str)
        .is_some();
    let has_refusal = delta_object
        .get("refusal")
        .and_then(Value::as_str)
        .is_some();
    let has_role = delta_object.get("role").and_then(Value::as_str).is_some();
    let decision = openai_delta_policy::classify_openai_chat_delta(
        openai_delta_policy::OpenAiChatDeltaFacts {
            has_tool_calls,
            has_content,
            has_reasoning,
            has_refusal,
            has_role,
        },
    );
    let semantic_delta = match decision.kind {
        openai_delta_policy::OpenAiChatDeltaKind::ToolCalls => {
            let tool_calls = delta_object
                .get("tool_calls")
                .and_then(Value::as_array)
                .ok_or(V3OpenAiChatSseTreeError::ToolCallNotObject)?;
            let calls = tool_calls
                .iter()
                .map(|call| {
                    let call_object = call
                        .as_object()
                        .ok_or(V3OpenAiChatSseTreeError::ToolCallNotObject)?;
                    let function = call_object.get("function").and_then(Value::as_object);
                    Ok(V3OpenAiChatSseToolCall {
                        position: call_object
                            .get("index")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as usize,
                        call_id: json_str(call_object, "id"),
                        name: function.and_then(|value| json_str(value, "name")),
                        arguments: function
                            .and_then(|value| argument_text_field(value, "arguments")),
                        extensions: tool_call_extensions(
                            call_object,
                            openai_chat_sse_known_fields("tool_call"),
                        ),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            V3OpenAiChatSseDelta::ToolCalls(calls)
        }
        openai_delta_policy::OpenAiChatDeltaKind::Text => {
            let value = delta_object.get("content").and_then(Value::as_str);
            V3OpenAiChatSseDelta::Text(value.unwrap_or_default().to_owned())
        }
        openai_delta_policy::OpenAiChatDeltaKind::Reasoning => {
            let value = delta_object
                .get("reasoning_content")
                .or_else(|| delta_object.get("reasoning"))
                .and_then(Value::as_str);
            V3OpenAiChatSseDelta::Reasoning(value.unwrap_or_default().to_owned())
        }
        openai_delta_policy::OpenAiChatDeltaKind::Refusal => {
            let value = delta_object.get("refusal").and_then(Value::as_str);
            V3OpenAiChatSseDelta::Refusal(value.unwrap_or_default().to_owned())
        }
        openai_delta_policy::OpenAiChatDeltaKind::Role => {
            let value = delta_object.get("role").and_then(Value::as_str);
            V3OpenAiChatSseDelta::Role(value.unwrap_or_default().to_owned())
        }
        openai_delta_policy::OpenAiChatDeltaKind::Empty => V3OpenAiChatSseDelta::Empty,
    };
    // Only the primary semantic field is consumed. Co-located fields remain
    // available to both wire projection and complete-response materialization.
    let consumed: &[&str] = decision.consumed;
    let delta_extensions = collect_extensions_from_map(delta_object, consumed);
    let extensions =
        collect_extensions_from_map(object, openai_chat_sse_known_fields("choice_delta"));
    let finish_reason = match object.get("finish_reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(reason)) => Some(reason.clone()),
        Some(_) => return Err(V3OpenAiChatSseTreeError::FinishReasonNotString),
    };
    Ok(V3OpenAiChatSseChoice {
        index,
        delta: semantic_delta,
        finish_reason,
        extensions,
        delta_extensions,
    })
}

fn accumulate_extension(
    target: &mut BTreeMap<String, Value>,
    extension: &V3OpenAiChatSseExtension,
) {
    target
        .entry(extension.name.clone())
        .or_insert_with(|| extension.value.clone());
}

/// Choice extensions can repeat across chunks. `logprobs` in particular is
/// emitted one token per chunk, so merge it in stream order instead of keeping
/// only the first observation.
fn accumulate_choice_extension(
    target: &mut BTreeMap<String, Value>,
    extension: &V3OpenAiChatSseExtension,
) {
    match choice_extension_accumulation(&extension.name) {
        OpenAiChatSseChoiceExtensionAccumulation::FirstWins => {
            accumulate_extension(target, extension);
        }
        OpenAiChatSseChoiceExtensionAccumulation::MergeLogprobs => {
            match target.get_mut(&extension.name) {
                Some(existing) => merge_logprobs_value(existing, &extension.value),
                None => {
                    target.insert(extension.name.clone(), extension.value.clone());
                }
            }
        }
    }
}

fn merge_logprobs_value(existing: &mut Value, incoming: &Value) {
    if incoming.is_null() {
        return;
    }
    if existing.is_null() {
        *existing = incoming.clone();
        return;
    }
    if !(existing.is_object() && incoming.is_object()) {
        *existing = incoming.clone();
        return;
    }
    let incoming = incoming.as_object().expect("object checked");
    let existing = existing.as_object_mut().expect("object checked");
    for (name, value) in incoming {
        match existing.get_mut(name) {
            // A later chunk can repeat a field with an explicit null while the
            // other fields still carry accumulated tokens. A null observation
            // must never erase a value that was already received.
            Some(slot) if value.is_null() && !slot.is_null() => {}
            Some(slot) if slot.is_null() => *slot = value.clone(),
            Some(Value::Array(slot)) if value.is_array() => {
                slot.extend(value.as_array().expect("array checked").iter().cloned());
            }
            Some(slot) => *slot = value.clone(),
            None => {
                existing.insert(name.clone(), value.clone());
            }
        }
    }
}

fn argument_text_field(object: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    match object.get(field) {
        Some(Value::String(value)) => Some(value.clone()),
        Some(value) => Some(value.to_string()),
        None => None,
    }
}

fn tool_call_extensions(
    object: &serde_json::Map<String, Value>,
    known: &[&str],
) -> Vec<V3OpenAiChatSseExtension> {
    let mut extensions = collect_extensions_from_map(object, known);
    if object
        .get("function")
        .and_then(|function| function.get("arguments"))
        .is_some_and(|arguments| !arguments.is_string())
    {
        let mut association = object
            .get("routecodex_chat_extension")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        association.insert(
            "responses_arguments_serialized".to_string(),
            Value::Bool(true),
        );
        extensions.retain(|extension| extension.name != "routecodex_chat_extension");
        extensions.push(V3OpenAiChatSseExtension {
            name: "routecodex_chat_extension".to_string(),
            value: Value::Object(association),
        });
    }
    extensions
}

fn parse_chat_usage(value: &Value) -> Result<V3OpenAiChatSseUsage, V3OpenAiChatSseTreeError> {
    let object = value
        .as_object()
        .ok_or(V3OpenAiChatSseTreeError::UsageNotObject)?;
    Ok(V3OpenAiChatSseUsage {
        prompt_tokens: json_u64(object, "prompt_tokens"),
        completion_tokens: json_u64(object, "completion_tokens"),
        total_tokens: json_u64(object, "total_tokens"),
        extensions: collect_extensions_from_map(object, openai_chat_sse_known_fields("usage")),
    })
}

/// Typed non-streaming Chat completion document.
///
/// Chat JSON and Chat SSE use different wire envelopes, but both are decoded
/// into explicit protocol nodes before Relay performs any cross-protocol
/// projection. The JSON boundary may inspect `Value`; no raw document is
/// retained in this tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatJsonDocument {
    pub object: String,
    pub id: Option<String>,
    pub created: Option<u64>,
    pub model: Option<String>,
    pub system_fingerprint: Option<String>,
    pub choices: Vec<V3OpenAiChatJsonChoice>,
    pub usage: Option<V3OpenAiChatJsonUsage>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatJsonChoice {
    pub index: usize,
    pub message: V3OpenAiChatJsonMessage,
    pub finish_reason: Option<String>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatJsonMessage {
    pub role: Option<String>,
    pub content: Option<V3OpenAiChatJsonContent>,
    pub content_present: bool,
    pub refusal: Option<String>,
    pub refusal_present: bool,
    pub tool_calls: Vec<V3OpenAiChatJsonToolCall>,
    pub tool_calls_present: bool,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3OpenAiChatJsonContent {
    Text(String),
    Parts(Vec<V3OpenAiChatJsonContentPart>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatJsonContentPart {
    pub part_type: String,
    pub text: Option<String>,
    pub refusal: Option<String>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3OpenAiChatJsonToolCall {
    pub call_id: Option<String>,
    pub call_type: Option<String>,
    pub function_name: Option<String>,
    pub function_arguments: Option<String>,
    pub extensions: Vec<V3OpenAiChatSseExtension>,
}

pub type V3OpenAiChatJsonUsage = V3OpenAiChatSseUsage;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum V3OpenAiChatJsonTreeError {
    #[error("OpenAI Chat JSON document must be an object")]
    DocumentNotObject,
    #[error("OpenAI Chat JSON object must be chat.completion")]
    WrongObjectType,
    #[error("OpenAI Chat JSON choices must be an array")]
    ChoicesNotArray,
    #[error("OpenAI Chat JSON choice must be an object")]
    ChoiceNotObject,
    #[error("OpenAI Chat JSON choice index is missing or invalid")]
    ChoiceIndexInvalid,
    #[error("OpenAI Chat JSON choice message must be an object")]
    MessageNotObject,
    #[error("OpenAI Chat JSON message content has unsupported shape")]
    ContentShapeInvalid,
    #[error("OpenAI Chat JSON content part must be an object")]
    ContentPartNotObject,
    #[error("OpenAI Chat JSON tool call must be an object")]
    ToolCallNotObject,
    #[error("OpenAI Chat JSON tool call function must be an object")]
    ToolFunctionNotObject,
    #[error("OpenAI Chat JSON usage must be an object")]
    UsageNotObject,
    #[error("OpenAI Chat JSON projection failed: {0}")]
    Projection(String),
}

impl V3OpenAiChatJsonDocument {
    pub fn from_json(value: &Value) -> Result<Self, V3OpenAiChatJsonTreeError> {
        let object = value
            .as_object()
            .ok_or(V3OpenAiChatJsonTreeError::DocumentNotObject)?;
        let object_type = object
            .get("object")
            .and_then(Value::as_str)
            .filter(|value| *value == "chat.completion")
            .ok_or(V3OpenAiChatJsonTreeError::WrongObjectType)?
            .to_owned();
        let choices = object
            .get("choices")
            .and_then(Value::as_array)
            .ok_or(V3OpenAiChatJsonTreeError::ChoicesNotArray)?
            .iter()
            .map(parse_v3_openai_chat_json_choice)
            .collect::<Result<Vec<_>, _>>()?;
        let usage = object
            .get("usage")
            .map(parse_v3_openai_chat_json_usage)
            .transpose()?;
        Ok(Self {
            object: object_type,
            id: json_str(object, "id"),
            created: object.get("created").and_then(Value::as_u64),
            model: json_str(object, "model"),
            system_fingerprint: json_str(object, "system_fingerprint"),
            choices,
            usage,
            extensions: collect_extensions_from_map(object, openai_chat_sse_known_fields("chunk")),
        })
    }

    pub fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("object".to_owned(), Value::String(self.object.clone()));
        insert_opt_str(&mut value, "id", &self.id);
        insert_opt_u64(&mut value, "created", self.created);
        insert_opt_str(&mut value, "model", &self.model);
        insert_opt_str(&mut value, "system_fingerprint", &self.system_fingerprint);
        value.insert(
            "choices".to_owned(),
            Value::Array(
                self.choices
                    .iter()
                    .map(V3OpenAiChatJsonChoice::to_normalized_value)
                    .collect(),
            ),
        );
        if let Some(usage) = &self.usage {
            value.insert("usage".to_owned(), usage.to_normalized_value());
        }
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

impl V3OpenAiChatJsonChoice {
    fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("index".to_owned(), Value::from(self.index));
        value.insert("message".to_owned(), self.message.to_normalized_value());
        value.insert(
            "finish_reason".to_owned(),
            self.finish_reason
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

impl V3OpenAiChatJsonMessage {
    fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        insert_opt_str(&mut value, "role", &self.role);
        if self.content_present {
            value.insert(
                "content".to_owned(),
                self.content
                    .as_ref()
                    .map(V3OpenAiChatJsonContent::to_normalized_value)
                    .unwrap_or(Value::Null),
            );
        }
        if self.refusal_present {
            value.insert(
                "refusal".to_owned(),
                self.refusal
                    .as_ref()
                    .map(|refusal| Value::String(refusal.clone()))
                    .unwrap_or(Value::Null),
            );
        }
        if self.tool_calls_present {
            value.insert(
                "tool_calls".to_owned(),
                Value::Array(
                    self.tool_calls
                        .iter()
                        .map(V3OpenAiChatJsonToolCall::to_normalized_value)
                        .collect(),
                ),
            );
        }
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

impl V3OpenAiChatJsonContent {
    fn to_normalized_value(&self) -> Value {
        match self {
            Self::Text(text) => Value::String(text.clone()),
            Self::Parts(parts) => Value::Array(
                parts
                    .iter()
                    .map(V3OpenAiChatJsonContentPart::to_normalized_value)
                    .collect(),
            ),
        }
    }
}

impl V3OpenAiChatJsonContentPart {
    fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        value.insert("type".to_owned(), Value::String(self.part_type.clone()));
        insert_opt_str(&mut value, "text", &self.text);
        insert_opt_str(&mut value, "refusal", &self.refusal);
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

impl V3OpenAiChatJsonToolCall {
    fn to_normalized_value(&self) -> Value {
        let mut function = serde_json::Map::new();
        insert_opt_str(&mut function, "name", &self.function_name);
        insert_opt_str(&mut function, "arguments", &self.function_arguments);
        let mut value = serde_json::Map::new();
        insert_opt_str(&mut value, "id", &self.call_id);
        insert_opt_str(&mut value, "type", &self.call_type);
        value.insert("function".to_owned(), Value::Object(function));
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

impl V3OpenAiChatSseUsage {
    fn to_normalized_value(&self) -> Value {
        let mut value = serde_json::Map::new();
        insert_opt_u64(&mut value, "prompt_tokens", self.prompt_tokens);
        insert_opt_u64(&mut value, "completion_tokens", self.completion_tokens);
        insert_opt_u64(&mut value, "total_tokens", self.total_tokens);
        insert_extensions(&mut value, &self.extensions);
        Value::Object(value)
    }
}

fn parse_v3_openai_chat_json_choice(
    value: &Value,
) -> Result<V3OpenAiChatJsonChoice, V3OpenAiChatJsonTreeError> {
    let object = value
        .as_object()
        .ok_or(V3OpenAiChatJsonTreeError::ChoiceNotObject)?;
    let index = object
        .get("index")
        .and_then(Value::as_u64)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(V3OpenAiChatJsonTreeError::ChoiceIndexInvalid)?;
    let message = parse_v3_openai_chat_json_message(
        object
            .get("message")
            .ok_or(V3OpenAiChatJsonTreeError::MessageNotObject)?,
    )?;
    Ok(V3OpenAiChatJsonChoice {
        index,
        message,
        finish_reason: json_str(object, "finish_reason"),
        extensions: collect_extensions_from_map(
            object,
            openai_chat_sse_known_fields("json_choice"),
        ),
    })
}

fn parse_v3_openai_chat_json_message(
    value: &Value,
) -> Result<V3OpenAiChatJsonMessage, V3OpenAiChatJsonTreeError> {
    let object = value
        .as_object()
        .ok_or(V3OpenAiChatJsonTreeError::MessageNotObject)?;
    let content = match object.get("content") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(V3OpenAiChatJsonContent::Text(text.clone())),
        Some(Value::Array(parts)) => Some(V3OpenAiChatJsonContent::Parts(
            parts
                .iter()
                .map(parse_v3_openai_chat_json_content_part)
                .collect::<Result<Vec<_>, _>>()?,
        )),
        Some(_) => return Err(V3OpenAiChatJsonTreeError::ContentShapeInvalid),
    };
    let tool_calls = object
        .get("tool_calls")
        .map(|value| {
            value
                .as_array()
                .ok_or(V3OpenAiChatJsonTreeError::ToolCallNotObject)?
                .iter()
                .map(parse_v3_openai_chat_json_tool_call)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    Ok(V3OpenAiChatJsonMessage {
        role: json_str(object, "role"),
        content,
        content_present: object.contains_key("content"),
        refusal: json_str(object, "refusal"),
        refusal_present: object.contains_key("refusal"),
        tool_calls,
        tool_calls_present: object.contains_key("tool_calls"),
        extensions: collect_extensions_from_map(
            object,
            openai_chat_sse_known_fields("json_message"),
        ),
    })
}

fn parse_v3_openai_chat_json_content_part(
    value: &Value,
) -> Result<V3OpenAiChatJsonContentPart, V3OpenAiChatJsonTreeError> {
    let object = value
        .as_object()
        .ok_or(V3OpenAiChatJsonTreeError::ContentPartNotObject)?;
    let part_type =
        json_str(object, "type").ok_or(V3OpenAiChatJsonTreeError::ContentPartNotObject)?;
    Ok(V3OpenAiChatJsonContentPart {
        part_type,
        text: json_str(object, "text"),
        refusal: json_str(object, "refusal"),
        extensions: collect_extensions_from_map(
            object,
            openai_chat_sse_known_fields("json_content_part"),
        ),
    })
}

fn parse_v3_openai_chat_json_tool_call(
    value: &Value,
) -> Result<V3OpenAiChatJsonToolCall, V3OpenAiChatJsonTreeError> {
    let object = value
        .as_object()
        .ok_or(V3OpenAiChatJsonTreeError::ToolCallNotObject)?;
    let function = object
        .get("function")
        .and_then(Value::as_object)
        .ok_or(V3OpenAiChatJsonTreeError::ToolFunctionNotObject)?;
    Ok(V3OpenAiChatJsonToolCall {
        call_id: json_str(object, "id"),
        call_type: json_str(object, "type"),
        function_name: json_str(function, "name"),
        function_arguments: argument_text_field(function, "arguments"),
        extensions: tool_call_extensions(object, openai_chat_sse_known_fields("json_tool_call")),
    })
}

fn parse_v3_openai_chat_json_usage(
    value: &Value,
) -> Result<V3OpenAiChatJsonUsage, V3OpenAiChatJsonTreeError> {
    parse_chat_usage(value).map_err(|_| V3OpenAiChatJsonTreeError::UsageNotObject)
}

#[cfg(test)]
#[path = "openai_chat_sse_tree_tests.rs"]
mod tests;
