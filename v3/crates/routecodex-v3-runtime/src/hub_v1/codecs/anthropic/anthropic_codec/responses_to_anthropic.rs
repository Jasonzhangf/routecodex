use super::super::anthropic_codec_tool_projection::is_native_anthropic_search_tool;
use super::super::responses_openai_codec::{
    is_native_search_history_item, responses_image_url, responses_tool_output_content,
};
use super::namespace_tool_names::anthropic_tool_call_wire_name;
use super::reasoning_projection::{
    chat_message_reasoning_as_anthropic_content,
    project_v3_responses_reasoning_item_as_anthropic_content,
};
use super::*;
use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;

pub(super) fn responses_system_as_anthropic_system(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty_string(text),
        Value::Array(items) => {
            let parts = items
                .iter()
                .filter_map(|item| {
                    item.get("text")
                        .and_then(Value::as_str)
                        .or_else(|| item.as_str())
                        .and_then(non_empty_string)
                })
                .collect::<Vec<_>>();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }
        Value::Object(object) => object
            .get("text")
            .and_then(Value::as_str)
            .and_then(non_empty_string),
        _ => None,
    }
}

pub(super) fn append_responses_instruction_part(
    system_parts: &mut Vec<String>,
    value: Option<&Value>,
) {
    if let Some(system) = value.and_then(responses_system_as_anthropic_system) {
        system_parts.push(system);
    }
}

pub(super) fn responses_input_as_anthropic_messages(
    value: Option<&Value>,
    system_parts: &mut Vec<String>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    match value {
        Value::String(text) => Ok(vec![json!({
            "role":"user",
            "content":[{"type":"text","text":text}]
        })]),
        Value::Array(items) => responses_input_array_as_anthropic_messages(items, system_parts),
        Value::Object(_) => {
            let mut messages = Vec::new();
            responses_input_item_as_anthropic_messages(value, &mut messages, system_parts)?;
            Ok(messages)
        }
        _ => Err(V3AnthropicCodecError::MalformedField { field: "input" }),
    }
}

pub(super) fn chat_messages_as_anthropic_messages(
    value: &Value,
    system_parts: &mut Vec<String>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let messages = value
        .as_array()
        .ok_or(V3AnthropicCodecError::MessagesNotArray)?;
    let mut output = Vec::new();
    for message in messages {
        let object = message
            .as_object()
            .ok_or(V3AnthropicCodecError::MalformedField { field: "message" })?;
        let role = object.get("role").and_then(Value::as_str).unwrap_or("user");
        if role == "system" || role == "developer" {
            append_responses_instruction_part(system_parts, object.get("content"));
            continue;
        }
        if role == "tool" {
            let mut tool_result = Map::new();
            tool_result.insert("type".to_string(), Value::String("tool_result".to_string()));
            tool_result.insert(
                "tool_use_id".to_string(),
                object.get("tool_call_id").cloned().unwrap_or(Value::Null),
            );
            tool_result.insert(
                "content".to_string(),
                responses_tool_output_as_anthropic_content(object.get("content"))?,
            );
            if let Some(is_error) = tool_result_explicit_is_error(object)? {
                tool_result.insert("is_error".to_string(), is_error.clone());
            } else if responses_tool_result_is_error(chat_tool_result_status(object)?)? {
                tool_result.insert("is_error".to_string(), Value::Bool(true));
            }
            output.push(json!({
                "role":"user",
                "content":[Value::Object(tool_result)]
            }));
            continue;
        }
        let mut reasoning = chat_message_reasoning_as_anthropic_content(object)?.into_iter();
        let mut parts = responses_content_as_anthropic_content(object.get("content"))?.into_iter();
        let mut calls = object
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(openai_chat_tool_call_as_anthropic_tool_use)
            .collect::<Result<Vec<_>, _>>()?;
        let mut content = Vec::new();
        if let Some(layout) = object
            .get("routecodex_chat_extension")
            .and_then(|extension| extension.get(ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION))
            .and_then(Value::as_array)
        {
            for position in layout {
                let block = if let Some(block) = position.get("block") {
                    Some(block.clone())
                } else if let Some(call_id) = position["call_id"].as_str() {
                    calls
                        .iter()
                        .position(|call| call["id"] == call_id)
                        .map(|index| calls.remove(index))
                } else if position["reasoning"] == true {
                    reasoning.next()
                } else {
                    parts.next()
                };
                content.extend(block);
            }
        }
        content.extend(reasoning);
        content.extend(parts);
        content.extend(calls);
        if content.is_empty() {
            continue;
        }
        output.push(json!({
            "role": role,
            "content": content
        }));
    }
    Ok(output)
}

