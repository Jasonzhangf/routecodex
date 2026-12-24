use super::V3HubEntryProtocol;
use crate::protocol_tables::responses_item_extension_field_pairs;
use crate::protocol_tables::stage_tables::{run_stage, V3Stage, V3StageOperator};
use provider_compat_core::namespace_tools::resolve_responses_tool_declarations;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
#[path = "responses_openai_codec/chat_extension_merge.rs"]
mod chat_extension_merge;
#[path = "responses_openai_codec/tool_output.rs"]
mod tool_output;
// @table:decisions object=ResponsesToolOutputItemFields module=runtime-responses-openai-codec
const RESPONSES_TOOL_OUTPUT_ITEM_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("id", true),
    ("status", true),
    ("call_id", true),
    ("tool_call_id", true),
    ("tool_use_id", true),
    ("output", true),
    ("content", true),
    ("routecodex_chat_extension", true),
];
// @table:decisions object=ResponsesToolOutputIdentityFields module=runtime-responses-openai-codec
const RESPONSES_TOOL_OUTPUT_IDENTITY_FIELDS: &[(&str, bool)] =
    &[("name", true), ("namespace", true)];
// @table:decisions object=ResponsesToolResultAcceptedStatuses module=runtime-responses-openai-codec
const RESPONSES_TOOL_RESULT_ACCEPTED_STATUSES: &[(&str, bool)] =
    &[("completed", true), ("incomplete", true)];
// @table:decisions object=ResponsesToolSchemaPropertyFields module=runtime-responses-openai-codec
const RESPONSES_TOOL_SCHEMA_PROPERTY_FIELDS: &[(&str, bool)] = &[
    ("type", true),
    ("description", true),
    ("items", true),
    ("enum", true),
];

const ANTHROPIC_REASONING_EXTENSION: &str = "anthropic_reasoning";
const ANTHROPIC_REASONING_BLOCKS_EXTENSION: &str = "anthropic_reasoning_blocks";
pub(super) const RESPONSES_REASONING_ITEMS_EXTENSION: &str = "responses_reasoning_items";
pub(super) const RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION: &str = "responses_native_search_item";
pub(super) use tool_output::{
    canonical_content as responses_tool_output_content, image_url as responses_image_url,
};

// @table:decisions object=ResponsesRequestExtensionFields module=responses-openai-codec
const RESPONSES_REQUEST_EXTENSION_FIELDS: &[(&str, bool)] =
    &[("prompt_cache_key", true), ("store", true), ("text", true)];

// @table:decisions object=ResponsesReasoningTextFields module=responses-openai-codec
const RESPONSES_REASONING_TEXT_FIELDS: &[(&str, bool)] = &[
    ("text", true),
    ("content", true),
    ("summary", true),
    ("reasoning_content", true),
    ("thinking", true),
];

// @table:decisions object=ResponsesImageSourceKeyFields module=responses-openai-codec
const RESPONSES_IMAGE_SOURCE_KEY_FIELDS: &[(&str, bool)] = &[
    ("image_url", true),
    ("url", true),
    ("file_url", true),
    ("data", true),
];

// @table:decisions object=ResponsesImageMediaTypeFields module=responses-openai-codec
const RESPONSES_IMAGE_MEDIA_TYPE_FIELDS: &[(&str, bool)] =
    &[("media_type", true), ("mime_type", true)];

// @table:decisions object=ResponsesInputItemKind module=responses-openai-codec
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesInputItemKind {
    AdditionalTools,
    Message,
    OutputText,
    Reasoning,
    AssistantToolCall,
    ToolResult,
    ToolSearchCall,
    ToolSearchOutput,
    AgentMessage,
    Compaction,
    Unsupported,
}

// @table:decisions object=ResponsesInputItemKinds module=runtime-codecs
const RESPONSES_INPUT_ITEM_KINDS: &[(&str, ResponsesInputItemKind)] = &[
    ("additional_tools", ResponsesInputItemKind::AdditionalTools),
    ("message", ResponsesInputItemKind::Message),
    ("output_text", ResponsesInputItemKind::OutputText),
    ("reasoning", ResponsesInputItemKind::Reasoning),
    ("function_call", ResponsesInputItemKind::AssistantToolCall),
    ("tool_call", ResponsesInputItemKind::AssistantToolCall),
    (
        "custom_tool_call",
        ResponsesInputItemKind::AssistantToolCall,
    ),
    ("function_call_output", ResponsesInputItemKind::ToolResult),
    ("tool_call_output", ResponsesInputItemKind::ToolResult),
    (
        "custom_tool_call_output",
        ResponsesInputItemKind::ToolResult,
    ),
    ("tool_result", ResponsesInputItemKind::ToolResult),
    ("tool_message", ResponsesInputItemKind::ToolResult),
    ("tool_search_call", ResponsesInputItemKind::ToolSearchCall),
    (
        "tool_search_output",
        ResponsesInputItemKind::ToolSearchOutput,
    ),
    ("agent_message", ResponsesInputItemKind::AgentMessage),
    ("compaction", ResponsesInputItemKind::Compaction),
];

fn classify_responses_input_item_kind(item_type: &str) -> ResponsesInputItemKind {
    routecodex_v3_config::table_fsm::select(RESPONSES_INPUT_ITEM_KINDS, |(candidate, _)| {
        candidate == &item_type
    })
    .map(|(_, kind)| *kind)
    .unwrap_or(ResponsesInputItemKind::Unsupported)
}

// @table:decisions object=ResponsesManagedToolDeclarationType module=responses-openai-codec
const RESPONSES_MANAGED_TOOL_DECLARATION_TYPES: &[(&str, bool)] =
    &[("namespace", true), ("function", true), ("custom", true)];

// @table:decisions object=ResponsesOpaquePartType module=responses-openai-codec
const RESPONSES_OPAQUE_PART_TYPES: &[(&str, bool)] = &[("encrypted_content", true)];

fn in_managed_declaration_types(kind: Option<&str>) -> bool {
    kind.is_some_and(|kind| {
        routecodex_v3_config::table_fsm::select(
            RESPONSES_MANAGED_TOOL_DECLARATION_TYPES,
            |(candidate, _)| *candidate == kind,
        )
        .map(|(_, keep)| *keep)
        .unwrap_or(false)
    })
}

fn is_opaque_part_type(part_type: Option<&str>) -> bool {
    part_type.is_some_and(|part_type| {
        routecodex_v3_config::table_fsm::select(RESPONSES_OPAQUE_PART_TYPES, |(candidate, _)| {
            *candidate == part_type
        })
        .map(|(_, keep)| *keep)
        .unwrap_or(false)
    })
}
pub(crate) fn build_v3_chat_canonical_request_from_responses_payload(
    payload: &Value,
) -> Result<Value, String> {
    build_v3_chat_canonical_request_from_responses_semantic(payload, V3HubEntryProtocol::Responses)
}

