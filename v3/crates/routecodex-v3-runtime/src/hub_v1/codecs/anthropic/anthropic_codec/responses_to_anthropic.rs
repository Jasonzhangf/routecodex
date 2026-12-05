use super::super::responses_openai_codec::{responses_image_url, responses_tool_output_content};
use super::namespace_tool_names::anthropic_tool_call_wire_name;
use super::reasoning_projection::{
    chat_message_reasoning_as_anthropic_content,
    project_v3_responses_reasoning_item_as_anthropic_content,
};
use super::*;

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
    restore_responses_native_search: bool,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let messages = value
        .as_array()
        .ok_or(V3AnthropicCodecError::MessagesNotArray)?;
    let mut output = Vec::new();
    let mut consumed_search_results = HashSet::new();
    for (index, message) in messages.iter().enumerate() {
        if consumed_search_results.remove(&index) {
            continue;
        }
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
        let mut content = Vec::new();
        content.extend(chat_message_reasoning_as_anthropic_content(object)?);
        content.extend(responses_content_as_anthropic_content(
            object.get("content"),
        )?);
        if let Some(tool_calls) = object.get("tool_calls").and_then(Value::as_array) {
            for tool_call in tool_calls {
                let native_history = if restore_responses_native_search {
                    native_web_search_as_anthropic_history(tool_call, &messages[index + 1..])
                } else {
                    None
                };
                if let Some((offset, blocks)) = native_history {
                    consumed_search_results.insert(index + 1 + offset);
                    content.extend(blocks);
                } else {
                    content.push(openai_chat_tool_call_as_anthropic_tool_use(tool_call)?);
                }
            }
        }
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

pub(crate) fn read_native_anthropic_web_search_results(output: &Value) -> Option<Vec<Value>> {
    let parsed;
    let output = if let Some(raw) = output.as_str() {
        parsed = serde_json::from_str::<Value>(raw).ok()?;
        &parsed
    } else {
        output
    };
    if output["type"] != "web_search_tool_result" {
        return None;
    }
    output["results"].as_array().cloned()
}

fn native_web_search_as_anthropic_history(
    call: &Value,
    following_messages: &[Value],
) -> Option<(usize, [Value; 2])> {
    if call
        .pointer("/routecodex_chat_extension/responses_tool_call_type")?
        .as_str()
        != Some("web_search_call")
    {
        return None;
    }
    let call_id = call["id"].as_str()?;
    let arguments = serde_json::from_str::<Value>(call["function"]["arguments"].as_str()?).ok()?;
    let query = arguments["query"]
        .as_str()
        .filter(|query| !query.is_empty())?;
    if arguments["type"] != "search" {
        return None;
    }
    let (offset, results) = following_messages
        .iter()
        .take_while(|message| message["role"] == "tool")
        .enumerate()
        .find_map(|(offset, message)| {
            if message["tool_call_id"] != call_id
                || message["routecodex_chat_extension"]["anthropic_tool_result_type"]
                    != "web_search_tool_result"
            {
                return None;
            }
            let results = read_native_anthropic_web_search_results(message.get("content")?)?;
            Some((offset, results))
        })?;
    Some((
        offset,
        anthropic_web_search_history(call_id, json!({"query":query}), Value::Array(results)),
    ))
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
        if responses_input_item_type(item) == Some("web_search_call") {
            messages.push(json!({
                "role":"assistant",
                "content": responses_web_search_call_as_anthropic_server_tool_history(item, index)?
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
                if responses_input_item_type(current) == Some("web_search_call") {
                    assistant_interleaved_content.extend(
                        responses_web_search_call_as_anthropic_server_tool_history(current, index)?,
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
    match object.get("type").and_then(Value::as_str) {
        Some("reasoning") => {
            messages.push(json!({
                "role":"assistant",
                "content":[project_v3_responses_reasoning_item_as_anthropic_content(item)?]
            }));
            Ok(())
        }
        Some("function_call") | Some("custom_tool_call") | Some("tool_call") => {
            messages.push(json!({
                "role":"assistant",
                "content":[responses_tool_call_as_anthropic_tool_use(object)?]
            }));
            Ok(())
        }
        Some("function_call_output")
        | Some("custom_tool_call_output")
        | Some("tool_call_output") => {
            messages.push(json!({
                "role":"user",
                "content":[responses_tool_output_as_anthropic_tool_result(object)?]
            }));
            Ok(())
        }
        _ => {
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
    matches!(
        responses_input_item_type(item),
        Some("function_call" | "custom_tool_call" | "tool_call")
    )
}

pub(super) fn is_responses_tool_output_item(item: &Value) -> bool {
    matches!(
        responses_input_item_type(item),
        Some("function_call_output" | "custom_tool_call_output" | "tool_call_output")
    )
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

fn responses_tool_result_is_error(status: Option<&Value>) -> Result<bool, V3AnthropicCodecError> {
    Ok(match status {
        None => false,
        Some(Value::String(status)) if status == "completed" => false,
        Some(Value::String(status)) if status == "incomplete" => true,
        Some(_) => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "function_call_output.status",
            })
        }
    })
}

pub(super) fn responses_web_search_call_as_anthropic_server_tool_history(
    item: &Value,
    input_index: usize,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let object = item
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "web_search_call",
        })?;
    let action = object.get("action").and_then(Value::as_object).ok_or(
        V3AnthropicCodecError::MalformedField {
            field: "web_search_call.action",
        },
    )?;
    let action = validate_responses_web_search_action(action)?;
    let call_id = responses_web_search_call_history_id(object, input_index)?;
    let result_content = responses_web_search_call_result_content(object)?;
    Ok(Vec::from(anthropic_web_search_history(
        &call_id,
        Value::Object(action),
        result_content,
    )))
}

fn anthropic_web_search_history(call_id: &str, input: Value, result_content: Value) -> [Value; 2] {
    [
        json!({
            "type":"server_tool_use",
            "id":call_id,
            "name":"web_search",
            "input":input
        }),
        json!({
            "type":"web_search_tool_result",
            "tool_use_id":call_id,
            "content":result_content
        }),
    ]
}

pub(super) fn responses_web_search_call_history_id(
    object: &Map<String, Value>,
    input_index: usize,
) -> Result<String, V3AnthropicCodecError> {
    let mut values = Vec::new();
    for key in ["call_id", "tool_call_id", "id"] {
        if let Some(value) = object
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if !values.iter().any(|seen| seen == value) {
                values.push(value.to_string());
            }
        }
    }
    match values.len() {
        0 => Ok(format!("call_routecodex_web_search_{input_index}")),
        1 => Ok(values.pop().expect("single web search identity")),
        _ => Err(V3AnthropicCodecError::MalformedField {
            field: "web_search_call.id",
        }),
    }
}

pub(super) fn validate_responses_web_search_action(
    action: &Map<String, Value>,
) -> Result<Map<String, Value>, V3AnthropicCodecError> {
    let action_type = action
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "web_search_call.action.type",
        })?;
    match action_type {
        "search" => {
            let has_scalar_query = action
                .get("query")
                .and_then(Value::as_str)
                .map(str::trim)
                .is_some_and(|value| !value.is_empty());
            let has_queries =
                action
                    .get("queries")
                    .and_then(Value::as_array)
                    .is_some_and(|queries| {
                        queries.iter().any(|query| {
                            query
                                .as_str()
                                .map(str::trim)
                                .is_some_and(|value| !value.is_empty())
                        })
                    });
            if !has_scalar_query && !has_queries {
                return Err(V3AnthropicCodecError::MalformedField {
                    field: "web_search_call.action.query",
                });
            }
        }
        "open_page" => {
            action
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "web_search_call.action.url",
                })?;
        }
        "find_in_page" => {
            action
                .get("url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "web_search_call.action.url",
                })?;
            action
                .get("pattern")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "web_search_call.action.pattern",
                })?;
        }
        _ => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "web_search_call.action.type",
            });
        }
    }
    Ok(action.clone())
}