pub(super) fn openai_chat_tool_call_as_anthropic_tool_use(
    value: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let object = value
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField { field: "tool_call" })?;
    let function = object.get("function").and_then(Value::as_object);
    let input = match function
        .and_then(|function| function.get("arguments"))
        .or_else(|| object.get("arguments"))
    {
        Some(Value::String(raw)) => {
            Some(serde_json::from_str(raw).unwrap_or_else(|_| json!({"input": raw})))
        }
        Some(value) => Some(value.to_owned()),
        None => None,
    };
    let is_custom = value
        .pointer("/routecodex_chat_extension/responses_tool_call_type")
        .and_then(Value::as_str)
        == Some("custom_tool_call");
    let name = function
        .and_then(|function| function.get("name"))
        .or_else(|| object.get("name"))
        .and_then(Value::as_str)
        .map(|name| anthropic_tool_call_wire_name(name, is_custom))
        .map(Value::String)
        .unwrap_or(Value::Null);
    let mut tool_use = json!({"type":"tool_use","id":object.get("id").cloned().unwrap_or(Value::Null),"name":name});
    if let Some(input) = input {
        tool_use["input"] = input;
    }
    Ok(tool_use)
}

pub(super) fn responses_input_array_as_anthropic_messages(
    items: &[Value],
    system_parts: &mut Vec<String>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let mut messages = Vec::new();
    let mut index = 0usize;
    while index < items.len() {
        let item = &items[index];
        if responses_input_item_type(item) == Some("reasoning") {
            messages.push(json!({
                "role":"assistant",
                "content":[project_v3_responses_reasoning_item_as_anthropic_content(item)?]
            }));
            index += 1;
            continue;
        }
        if is_responses_tool_call_item(item) {
            let mut tool_uses = Vec::new();
            let mut expected_ids = Vec::new();
            while index < items.len() {
                let current = &items[index];
                if responses_input_item_type(current) == Some("reasoning") {
                    tool_uses.push(project_v3_responses_reasoning_item_as_anthropic_content(
                        current,
                    )?);
                    index += 1;
                    continue;
                }
                if !is_responses_tool_call_item(current) {
                    break;
                }
                let object = current
                    .as_object()
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "input item",
                    })?;
                expected_ids.push(responses_tool_call_id_value(object));
                tool_uses.push(responses_tool_call_as_anthropic_tool_use(object)?);
                index += 1;
            }

            let mut assistant_interleaved_content = Vec::new();
            while index < items.len() {
                let current = &items[index];
                if responses_input_item_type(current) == Some("reasoning") {
                    assistant_interleaved_content.push(
                        project_v3_responses_reasoning_item_as_anthropic_content(current)?,
                    );
                    index += 1;
                    continue;
                }
                if is_responses_tool_output_item(current) {
                    break;
                }
                let Some(object) = current.as_object() else {
                    break;
                };
                if object.get("type").and_then(Value::as_str) != Some("message") {
                    break;
                }
                let role = object.get("role").and_then(Value::as_str).unwrap_or("user");
                if role == "system" || role == "developer" {
                    append_responses_instruction_part(system_parts, object.get("content"));
                    index += 1;
                    continue;
                }
                if role != "assistant" {
                    break;
                }
                assistant_interleaved_content.extend(responses_content_as_anthropic_content(
                    object.get("content"),
                )?);
                index += 1;
            }

            let mut tool_results = Vec::new();
            let mut result_ids = Vec::new();
            while index < items.len() {
                let current = &items[index];
                if !is_responses_tool_output_item(current) {
                    break;
                }
                let object = current
                    .as_object()
                    .ok_or(V3AnthropicCodecError::MalformedField {
                        field: "input item",
                    })?;
                let result_id = responses_tool_output_id_value(object);
                if !expected_ids.iter().any(|expected| expected == &result_id) {
                    return Err(V3AnthropicCodecError::MalformedField {
                        field: "function_call_output",
                    });
                }
                result_ids.push(result_id);
                tool_results.push(responses_tool_output_as_anthropic_tool_result(object)?);
                index += 1;
            }

            let all_results_present = expected_ids
                .iter()
                .all(|expected| result_ids.iter().any(|actual| actual == expected));
            if tool_results.is_empty() || !all_results_present {
                return Err(V3AnthropicCodecError::MalformedField {
                    field: "function_call_output",
                });
            }

            let mut assistant_content = tool_uses;
            assistant_content.extend(assistant_interleaved_content);
            messages.push(json!({
                "role":"assistant",
                "content": assistant_content
            }));
            messages.push(json!({
                "role":"user",
                "content": tool_results
            }));
            continue;
        }
        if is_responses_tool_output_item(item) {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "function_call_output",
            });
        }
        responses_input_item_as_anthropic_messages(item, &mut messages, system_parts)?;
        index += 1;
    }
    Ok(messages)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesInputItemKind {
    Reasoning,
    ToolCall,
    ToolOutput,
    Message,
}