fn build_responses_chat_messages_and_tools(
    payload: &Value,
    native_responses: bool,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let root = payload.as_object().ok_or_else(|| {
        "Responses request payload must be an object before OpenAI Chat encoding".to_string()
    })?;
    let input = match root.get("input") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::String(text)) => vec![json!({
            "type": "message",
            "role": "user",
            "content": text
        })],
        _ => {
            return Err(
                "Responses request payload must contain input array before OpenAI Chat encoding"
                    .to_string(),
            );
        }
    };
    let mut messages = Vec::new();
    let mut pending_tool_message_index: Option<usize> = None;
    let mut pending_tool_call_ids: Vec<String> = Vec::new();
    let mut pending_tool_adjacent_deferred_messages: Vec<Value> = Vec::new();
    let mut native_search_call_ids = HashSet::new();
    let mut turn_assistant_tail_index: Option<usize> = None;
    if let Some(instructions) = root
        .get("instructions")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        messages.push(json!({"role":"system","content":instructions}));
    }

    // The declaration registry owns the current declaration surface. It merges
    // the root `tools` and every `additional_tools` source in source order, so
    // a later source refreshes an earlier one and one client identity keeps
    // one effective schema. The canonical Chat request carries exactly one
    // declaration source, so re-appending the raw `additional_tools` children
    // here would place two different schemas for one identity into that single
    // source and turn a representable request into a local conflict.
    let mut tools = resolve_responses_tool_declarations(payload)?;
    for (input_index, item) in input.iter().enumerate() {
        let item = item.as_object().ok_or_else(|| {
            "Responses input item must be an object before OpenAI Chat encoding".to_string()
        })?;
        let item_type = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("message");
        if is_native_search_history_item(item, &mut native_search_call_ids) {
            let message = json!({
                "role": "assistant",
                "content": null,
                "routecodex_chat_extension": {
                    (RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION): item,
                    "responses_tool_input_order": input_index
                }
            });
            if pending_tool_message_index.is_some() {
                pending_tool_adjacent_deferred_messages.push(message);
            } else {
                messages.push(message);
            }
            turn_assistant_tail_index = None;
            continue;
        }
        match classify_responses_input_item_kind(item_type) {
            ResponsesInputItemKind::AdditionalTools => {
                let embedded = item.get("tools").and_then(Value::as_array).ok_or_else(|| {
                    "Responses additional_tools.tools must be an array before OpenAI Chat encoding"
                        .to_string()
                })?;
                for tool in embedded {
                    // Only declarations the identity registry does not manage
                    // stay here, such as the native discovery declaration and
                    // hosted tools. Identity declarations are already merged
                    // into one effective declaration per client identity.
                    if !in_managed_declaration_types(tool.get("type").and_then(Value::as_str)) {
                        tools.push(tool.clone());
                    }
                }
            }
            ResponsesInputItemKind::Message => {
                let is_assistant_message = item
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("user")
                    .trim()
                    .eq_ignore_ascii_case("assistant");
                let mut message = build_v3_openai_chat_message_from_responses_message(item)?;
                if native_responses && pending_tool_message_index.is_some() {
                    attach_native_responses_input_order(&mut message, input_index);
                }
                append_v3_openai_chat_message_preserving_tool_adjacency(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_adjacent_deferred_messages,
                    message,
                    turn_assistant_tail_index,
                )?;
                if is_assistant_message {
                    turn_assistant_tail_index = Some(messages.len() - 1);
                } else {
                    turn_assistant_tail_index = None;
                }
            }
            ResponsesInputItemKind::OutputText => {
                let mut message = build_v3_openai_chat_assistant_output_text_message(item);
                if native_responses && pending_tool_message_index.is_some() {
                    attach_native_responses_input_order(&mut message, input_index);
                }
                append_v3_openai_chat_message_preserving_tool_adjacency(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_adjacent_deferred_messages,
                    message,
                    turn_assistant_tail_index,
                )?;
                turn_assistant_tail_index = Some(messages.len() - 1);
            }
            ResponsesInputItemKind::Reasoning => {
                if let Some(mut message) = build_v3_openai_chat_assistant_reasoning_message(item) {
                    if native_responses && pending_tool_message_index.is_some() {
                        attach_native_responses_input_order(&mut message, input_index);
                    }
                    append_v3_openai_chat_message_preserving_tool_adjacency(
                        &mut messages,
                        &mut pending_tool_message_index,
                        &mut pending_tool_adjacent_deferred_messages,
                        message,
                        turn_assistant_tail_index,
                    )?;
                    turn_assistant_tail_index = Some(messages.len() - 1);
                }
            }
            ResponsesInputItemKind::AssistantToolCall => {
                let mut message = build_v3_openai_chat_assistant_tool_call_message(item)?;
                if native_responses {
                    message["tool_calls"][0]["routecodex_chat_extension"]
                        ["responses_tool_input_order"] = json!(input_index);
                }
                append_v3_openai_chat_tool_call_message(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_call_ids,
                    message,
                    turn_assistant_tail_index,
                )?;
                turn_assistant_tail_index = None;
            }
            ResponsesInputItemKind::ToolResult => {
                let mut message = build_v3_openai_chat_tool_result_message(item, native_responses)?;
                if native_responses {
                    message["routecodex_chat_extension"]["responses_tool_input_order"] =
                        json!(input_index);
                }
                append_v3_openai_chat_tool_result_message(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_call_ids,
                    &mut pending_tool_adjacent_deferred_messages,
                    message,
                )?;
                turn_assistant_tail_index = None;
            }
            ResponsesInputItemKind::ToolSearchCall => {
                let assistant = build_v3_openai_chat_tool_search_call_message(
                    item,
                    read_v3_non_empty_str(item.get("call_id")).ok_or_else(|| {
                        "Responses tool_search_call is missing call_id before Chat canonicalization"
                            .to_string()
                    })?,
                )?;
                append_v3_openai_chat_tool_call_message(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_call_ids,
                    assistant,
                    None,
                )?;
                turn_assistant_tail_index = None;
            }
            ResponsesInputItemKind::ToolSearchOutput => {
                let call_id = read_v3_non_empty_str(item.get("call_id")).ok_or_else(|| {
                    "Responses tool_search_output is missing call_id before Chat canonicalization"
                        .to_string()
                })?;
                if !pending_tool_call_ids.iter().any(|entry| entry == call_id) {
                    return Err(format!(
                        "OpenAI Chat provider encoding tool_search_output has no preceding assistant tool_call: {call_id}"
                    ));
                }
                let tool_result = build_v3_openai_chat_tool_search_output_message(item)?;
                append_v3_openai_chat_tool_result_message(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_call_ids,
                    &mut pending_tool_adjacent_deferred_messages,
                    tool_result,
                )?;
            }
            ResponsesInputItemKind::AgentMessage => {
                // Chat has no native agent item. Keep its complete business
                // association for Responses projection, alongside visible Chat
                // content. Only this decoded native item creates the carrier.
                let parts_value: Option<Value> = item
                    .get("content")
                    .and_then(Value::as_array)
                    .map(|parts| {
                        parts
                            .iter()
                            .filter(|part| {
                                !is_opaque_part_type(part.get("type").and_then(Value::as_str))
                            })
                            .cloned()
                            .collect::<Vec<Value>>()
                    })
                    .map(Value::Array);
                let (content, _) = build_v3_openai_chat_content_from_responses_content(
                    parts_value
                        .as_ref()
                        .or(item.get("content"))
                        .or(Some(&Value::Null)),
                )?;
                let mut message = json!({"role": "user", "content": content});
                if native_responses {
                    message["routecodex_chat_extension"] = json!({
                        "responses_agent_message": item,
                        "responses_tool_input_order": input_index
                    });
                }
                append_v3_openai_chat_message_preserving_tool_adjacency(
                    &mut messages,
                    &mut pending_tool_message_index,
                    &mut pending_tool_adjacent_deferred_messages,
                    message,
                    turn_assistant_tail_index,
                )?;
                turn_assistant_tail_index = None;
            }
            ResponsesInputItemKind::Compaction => {
                // Client session-compaction marker. Its encrypted_content is Fernet
                // ciphertext of prior context and must be discarded here, never
                // encoded into provider messages: retaining it would pollute the
                // conversation history rendered to the provider. Mirrors the
                // encrypted-reasoning discard rule applied at response ingress.
            }
            ResponsesInputItemKind::Unsupported => {
                return Err(format!(
                    "unsupported Responses input item type for OpenAI Chat provider encoding: {item_type}"
                ));
            }
        }
    }
    messages.extend(std::mem::take(&mut pending_tool_adjacent_deferred_messages));
    if messages.is_empty() {
        return Err("OpenAI Chat provider encoding produced no messages".to_string());
    }
    Ok((messages, tools))
}

struct ResponsesRequestInboundOperators {
    entry_protocol: V3HubEntryProtocol,
}

impl V3StageOperator for ResponsesRequestInboundOperators {
    fn apply(
        &self,
        operator: &str,
        root: &Value,
        _source: Option<&Value>,
        output: &mut Map<String, Value>,
        _scratch: &mut BTreeMap<String, Value>,
    ) -> Result<(), String> {
        let payload = root;
        let root = payload.as_object().ok_or_else(|| {
            "Responses request payload must be an object before OpenAI Chat encoding".to_string()
        })?;
        match operator {
            "responses.input_items" => {
                let (messages, tools) = build_responses_chat_messages_and_tools(
                    payload,
                    self.entry_protocol == V3HubEntryProtocol::Responses,
                )?;
                output.insert("messages".to_string(), Value::Array(messages));
                if !tools.is_empty() {
                    output.insert("tools".to_string(), Value::Array(tools));
                } else if let Some(value) = root.get("tools").filter(|value| !value.is_null()) {
                    output.insert("tools".to_string(), value.clone());
                }
            }
            "responses.top_logprobs" => {
                if let Some(value) = root.get("top_logprobs") {
                    output.insert("logprobs".to_string(), Value::Bool(true));
                    output.insert("top_logprobs".to_string(), value.clone());
                }
            }
            "responses.request_extension" => {
                let mut responses_request_extension = Map::new();
                if let Some(metadata) = root.get("metadata") {
                    if !metadata.is_object() {
                        return Err(
                            "Responses metadata/client_metadata must be an object".to_string()
                        );
                    }
                    responses_request_extension.insert("metadata".to_string(), metadata.clone());
                }
                if let Some(client_metadata) = root.get("client_metadata") {
                    if !client_metadata.is_object() {
                        return Err(
                            "Responses metadata/client_metadata must be an object".to_string()
                        );
                    }
                    responses_request_extension
                        .insert("client_metadata".to_string(), client_metadata.clone());
                }
                responses_request_extension.extend(routecodex_v3_config::table_fsm::matching_map(
                    RESPONSES_REQUEST_EXTENSION_FIELDS,
                    |&(key, _)| root.get(key).map(|value| (key.to_string(), value.clone())),
                ));
                if !responses_request_extension.is_empty() {
                    output.insert(
                        "routecodex_chat_extension".to_string(),
                        json!({"responses_request": Value::Object(responses_request_extension)}),
                    );
                }
            }
            "responses.reasoning" => {
                project_responses_reasoning_to_chat_fields(root, output)?;
            }
            other => {
                return Err(format!(
                    "unknown Responses request inbound operator: {other}"
                ))
            }
        }
        Ok(())
    }
}

