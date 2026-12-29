//! Outbound projection for Responses request chat extensions and text format.

use crate::outbound_projection::{
    classify_responses_text_format, enabled_key, json_path_child, OutboundProjectionDrop,
    ResponsesTextFormatClass,
};
use serde_json::{json, Map, Value};

const RESPONSES_TOOL_ASSOCIATION_FIELDS: &[(&str, bool)] = &[
    ("tool_index", true),
    ("declaration_index", true),
    ("canonical_index", true),
    ("tool_fields", true),
    ("bindings", true),
    ("fields", true),
    ("parameters_json_schema_present", true),
];
const RESPONSES_REQUEST_CHAT_EXTENSION_FIELDS: &[(&str, bool)] = &[
    ("metadata", true),
    ("prompt_cache_key", true),
    ("store", true),
    ("text", true),
];
const RESPONSES_TEXT_FORMAT_KEYS: &[(&str, bool)] = &[("type", true)];
const RESPONSES_TEXT_FORMAT_JSON_SCHEMA_KEYS: &[(&str, bool)] = &[
    ("type", true),
    ("name", true),
    ("description", true),
    ("schema", true),
    ("strict", true),
];
const RESPONSES_REASONING_FIELDS: &[(&str, &str, &[&str])] = &[
    ("reasoning_effort", "effort", &[]),
    (
        "reasoning_summary_policy",
        "summary",
        &["auto", "concise", "detailed"],
    ),
    (
        "reasoning_context_policy",
        "context",
        &["auto", "current_turn", "all_turns"],
    ),
    ("reasoning_mode", "mode", &[]),
];

pub fn project_responses_request_chat_extension_to_openai_responses(
    projected: &mut Value,
) -> Result<(), String> {
    consume_anthropic_system_block_text(projected);
    let Some(extension) = take_responses_request_chat_extension(projected, "responses")? else {
        return Ok(());
    };
    let row = projected
        .as_object_mut()
        .ok_or_else(|| "OpenAI Responses projection requires an object".to_string())?;
    for (key, _) in RESPONSES_REQUEST_CHAT_EXTENSION_FIELDS {
        if let Some(value) = extension.get(*key) {
            insert_unless_matching(row, key, value.clone(), "responses")?;
        }
    }
    Ok(())
}

fn consume_anthropic_system_block_text(projected: &mut Value) {
    if let Some(parts) = projected
        .pointer_mut("/routecodex_chat_extension/anthropic_request/system")
        .and_then(Value::as_array_mut)
    {
        for part in parts {
            if part.get("type").and_then(Value::as_str) == Some("text")
                && part.get("text").is_some_and(Value::is_string)
            {
                // Its text has already passed through canonical system
                // governance. Retain block siblings and positions, not a
                // second copy of the source instruction.
                part.as_object_mut().unwrap().remove("text");
            }
        }
    }
}

pub fn project_responses_request_chat_extension_to_openai_chat(
    projected: &mut Value,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    consume_anthropic_system_block_text(projected);
    let Some(mut extension) = take_responses_request_chat_extension(projected, "openai_chat")?
    else {
        return Ok(());
    };
    let row = projected
        .as_object_mut()
        .ok_or_else(|| "OpenAI Chat projection requires an object".to_string())?;
    for key in [
        "metadata",
        "client_metadata",
        "prompt_cache_key",
        "store",
        "reasoning_summary_policy",
        "reasoning_context_policy",
    ] {
        if let Some(value) = extension.remove(key) {
            insert_unless_matching(row, key, value, "openai_chat")?;
        }
    }
    if let Some(text) = extension.remove("text") {
        let mut text = text.as_object().cloned().ok_or_else(|| {
            "MalformedOutboundField target_protocol=openai_chat path=$.text".to_string()
        })?;
        if let Some(verbosity) = text.remove("verbosity") {
            insert_unless_matching(row, "verbosity", verbosity, "openai_chat")?;
        }
        if let Some(format) = text.remove("format") {
            project_responses_text_format_to_openai_chat_response_format(row, format, drops)?;
        }
        for (key, value) in text {
            drops.push(OutboundProjectionDrop::new(
                "openai_chat",
                json_path_child("$.text", &key),
                "unmapped_target_protocol_field_unrepresentable",
                value,
                "project_responses_request_chat_extension_to_openai_chat",
            ));
        }
    }
    for (key, value) in extension {
        drops.push(OutboundProjectionDrop::new(
            "openai_chat",
            json_path_child("$", &key),
            "unmapped_target_protocol_field_unrepresentable",
            value,
            "project_responses_request_chat_extension_to_openai_chat",
        ));
    }
    Ok(())
}