// @table:decisions object=ResponsesInputItemKindTable module=anthropic-codec
const RESPONSES_INPUT_ITEM_KINDS: &[(&str, ResponsesInputItemKind)] = &[
    ("reasoning", ResponsesInputItemKind::Reasoning),
    ("function_call", ResponsesInputItemKind::ToolCall),
    ("custom_tool_call", ResponsesInputItemKind::ToolCall),
    ("tool_call", ResponsesInputItemKind::ToolCall),
    ("function_call_output", ResponsesInputItemKind::ToolOutput),
    (
        "custom_tool_call_output",
        ResponsesInputItemKind::ToolOutput,
    ),
    ("tool_call_output", ResponsesInputItemKind::ToolOutput),
];

fn responses_input_item_kind(object: &Map<String, Value>) -> ResponsesInputItemKind {
    routecodex_v3_config::table_fsm::select(RESPONSES_INPUT_ITEM_KINDS, |(item_type, _)| {
        object.get("type").and_then(Value::as_str) == Some(*item_type)
    })
    .map(|(_, kind)| *kind)
    .unwrap_or(ResponsesInputItemKind::Message)
}

pub(super) fn responses_input_item_as_anthropic_messages(
    item: &Value,
    messages: &mut Vec<Value>,
    system_parts: &mut Vec<String>,
) -> Result<(), V3AnthropicCodecError> {
    let object = item
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "input item",
        })?;
    match responses_input_item_kind(object) {
        ResponsesInputItemKind::Reasoning => {
            messages.push(json!({
                "role":"assistant",
                "content":[project_v3_responses_reasoning_item_as_anthropic_content(item)?]
            }));
            Ok(())
        }
        ResponsesInputItemKind::ToolCall => {
            messages.push(json!({
                "role":"assistant",
                "content":[responses_tool_call_as_anthropic_tool_use(object)?]
            }));
            Ok(())
        }
        ResponsesInputItemKind::ToolOutput => {
            messages.push(json!({
                "role":"user",
                "content":[responses_tool_output_as_anthropic_tool_result(object)?]
            }));
            Ok(())
        }
        ResponsesInputItemKind::Message => {
            let role = object.get("role").and_then(Value::as_str).unwrap_or("user");
            if role == "system" || role == "developer" {
                append_responses_instruction_part(system_parts, object.get("content"));
                return Ok(());
            }
            let content = responses_content_as_anthropic_content(object.get("content"))?;
            if content.is_empty() {
                return Ok(());
            }
            messages.push(json!({
                "role": role,
                "content": content
            }));
            Ok(())
        }
    }
}

pub(super) fn responses_input_item_type(item: &Value) -> Option<&str> {
    item.as_object()
        .and_then(|object| object.get("type"))
        .and_then(Value::as_str)
}

pub(super) fn is_responses_tool_call_item(item: &Value) -> bool {
    item.as_object()
        .map(responses_input_item_kind)
        .is_some_and(|kind| kind == ResponsesInputItemKind::ToolCall)
}

pub(super) fn is_responses_tool_output_item(item: &Value) -> bool {
    item.as_object()
        .map(responses_input_item_kind)
        .is_some_and(|kind| kind == ResponsesInputItemKind::ToolOutput)
}

pub(super) fn responses_tool_call_id_value(object: &Map<String, Value>) -> Value {
    object
        .get("call_id")
        .or_else(|| object.get("id"))
        .cloned()
        .unwrap_or(Value::Null)
}

pub(super) fn responses_tool_output_id_value(object: &Map<String, Value>) -> Value {
    object
        .get("call_id")
        .or_else(|| object.get("tool_call_id"))
        .cloned()
        .unwrap_or(Value::Null)
}

pub(super) fn responses_tool_call_as_anthropic_tool_use(
    object: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(|name| {
            anthropic_tool_call_wire_name(
                name,
                object.get("type").and_then(Value::as_str) == Some("custom_tool_call"),
            )
        })
        .map(Value::String)
        .unwrap_or(Value::Null);
    let parameter = if object.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
        object.get("input")
    } else {
        object.get("arguments").or_else(|| object.get("input"))
    };
    let mut tool_use =
        json!({"type":"tool_use","id":responses_tool_call_id_value(object),"name":name});
    if parameter.is_some() {
        tool_use["input"] = responses_function_call_input(object)?;
    }
    Ok(tool_use)
}