pub(super) fn build_v3_chat_canonical_request_from_responses_semantic(
    payload: &Value,
    entry_protocol: V3HubEntryProtocol,
) -> Result<Value, String> {
    let operators = ResponsesRequestInboundOperators { entry_protocol };
    run_stage(V3Stage::RequestInbound, "responses", payload, &operators)
}

// @table:decisions object=ResponsesReasoningAllowedFields module=responses-openai-codec
const RESPONSES_REASONING_ALLOWED_FIELDS: &[(&str, bool)] = &[
    ("effort", true),
    ("summary", true),
    ("generate_summary", true),
    ("context", true),
    ("mode", true),
];
// @table:decisions object=ResponsesReasoningEffortValues module=responses-openai-codec
const RESPONSES_REASONING_EFFORT_VALUES: &[(&str, bool)] = &[
    ("none", true),
    ("minimal", true),
    ("low", true),
    ("medium", true),
    ("high", true),
    ("xhigh", true),
    ("max", true),
];
// @table:decisions object=ResponsesReasoningSummaryValues module=responses-openai-codec
const RESPONSES_REASONING_SUMMARY_VALUES: &[(&str, bool)] =
    &[("auto", true), ("concise", true), ("detailed", true)];
// @table:decisions object=ResponsesReasoningContextValues module=responses-openai-codec
const RESPONSES_REASONING_CONTEXT_VALUES: &[(&str, bool)] =
    &[("auto", true), ("current_turn", true), ("all_turns", true)];

fn project_responses_reasoning_to_chat_fields(
    root: &Map<String, Value>,
    request: &mut Map<String, Value>,
) -> Result<(), String> {
    if root.contains_key("reasoning_effort") {
        return Err(
            "Responses reasoning_effort is not a declared top-level Responses field".to_string(),
        );
    }
    let Some(reasoning) = root.get("reasoning") else {
        return Ok(());
    };
    let reasoning = reasoning
        .as_object()
        .ok_or_else(|| "Responses reasoning must be an object".to_string())?;
    for key in reasoning.keys() {
        if routecodex_v3_config::table_fsm::select(
            RESPONSES_REASONING_ALLOWED_FIELDS,
            |&(field, _)| field == key.as_str(),
        )
        .is_none()
        {
            return Err(format!("Unsupported Responses reasoning field: {key}"));
        }
    }
    if let Some(effort) = reasoning.get("effort").filter(|value| !value.is_null()) {
        let effort = effort
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Responses reasoning.effort must be a non-empty string".to_string())?;
        let normalized = effort.trim().to_ascii_lowercase();
        let effort = if routecodex_v3_config::table_fsm::select(
            RESPONSES_REASONING_EFFORT_VALUES,
            |&(value, _)| value == normalized.as_str(),
        )
        .is_some()
        {
            normalized
        } else {
            effort.to_string()
        };
        request.insert("reasoning_effort".to_string(), Value::String(effort));
    }
    let summary = match (reasoning.get("summary"), reasoning.get("generate_summary")) {
        (Some(summary), Some(generate_summary)) if summary != generate_summary => {
            return Err(
                "Responses reasoning.summary conflicts with reasoning.generate_summary".to_string(),
            );
        }
        (Some(summary), _) | (_, Some(summary)) => Some(summary),
        (None, None) => None,
    };
    if let Some(summary) = summary.filter(|value| !value.is_null()) {
        if !summary.as_str().is_some_and(|value| {
            routecodex_v3_config::table_fsm::select(
                RESPONSES_REASONING_SUMMARY_VALUES,
                |&(allowed, _)| allowed == value,
            )
            .is_some()
        }) {
            return Err("Responses reasoning summary policy has an invalid value".to_string());
        }
        request.insert("reasoning_summary_policy".to_string(), summary.clone());
    }
    if let Some(context) = reasoning.get("context").filter(|value| !value.is_null()) {
        if !context.as_str().is_some_and(|value| {
            routecodex_v3_config::table_fsm::select(
                RESPONSES_REASONING_CONTEXT_VALUES,
                |&(allowed, _)| allowed == value,
            )
            .is_some()
        }) {
            return Err("Responses reasoning.context has an invalid value".to_string());
        }
        request.insert("reasoning_context_policy".to_string(), context.clone());
    }
    if let Some(mode) = reasoning.get("mode").filter(|value| !value.is_null()) {
        if mode.as_str().is_none_or(|value| value.trim().is_empty()) {
            return Err("Responses reasoning.mode must be a non-empty string".to_string());
        }
        request.insert("reasoning_mode".to_string(), mode.clone());
    }
    Ok(())
}

fn attach_native_responses_input_order(message: &mut Value, input_index: usize) {
    let Some(message) = message.as_object_mut() else {
        return;
    };
    let extension = message
        .entry("routecodex_chat_extension")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(extension) = extension.as_object_mut() {
        extension.insert(
            "responses_tool_input_order".to_string(),
            Value::Number(input_index.into()),
        );
    }
}

