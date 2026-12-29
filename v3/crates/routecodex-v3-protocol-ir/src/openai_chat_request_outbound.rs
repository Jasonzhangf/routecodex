//! OpenAI Chat request outbound projection from canonical Chat semantics.
//!
//! The unified protocol IR crate owns the Chat canonical -> OpenAI Chat
//! provider wire construction, normalization, field projection and drop
//! records. Runtime keeps only a thin adapter mapping drop records into the
//! request-scoped projection log type.

use crate::outbound_projection::{
    is_retained_tool_result_part_type, is_system_instruction_role, is_tool_result_role,
    normalize_openai_chat_message_content_part, omit_incompatible_native_search_declarations,
    role_wire_alias, unrepresentable_call_extension_paths, OutboundProjectionDrop,
};
use crate::projection_drop_log::{remove_v3_json_path, resolve_v3_json_path};
use crate::request_outbound_chat_extension::project_responses_request_chat_extension_to_openai_chat;
use crate::request_outbound_mcp_names::{
    normalize_openai_chat_namespace_history_names, project_openai_chat_namespace_wire_names,
};
use crate::request_outbound_metadata::{
    project_openai_chat_reasoning_context_policy,
    project_openai_chat_reasoning_effort_from_reasoning,
    project_openai_chat_reasoning_summary_policy, project_openai_client_metadata_to_metadata,
    validate_openai_metadata,
};
use crate::request_outbound_tool_projection::{
    project_openai_chat_provider_tools_with_drops,
    promote_tool_search_output_tools_to_provider_tools,
};
use crate::responses_request_outbound::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION;
use serde_json::{json, Map, Value};

const OPENAI_CHAT_TARGET_PROTOCOL: &str = "openai_chat";
const UNMAPPED_FIELD_REASON: &str = "unmapped_target_protocol_field_unrepresentable";

/// Project a governed Chat canonical request into the OpenAI Chat provider wire.
///
/// Returns the projected payload together with every target-protocol field
/// omission produced by the projection.
pub fn project_openai_chat_request_from_chat_canonical(
    payload: &Value,
) -> Result<(Value, Vec<OutboundProjectionDrop>), String> {
    if payload.get("messages").and_then(Value::as_array).is_none() {
        return Err("OpenAI Chat provider wire requires Chat canonical messages".to_string());
    }
    normalize_openai_chat_messages_payload(payload)
}

fn project_outbound_payload_for_openai_chat_with_drops(
    payload: &Value,
) -> Result<(Value, Vec<OutboundProjectionDrop>), String> {
    let mut source = payload.clone();
    promote_tool_search_output_tools_to_provider_tools(&mut source)?;
    let mut drops = Vec::new();
    let unmapped = collect_unmapped_outbound_field_paths(&source);
    for json_path in &unmapped {
        drops.push(OutboundProjectionDrop::new(
            OPENAI_CHAT_TARGET_PROTOCOL,
            json_path.clone(),
            UNMAPPED_FIELD_REASON,
            resolve_v3_json_path(&source, json_path).unwrap_or(Value::Null),
            "project_outbound_payload_for_target_protocol_inner_with_drops",
        ));
    }
    let mut projected = source.clone();
    for json_path in &unmapped {
        remove_v3_json_path(&mut projected, json_path);
    }
    apply_openai_chat_outbound_projection_transforms(&mut projected, &mut drops)?;
    Ok((projected, drops))
}

fn collect_unmapped_outbound_field_paths(source: &Value) -> Vec<String> {
    let mut paths = unrepresentable_call_extension_paths(source, OPENAI_CHAT_TARGET_PROTOCOL);
    if let Some(messages) = source.get("messages").and_then(Value::as_array) {
        for (index, message) in messages.iter().enumerate() {
            if message
                .pointer("/routecodex_chat_extension/responses_tool_output_extra_fields")
                .is_some_and(|fields| fields.as_object().is_none_or(|fields| !fields.is_empty()))
            {
                paths.push(format!(
                    "$.messages[{index}].routecodex_chat_extension.responses_tool_output_extra_fields"
                ));
            }
        }
    }
    paths
}

fn apply_openai_chat_outbound_projection_transforms(
    projected: &mut Value,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    if let Some(messages) = projected.get_mut("messages").and_then(Value::as_array_mut) {
        let mut index = 0;
        messages.retain(|message| {
            let path_index = index;
            index += 1;
            let Some(item) = message
                .get("routecodex_chat_extension")
                .and_then(|extension| extension.get(RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION))
            else {
                return true;
            };
            drops.push(OutboundProjectionDrop::new(
                OPENAI_CHAT_TARGET_PROTOCOL,
                format!(
                    "$.messages[{path_index}].routecodex_chat_extension.{RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION}"
                ),
                UNMAPPED_FIELD_REASON,
                item.clone(),
                "apply_outbound_projection_transforms",
            ));
            false
        });
    }
    apply_openai_chat_outbound_projection(projected, drops)
}