pub(super) fn responses_tool_output_as_anthropic_tool_result(
    object: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let mut result = Map::new();
    result.insert("type".to_string(), Value::String("tool_result".to_string()));
    result.insert(
        "tool_use_id".to_string(),
        responses_tool_output_id_value(object),
    );
    result.insert(
        "content".to_string(),
        responses_tool_output_as_anthropic_content(object.get("output"))?,
    );
    if let Some(is_error) = tool_result_explicit_is_error(object)? {
        result.insert("is_error".to_string(), is_error.clone());
    } else if responses_tool_result_is_error(object.get("status"))? {
        result.insert("is_error".to_string(), Value::Bool(true));
    }
    Ok(Value::Object(result))
}

fn tool_result_explicit_is_error(
    object: &Map<String, Value>,
) -> Result<Option<&Value>, V3AnthropicCodecError> {
    match object.get("routecodex_chat_extension") {
        None => Ok(None),
        Some(Value::Object(extension)) => Ok(extension.get("anthropic_tool_result_is_error")),
        Some(_) => Err(V3AnthropicCodecError::MalformedField {
            field: "routecodex_chat_extension",
        }),
    }
}

fn chat_tool_result_status(
    object: &Map<String, Value>,
) -> Result<Option<&Value>, V3AnthropicCodecError> {
    match object.get("routecodex_chat_extension") {
        None => Ok(None),
        Some(Value::Object(extension)) => Ok(extension.get("responses_tool_output_status")),
        Some(_) => Err(V3AnthropicCodecError::MalformedField {
            field: "routecodex_chat_extension",
        }),
    }
}

// @table:decisions object=ResponsesToolResultStatusIsError module=anthropic-codec
const RESPONSES_TOOL_RESULT_STATUS_IS_ERROR: &[(&str, bool)] =
    &[("completed", false), ("incomplete", true)];

fn responses_tool_result_is_error(status: Option<&Value>) -> Result<bool, V3AnthropicCodecError> {
    let Some(status) = status else {
        return Ok(false);
    };
    let Some(status) = status.as_str() else {
        return Err(V3AnthropicCodecError::MalformedField {
            field: "function_call_output.status",
        });
    };
    routecodex_v3_config::table_fsm::select(
        RESPONSES_TOOL_RESULT_STATUS_IS_ERROR,
        |&(row_status, _)| row_status == status,
    )
    .map(|(_, is_error)| *is_error)
    .ok_or(V3AnthropicCodecError::MalformedField {
        field: "function_call_output.status",
    })
}

pub(super) fn omit_unmappable_responses_search_history(
    input: &mut Value,
    drops: &mut Vec<V3ProjectionDropRecord>,
) {
    let mut record_drop = |path: String, item: &Value| {
        drops.push(V3ProjectionDropRecord::new(
            "anthropic",
            path,
            "unmapped_target_protocol_field_unrepresentable",
            item.clone(),
            "omit_unmappable_responses_search_history",
        ));
    };
    if let Some(items) = input.as_array_mut() {
        let mut native_call_ids = std::collections::HashSet::new();
        let omitted: Vec<_> = items
            .iter()
            .map(|item| {
                item.as_object()
                    .is_some_and(|row| is_native_search_history_item(row, &mut native_call_ids))
            })
            .collect();
        let mut index = 0;
        items.retain(|item| {
            let source_index = index;
            index += 1;
            if omitted[source_index] {
                record_drop(format!("$.input[{source_index}]"), item);
                false
            } else {
                true
            }
        });
    } else if input.as_object().is_some_and(|row| {
        is_native_search_history_item(row, &mut std::collections::HashSet::new())
    }) {
        record_drop("$.input".to_string(), input);
        *input = Value::Array(Vec::new());
    }
}