pub(crate) fn append_v3_openai_chat_message_preserving_tool_adjacency(
    messages: &mut Vec<Value>,
    pending_tool_message_index: &mut Option<usize>,
    pending_tool_adjacent_deferred_messages: &mut Vec<Value>,
    message: Value,
    turn_assistant_tail_index: Option<usize>,
) -> Result<(), String> {
    if let Some(index) = *pending_tool_message_index {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .trim();
        if role.eq_ignore_ascii_case("assistant") {
            merge_v3_openai_chat_message_into_pending_tool_message(messages, index, &message)?;
            return Ok(());
        }
        pending_tool_adjacent_deferred_messages.push(message);
        return Ok(());
    } else if let Some(tail_index) = turn_assistant_tail_index {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .trim();
        if role.eq_ignore_ascii_case("assistant")
            && messages.len() == tail_index + 1
            && (v3_openai_chat_content_is_empty(
                messages[tail_index].get("content").unwrap_or(&Value::Null),
            ) || v3_openai_chat_content_is_empty(
                message.get("content").unwrap_or(&Value::Null),
            ))
        {
            merge_v3_openai_chat_message_into_pending_tool_message(messages, tail_index, &message)?;
            return Ok(());
        }
    }
    messages.push(message);
    Ok(())
}
fn append_v3_openai_chat_tool_call_message(
    messages: &mut Vec<Value>,
    pending_tool_message_index: &mut Option<usize>,
    pending_tool_call_ids: &mut Vec<String>,
    message: Value,
    turn_assistant_tail_index: Option<usize>,
) -> Result<(), String> {
    let call_ids = collect_v3_openai_chat_tool_call_ids(&message);
    if call_ids.is_empty() {
        messages.push(message);
        return Ok(());
    }
    if let Some(index) = *pending_tool_message_index {
        merge_v3_openai_chat_message_into_pending_tool_message(messages, index, &message)?;
    } else if let Some(tail_index) = turn_assistant_tail_index {
        if messages.len() == tail_index + 1 {
            merge_v3_openai_chat_message_into_pending_tool_message(messages, tail_index, &message)?;
            *pending_tool_message_index = Some(tail_index);
        } else {
            messages.push(message);
            *pending_tool_message_index = Some(messages.len() - 1);
        }
    } else {
        messages.push(message);
        *pending_tool_message_index = Some(messages.len() - 1);
    }
    for call_id in call_ids {
        if !pending_tool_call_ids.iter().any(|entry| entry == &call_id) {
            pending_tool_call_ids.push(call_id);
        }
    }
    Ok(())
}
fn append_v3_openai_chat_tool_result_message(
    messages: &mut Vec<Value>,
    pending_tool_message_index: &mut Option<usize>,
    pending_tool_call_ids: &mut Vec<String>,
    pending_tool_adjacent_deferred_messages: &mut Vec<Value>,
    message: Value,
) -> Result<(), String> {
    let call_id = message
        .get("tool_call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(call_id) = call_id {
        if let Some(position) = pending_tool_call_ids
            .iter()
            .position(|entry| entry == &call_id)
        {
            messages.push(message);
            pending_tool_call_ids.remove(position);
            if pending_tool_call_ids.is_empty() {
                *pending_tool_message_index = None;
                messages.extend(std::mem::take(pending_tool_adjacent_deferred_messages));
            }
            return Ok(());
        }
    }
    messages.push(message);
    Ok(())
}
fn merge_v3_openai_chat_message_into_pending_tool_message(
    messages: &mut [Value],
    index: usize,
    source: &Value,
) -> Result<(), String> {
    let target = messages
        .get_mut(index)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            "OpenAI Chat provider encoding pending tool message is not an object".to_string()
        })?;
    if let Some(source_tool_calls) = source.get("tool_calls").and_then(Value::as_array) {
        let target_tool_calls = target
            .entry("tool_calls".to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| {
                "OpenAI Chat provider encoding pending tool_calls is not an array".to_string()
            })?;
        target_tool_calls.extend(source_tool_calls.iter().cloned());
    }
    if let Some(source_content) = source.get("content") {
        merge_v3_openai_chat_message_content(target, source_content);
    }
    if let Some(source_reasoning) = source
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let existing = target
            .get("reasoning_content")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        let merged = if existing.trim().is_empty() {
            source_reasoning.to_string()
        } else {
            format!("{existing}\n{source_reasoning}")
        };
        target.insert("reasoning_content".to_string(), Value::String(merged));
    }
    if let Some(source_extension) = source.get("routecodex_chat_extension") {
        // Keep every Responses reasoning id/cipher association in source order.
        // The canonical assistant message may fold several provider-origin
        // reasoning items, so the ordered list is the complete business
        // association while the legacy scalar fields remain compatibility
        // projections of the first item.
        let existing_items = target
            .get("routecodex_chat_extension")
            .and_then(Value::as_object)
            .and_then(|extension| extension.get(RESPONSES_REASONING_ITEMS_EXTENSION))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let existing_signature = target
            .get("routecodex_chat_extension")
            .and_then(Value::as_object)
            .and_then(|extension| extension.get("responses_reasoning_encrypted_content"))
            .cloned();
        chat_extension_merge::merge_chat_extension(target, source_extension)?;
        let source_items = source_extension
            .get(RESPONSES_REASONING_ITEMS_EXTENSION)
            .and_then(Value::as_array);
        let mut ordered_items = existing_items;
        if let Some(source_items) = source_items {
            ordered_items.extend(source_items.iter().cloned());
        }
        if let Some(extension) = target
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        {
            if !ordered_items.is_empty() {
                extension.insert(
                    RESPONSES_REASONING_ITEMS_EXTENSION.to_string(),
                    Value::Array(ordered_items),
                );
            }
            if let Some(signature) = existing_signature {
                extension.insert(
                    "responses_reasoning_encrypted_content".to_string(),
                    signature,
                );
            }
        }
    }
    Ok(())
}

fn merge_v3_openai_chat_message_content(target: &mut Map<String, Value>, source_content: &Value) {
    if v3_openai_chat_content_is_empty(source_content) {
        return;
    }
    let Some(existing) = target.get_mut("content") else {
        target.insert("content".to_string(), source_content.clone());
        return;
    };
    if v3_openai_chat_content_is_empty(existing) {
        *existing = source_content.clone();
        return;
    }
    match (existing, source_content) {
        (Value::String(existing_text), Value::String(source_text)) => {
            if !existing_text.trim().is_empty() && !source_text.trim().is_empty() {
                existing_text.push('\n');
            }
            existing_text.push_str(source_text);
        }
        (existing_value, source_value) => {
            let mut parts = v3_openai_chat_content_to_parts(existing_value);
            parts.extend(v3_openai_chat_content_to_parts(source_value));
            *existing_value = Value::Array(parts);
        }
    }
}

fn v3_openai_chat_content_is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.trim().is_empty(),
        Value::Array(parts) => parts.is_empty(),
        _ => false,
    }
}

fn v3_openai_chat_content_to_parts(value: &Value) -> Vec<Value> {
    match value {
        Value::Array(parts) => parts.clone(),
        Value::String(text) => {
            if text.trim().is_empty() {
                Vec::new()
            } else {
                vec![json!({"type":"text","text":text})]
            }
        }
        Value::Null => Vec::new(),
        other => vec![other.clone()],
    }
}