/// Apply the OpenAI Chat target projection transforms after allowlist field
/// removal and message filtering.
pub fn apply_openai_chat_outbound_projection(
    projected: &mut Value,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    omit_incompatible_native_search_declarations(projected, OPENAI_CHAT_TARGET_PROTOCOL, drops);
    project_responses_request_chat_extension_to_openai_chat(projected, drops)?;
    project_openai_client_metadata_to_metadata(projected, OPENAI_CHAT_TARGET_PROTOCOL, drops)?;
    validate_openai_metadata(projected, OPENAI_CHAT_TARGET_PROTOCOL)?;
    project_openai_chat_reasoning_summary_policy(projected)?;
    project_openai_chat_reasoning_context_policy(projected)?;
    Ok(())
}

fn normalize_openai_chat_messages_payload(
    payload: &Value,
) -> Result<(Value, Vec<OutboundProjectionDrop>), String> {
    let mut drops = Vec::new();
    let (mut normalized, mut carrier_drops) =
        project_outbound_payload_for_openai_chat_with_drops(payload)?;
    drops.append(&mut carrier_drops);
    let has_reasoning_effort = normalized
        .as_object()
        .is_some_and(|row| row.contains_key("reasoning_effort"));
    let promoted_effort = normalized
        .as_object_mut()
        .and_then(project_openai_chat_reasoning_effort_from_reasoning);
    if let Some(effort) = promoted_effort {
        if !has_reasoning_effort {
            if let Some(row) = normalized.as_object_mut() {
                row.insert("reasoning_effort".to_string(), effort);
            }
        }
    }
    if let Some(row) = normalized.as_object_mut() {
        if let Some(value) = row.remove("max_output_tokens") {
            row.entry("max_completion_tokens").or_insert(value);
        }
    }
    let instructions = normalized
        .as_object_mut()
        .and_then(|row| row.remove("instructions"))
        .and_then(|value| value.as_str().map(str::to_string))
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    normalize_openai_chat_namespace_history_names(&mut normalized)?;
    let Some(messages) = normalized.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok((normalized, drops));
    };
    if let Some(instructions) = instructions {
        let already_visible = messages.iter().any(|message| {
            message
                .get("role")
                .and_then(Value::as_str)
                .is_some_and(is_system_instruction_role)
                && message
                    .get("content")
                    .and_then(Value::as_str)
                    .is_some_and(|content| content.contains(&instructions))
        });
        if !already_visible {
            if let Some(system_message) = messages.iter_mut().find(|message| {
                message
                    .get("role")
                    .and_then(Value::as_str)
                    .is_some_and(is_system_instruction_role)
            }) {
                if let Some(system_row) = system_message.as_object_mut() {
                    match system_row.get_mut("content") {
                        Some(Value::String(content)) => {
                            if !content.trim().is_empty() {
                                content.push_str("\n\n");
                            }
                            content.push_str(&instructions);
                        }
                        Some(Value::Array(parts)) => {
                            parts.push(json!({"type": "text", "text": instructions}));
                        }
                        _ => {
                            system_row.insert("content".to_string(), Value::String(instructions));
                        }
                    }
                }
            } else {
                messages.insert(0, json!({"role": "system", "content": instructions}));
            }
        }
    }
    let synthesized_tool_text = messages
        .iter()
        .map(|message| {
            message
                .pointer("/routecodex_chat_extension/gemini_native_fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .flat_map(|record| {
                    record
                        .get("bindings")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                })
                .any(|binding| {
                    binding.get("encoding").and_then(Value::as_str) == Some("json_text")
                        && binding.get("source_path")
                            == Some(&json!(["functionResponse", "response"]))
                        && binding.get("canonical_path") == Some(&json!(["content", "0", "text"]))
                })
        })
        .collect::<Vec<_>>();
    for message in messages.iter_mut() {
        let Some(message_row) = message.as_object_mut() else {
            continue;
        };
        consume_routecodex_chat_extension_for_openai_chat_provider(message_row);
        // Map `developer` role to `system` for OpenAI Chat provider wire
        // compatibility. Many third-party Chat Completions providers (e.g.
        // xmcc2) reject `developer` role with HTTP 400, accepting only
        // `system`. The `developer` role is an OpenAI extension; standard
        // Chat Completions providers expect `system` for instruction messages.
        let role_alias = message_row
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_ascii_lowercase)
            .and_then(|role| role_wire_alias(&role));
        if let Some(alias) = role_alias {
            message_row.insert("role".to_string(), Value::String(alias.to_string()));
        }
        let Some(content) = message_row.get_mut("content") else {
            continue;
        };
        if let Value::Array(parts) = content {
            let normalized_parts = parts
                .iter()
                .map(normalize_openai_chat_message_content_part)
                .collect::<Result<Vec<_>, String>>()?;
            *content = Value::Array(normalized_parts);
        }
    }
    // Keep the result and call identity; carry images and files after the
    // complete consecutive tool-result group.
    let mut projected_messages = Vec::with_capacity(messages.len());
    let mut images = Vec::new();
    for (mut message, synthesized_tool_text) in std::mem::take(messages)
        .into_iter()
        .zip(synthesized_tool_text)
    {
        if message
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(is_tool_result_role)
        {
            if let Some(content) = message.get_mut("content") {
                if let Some(parts) = content.as_array_mut() {
                    parts.retain(|part| {
                        let retained = part
                            .get("type")
                            .and_then(Value::as_str)
                            .is_some_and(is_retained_tool_result_part_type);
                        if retained {
                            images.push(part.clone());
                            false
                        } else {
                            true
                        }
                    });
                    if synthesized_tool_text
                        && parts.len() == 1
                        && parts[0].as_object().is_some_and(|part| part.len() == 2)
                        && parts[0].get("type").and_then(Value::as_str) == Some("text")
                    {
                        if let Some(text) = parts[0].get("text").and_then(Value::as_str) {
                            *content = Value::String(text.to_owned());
                        }
                    }
                }
            }
        } else if !images.is_empty() {
            projected_messages.push(json!({"role":"user","content":std::mem::take(&mut images)}));
        }
        projected_messages.push(message);
    }
    if !images.is_empty() {
        projected_messages.push(json!({"role":"user","content":images}));
    }
    *messages = projected_messages;
    project_openai_chat_provider_tools_with_drops(&mut normalized, &mut drops)?;
    ensure_openai_chat_stream_usage_option(&mut normalized);
    project_openai_chat_namespace_wire_names(&mut normalized, payload)?;
    if let Some(choice) = normalized
        .get_mut("tool_choice")
        .and_then(Value::as_object_mut)
    {
        if choice.get("type").and_then(Value::as_str) == Some("function")
            && !choice.contains_key("function")
        {
            if let Some(name) = choice.remove("name") {
                choice.insert("function".to_owned(), json!({"name": name}));
            }
        }
    }
    Ok((normalized, drops))
}