pub(super) fn responses_content_as_anthropic_content(
    value: Option<&Value>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    match value {
        Value::Null => Ok(Vec::new()),
        Value::String(text) => Ok(vec![json!({"type":"text","text":text})]),
        Value::Array(parts) => parts
            .iter()
            .map(responses_content_part_as_anthropic_content_part)
            .collect(),
        Value::Object(_) => Ok(vec![responses_content_part_as_anthropic_content_part(
            value,
        )?]),
        _ => Err(V3AnthropicCodecError::MalformedField { field: "content" }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponsesContentPartShape {
    Text,
    Image,
    Refusal,
}

// @table:decisions object=ResponsesContentPartShape module=anthropic-codec
const RESPONSES_CONTENT_PART_SHAPES: &[(&str, ResponsesContentPartShape)] = &[
    ("input_text", ResponsesContentPartShape::Text),
    ("output_text", ResponsesContentPartShape::Text),
    ("text", ResponsesContentPartShape::Text),
    ("input_image", ResponsesContentPartShape::Image),
    ("image", ResponsesContentPartShape::Image),
    ("image_url", ResponsesContentPartShape::Image),
    ("refusal", ResponsesContentPartShape::Refusal),
];

pub(super) fn responses_content_part_as_anthropic_content_part(
    part: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let object = part
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "content part",
        })?;
    let shape = object
        .get("type")
        .and_then(Value::as_str)
        .and_then(|part_type| {
            routecodex_v3_config::table_fsm::select(
                RESPONSES_CONTENT_PART_SHAPES,
                |&(row_type, _)| row_type == part_type,
            )
            .map(|(_, shape)| *shape)
        });
    match shape {
        Some(ResponsesContentPartShape::Text) => Ok(json!({
            "type":"text",
            "text": object.get("text").cloned().unwrap_or(Value::String(String::new()))
        })),
        Some(ResponsesContentPartShape::Image) => responses_image_part_as_anthropic_image(part),
        Some(ResponsesContentPartShape::Refusal) => Ok(json!({
            "type":"text",
            "text": object.get("refusal").or_else(|| object.get("text")).cloned().unwrap_or(Value::String(String::new()))
        })),
        None => Err(V3AnthropicCodecError::MalformedField {
            field: "content part type",
        }),
    }
}

pub(super) fn responses_image_part_as_anthropic_image(
    part: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let image_url_value = part
        .as_object()
        .and_then(responses_image_url)
        .ok_or(V3AnthropicCodecError::MalformedField { field: "image_url" })?;
    let image_url = match &image_url_value {
        Value::String(value) => value.as_str(),
        Value::Object(object) => object.get("url").and_then(Value::as_str).ok_or(
            V3AnthropicCodecError::MalformedField {
                field: "image_url.url",
            },
        )?,
        _ => {
            return Err(V3AnthropicCodecError::MalformedField { field: "image_url" });
        }
    };
    if image_url.is_empty() {
        return Err(V3AnthropicCodecError::MalformedField { field: "image_url" });
    }
    if let Some((media_type, data)) = image_url.strip_prefix("data:").and_then(|rest| {
        let (media_type, data) = rest.split_once(";base64,")?;
        Some((media_type, data))
    }) {
        return Ok(json!({
            "type":"image",
            "source":{"type":"base64","media_type":media_type,"data":data}
        }));
    }
    Ok(json!({
        "type":"image",
        "source":{"type":"url","url":image_url}
    }))
}

pub(super) fn responses_function_call_input(
    object: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    if object.get("type").and_then(Value::as_str) == Some("custom_tool_call") {
        return match object.get("input") {
            Some(input) => Ok(json!({"input": input})),
            None => Err(V3AnthropicCodecError::MalformedField {
                field: "custom_tool_call.input",
            }),
        };
    }
    match object.get("arguments").or_else(|| object.get("input")) {
        Some(Value::String(raw)) => {
            Ok(serde_json::from_str(raw).unwrap_or_else(|_| json!({"input": raw})))
        }
        Some(value) => Ok(value.to_owned()),
        None => Ok(json!({})),
    }
}

pub(super) fn responses_tool_output_as_anthropic_content(
    value: Option<&Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let Some(value) = value else {
        return Ok(Value::String(String::new()));
    };
    let content = responses_tool_output_content(value).map_err(|_| {
        V3AnthropicCodecError::MalformedField {
            field: "tool output content",
        }
    })?;
    Ok(match content {
        Value::Array(parts) => Value::Array(
            parts
                .iter()
                .map(responses_content_part_as_anthropic_content_part)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        other => other,
    })
}

#[cfg(test)]
pub(super) fn responses_tools_for_anthropic_wire(
    object: &Map<String, Value>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let mut drops = Vec::new();
    let registry =
        NamespaceToolIdentityRegistry::from_request(&Value::Object(object.clone()), "anthropic")
            .map_err(|reason| V3AnthropicCodecError::AmbiguousToolDispatch { reason })?;
    responses_tools_for_anthropic_wire_with_drops(object, &registry, &mut drops)
        .map(|(tools, _)| tools)
}

pub(super) fn responses_tools_for_anthropic_wire_with_drops(
    object: &Map<String, Value>,
    registry: &NamespaceToolIdentityRegistry,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(Vec<Value>, bool), V3AnthropicCodecError> {
    let mut output = Vec::new();
    let mut tool_indexes = HashMap::new();
    let tools = registry
        .project_tools(
            "openai-responses",
            object
                .get("tools")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default(),
        )
        .map_err(|reason| V3AnthropicCodecError::AmbiguousToolDispatch { reason })?;
    let omitted_search = append_responses_tools_for_anthropic_wire_with_drops(
        Some(&Value::Array(tools)),
        &mut output,
        &mut tool_indexes,
        drops,
    )?;
    Ok((output, omitted_search))
}

fn append_responses_tools_for_anthropic_wire_with_drops(
    tools: Option<&Value>,
    output: &mut Vec<Value>,
    tool_indexes: &mut HashMap<String, usize>,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<bool, V3AnthropicCodecError> {
    let mut omitted_search = false;
    for (index, tool) in tools
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let tool_object = tool
            .as_object()
            .ok_or(V3AnthropicCodecError::MalformedField { field: "tools[]" })?;
        if is_unmapped_responses_search_type(tool_object.get("type").and_then(Value::as_str)) {
            omitted_search = true;
            drops.push(V3ProjectionDropRecord::new(
                "anthropic",
                format!("$.tools[{index}]"),
                "unmapped_target_protocol_field_unrepresentable",
                tool.clone(),
                "responses_tools_for_anthropic_wire_with_drops",
            ));
            continue;
        }
        let anthropic_tool =
            responses_tool_as_anthropic_tool_with_drops(tool_object, index, drops)?;
        let name = anthropic_tool
            .get("name")
            .and_then(Value::as_str)
            .ok_or(V3AnthropicCodecError::MalformedField {
                field: "tools[].name",
            })?
            .to_string();
        if let Some(index) = tool_indexes.get(&name).copied() {
            output[index] = anthropic_tool;
        } else {
            tool_indexes.insert(name, output.len());
            output.push(anthropic_tool);
        }
    }
    Ok(omitted_search)
}

// @table:decisions object=UnmappedResponsesSearchType module=anthropic-codec
const UNMAPPED_RESPONSES_SEARCH_TYPES: &[(&str, bool)] = &[
    ("web_search", true),
    ("web_search_preview", true),
    ("web_search_preview_2025_03_11", true),
];

pub(super) fn is_unmapped_responses_search_type(tool_type: Option<&str>) -> bool {
    tool_type.is_some_and(|tool_type| {
        routecodex_v3_config::table_fsm::select(
            UNMAPPED_RESPONSES_SEARCH_TYPES,
            |&(row_type, _)| row_type == tool_type,
        )
        .is_some()
    })
}

#[cfg(test)]
pub(super) fn responses_tool_as_anthropic_tool(
    tool: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let mut drops = Vec::new();
    responses_tool_as_anthropic_tool_with_drops(tool, 0, &mut drops)
}

pub(super) fn responses_tool_as_anthropic_tool_with_drops(
    tool: &Map<String, Value>,
    index: usize,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<Value, V3AnthropicCodecError> {
    if tool.get("type").and_then(Value::as_str) == Some("custom") {
        return responses_custom_tool_as_anthropic_compatibility_tool(tool, index, drops);
    }
    // A client-authored native Anthropic declaration is already in wire shape.
    // Preserve it without synthesizing a version, name, schema or options.
    if is_native_anthropic_search_tool(tool.get("type").and_then(Value::as_str)) {
        return Ok(Value::Object(tool.clone()));
    }
    // Start from the complete canonical declaration so unconsumed business
    // members remain associated with this exact tool on the Anthropic wire.
    let mut output = tool.clone();
    let name = tool
        .get("name")
        .or_else(|| {
            tool.get("function")
                .and_then(|function| function.get("name"))
        })
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            tool.get("type")
                .and_then(Value::as_str)
                .filter(|tool_type| matches!(*tool_type, "tool_search"))
                .map(str::to_string)
        })
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "tools[].name",
        })?;
    output.insert(
        "name".to_string(),
        Value::String(super::super::request_outbound_mcp_names::provider_function_name(&name)),
    );
    match tool.get("description").or_else(|| {
        tool.get("function")
            .and_then(|function| function.get("description"))
    }) {
        Some(description) => {
            output.insert("description".to_string(), description.clone());
        }
        None => {
            output.remove("description");
        }
    }
    let input_schema = tool
        .get("parameters")
        .or_else(|| {
            tool.get("function")
                .and_then(|function| function.get("parameters"))
        })
        .cloned()
        .unwrap_or_else(|| json!({"type":"object"}));
    output.insert("input_schema".to_string(), input_schema);
    // Canonical structural aliases and internal carrier fields stay out of the
    // provider declaration; only client business members ride through beside
    // the mapped name, description and input_schema.
    // @table:decisions object=AnthropicToolAliasFields module=anthropic-codec
    const ANTHROPIC_TOOL_ALIAS_FIELDS: &[(&str, bool)] = &[
        ("type", true),
        ("parameters", true),
        ("function", true),
        ("strict", true),
        ("execution", true),
    ];
    for &(alias, _) in ANTHROPIC_TOOL_ALIAS_FIELDS {
        output.remove(alias);
    }
    Ok(Value::Object(output))
}