fn collect_v3_openai_chat_tool_call_ids(message: &Value) -> Vec<String> {
    message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|tool_calls| {
            tool_calls
                .iter()
                .filter_map(|call| {
                    call.get("id")
                        .or_else(|| call.get("call_id"))
                        .or_else(|| call.get("tool_call_id"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

pub(crate) fn build_v3_chat_canonical_request_from_responses_payload_for_req_inbound(
    payload: &Value,
) -> Result<Value, String> {
    build_v3_chat_canonical_request_from_responses_payload(payload)
}

pub(super) fn build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat(
    payload: &Value,
) -> Result<Value, String> {
    let mut request = build_v3_chat_canonical_request_from_responses_payload(payload)?;
    let root_tool_count = payload
        .get("tools")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if let Some(tools) = request.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools.iter_mut().take(root_tool_count) {
            normalize_v3_codex_integer_tool_schema(tool);
        }
    }
    Ok(request)
}

/// Convert a finalized Responses `message` output item into a canonical Chat
/// assistant message for a refill continuation history. The Chat Process owns
/// continuation construction; this codec owns the Responses-to-Chat content
/// projection, so the continuation reuses the exact same conversion the inbound
/// canonicalization already applies.
pub(crate) fn build_v3_chat_assistant_message_from_responses_output_item(
    item: &Value,
) -> Result<Value, String> {
    let item = item.as_object().ok_or_else(|| {
        "Responses message output item must be an object before Chat assistant encoding".to_string()
    })?;
    build_v3_openai_chat_message_from_responses_message(item)
}

/// Convert a finalized Responses `reasoning` output item into a canonical Chat
/// assistant message carrying the provider-origin reasoning content and opaque
/// signature association. RCC-synthesized reasoning has no provider identity
/// and is omitted by the caller before this helper runs.
pub(crate) fn build_v3_chat_assistant_reasoning_message_from_responses_output_item(
    item: &Value,
) -> Option<Value> {
    let item = item.as_object()?;
    build_v3_openai_chat_assistant_reasoning_message(item)
}

fn build_v3_openai_chat_message_from_responses_message(
    item: &Map<String, Value>,
) -> Result<Value, String> {
    let role = item
        .get("role")
        .and_then(Value::as_str)
        .map(v3_openai_chat_wire_role)
        .unwrap_or("user");
    let (content, mut reasoning_segments) =
        build_v3_openai_chat_content_from_responses_content(item.get("content"))?;
    reasoning_segments.extend(collect_v3_openai_chat_reasoning_segments(
        item.get("reasoning_content")
            .or_else(|| item.get("reasoning_text"))
            .or_else(|| item.get("thinking")),
    ));
    let mut message = item.clone();
    message.remove("type");
    message.insert("role".to_string(), Value::String(role.to_string()));
    message.insert("content".to_string(), content);
    if let Some(reasoning_content) =
        join_v3_openai_chat_reasoning_segments(reasoning_segments.as_slice())
    {
        message.insert(
            "reasoning_content".to_string(),
            Value::String(reasoning_content.clone()),
        );
        retain_anthropic_reasoning_block_for_message(item, &reasoning_content, &mut message)?;
    }
    Ok(Value::Object(message))
}

fn build_v3_openai_chat_assistant_output_text_message(item: &Map<String, Value>) -> Value {
    let content = item
        .get("text")
        .or_else(|| item.get("content"))
        .or_else(|| item.get("output"))
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string(other).unwrap_or_else(|_| String::new()),
        })
        .unwrap_or_default();
    json!({"role":"assistant", "content":content})
}

fn build_v3_openai_chat_assistant_reasoning_message(item: &Map<String, Value>) -> Option<Value> {
    // 提取 reasoning 条目的明文段（text/content/summary/reasoning_content/thinking）。
    // 无任何明文（如 Codex 只回传 encrypted_content 密文、密文在 wire 层已剥离）时
    // 仍保留 reasoning 条目并以空 reasoning_content 呈现——opencode/DeepSeek 语义要求
    // 每条 assistant 消息都必须带 reasoning 表示（transform.ts 对缺失轮补
    // `{type:"reasoning", text:""}`；空 reasoning_content 是 DeepSeek 标准接受的回传形态）。
    // 直接丢弃会让该轮 assistant 消息缺 reasoning，触发 "reasoning_content must be passed
    // back" 400。
    let reasoning_content = join_v3_openai_chat_reasoning_segments(
        collect_v3_openai_chat_reasoning_segments(Some(&Value::Object(item.clone()))).as_slice(),
    )
    .unwrap_or_default();
    let mut message = json!({
        "role":"assistant",
        "content":"",
        "reasoning_content":reasoning_content
    });
    if let Some(extension) = item.get("routecodex_chat_extension") {
        let mut extension = extension.clone();
        if let Some(extension) = extension.as_object_mut() {
            retain_anthropic_reasoning_block_association(item, &reasoning_content, extension);
        }
        message["routecodex_chat_extension"] = extension;
    } else {
        let mut extension = Map::new();
        retain_anthropic_reasoning_block_association(item, &reasoning_content, &mut extension);
        message["routecodex_chat_extension"] = Value::Object(extension);
    }
    // Preserve the Responses reasoning `encrypted_content` as an opaque business
    // association so the Anthropic outbound projection can restore the exact
    // thinking signature. Present-empty and non-empty both pass through; an
    // absent field leaves the key absent.
    if let Some(Value::String(signature)) = item.get("encrypted_content") {
        if let Some(extension) = message
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        {
            extension.insert(
                "responses_reasoning_encrypted_content".to_string(),
                Value::String(signature.clone()),
            );
        } else {
            message["routecodex_chat_extension"] = json!({
                "responses_reasoning_encrypted_content": signature
            });
        }
    }
    // Carry the Responses reasoning item identity so an outbound Chat->Responses
    // projection can restore a reasoning input item even when the plaintext
    // summary is empty. Every provider-origin reasoning item in the same turn
    // keeps its complete id/cipher pair in source order so a continuation does
    // not collapse distinct reasoning items into one.
    let provider_item_id = item
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty());
    if let Some(item_id) = provider_item_id {
        if let Some(extension) = message
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        {
            extension.insert(
                "responses_reasoning_item_id".to_string(),
                Value::String(item_id.to_string()),
            );
            let mut ordered = extension
                .get(RESPONSES_REASONING_ITEMS_EXTENSION)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut entry = Map::new();
            entry.insert("id".to_string(), Value::String(item_id.to_string()));
            if let Some(Value::String(signature)) = item.get("encrypted_content") {
                entry.insert(
                    "encrypted_content".to_string(),
                    Value::String(signature.clone()),
                );
            }
            if let Some(summary) = item
                .get("summary")
                .and_then(Value::as_array)
                .filter(|value| !value.is_empty())
            {
                entry.insert("summary".to_string(), Value::Array(summary.clone()));
            }
            if let Some(content) = item.get("content").filter(|value| !value.is_null()) {
                entry.insert("content".to_string(), content.clone());
            }
            if let Some(text) = item.get("text").filter(|value| !value.is_null()) {
                entry.insert("text".to_string(), text.clone());
            }
            if !ordered.iter().any(|entry| entry["id"] == item_id) {
                ordered.push(Value::Object(entry));
            }
            extension.insert(
                RESPONSES_REASONING_ITEMS_EXTENSION.to_string(),
                Value::Array(ordered),
            );
        }
    }
    Some(message)
}

fn retain_anthropic_reasoning_block_association(
    item: &Map<String, Value>,
    reasoning_content: &str,
    extension: &mut Map<String, Value>,
) {
    let anthropic_reasoning = extension
        .get(ANTHROPIC_REASONING_EXTENSION)
        .and_then(Value::as_object);
    if extension
        .get(ANTHROPIC_REASONING_BLOCKS_EXTENSION)
        .and_then(Value::as_array)
        .is_some_and(|blocks| !blocks.is_empty())
    {
        return;
    }
    let mut block = Map::new();
    let has_encrypted_content = item
        .get("encrypted_content")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty());
    let native_type = anthropic_reasoning
        .and_then(|extension| extension.get("type"))
        .and_then(Value::as_str)
        .filter(|native_type| *native_type != "redacted_thinking" || has_encrypted_content)
        .unwrap_or_else(|| {
            // `encrypted_content: null` is a present key without ciphertext.
            // Only non-empty ciphertext can form a legal `redacted_thinking`
            // block; key presence alone would fabricate a data-less block.
            if reasoning_content.trim().is_empty() && has_encrypted_content {
                "redacted_thinking"
            } else {
                "thinking"
            }
        });
    block.insert("type".to_string(), Value::String(native_type.to_string()));
    block.insert(
        "reasoning_content".to_string(),
        Value::String(reasoning_content.to_string()),
    );
    let downgraded_redacted_thinking = anthropic_reasoning
        .and_then(|extension| extension.get("type"))
        .and_then(Value::as_str)
        == Some("redacted_thinking")
        && !has_encrypted_content;
    if let Some(encrypted_content) = item.get("encrypted_content").filter(|value| {
        !downgraded_redacted_thinking || value.as_str().is_none_or(|raw| !raw.is_empty())
    }) {
        block.insert("encrypted_content".to_string(), encrypted_content.clone());
    }
    if let Some(anthropic_reasoning) = anthropic_reasoning {
        block.insert(
            ANTHROPIC_REASONING_EXTENSION.to_string(),
            Value::Object(anthropic_reasoning.clone()),
        );
    }
    extension.insert(
        ANTHROPIC_REASONING_BLOCKS_EXTENSION.to_string(),
        Value::Array(vec![Value::Object(block)]),
    );
}

fn retain_anthropic_reasoning_block_for_message(
    item: &Map<String, Value>,
    reasoning_content: &str,
    message: &mut Map<String, Value>,
) -> Result<(), String> {
    let mut extension = match item.get("routecodex_chat_extension") {
        Some(extension) => extension
            .as_object()
            .cloned()
            .ok_or_else(|| "reasoning routecodex_chat_extension is not an object".to_string())?,
        None => Map::new(),
    };
    retain_anthropic_reasoning_block_association(item, reasoning_content, &mut extension);
    message.insert(
        "routecodex_chat_extension".to_string(),
        Value::Object(extension),
    );
    Ok(())
}

fn build_v3_openai_chat_assistant_tool_call_message(
    item: &Map<String, Value>,
) -> Result<Value, String> {
    let call_id = read_v3_non_empty_str(item.get("call_id"))
        .or_else(|| read_v3_non_empty_str(item.get("tool_call_id")))
        .or_else(|| read_v3_non_empty_str(item.get("id")))
        .ok_or_else(|| {
            "Responses function_call is missing call_id/id before OpenAI Chat encoding".to_string()
        })?;
    let name = read_v3_non_empty_str(item.get("name"))
        .or_else(|| {
            item.get("function")
                .and_then(Value::as_object)
                .and_then(|function| read_v3_non_empty_str(function.get("name")))
        })
        .ok_or_else(|| {
            "Responses function_call is missing name before OpenAI Chat encoding".to_string()
        })?;
    let tool_call = project_v3_responses_tool_call_to_openai_chat(item, call_id, name);
    let mut message = Map::new();
    message.insert("role".to_string(), Value::String("assistant".to_string()));
    if item.contains_key("content") {
        let (content, _) =
            build_v3_openai_chat_content_from_responses_content(item.get("content"))?;
        message.insert("content".to_string(), content);
    }
    message.insert("tool_calls".to_string(), Value::Array(vec![tool_call]));
    if let Some(reasoning_content) = join_v3_openai_chat_reasoning_segments(
        collect_v3_openai_chat_reasoning_segments(
            item.get("reasoning_content")
                .or_else(|| item.get("reasoning_text"))
                .or_else(|| item.get("thinking")),
        )
        .as_slice(),
    ) {
        message.insert(
            "reasoning_content".to_string(),
            Value::String(reasoning_content.clone()),
        );
        retain_anthropic_reasoning_block_for_message(item, &reasoning_content, &mut message)?;
    }
    Ok(Value::Object(message))
}

/// The request and response adapters use the same reversible Chat encoding.
pub(crate) fn project_v3_responses_tool_call_to_openai_chat(
    item: &Map<String, Value>,
    call_id: &str,
    name: &str,
) -> Value {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
    let name = if let Some(namespace) = read_v3_non_empty_str(item.get("namespace")) {
        if item_type == "custom_tool_call" {
            format!("{namespace}.{name}")
        } else {
            format!("{namespace}__{name}")
        }
    } else {
        name.to_string()
    };
    let arguments = if item_type == "custom_tool_call" {
        item.get("input")
            .map(|input| json!({ "input": input }).to_string())
    } else {
        item.get("arguments")
            .or_else(|| {
                item.get("function")
                    .and_then(|function| function.get("arguments"))
            })
            .map(|arguments| match arguments {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            })
    };
    let mut function = Map::new();
    function.insert("name".to_string(), Value::String(name));
    if let Some(arguments) = arguments {
        function.insert("arguments".to_string(), Value::String(arguments));
    }
    let mut tool_call = json!({
        "id": call_id,
        "type": "function",
        "function": Value::Object(function)
    });
    if let Some(signature) = item.get("thought_signature") {
        tool_call["thought_signature"] = signature.clone();
    }
    let responses_item_id = read_v3_non_empty_str(item.get("id"));
    if item_type == "custom_tool_call" || responses_item_id.is_some() {
        let mut extension = Map::new();
        if item_type == "custom_tool_call" {
            extension.insert(
                "responses_tool_call_type".to_string(),
                Value::String("custom_tool_call".to_string()),
            );
        }
        if let Some(item_id) = responses_item_id {
            extension.insert(
                "responses_item_id".to_string(),
                Value::String(item_id.to_string()),
            );
        }
        if let Some(object) = tool_call.as_object_mut() {
            object.insert(
                "routecodex_chat_extension".to_string(),
                Value::Object(extension),
            );
        }
    }
    tool_call
}

fn build_v3_openai_chat_tool_result_message(
    item: &Map<String, Value>,
    native_responses: bool,
) -> Result<Value, String> {
    let call_id = read_v3_non_empty_str(item.get("tool_call_id"))
        .or_else(|| read_v3_non_empty_str(item.get("call_id")))
        .or_else(|| read_v3_non_empty_str(item.get("tool_use_id")));
    let output = item
        .get("output")
        .or_else(|| item.get("content"))
        .ok_or("Responses tool output is missing output/content before OpenAI Chat encoding")?;
    let content = tool_output::canonical_content(output)?;
    let item_type = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("function_call_output");
    let mut extension = Map::new();
    extension.insert("responses_tool_output_type".to_string(), json!(item_type));
    if let Some(item_id) = read_v3_non_empty_str(item.get("id")) {
        extension.insert("responses_item_id".to_string(), json!(item_id));
    } else if native_responses {
        extension.insert(
            "responses_tool_output_id_omitted".to_string(),
            Value::Bool(true),
        );
    }
    if native_responses
        && item_type == "function_call_output"
        && output.as_array().is_some_and(|parts| {
            parts
                .iter()
                .all(|part| part["type"] == "input_text" && part["text"].is_string())
        })
    {
        extension.insert("responses_tool_output_content".to_string(), output.clone());
    }
    let extra_fields: Map<String, Value> = item
        .iter()
        .filter(|(key, _)| {
            !(routecodex_v3_config::table_fsm::contains_key(
                RESPONSES_TOOL_OUTPUT_ITEM_FIELDS,
                key.as_str(),
            ) || (call_id.is_none()
                && routecodex_v3_config::table_fsm::contains_key(
                    RESPONSES_TOOL_OUTPUT_IDENTITY_FIELDS,
                    key.as_str(),
                )))
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !extra_fields.is_empty() {
        extension.insert(
            "responses_tool_output_extra_fields".to_string(),
            Value::Object(extra_fields),
        );
    }
    let Some(call_id) = call_id else {
        // 命名无配对输出：name/namespace 是配对身份，不得伪造 call_id。Chat 的 tool 角色
        // 只能按 tool_call_id 配对，故以 user 角色承载 output 并保留注册扩展身份。
        let name = read_v3_non_empty_str(item.get("name")).ok_or(
            "Responses tool output is missing call_id/tool_call_id before OpenAI Chat encoding",
        )?;
        let mut named_extension = extension;
        named_extension.insert("responses_tool_output_name".to_string(), json!(name));
        if let Some(namespace) = read_v3_non_empty_str(item.get("namespace")) {
            named_extension.insert(
                "responses_tool_output_namespace".to_string(),
                json!(namespace),
            );
        }
        copy_v3_responses_tool_result_status(item, &mut named_extension)?;
        copy_v3_anthropic_tool_result_is_error(item, &mut named_extension);
        return Ok(json!({
            "role":"user",
            "content":content,
            "routecodex_chat_extension":Value::Object(named_extension)
        }));
    };
    copy_v3_responses_tool_result_status(item, &mut extension)?;
    copy_v3_anthropic_tool_result_is_error(item, &mut extension);
    Ok(json!({
        "role":"tool",
        "tool_call_id":call_id,
        "content":content,
        "routecodex_chat_extension":Value::Object(extension)
    }))
}

fn copy_v3_responses_tool_result_status(
    item: &Map<String, Value>,
    extension: &mut Map<String, Value>,
) -> Result<(), String> {
    match item.get("status") {
        None => Ok(()),
        Some(_)
            if !item["status"].as_str().is_some_and(|status| {
                routecodex_v3_config::table_fsm::contains_key(
                    RESPONSES_TOOL_RESULT_ACCEPTED_STATUSES,
                    status,
                )
            }) =>
        {
            Err(TOOL_RESULT_STATUS_ERROR.to_string())
        }
        Some(status) => {
            extension.insert("responses_tool_output_status".to_string(), status.clone());
            Ok(())
        }
    }
}

fn copy_v3_anthropic_tool_result_is_error(
    item: &Map<String, Value>,
    extension: &mut Map<String, Value>,
) {
    if let Some(Value::Object(source)) = item.get("routecodex_chat_extension") {
        if let Some(is_error) = source.get("anthropic_tool_result_is_error") {
            extension.insert(
                "anthropic_tool_result_is_error".to_string(),
                is_error.clone(),
            );
        }
    }
}

pub(super) fn is_native_search_history_item<'a>(
    item: &'a Map<String, Value>,
    native_search_call_ids: &mut HashSet<&'a str>,
) -> bool {
    match item.get("type").and_then(Value::as_str) {
        Some("web_search_call") => {
            native_search_call_ids.extend(read_v3_non_empty_str(item.get("call_id")));
            if let Some(id) = item.get("id").and_then(Value::as_str) {
                native_search_call_ids.insert(id);
                native_search_call_ids.extend(id.strip_prefix("web_search_"));
            }
            true
        }
        Some("web_search") => true,
        Some("function_call_output") => {
            item.get("output")
                .and_then(|output| output.get("type"))
                .and_then(Value::as_str)
                == Some("web_search_tool_result")
                && read_v3_non_empty_str(item.get("call_id"))
                    .is_some_and(|call_id| native_search_call_ids.contains(call_id))
        }
        _ => false,
    }
}

pub(super) fn native_search_item(message: &Value) -> Option<&Value> {
    message
        .get("routecodex_chat_extension")?
        .get(RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION)
}

const TOOL_RESULT_STATUS_ERROR: &str = "Responses function_call_output.status must be completed or incomplete before OpenAI Chat encoding";

fn build_v3_openai_chat_tool_search_call_message(
    item: &Map<String, Value>,
    call_id: &str,
) -> Result<Value, String> {
    let mut extension = Map::new();
    extension.insert(
        "responses_tool_call_type".to_string(),
        Value::String("tool_search_call".to_string()),
    );
    let mut function = json!({"name":"tool_search"});
    if let Some(arguments_value) = item.get("arguments").or_else(|| item.get("action")) {
        let (arguments, serialized) = if let Some(raw_arguments) = arguments_value.as_str() {
            (raw_arguments.to_owned(), false)
        } else {
            (
                serde_json::to_string(arguments_value).map_err(|error| error.to_string())?,
                true,
            )
        };
        function["arguments"] = Value::String(arguments);
        extension.insert(
            "responses_arguments_serialized".to_string(),
            Value::Bool(serialized),
        );
    }
    copy_v3_responses_item_extension_fields(item, &mut extension)?;
    Ok(json!({
        "role": "assistant",
        "content": "",
        "tool_calls": [{
            "id": call_id,
            "type": "function",
            "function": function,
            "routecodex_chat_extension": Value::Object(extension)
        }]
    }))
}

fn build_v3_openai_chat_tool_search_output_message(
    item: &Map<String, Value>,
) -> Result<Value, String> {
    let call_id = read_v3_non_empty_str(item.get("call_id")).ok_or_else(|| {
        "Responses tool_search_output is missing call_id before Chat canonicalization".to_string()
    })?;
    let tools = item.get("tools").and_then(Value::as_array).ok_or_else(|| {
        "Responses tool_search_output is missing tools array before Chat canonicalization"
            .to_string()
    })?;
    let content = serde_json::to_string(tools).map_err(|error| error.to_string())?;
    let mut extension = Map::new();
    extension.insert(
        "responses_tool_output_type".to_string(),
        Value::String("tool_search_output".to_string()),
    );
    extension.insert(
        "responses_output_field".to_string(),
        Value::String("tools".to_string()),
    );
    copy_v3_responses_item_extension_fields(item, &mut extension)?;
    Ok(json!({
        "role": "tool",
        "tool_call_id": call_id,
        "content": content,
        "routecodex_chat_extension": Value::Object(extension)
    }))
}

fn copy_v3_responses_item_extension_fields(
    item: &Map<String, Value>,
    extension: &mut Map<String, Value>,
) -> Result<(), String> {
    // Inbound：阶段窄查询给出原表字段对；缺失输入跳过，原值完整复制。
    for (hub_field, protocol_field) in responses_item_extension_field_pairs()? {
        if let Some(value) = item.get(protocol_field) {
            extension.insert(hub_field.to_string(), value.clone());
        }
    }
    Ok(())
}

// @table:decisions object=ResponsesOpenAiChatTextContentPartTypes module=responses-codec
const RESPONSES_OPENAI_CHAT_TEXT_PART_TYPES: &[(&str, bool)] =
    &[("input_text", true), ("output_text", true), ("text", true)];
// @table:decisions object=ResponsesOpenAiChatReasoningContentPartTypes module=responses-codec
const RESPONSES_OPENAI_CHAT_REASONING_PART_TYPES: &[(&str, bool)] = &[
    ("reasoning_text", true),
    ("thinking", true),
    ("reasoning", true),
];
// @table:decisions object=ResponsesOpenAiChatImageContentPartTypes module=responses-codec
const RESPONSES_OPENAI_CHAT_IMAGE_PART_TYPES: &[(&str, bool)] =
    &[("input_image", true), ("image_url", true)];
// @table:decisions object=ResponsesOpenAiChatRefusalContentPartTypes module=responses-codec
const RESPONSES_OPENAI_CHAT_REFUSAL_PART_TYPES: &[(&str, bool)] = &[("refusal", true)];

fn build_v3_openai_chat_content_from_responses_content(
    content: Option<&Value>,
) -> Result<(Value, Vec<String>), String> {
    let Some(content) = content else {
        return Ok((Value::String(String::new()), Vec::new()));
    };
    if let Some(text) = content.as_str() {
        return Ok((Value::String(text.to_string()), Vec::new()));
    }
    let Some(parts) = content.as_array() else {
        return Ok((Value::String(content.to_string()), Vec::new()));
    };
    let mut converted_parts = Vec::new();
    let mut reasoning_segments = Vec::new();
    for part in parts {
        let object = part.as_object().ok_or_else(|| {
            "Responses message content part must be an object before OpenAI Chat encoding"
                .to_string()
        })?;
        let Some(part_type) = object.get("type").and_then(Value::as_str) else {
            return Err(
                "Responses message content part is missing type before OpenAI Chat encoding"
                    .to_string(),
            );
        };
        if routecodex_v3_config::table_fsm::contains_key(
            RESPONSES_OPENAI_CHAT_TEXT_PART_TYPES,
            part_type,
        ) {
            let mut converted = object.clone();
            converted.insert("type".to_string(), Value::String("text".to_string()));
            if let Some(text) = converted.get_mut("text") {
                if !text.is_string() {
                    *text = Value::String(text.to_string());
                }
            }
            converted_parts.push(Value::Object(converted));
        } else if routecodex_v3_config::table_fsm::contains_key(
            RESPONSES_OPENAI_CHAT_REASONING_PART_TYPES,
            part_type,
        ) {
            reasoning_segments.extend(collect_v3_openai_chat_reasoning_segments(Some(part)));
        } else if routecodex_v3_config::table_fsm::contains_key(
            RESPONSES_OPENAI_CHAT_IMAGE_PART_TYPES,
            part_type,
        ) {
            converted_parts.push(convert_v3_responses_image_part_to_openai_chat_part(object));
        } else if routecodex_v3_config::table_fsm::contains_key(
            RESPONSES_OPENAI_CHAT_REFUSAL_PART_TYPES,
            part_type,
        ) {
            // A provider refusal is legal business content: preserve it
            // faithfully in the continuation history rather than treating
            // the whole assistant message as unsupported.
            let mut converted = object.clone();
            if let Some(text) = converted.get_mut("refusal") {
                if !text.is_string() {
                    *text = Value::String(text.to_string());
                }
            }
            converted_parts.push(Value::Object(converted));
        } else {
            return Err(format!(
                "unsupported Responses message content part for OpenAI Chat provider encoding: {part_type}"
            ));
        }
    }
    Ok((Value::Array(converted_parts), reasoning_segments))
}

fn collect_v3_openai_chat_reasoning_segments(value: Option<&Value>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    match value {
        Value::String(text) => read_v3_trimmed_owned(text).into_iter().collect(),
        Value::Array(items) => items
            .iter()
            .flat_map(|item| collect_v3_openai_chat_reasoning_segments(Some(item)))
            .collect(),
        Value::Object(row) => {
            // Codex 回传的 reasoning item 常带显式 `content: null` 占位（明文在
            // `summary`），JSON null 等价于缺失，必须按 key 顺序取第一个非 null 值。
            let picked = routecodex_v3_config::table_fsm::matching_map(
                RESPONSES_REASONING_TEXT_FIELDS,
                |&(key, _)| row.get(key).filter(|value| !value.is_null()),
            )
            .next();
            picked
                .into_iter()
                .flat_map(|item| collect_v3_openai_chat_reasoning_segments(Some(item)))
                .collect()
        }
        _ => Vec::new(),
    }
}

fn join_v3_openai_chat_reasoning_segments(segments: &[String]) -> Option<String> {
    let joined = segments
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    read_v3_trimmed_owned(joined.as_str())
}

fn read_v3_trimmed_owned(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn convert_v3_responses_image_part_to_openai_chat_part(part: &Map<String, Value>) -> Value {
    let image_url = responses_image_url(part);
    let source_key = image_url.as_ref().and_then(|_| {
        routecodex_v3_config::table_fsm::ordered(RESPONSES_IMAGE_SOURCE_KEY_FIELDS, |(key, _)| {
            part.contains_key(*key)
        })
        .map(|&(key, _)| key)
    });
    let mut converted = part.clone();
    converted.insert("type".to_string(), Value::String("image_url".to_string()));
    if let Some(source_key) = source_key {
        if source_key != "image_url" {
            converted.remove(source_key);
        }
        if source_key == "data"
            && part
                .get("data")
                .and_then(Value::as_str)
                .is_some_and(|data| !data.starts_with("data:image/"))
        {
            if let Some(&(media_type_key, _)) = routecodex_v3_config::table_fsm::ordered(
                RESPONSES_IMAGE_MEDIA_TYPE_FIELDS,
                |(key, _)| part.contains_key(*key),
            ) {
                converted.remove(media_type_key);
            }
        }
        let nested_detail_already_present = part
            .get(source_key)
            .and_then(Value::as_object)
            .is_some_and(|source| source.contains_key("detail"));
        if !nested_detail_already_present {
            converted.remove("detail");
        }
    }
    converted.insert(
        "image_url".to_string(),
        image_url.unwrap_or_else(|| json!({"url":null})),
    );
    Value::Object(converted)
}

fn v3_openai_chat_wire_role(role: &str) -> &str {
    match role {
        "developer" => "system",
        other => other,
    }
}

fn read_v3_non_empty_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

struct CodexToolSchemaDescriptor {
    name: &'static str,
    description: &'static str,
    legacy_description: Option<&'static str>,
    properties: &'static [&'static str],
    required: &'static [&'static str],
    integer_fields: &'static [&'static str],
}