fn consume_routecodex_chat_extension_for_openai_chat_provider(
    message_row: &mut Map<String, Value>,
) {
    fn merge_residual_fields(target: &mut Map<String, Value>, residual: &Map<String, Value>) {
        for (key, value) in residual {
            match target.get_mut(key) {
                Some(existing) => {
                    if let (Some(existing), Some(value)) =
                        (existing.as_object_mut(), value.as_object())
                    {
                        merge_residual_fields(existing, value);
                    }
                }
                None => {
                    target.insert(key.clone(), value.clone());
                }
            }
        }
    }

    fn consume_gemini_content_part(part: &mut Value) {
        let Some(row) = part.as_object_mut() else {
            return;
        };
        let Some(extension) = row
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        else {
            return;
        };
        let Some(records) = extension.remove("gemini_native_fields") else {
            return;
        };
        let residual_fields = records
            .as_array()
            .map(|records| {
                records
                    .iter()
                    .filter_map(|record| record.get("fields").and_then(Value::as_object).cloned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for fields in &residual_fields {
            merge_residual_fields(row, fields);
        }
        if row
            .get("routecodex_chat_extension")
            .and_then(Value::as_object)
            .is_some_and(Map::is_empty)
        {
            row.remove("routecodex_chat_extension");
        }
    }

    remove_object_field(message_row, "routecodex_chat_extension");
    if let Some(content) = message_row.get_mut("content") {
        if let Some(parts) = content.as_array_mut() {
            for part in parts.iter_mut() {
                consume_gemini_content_part(part);
            }
        }
    }
    let Some(tool_calls) = message_row
        .get_mut("tool_calls")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for tool_call in tool_calls {
        if let Some(tool_call_row) = tool_call.as_object_mut() {
            remove_object_field(tool_call_row, "routecodex_chat_extension");
        }
    }
}

fn remove_object_field(row: &mut Map<String, Value>, key: &str) -> Option<Value> {
    row.remove(key)
}

fn ensure_openai_chat_stream_usage_option(payload: &mut Value) {
    let Some(row) = payload.as_object_mut() else {
        return;
    };
    if row.get("stream").and_then(Value::as_bool) != Some(true) {
        return;
    }
    if row.contains_key("stream_options") {
        return;
    }
    row.insert("stream_options".to_string(), json!({"include_usage": true}));
}