fn project_responses_text_format_to_openai_chat_response_format(
    row: &mut Map<String, Value>,
    format: Value,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    let format = format.as_object().ok_or_else(|| {
        "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format".to_string()
    })?;
    let format_type = format.get("type").and_then(Value::as_str).ok_or_else(|| {
        "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.type"
            .to_string()
    })?;
    match classify_responses_text_format(format_type) {
        ResponsesTextFormatClass::Text => {
            if let Some(existing) = row.get("response_format") {
                let existing_type = existing
                    .as_object()
                    .and_then(|value| value.get("type"))
                    .and_then(Value::as_str);
                if existing_type != Some("text") {
                    return Err(
                        "ConflictingOutboundField target_protocol=openai_chat path=$.response_format"
                            .to_string(),
                    );
                }
            }
            record_unmapped_responses_text_format_keys(format, RESPONSES_TEXT_FORMAT_KEYS, drops);
            Ok(())
        }
        ResponsesTextFormatClass::JsonObject => {
            record_unmapped_responses_text_format_keys(format, RESPONSES_TEXT_FORMAT_KEYS, drops);
            insert_unless_matching(
                row,
                "response_format",
                json!({"type": "json_object"}),
                "openai_chat",
            )
        }
        ResponsesTextFormatClass::JsonSchema => {
            record_unmapped_responses_text_format_keys(
                format,
                RESPONSES_TEXT_FORMAT_JSON_SCHEMA_KEYS,
                drops,
            );
            let name = format
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.name"
                        .to_string()
                })?;
            let schema = format.get("schema").ok_or_else(|| {
                "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.schema"
                    .to_string()
            })?;
            if !schema.is_object() {
                return Err(
                    "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.schema"
                        .to_string(),
                );
            }
            let mut json_schema = Map::new();
            json_schema.insert("name".to_string(), Value::String(name.to_string()));
            if let Some(description) = format.get("description") {
                if !description.is_string() {
                    return Err(
                        "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.description"
                            .to_string(),
                    );
                }
                json_schema.insert("description".to_string(), description.clone());
            }
            json_schema.insert("schema".to_string(), schema.clone());
            if let Some(strict) = format.get("strict") {
                if !strict.is_boolean() {
                    return Err(
                        "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.strict"
                            .to_string(),
                    );
                }
                json_schema.insert("strict".to_string(), strict.clone());
            }
            insert_unless_matching(
                row,
                "response_format",
                json!({"type": "json_schema", "json_schema": Value::Object(json_schema)}),
                "openai_chat",
            )
        }
        ResponsesTextFormatClass::Unsupported => Err(format!(
            "MalformedOutboundField target_protocol=openai_chat path=$.request.text.format.type unsupported={format_type}"
        )),
    }
}

fn record_unmapped_responses_text_format_keys(
    format: &Map<String, Value>,
    allowed: &[(&str, bool)],
    drops: &mut Vec<OutboundProjectionDrop>,
) {
    for (key, value) in format {
        if enabled_key(allowed, key) {
            continue;
        }
        drops.push(OutboundProjectionDrop::new(
            "openai_chat",
            json_path_child("$.text.format", key),
            "unmapped_target_protocol_field_unrepresentable",
            value.clone(),
            "record_unmapped_responses_text_format_keys",
        ));
    }
}