// @table:decisions object=CodexToolSchemaDescriptor module=responses-codec
const CODEX_TOOL_SCHEMA_DESCRIPTORS: &[CodexToolSchemaDescriptor] = &[
    CodexToolSchemaDescriptor {
        name: "exec_command",
        description: "Runs a command in a PTY, returning output or a session ID.",
        legacy_description: Some(
            "Runs a command in a PTY, returning output or a session ID for ongoing interaction.",
        ),
        properties: &[
            "cmd",
            "justification",
            "login",
            "max_output_tokens",
            "prefix_rule",
            "sandbox_permissions",
            "shell",
            "tty",
            "workdir",
            "yield_time_ms",
        ],
        required: &["cmd"],
        integer_fields: &["yield_time_ms", "max_output_tokens"],
    },
    CodexToolSchemaDescriptor {
        name: "write_stdin",
        description:
            "Writes characters to an existing unified exec session and returns recent output.",
        legacy_description: None,
        properties: &["chars", "max_output_tokens", "session_id", "yield_time_ms"],
        required: &["session_id"],
        integer_fields: &["session_id", "yield_time_ms", "max_output_tokens"],
    },
];

fn codex_tool_schema_descriptor(name: Option<&str>) -> Option<&'static CodexToolSchemaDescriptor> {
    routecodex_v3_config::table_fsm::select(CODEX_TOOL_SCHEMA_DESCRIPTORS, |row| {
        Some(row.name) == name
    })
}

