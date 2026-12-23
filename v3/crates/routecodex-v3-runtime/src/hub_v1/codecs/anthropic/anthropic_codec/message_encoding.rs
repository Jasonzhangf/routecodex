// Anthropic message/part -> Responses semantic encoding helpers, split from
// anthropic_codec.rs to satisfy verify:v3-file-size. Semantics unchanged; the
// call sites in anthropic_codec.rs were prefixed with `message_encoding::`.

use super::*;

pub(super) fn push_anthropic_shape_string(
    semantics: &mut Vec<V3AnthropicRequestShapeBranchSemantic>,
    message_index: usize,
    content_index: usize,
    source: &Map<String, Value>,
    provider_field: &'static str,
    source_field: &'static str,
    chat_semantic: V3AnthropicChatShapeBranchSemantic,
) -> Result<(), V3AnthropicCodecError> {
    let value = source
        .get(provider_field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(V3AnthropicCodecError::MalformedField {
            field: source_field,
        })?;
    semantics.push(V3AnthropicRequestShapeBranchSemantic {
        message_index,
        content_index,
        source_field,
        chat_semantic,
        value: value.to_owned(),
    });
    Ok(())
}

// @table:decisions object=AnthropicNativeSearchBlockTypes module=anthropic-codec
const ANTHROPIC_NATIVE_SEARCH_BLOCK_TYPES: &[(&str, bool)] =
    &[("server_tool_use", true), ("web_search_tool_result", true)];
// @table:decisions object=AnthropicImageSourcePartFields module=anthropic-codec
const ANTHROPIC_IMAGE_SOURCE_PART_FIELDS: &[(&str, bool)] =
    &[("type", true), ("source", true), ("image_url", true)];

fn message_encoding_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

pub(super) fn encode_anthropic_messages_as_responses_semantic(
    messages: &[Value],
) -> Result<Vec<Value>, V3AnthropicCodecError> {
    let is_native_search_block = |part: &Value| {
        part["type"].as_str().is_some_and(|part_type| {
            message_encoding_table_contains(ANTHROPIC_NATIVE_SEARCH_BLOCK_TYPES, part_type)
        })
    };
    let preserve_assistant_layout = messages.iter().any(|message| {
        message["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(is_native_search_block))
    });
    let mut custom_results = HashMap::new();
    let mut encoded = Vec::new();
    for message in messages {
        let role = message.get("role").cloned().unwrap_or(Value::Null);
        let tracks_sibling_positions = preserve_assistant_layout && role == "assistant";
        match message.get("content") {
            Some(Value::String(text)) if tracks_sibling_positions => {
                encoded.push(json!({
                    "role":role,
                    "content":[{"type":"output_text","text":text}],
                    "routecodex_chat_extension":{
                        (ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION):[{"content":true}]
                    }
                }));
            }
            Some(Value::String(text)) => {
                encoded.push(json!({
                    "role":role,
                    "content":text
                }));
            }
            Some(Value::Array(parts)) => {
                let capture_layout =
                    tracks_sibling_positions || parts.iter().any(is_native_search_block);
                if parts.iter().any(|part| part["type"] == "tool_use") {
                    custom_results.clear();
                    for part in parts.iter().filter(|part| part["type"] == "tool_use") {
                        if let Some(id) = part.get("id").and_then(Value::as_str) {
                            let custom = part["routecodex_chat_extension"]
                                ["responses_tool_call_type"]
                                == "custom_tool_call";
                            custom_results
                                .entry(id)
                                .and_modify(|all_custom| *all_custom &= custom)
                                .or_insert(custom);
                        }
                    }
                }
                let mut message_content = Vec::new();
                let mut message_reasoning = Vec::new();
                for part in parts {
                    match part.get("type").and_then(Value::as_str) {
                        Some("text" | "image") => {
                            if let Some(content_part) =
                                anthropic_content_part_as_responses_message_part(part)
                            {
                                message_content.push(content_part?);
                            }
                        }
                        Some("thinking" | "redacted_thinking") => {
                            let reasoning =
                                anthropic_history_reasoning_part_as_responses_reasoning(part)?;
                            if capture_layout {
                                message_reasoning.push(reasoning);
                            } else {
                                push_responses_message_content(
                                    &mut encoded,
                                    &role,
                                    &mut message_content,
                                );
                                encoded.push(reasoning);
                            }
                        }
                        Some("reasoning") => {
                            return Err(V3AnthropicCodecError::MalformedField {
                                field: "reasoning content",
                            });
                        }
                        Some("tool_use") => {
                            if !capture_layout {
                                push_responses_message_content(
                                    &mut encoded,
                                    &role,
                                    &mut message_content,
                                );
                            }
                            let association = &part["routecodex_chat_extension"];
                            if association["responses_tool_call_type"] == "custom_tool_call" {
                                let mut call = json!({"type":"custom_tool_call","call_id":part.get("id").cloned().unwrap_or(Value::Null),"name":part.get("name").cloned().unwrap_or(Value::Null)});
                                let input = if association["responses_custom_input_wrapped"] == true
                                {
                                    part.get("input").and_then(|input| input.get("input"))
                                } else {
                                    part.get("input")
                                };
                                if let Some(input) = input {
                                    call["input"] = input.clone();
                                }
                                if let Some(id) = association.get("responses_item_id") {
                                    call["id"] = id.clone();
                                }
                                if let Some(namespace) = association.get("responses_namespace") {
                                    call["namespace"] = namespace.clone();
                                }
                                encoded.push(call);
                            } else {
                                let mut call = json!({"type":"function_call","call_id":part.get("id").cloned().unwrap_or(Value::Null),"name":part.get("name").cloned().unwrap_or(Value::Null),"arguments":serde_json::to_string(part.get("input").unwrap_or(&Value::Null)).map_err(|_| V3AnthropicCodecError::MalformedField { field: "tool_use input" })?});
                                if let Some(signature) = part.get("thought_signature") {
                                    call["thought_signature"] = signature.clone();
                                }
                                encoded.push(call);
                            }
                        }
                        Some("tool_result") => {
                            push_responses_message_content(
                                &mut encoded,
                                &role,
                                &mut message_content,
                            );
                            let custom = part
                                .get("tool_use_id")
                                .and_then(Value::as_str)
                                .and_then(|id| custom_results.get(id))
                                .copied()
                                .unwrap_or(false);
                            let mut output = json!({"type":if custom {"custom_tool_call_output"} else {"function_call_output"},"call_id":part.get("tool_use_id").cloned().unwrap_or(Value::Null),"output":anthropic_tool_result_output_as_responses_semantic(part.get("content"))?});
                            // Preserve the native explicit is_error marker as
                            // opaque business data so the inverse projection can
                            // distinguish an explicit false from an absent flag.
                            if let Some(is_error) = part.get("is_error") {
                                output["routecodex_chat_extension"] =
                                    json!({"anthropic_tool_result_is_error": is_error.clone()});
                            }
                            encoded.push(output);
                        }
                        _ => {}
                    }
                }
                if capture_layout {
                    // Keep the layout on the message that carries its ordinary content.
                    // Outbound uses the governed values for the ordinary positions.
                    let layout: Vec<_> = parts
                        .iter()
                        .filter_map(|part| match part["type"].as_str() {
                            Some("server_tool_use" | "web_search_tool_result") => {
                                Some(json!({"block":part}))
                            }
                            Some("thinking" | "redacted_thinking") => {
                                Some(json!({"reasoning":true}))
                            }
                            Some("tool_use") => Some(json!({"call_id":part["id"]})),
                            Some("text" | "image") => Some(json!({"content":true})),
                            _ => None,
                        })
                        .collect();
                    encoded.push(json!({
                        "type": "message", "role": role, "content": message_content,
                        "routecodex_chat_extension": {
                            (ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION): layout
                        }
                    }));
                    // The canonical assistant fold attaches reasoning to the
                    // populated row that precedes it. Emit it after its own layout.
                    encoded.extend(message_reasoning);
                } else {
                    push_responses_message_content(&mut encoded, &role, &mut message_content);
                }
            }
            _ => {}
        }
    }
    Ok(encoded)
}

pub(super) fn push_responses_message_content(
    encoded: &mut Vec<Value>,
    role: &Value,
    content: &mut Vec<Value>,
) {
    if !content.is_empty() {
        encoded.push(json!({
            "role":role,
            "content":std::mem::take(content)
        }));
    }
}

pub(super) fn anthropic_tool_result_output_as_responses_semantic(
    content: Option<&Value>,
) -> Result<Value, V3AnthropicCodecError> {
    Ok(match content {
        Some(Value::String(text)) => Value::String(text.clone()),
        Some(Value::Array(parts)) => {
            if parts
                .iter()
                .any(|part| part.get("type").and_then(Value::as_str) == Some("image"))
            {
                let parts = parts
                    .iter()
                    .map(|part| {
                        anthropic_content_part_as_responses_message_part(part)
                            .unwrap_or_else(|| Ok(part.clone()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                return Ok(Value::Array(parts));
            }
            let text = parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            if text.is_empty() {
                Value::String(serde_json::to_string(parts).unwrap_or_else(|_| "[]".into()))
            } else {
                Value::String(text)
            }
        }
        Some(value) => {
            Value::String(serde_json::to_string(value).unwrap_or_else(|_| "null".into()))
        }
        None => Value::String(String::new()),
    })
}

pub(super) fn system_as_responses_instructions(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty_string(text),
        Value::Array(items) => {
            let parts = items
                .iter()
                .filter_map(anthropic_text_block_text)
                .collect::<Vec<_>>();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n\n"))
            }
        }
        Value::Object(_) => anthropic_text_block_text(value),
        _ => None,
    }
}

pub(super) fn anthropic_text_block_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty_string(text),
        Value::Object(object) => object
            .get("text")
            .and_then(Value::as_str)
            .and_then(non_empty_string),
        _ => None,
    }
}

pub(super) fn non_empty_string(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

pub(super) fn anthropic_content_part_as_responses_message_part(
    part: &Value,
) -> Option<Result<Value, V3AnthropicCodecError>> {
    let part_type = part.get("type").and_then(Value::as_str)?;
    match part_type {
        "text" => Some(Ok(
            json!({"type":"input_text","text":part.get("text").cloned().unwrap_or(Value::Null)}),
        )),
        "image" => Some(anthropic_image_part_as_responses_input_image(part)),
        _ => None,
    }
}

pub(super) fn anthropic_image_part_as_responses_input_image(
    part: &Value,
) -> Result<Value, V3AnthropicCodecError> {
    let source = part.get("source").and_then(Value::as_object).ok_or(
        V3AnthropicCodecError::MalformedField {
            field: "image source",
        },
    )?;
    let image_url = match source.get("type").and_then(Value::as_str) {
        Some("url") => source
            .get("url")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .ok_or(V3AnthropicCodecError::MalformedField { field: "image url" })?,
        Some("base64") => {
            let media_type = source
                .get("media_type")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "image media_type",
                })?;
            let data = source
                .get("data")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or(V3AnthropicCodecError::MalformedField {
                    field: "image data",
                })?;
            format!("data:{media_type};base64,{data}")
        }
        _ => {
            return Err(V3AnthropicCodecError::MalformedField {
                field: "image source type",
            });
        }
    };
    let mut converted = Map::new();
    converted.insert("type".to_string(), Value::String("input_image".to_string()));
    converted.insert("image_url".to_string(), Value::String(image_url));
    if let Some(object) = part.as_object() {
        for (key, value) in object {
            if !message_encoding_table_contains(ANTHROPIC_IMAGE_SOURCE_PART_FIELDS, key.as_str()) {
                converted.insert(key.clone(), value.clone());
            }
        }
    }
    Ok(Value::Object(converted))
}