fn responses_custom_tool_as_anthropic_compatibility_tool(
    tool: &Map<String, Value>,
    index: usize,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<Value, V3AnthropicCodecError> {
    // @table:decisions object=AnthropicCustomToolFields module=anthropic-codec
    const ANTHROPIC_CUSTOM_TOOL_FIELDS: &[(&str, bool)] = &[
        ("type", true),
        ("name", true),
        ("description", true),
        ("format", true),
    ];
    for (key, value) in tool {
        if routecodex_v3_config::table_fsm::select(ANTHROPIC_CUSTOM_TOOL_FIELDS, |&(field, _)| {
            field == key.as_str()
        })
        .is_none()
        {
            drops.push(V3ProjectionDropRecord::new(
                "anthropic",
                format!("$.tools[{index}].{key}"),
                "unmapped_target_protocol_field_unrepresentable",
                value.clone(),
                "responses_custom_tool_as_anthropic_compatibility_tool",
            ));
        }
    }
    let name = tool
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.trim().is_empty())
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "tools[].name",
        })?;
    let source_description = match tool.get("description") {
        Some(Value::String(description)) => Some(description.as_str()),
        Some(_) => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "tools[].description",
            })
        }
        None => None,
    };
    let compatibility_note = match tool.get("format") {
        Some(Value::String(format)) if format == "custom" => "RouteCodex compatibility v3.custom_tool.anthropic_string_input_wrapper.v1: Anthropic does not natively enforce the source free-form custom-tool format; provide the exact raw string in the input field.".to_string(),
        Some(Value::Object(format)) => {
            let format_type = format.get("type").and_then(Value::as_str).ok_or(
                V3AnthropicCodecError::MalformedField {
                    field: "tools[].format.type",
                },
            )?;
            match format_type {
                "text" => {
                    for (key, value) in format {
                        if key != "type" {
                            drops.push(V3ProjectionDropRecord::new(
                                "anthropic",
                                format!("$.tools[{index}].format.{key}"),
                                "unmapped_target_protocol_field_unrepresentable",
                                value.clone(),
                                "responses_custom_tool_as_anthropic_compatibility_tool",
                            ));
                        }
                    }
                    "RouteCodex compatibility v3.custom_tool.anthropic_string_input_wrapper.v1: Anthropic does not natively enforce the source free-form custom-tool format; provide the exact raw string in the input field.".to_string()
                }
                "grammar" => {
                    // @table:decisions object=AnthropicCustomGrammarFormatFields module=anthropic-codec
                    const ANTHROPIC_CUSTOM_GRAMMAR_FORMAT_FIELDS: &[(&str, bool)] = &[
                        ("type", true),
                        ("syntax", true),
                        ("definition", true),
                    ];
                    for (key, value) in format {
                        if routecodex_v3_config::table_fsm::select(
                            ANTHROPIC_CUSTOM_GRAMMAR_FORMAT_FIELDS,
                            |&(field, _)| field == key.as_str(),
                        )
                        .is_none()
                        {
                            drops.push(V3ProjectionDropRecord::new(
                                "anthropic",
                                format!("$.tools[{index}].format.{key}"),
                                "unmapped_target_protocol_field_unrepresentable",
                                value.clone(),
                                "responses_custom_tool_as_anthropic_compatibility_tool",
                            ));
                        }
                    }
                    let syntax = format
                        .get("syntax")
                        .and_then(Value::as_str)
                        .ok_or(V3AnthropicCodecError::MalformedField {
                            field: "tools[].format.syntax",
                        })?;
                    let definition = format
                        .get("definition")
                        .and_then(Value::as_str)
                        .ok_or(V3AnthropicCodecError::MalformedField {
                            field: "tools[].format.definition",
                        })?;
                    format!(
                        "RouteCodex compatibility v3.custom_tool.anthropic_string_input_wrapper.v1: source grammar syntax={} definition={}; Anthropic does not natively enforce this grammar; provide the exact raw string in the input field.",
                        serde_json::to_string(syntax).map_err(|_| V3AnthropicCodecError::MalformedField { field: "tools[].format.syntax" })?,
                        serde_json::to_string(definition).map_err(|_| V3AnthropicCodecError::MalformedField { field: "tools[].format.definition" })?
                    )
                }
                _ => {
                    drops.push(V3ProjectionDropRecord::new(
                        "anthropic",
                        format!("$.tools[{index}].format"),
                        "unmapped_target_protocol_field_unrepresentable",
                        Value::Object(format.clone()),
                        "responses_custom_tool_as_anthropic_compatibility_tool",
                    ));
                    "RouteCodex compatibility v3.custom_tool.anthropic_string_input_wrapper.v1: Anthropic does not natively enforce the source free-form custom-tool format; provide the exact raw string in the input field.".to_string()
                }
            }
        }
        _ => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "tools[].format",
            })
        }
    };
    let description = source_description
        .map(|source| format!("{source}\n\n{compatibility_note}"))
        .unwrap_or_else(|| compatibility_note.clone());
    let input_schema = json!({
        "type":"object",
        "properties":{
            "input":{
                "type":"string",
                "description":compatibility_note
            }
        },
        "required":["input"],
        "additionalProperties":false
    });
    Ok(json!({
        "name":name,
        "description":description,
        "input_schema":input_schema
    }))
}