fn normalize_v3_codex_integer_tool_schema(tool: &mut Value) {
    let Some(tool_object) = tool.as_object_mut() else {
        return;
    };
    let tool_name = tool_object.get("name").and_then(Value::as_str).or_else(|| {
        tool_object
            .get("function")
            .and_then(Value::as_object)
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
    });
    let Some(tool_name) = tool_name else {
        return;
    };
    let Some(descriptor) = codex_tool_schema_descriptor(Some(tool_name)) else {
        return;
    };
    if !is_registered_codex_tool_schema(tool_object, descriptor.properties, descriptor.required) {
        return;
    }
    let integer_fields = descriptor.integer_fields;
    let parameters = if tool_object.contains_key("parameters") {
        tool_object.get_mut("parameters")
    } else {
        tool_object
            .get_mut("function")
            .and_then(Value::as_object_mut)
            .and_then(|function| function.get_mut("parameters"))
    };
    let Some(properties) = parameters
        .and_then(Value::as_object_mut)
        .and_then(|parameters| parameters.get_mut("properties"))
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    for field in integer_fields {
        if properties
            .get(*field)
            .and_then(Value::as_object)
            .and_then(|property| property.get("type"))
            .and_then(Value::as_str)
            == Some("number")
        {
            if let Some(property) = properties.get_mut(*field).and_then(Value::as_object_mut) {
                property.insert("type".to_string(), Value::String("integer".to_string()));
            }
        }
    }
}