pub(super) fn responses_web_search_call_result_content(
    object: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let status = object.get("status").and_then(Value::as_str).ok_or(
        V3AnthropicCodecError::MalformedField {
            field: "web_search_call.status",
        },
    )?;
    let has_error = object.get("error").is_some();
    match status {
        "completed" if has_error => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "web_search_call.result",
            })
        }
        "completed" | "failed" => {}
        _ => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "web_search_call.status",
            })
        }
    }

    let mut outcome = Map::new();
    for key in [
        "status",
        "action",
        "result",
        "result_items",
        "output",
        "error",
    ] {
        if let Some(field_payload) = object.get(key) {
            outcome.insert(key.to_string(), field_payload.clone());
        }
    }
    Ok(Value::Object(outcome))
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

pub(super) fn responses_content_part_as_anthropic_content_part(
    part: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let object = part
        .as_object()
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: "content part",
        })?;
    match object.get("type").and_then(Value::as_str) {
        Some("input_text" | "output_text" | "text") => Ok(json!({
            "type":"text",
            "text": object.get("text").cloned().unwrap_or(Value::String(String::new()))
        })),
        Some("input_image" | "image" | "image_url") => {
            responses_image_part_as_anthropic_image(part)
        }
        Some("refusal") => Ok(json!({
            "type":"text",
            "text": object.get("refusal").or_else(|| object.get("text")).cloned().unwrap_or(Value::String(String::new()))
        })),
        _ => Err(V3AnthropicCodecError::MalformedField {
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
    responses_tools_for_anthropic_wire_with_drops(object, &mut drops)
}

pub(super) fn responses_tools_for_anthropic_wire_with_drops(
    object: &Map<String, Value>,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let mut output = Vec::new();
    let mut tool_indexes = HashMap::new();
    let registry =
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
            &Value::Object(object.clone()),
            "anthropic",
        )
        .map_err(|reason| V3AnthropicCodecError::AmbiguousToolDispatch { reason })?;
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
    append_responses_tools_for_anthropic_wire_with_drops(
        Some(&Value::Array(tools)),
        &mut output,
        &mut tool_indexes,
        drops,
    )?;
    Ok(output)
}

pub(super) fn append_responses_tools_for_anthropic_wire_with_drops(
    tools: Option<&Value>,
    output: &mut Vec<Value>,
    tool_indexes: &mut HashMap<String, usize>,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), V3AnthropicCodecError> {
    for (index, tool) in tools
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let tool_object = tool
            .as_object()
            .ok_or(V3AnthropicCodecError::MalformedField { field: "tools[]" })?;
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
    Ok(())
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
    if matches!(
        tool.get("type").and_then(Value::as_str),
        Some("web_search" | "web_search_preview")
    ) {
        return responses_web_search_tool_as_anthropic_tool(tool);
    }
    // Anthropic hosted server-tool 实际类型为 `web_search_20250305`（或未来
    // `_20990101` 等变体）：type 以 `web_search_` 开头即按 hosted 投影。
    // Mode A 直通 minimax 必须保留 `type:"web_search_20250305"`，否则
    // provider 把 tool 视作普通 function tool，model 返回 `function_call`
    // 而非 hosted `server_tool_use`（实测 root cause：wire 缺 type）。
    if tool
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.starts_with("web_search_"))
    {
        return responses_web_search_tool_as_anthropic_tool(tool);
    }
    // Mode B 本地 websearch function（chat 入口 client 声明
    // `{"type":"function","function":{"name":"websearch"}}`，outbound 投影保留
    // 为本地 function tool）在 Anthropic wire 上必须以官方 server tool 名
    // `web_search` 编码——MiniMax 等 Anthropic provider 不识别 `websearch`，
    // 否则 provider 收不到搜索工具（表现为"我没有 websearch 工具"纯文本回答）。
    // Codex client 也可能声明 `name:"web_search"`（无 type），按 hosted
    // 投影兼容处理。
    if tool
        .get("name")
        .or_else(|| tool.get("function").and_then(|f| f.get("name")))
        .and_then(Value::as_str)
        .is_some_and(|name| {
            let normalized = name.trim();
            normalized.eq_ignore_ascii_case("websearch")
                || normalized.eq_ignore_ascii_case("web_search")
        })
    {
        return responses_web_search_tool_as_anthropic_tool(tool);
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
    for alias in ["type", "parameters", "function", "strict", "execution"] {
        output.remove(alias);
    }
    Ok(Value::Object(output))
}

fn responses_custom_tool_as_anthropic_compatibility_tool(
    tool: &Map<String, Value>,
    index: usize,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<Value, V3AnthropicCodecError> {
    for (key, value) in tool {
        if !matches!(key.as_str(), "type" | "name" | "description" | "format") {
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
                    for (key, value) in format {
                        if !matches!(key.as_str(), "type" | "syntax" | "definition") {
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

pub(crate) fn responses_web_search_tool_as_anthropic_tool(
    tool: &Map<String, Value>,
) -> Result<Value, V3AnthropicCodecError> {
    let mut output = Map::from_iter([
        (
            "type".to_string(),
            Value::String("web_search_20250305".to_string()),
        ),
        ("name".to_string(), Value::String("web_search".to_string())),
    ]);
    for key in ["blocked_domains", "cache_control", "max_uses", "strict"] {
        if let Some(value) = tool.get(key) {
            output.insert(key.to_string(), value.to_owned());
        }
    }
    let allowed_domains = tool.get("allowed_domains").or_else(|| {
        tool.get("filters")
            .and_then(Value::as_object)
            .and_then(|filters| filters.get("allowed_domains"))
    });
    if let Some(allowed_domains) = allowed_domains {
        output.insert("allowed_domains".to_string(), allowed_domains.to_owned());
    }
    if let Some(user_location) = tool.get("user_location") {
        output.insert("user_location".to_string(), user_location.to_owned());
    }
    if output.contains_key("allowed_domains") && output.contains_key("blocked_domains") {
        return Err(V3AnthropicCodecError::MalformedField {
            field: "tools[].web_search.allowed_domains",
        });
    }
    Ok(Value::Object(output))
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
    let mut projected = match object.get("type").and_then(Value::as_str) {
        Some("function") | Some("tool") | Some("custom") => object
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
        Some("auto") | Some("any") | Some("none") => json!({
            "type": object.get("type").cloned().unwrap_or(Value::Null)
        }),
        Some("required") => json!({"type": responses_to_anthropic_type("required").unwrap_or("any")}),
        _ => {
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
#[path = "responses_to_anthropic_tests.rs"]
mod tests;