pub(super) fn responses_tool_choice_as_anthropic_tool_choice(
    value: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    // responses tool_choice type -> hub -> anthropic type（查表；未命中与原 match 一致报错/透传）
    let responses_to_anthropic_type = |responses_type: &str| -> Option<&'static str> {
        let hub = crate::protocol_tables::map_value(
            crate::protocol_tables::V3TableKind::ToolChoice,
            "responses",
            responses_type,
            crate::protocol_tables::V3TableDirection::Inbound,
        )
        .ok()
        .flatten()?;
        crate::protocol_tables::map_value(
            crate::protocol_tables::V3TableKind::ToolChoice,
            "anthropic",
            hub,
            crate::protocol_tables::V3TableDirection::Outbound,
        )
        .ok()
        .flatten()
    };
    if let Some(choice) = value.as_str() {
        return match responses_to_anthropic_type(choice) {
            Some(anthropic_type) => Ok(json!({"type": anthropic_type})),
            None => Err(V3AnthropicCodecError::MalformedField {
                field: "tool_choice",
            }),
        };
    }
    let Some(object) = value.as_object() else {
        return Err(V3AnthropicCodecError::MalformedField {
            field: "tool_choice",
        });
    };
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ToolChoiceObjectShape {
        NamedTool,
        Mode,
        Required,
    }
    // @table:decisions object=ResponsesToolChoiceObjectShape module=anthropic-codec
    const RESPONSES_TOOL_CHOICE_OBJECT_SHAPES: &[(&str, ToolChoiceObjectShape)] = &[
        ("function", ToolChoiceObjectShape::NamedTool),
        ("tool", ToolChoiceObjectShape::NamedTool),
        ("custom", ToolChoiceObjectShape::NamedTool),
        ("auto", ToolChoiceObjectShape::Mode),
        ("any", ToolChoiceObjectShape::Mode),
        ("none", ToolChoiceObjectShape::Mode),
        ("required", ToolChoiceObjectShape::Required),
    ];
    let shape = object
        .get("type")
        .and_then(Value::as_str)
        .and_then(|choice_type| {
            routecodex_v3_config::table_fsm::select(
                RESPONSES_TOOL_CHOICE_OBJECT_SHAPES,
                |&(row_type, _)| row_type == choice_type,
            )
            .map(|(_, shape)| *shape)
        });
    let mut projected = match shape {
        Some(ToolChoiceObjectShape::NamedTool) => object
            .get("name")
            .or_else(|| {
                object
                    .get("function")
                    .and_then(|function| function.get("name"))
            })
            .cloned()
            .map(|name| {
                json!({"type": responses_to_anthropic_type("tool").unwrap_or("tool"), "name": name})
            })
            .ok_or(V3AnthropicCodecError::MalformedField {
                field: "tool_choice.name",
            })?,
        Some(ToolChoiceObjectShape::Mode) => json!({
            "type": object.get("type").cloned().unwrap_or(Value::Null)
        }),
        Some(ToolChoiceObjectShape::Required) => {
            json!({"type": responses_to_anthropic_type("required").unwrap_or("any")})
        }
        None => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "tool_choice",
            })
        }
    };
    if let Some(disable_parallel) = object.get("disable_parallel_tool_use") {
        projected
            .as_object_mut()
            .ok_or(V3AnthropicCodecError::PayloadNotObject)?
            .insert(
                "disable_parallel_tool_use".to_string(),
                disable_parallel.clone(),
            );
    }
    Ok(projected)
}

#[cfg(test)]
mod tests;