// @table:decisions object=CodexToolSchemaFields module=responses-openai-codec
const CODEX_TOOL_SCHEMA_FIELDS: &[(&str, bool)] = &[
    ("description", true),
    ("name", true),
    ("parameters", true),
    ("strict", true),
    ("type", true),
];

pub(crate) fn is_registered_codex_tool_schema(
    tool: &Map<String, Value>,
    property_names: &[&str],
    required_names: &[&str],
) -> bool {
    let tool_name = tool.get("name").and_then(Value::as_str);
    let descriptor = codex_tool_schema_descriptor(tool_name);
    let description = tool.get("description").and_then(Value::as_str);
    let registered_description = descriptor.is_some_and(|descriptor| {
        description == Some(descriptor.description)
            || descriptor
                .legacy_description
                .is_some_and(|legacy| description == Some(legacy))
    });
    if !tool.keys().all(|key| {
        routecodex_v3_config::table_fsm::select(CODEX_TOOL_SCHEMA_FIELDS, |&(field, _)| {
            field == key.as_str()
        })
        .is_some()
    }) || !registered_description
    {
        return false;
    }
    if tool.get("type").and_then(Value::as_str) != Some("function")
        || tool.get("strict").and_then(Value::as_bool) != Some(false)
    {
        return false;
    }
    let Some(parameters) = tool.get("parameters").and_then(Value::as_object) else {
        return false;
    };
    if parameters.get("type").and_then(Value::as_str) != Some("object")
        || parameters
            .get("additionalProperties")
            .and_then(Value::as_bool)
            != Some(false)
    {
        return false;
    }
    let Some(properties) = parameters.get("properties").and_then(Value::as_object) else {
        return false;
    };
    let Some(required) = parameters.get("required").and_then(Value::as_array) else {
        return false;
    };
    let expected_types = [
        ("cmd", "string"),
        ("justification", "string"),
        ("login", "boolean"),
        ("prefix_rule", "array"),
        ("sandbox_permissions", "string"),
        ("shell", "string"),
        ("tty", "boolean"),
        ("workdir", "string"),
        ("chars", "string"),
    ];
    let schema_properties_are_registered = properties.iter().all(|(name, property)| {
        let Some(property) = property.as_object() else {
            return false;
        };
        if !property.keys().all(|key| {
            routecodex_v3_config::table_fsm::contains_key(
                RESPONSES_TOOL_SCHEMA_PROPERTY_FIELDS,
                key.as_str(),
            )
        }) {
            return false;
        }
        if property.get("items").is_some()
            && property
                .get("items")
                .and_then(Value::as_object)
                .and_then(|items| items.get("type"))
                .and_then(Value::as_str)
                != Some("string")
        {
            return false;
        }
        if property.get("enum").is_some()
            && !property
                .get("enum")
                .and_then(Value::as_array)
                .is_some_and(|values| values.iter().all(Value::is_string))
        {
            return false;
        }
        match name.as_str() {
            "prefix_rule" => property.get("items").is_some(),
            "sandbox_permissions" => property.get("enum").is_some(),
            _ => property.get("items").is_none() && property.get("enum").is_none(),
        }
    });
    properties.len() == property_names.len()
        && property_names
            .iter()
            .all(|name| properties.contains_key(*name))
        && schema_properties_are_registered
        && routecodex_v3_config::table_fsm::matching(&expected_types, |(name, _)| {
            routecodex_v3_config::table_fsm::select(property_names, |field| field == name).is_some()
        })
        .all(|(name, expected)| {
            properties
                .get(*name)
                .and_then(Value::as_object)
                .and_then(|property| property.get("type"))
                .and_then(Value::as_str)
                == Some(*expected)
        })
        && required.len() == required_names.len()
        && required.iter().all(|value| {
            value.as_str().is_some_and(|name| {
                routecodex_v3_config::table_fsm::select(required_names, |&field| field == name)
                    .is_some()
            })
        })
}

#[cfg(test)]
mod responses_openai_codec_tests;

#[cfg(test)]
mod responses_openai_codec_extra_tests;

#[cfg(test)]
mod classification_tests {
    use super::*;

    #[test]
    fn known_input_item_types_classify_to_their_kind() {
        let cases = [
            ("additional_tools", ResponsesInputItemKind::AdditionalTools),
            ("message", ResponsesInputItemKind::Message),
            ("output_text", ResponsesInputItemKind::OutputText),
            ("reasoning", ResponsesInputItemKind::Reasoning),
            ("function_call", ResponsesInputItemKind::AssistantToolCall),
            ("tool_call", ResponsesInputItemKind::AssistantToolCall),
            (
                "custom_tool_call",
                ResponsesInputItemKind::AssistantToolCall,
            ),
            ("function_call_output", ResponsesInputItemKind::ToolResult),
            ("tool_call_output", ResponsesInputItemKind::ToolResult),
            (
                "custom_tool_call_output",
                ResponsesInputItemKind::ToolResult,
            ),
            ("tool_result", ResponsesInputItemKind::ToolResult),
            ("tool_message", ResponsesInputItemKind::ToolResult),
            ("tool_search_call", ResponsesInputItemKind::ToolSearchCall),
            (
                "tool_search_output",
                ResponsesInputItemKind::ToolSearchOutput,
            ),
            ("agent_message", ResponsesInputItemKind::AgentMessage),
            ("compaction", ResponsesInputItemKind::Compaction),
        ];
        for (item_type, expected) in cases {
            assert_eq!(
                classify_responses_input_item_kind(item_type),
                expected,
                "item type {item_type}"
            );
        }
        assert_eq!(
            classify_responses_input_item_kind("unknown_item"),
            ResponsesInputItemKind::Unsupported
        );
    }

    #[test]
    fn managed_declaration_and_opaque_part_sets_are_closed() {
        for kind in ["namespace", "function", "custom"] {
            assert!(in_managed_declaration_types(Some(kind)));
        }
        assert!(!in_managed_declaration_types(Some("web_search")));
        assert!(is_opaque_part_type(Some("encrypted_content")));
        assert!(!is_opaque_part_type(Some("text")));
    }
}