fn take_responses_request_chat_extension(
    projected: &mut Value,
    _target_protocol: &str,
) -> Result<Option<Map<String, Value>>, String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(None);
    };
    let Some(extension) = row.remove("routecodex_chat_extension") else {
        return Ok(None);
    };
    let mut extension = extension
        .as_object()
        .cloned()
        .ok_or_else(|| "MalformedOutboundField path=$.routecodex_chat_extension".to_string())?;
    let responses_request = extension.remove("responses_request");
    if let Some(records) = extension
        .get_mut("gemini_native_fields")
        .and_then(Value::as_array_mut)
    {
        records.retain_mut(|record| {
            if record.get("kind").and_then(Value::as_str) != Some("request") {
                return true;
            }
            let Some(fields) = record.get_mut("fields").and_then(Value::as_object_mut) else {
                return true;
            };
            if let Some(tools) = fields.get_mut("tools").and_then(Value::as_array_mut) {
                tools.retain(|association| {
                    let Some(association) = association.as_object() else {
                        return true;
                    };
                    let mapped_function = association
                        .get("canonical_index")
                        .and_then(Value::as_u64)
                        .is_some()
                        && association
                            .get("declaration_index")
                            .and_then(Value::as_u64)
                            .is_some();
                    let no_declaration_residual = association
                        .get("fields")
                        .and_then(Value::as_object)
                        .is_some_and(Map::is_empty);
                    let no_tool_residual = association
                        .get("tool_fields")
                        .and_then(Value::as_object)
                        .is_some_and(|tool| tool.keys().all(|key| key == "functionDeclarations"));
                    let known_association_fields = association
                        .keys()
                        .all(|key| enabled_key(RESPONSES_TOOL_ASSOCIATION_FIELDS, key.as_str()));

                    !(mapped_function
                        && no_declaration_residual
                        && no_tool_residual
                        && known_association_fields)
                });
                if tools.is_empty() {
                    fields.remove("tools");
                }
            }
            // The canonical scalar fields already carry the mapped generation
            // leaves. This empty native container adds no target field.
            if fields
                .get("generationConfig")
                .and_then(Value::as_object)
                .is_some_and(Map::is_empty)
            {
                fields.remove("generationConfig");
            }
            if let Some(stream) = fields.remove("stream") {
                row.entry("stream").or_insert(stream);
            }
            !fields.is_empty()
        });
        if records.is_empty() {
            extension.remove("gemini_native_fields");
        }
    }
    if !extension.is_empty() {
        row.insert("routecodex_chat_extension".into(), Value::Object(extension));
    }
    responses_request
        .map(|value| {
            value.as_object().cloned().ok_or_else(|| {
                "MalformedOutboundField path=$.routecodex_chat_extension.responses_request"
                    .to_string()
            })
        })
        .transpose()
}

fn insert_unless_matching(
    row: &mut Map<String, Value>,
    field: &str,
    value: Value,
    target_protocol: &str,
) -> Result<(), String> {
    if row.get(field).is_some_and(|existing| existing != &value) {
        return Err(format!(
            "ConflictingOutboundField target_protocol={target_protocol} path=$.{field}"
        ));
    }
    row.insert(field.to_string(), value);
    Ok(())
}

pub fn project_openai_responses_reasoning_extensions_to_reasoning(
    projected: &mut Value,
) -> Result<(), String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(());
    };
    let mut fields = Vec::new();
    for (source, target, allowed) in RESPONSES_REASONING_FIELDS {
        let Some(value) = row.remove(*source) else {
            continue;
        };
        let valid = value.as_str().is_some_and(|text| {
            !text.trim().is_empty()
                && (allowed.is_empty() || allowed.iter().any(|option| *option == text))
        });
        if !valid {
            return Err(format!(
                "MalformedOutboundField target_protocol=responses path=$.request.{source}"
            ));
        }
        fields.push((target, value));
    }
    if fields.is_empty() {
        return Ok(());
    }
    let reasoning = row
        .entry("reasoning".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            "ConflictingOutboundFields target_protocol=responses path=$.reasoning".to_string()
        })?;
    for (key, value) in fields {
        let key = *key;
        if reasoning
            .get(key)
            .is_some_and(|existing| existing != &value)
        {
            return Err(format!(
                "ConflictingOutboundFields target_protocol=responses path=$.reasoning.{key}"
            ));
        }
        reasoning.insert(key.to_string(), value);
    }
    Ok(())
}
