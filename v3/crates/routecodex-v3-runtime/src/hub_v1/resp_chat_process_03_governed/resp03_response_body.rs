//! Resp03 响应体治理：控制标记剥离、think 块收割（Responses / OpenAI Chat / Gemini）
//! 与候选索引重映射。

use crate::tool_markup::{scan_tool_markup, ToolMarkupDeclarations, ToolMarkupSegment};
use serde_json::{json, Map, Value};
use std::sync::Arc;

use super::*;

pub(crate) fn classify_v3_hub_relay_tool_kind(raw_kind: &str, name: &str) -> V3HubRelayToolKind {
    if name == "apply_patch" {
        return V3HubRelayToolKind::ApplyPatch;
    }
    if raw_kind == "custom_tool_call" {
        return V3HubRelayToolKind::Custom;
    }
    if name.strip_prefix("mcp.").is_some() || name.strip_prefix("mcp__").is_some() {
        return V3HubRelayToolKind::Mcp;
    }
    if name.strip_prefix("native.").is_some() || name.strip_prefix("native__").is_some() {
        return V3HubRelayToolKind::Native;
    }
    V3HubRelayToolKind::Function
}

pub(crate) fn resp03_payload_contains(value: &Value, predicate: &impl Fn(&str, &Value) -> bool) -> bool {
    match value {
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| predicate(key, value) || resp03_payload_contains(value, predicate)),
        Value::Array(items) => items
            .iter()
            .any(|value| resp03_payload_contains(value, predicate)),
        _ => predicate("", value),
    }
}

pub(crate) fn resp03_has_markup(payload: &Value) -> bool {
    resp03_payload_contains(payload, &|_, value| {
        value.as_str().is_some_and(|text| text.contains('<'))
    })
}

pub(crate) fn harvest_v3_think_blocks_at_resp03(
    mut input: V3HubRespInbound02Normalized,
) -> V3HubRespInbound02Normalized {
    if !resp03_has_markup(input.provider_payload()) {
        return input;
    }
    let mut next = input.provider_payload().as_ref().clone();
    let changed = match input.semantic_protocol() {
        V3HubProviderWireProtocol::Responses => harvest_v3_responses_think_blocks(&mut next),
        V3HubProviderWireProtocol::OpenAiChat => harvest_v3_openai_chat_think_blocks(&mut next),
        V3HubProviderWireProtocol::Gemini => harvest_v3_gemini_think_blocks(&mut next),
        V3HubProviderWireProtocol::Anthropic => false,
    };
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    input
}

/// Remove only declared standalone control labels from the semantic response
/// carriers. This increment does not harvest serialized invocations: a parsed
/// call segment is restored from its original envelope text so its payload
/// bytes, order and association remain unchanged.
pub(crate) fn govern_v3_relay_control_markers_at_resp03(
    input: &mut V3HubRespInbound02Normalized,
) -> Result<(), V3HubRelayResponseError> {
    if !resp03_has_markup(input.provider_payload()) {
        return Ok(());
    }
    let declarations = ToolMarkupDeclarations::default();
    let mut next = input.provider_payload().as_ref().clone();
    let changed = match input.semantic_protocol() {
        V3HubProviderWireProtocol::Responses => {
            strip_v3_responses_control_markers(&mut next, &declarations)?
        }
        V3HubProviderWireProtocol::OpenAiChat => {
            strip_v3_openai_chat_control_markers(&mut next, &declarations)?
        }
        V3HubProviderWireProtocol::Gemini | V3HubProviderWireProtocol::Anthropic => false,
    };
    if changed {
        *input.provider_payload_mut() = Arc::new(next);
    }
    Ok(())
}

fn strip_v3_relay_control_marker_text(
    text: &str,
    declarations: &ToolMarkupDeclarations,
) -> Result<Option<String>, V3HubRelayResponseError> {
    let scan = scan_tool_markup(text, declarations);
    if scan.incomplete_tool_invocation {
        return Err(V3HubRelayResponseError::UnharvestableToolMarkup);
    }
    if !scan.removed_label {
        return Ok(None);
    }
    let mut visible = String::with_capacity(text.len());
    for segment in scan.segments {
        match segment {
            ToolMarkupSegment::Text(text) => visible.push_str(text),
            // This increment keeps every serialized invocation opaque. Calls
            // in one envelope share the envelope span; restore it once.
            ToolMarkupSegment::Calls(calls) => {
                if let Some(call) = calls.first() {
                    visible.push_str(call.envelope);
                }
            }
        }
    }
    Ok(Some(visible))
}

fn strip_v3_relay_control_marker_string(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let Some(text) = value.as_str() else {
        return Ok(false);
    };
    let Some(stripped) = strip_v3_relay_control_marker_text(text, declarations)? else {
        return Ok(false);
    };
    *value = Value::String(stripped);
    Ok(true)
}

fn strip_v3_relay_control_marker_content(
    value: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    match value {
        Value::String(_) => strip_v3_relay_control_marker_string(value, declarations),
        Value::Array(parts) => {
            let mut changed = false;
            for part in parts {
                match part {
                    Value::String(_) => {
                        changed |= strip_v3_relay_control_marker_string(part, declarations)?;
                    }
                    Value::Object(object) => {
                        let text_part =
                            object
                                .get("type")
                                .and_then(Value::as_str)
                                .is_none_or(|kind| {
                                    matches!(
                                        kind,
                                        "text" | "output_text" | "input_text" | "refusal"
                                    )
                                });
                        if !text_part {
                            continue;
                        }
                        if let Some(text) = object.get_mut("text") {
                            changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                        }
                        if let Some(refusal) = object.get_mut("refusal") {
                            changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
                        }
                    }
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
                }
            }
            Ok(changed)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => Ok(false),
    }
}

fn strip_v3_openai_chat_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    for choice in choices {
        // The same declared label grammar governs both materialized Chat
        // messages and projected Chat SSE delta carriers. Tool arguments,
        // reasoning and opaque fields are not text carriers here.
        for carrier in ["message", "delta"] {
            let Some(object) = choice.get_mut(carrier).and_then(Value::as_object_mut) else {
                continue;
            };
            if let Some(content) = object.get_mut("content") {
                changed |= strip_v3_relay_control_marker_content(content, declarations)?;
            }
        }
    }
    Ok(changed)
}

fn strip_v3_responses_control_markers(
    payload: &mut Value,
    declarations: &ToolMarkupDeclarations,
) -> Result<bool, V3HubRelayResponseError> {
    let mut changed = false;
    if let Some(output_text) = payload.get_mut("output_text") {
        changed |= strip_v3_relay_control_marker_string(output_text, declarations)?;
    }
    let Some(output) = payload.get_mut("output").and_then(Value::as_array_mut) else {
        return Ok(changed);
    };
    for item in output {
        match item {
            Value::String(_) => {
                changed |= strip_v3_relay_control_marker_string(item, declarations)?;
            }
            Value::Object(object) => match object.get("type").and_then(Value::as_str) {
                Some("message") => {
                    if let Some(text) = object.get_mut("text") {
                        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                    }
                    if let Some(content) = object.get_mut("content") {
                        changed |= strip_v3_relay_control_marker_content(content, declarations)?;
                    }
                }
                Some("output_text" | "refusal") => {
                    if let Some(text) = object.get_mut("text") {
                        changed |= strip_v3_relay_control_marker_string(text, declarations)?;
                    }
                    if let Some(refusal) = object.get_mut("refusal") {
                        changed |= strip_v3_relay_control_marker_string(refusal, declarations)?;
                    }
                }
                _ => {}
            },
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => {}
        }
    }
    Ok(changed)
}

#[derive(Default)]
pub(crate) struct V3ThinkHarvest {
    pub(crate) visible_text: String,
    pub(crate) reasoning_segments: Vec<String>,
    pub(crate) changed: bool,
}

/// Whole-attempt owner of the `think` block rule. The committed Relay client
/// projection applies the same rule while the text arrives, so this function and
/// `relay_client_frames` are bound by a parity gate.
pub(crate) fn harvest_v3_think_text(text: &str) -> V3ThinkHarvest {
    let mut output = String::new();
    let mut reasoning_segments = Vec::new();
    let mut cursor = 0usize;
    let mut changed = false;
    while let Some(relative_start) = text[cursor..].find("<think>") {
        let start = cursor + relative_start;
        output.push_str(&text[cursor..start].replace("</think>", ""));
        let content_start = start + "<think>".len();
        let Some(relative_end) = text[content_start..].find("</think>") else {
            output.push_str(&text[content_start..]);
            changed = true;
            return V3ThinkHarvest {
                visible_text: output,
                reasoning_segments,
                changed,
            };
        };
        let end = content_start + relative_end;
        if let Some(reasoning) = read_v3_resp03_trimmed_owned(&text[content_start..end]) {
            reasoning_segments.push(reasoning);
        }
        cursor = end + "</think>".len();
        changed = true;
    }
    let trailing = &text[cursor..];
    if trailing.contains("</think>") {
        output.push_str(&trailing.replace("</think>", ""));
        changed = true;
    } else {
        output.push_str(trailing);
    }
    V3ThinkHarvest {
        visible_text: output,
        reasoning_segments,
        changed,
    }
}

fn read_v3_resp03_trimmed_owned(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub(crate) fn v3_resp03_reasoning_item(reasoning_segments: Vec<String>) -> Value {
    let mut summary = Vec::new();
    for text in reasoning_segments {
        let Some(text) = read_v3_resp03_trimmed_owned(&text) else {
            continue;
        };
        summary.push(json!({"type":"summary_text","text":text}));
    }
    json!({
        "type": "reasoning",
        "summary": summary
    })
}

pub(crate) fn harvest_v3_responses_think_blocks(payload: &mut Value) -> bool {
    let Some(object) = payload.as_object_mut() else {
        return false;
    };
    let Some(output) = object.get_mut("output").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    let mut next_output = Vec::with_capacity(output.len());
    let mut output_sources = Vec::with_capacity(output.len());
    let mut aggregate_output_text = String::new();
    for (source, mut item) in std::mem::take(output).into_iter().enumerate() {
        let mut reasoning_segments = Vec::new();
        if harvest_v3_responses_output_item_think_blocks(&mut item, &mut reasoning_segments) {
            changed = true;
            if !reasoning_segments.is_empty() {
                next_output.push(v3_resp03_reasoning_item(reasoning_segments));
                output_sources.push(vec![source]);
            }
        }
        if !is_v3_resp03_empty_visible_text_item(&item) {
            append_v3_resp03_output_text_segments(&mut aggregate_output_text, &item);
            next_output.push(item);
            output_sources.push(vec![source]);
        } else {
            changed = true;
        }
    }
    *output = next_output;
    if changed {
        if aggregate_output_text.trim().is_empty() {
            object.remove("output_text");
        } else {
            object.insert(
                "output_text".to_string(),
                Value::String(aggregate_output_text),
            );
        }
        remap_v3_response_candidate_output_indices(payload, &output_sources);
    }
    changed
}

fn harvest_v3_responses_output_item_think_blocks(
    item: &mut Value,
    reasoning_segments: &mut Vec<String>,
) -> bool {
    let Some(row) = item.as_object_mut() else {
        return false;
    };
    let item_type = row.get("type").and_then(Value::as_str).unwrap_or_default();
    let mut changed = false;
    match item_type {
        "output_text" => {
            if let Some(text) = row.get("text").and_then(Value::as_str) {
                let harvest = harvest_v3_think_text(text);
                if harvest.changed {
                    changed = true;
                    reasoning_segments.extend(harvest.reasoning_segments);
                    row.insert("text".to_string(), Value::String(harvest.visible_text));
                }
            }
        }
        "message" => {
            if let Some(content) = row.get_mut("content").and_then(Value::as_array_mut) {
                for part in content {
                    let Some(part_row) = part.as_object_mut() else {
                        continue;
                    };
                    if !matches!(
                        part_row.get("type").and_then(Value::as_str),
                        Some("output_text" | "text")
                    ) {
                        continue;
                    }
                    let Some(text) = part_row.get("text").and_then(Value::as_str) else {
                        continue;
                    };
                    let harvest = harvest_v3_think_text(text);
                    if harvest.changed {
                        changed = true;
                        reasoning_segments.extend(harvest.reasoning_segments);
                        part_row.insert("text".to_string(), Value::String(harvest.visible_text));
                    }
                }
            }
        }
        _ => {}
    }
    changed
}

pub(crate) fn is_v3_resp03_empty_visible_text_item(item: &Value) -> bool {
    let Some(row) = item.as_object() else {
        return false;
    };
    match row.get("type").and_then(Value::as_str) {
        Some("output_text") => row
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.trim().is_empty()),
        Some("message") => row
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                parts.iter().all(|part| {
                    let Some(part_row) = part.as_object() else {
                        return false;
                    };
                    if !matches!(
                        part_row.get("type").and_then(Value::as_str),
                        Some("output_text" | "text")
                    ) {
                        return false;
                    }
                    part_row
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| text.trim().is_empty())
                })
            }),
        _ => false,
    }
}

pub(crate) fn append_v3_resp03_output_text_segments(output_text: &mut String, item: &Value) {
    let Some(row) = item.as_object() else {
        return;
    };
    match row.get("type").and_then(Value::as_str) {
        Some("output_text") => {
            if let Some(text) = row.get("text").and_then(Value::as_str) {
                output_text.push_str(text);
            }
        }
        Some("message") => {
            if let Some(parts) = row.get("content").and_then(Value::as_array) {
                for part in parts {
                    if let Some(text) = part
                        .as_object()
                        .filter(|part_row| {
                            matches!(
                                part_row.get("type").and_then(Value::as_str),
                                Some("output_text" | "text")
                            )
                        })
                        .and_then(|part_row| part_row.get("text"))
                        .and_then(Value::as_str)
                    {
                        output_text.push_str(text);
                    }
                }
            }
        }
        _ => {}
    }
}

pub(crate) fn harvest_v3_openai_chat_think_blocks(payload: &mut Value) -> bool {
    let Some(choices) = payload.get_mut("choices").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for choice in choices {
        let Some(message) = choice.get_mut("message").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(content) = message.get("content").and_then(Value::as_str) else {
            continue;
        };
        let harvest = harvest_v3_think_text(content);
        if !harvest.changed {
            continue;
        }
        changed = true;
        message.insert("content".to_string(), Value::String(harvest.visible_text));
        append_v3_resp03_openai_chat_reasoning_content(message, harvest.reasoning_segments);
    }
    changed
}

fn append_v3_resp03_openai_chat_reasoning_content(
    message: &mut Map<String, Value>,
    reasoning_segments: Vec<String>,
) {
    let mut joined = message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .map(|name| name.trim())
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .unwrap_or_default();
    for segment in reasoning_segments {
        let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
            continue;
        };
        if !joined.is_empty() {
            joined.push('\n');
        }
        joined.push_str(&segment);
    }
    if !joined.is_empty() {
        message.insert("reasoning_content".to_string(), Value::String(joined));
    }
}

fn harvest_v3_gemini_think_blocks(payload: &mut Value) -> bool {
    let Some(candidates) = payload.get_mut("candidates").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for candidate in candidates {
        let Some(parts) = candidate
            .get_mut("content")
            .and_then(|content| content.get_mut("parts"))
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for part in parts {
            let Some(row) = part.as_object_mut() else {
                continue;
            };
            let Some(text) = row.get("text").and_then(Value::as_str) else {
                continue;
            };
            let harvest = harvest_v3_think_text(text);
            if !harvest.changed {
                continue;
            }
            changed = true;
            row.insert("text".to_string(), Value::String(harvest.visible_text));
            let mut thought = String::new();
            for segment in harvest.reasoning_segments {
                let Some(segment) = read_v3_resp03_trimmed_owned(&segment) else {
                    continue;
                };
                if !thought.is_empty() {
                    thought.push('\n');
                }
                thought.push_str(&segment);
            }
            if !thought.is_empty() {
                row.insert("thought".to_string(), Value::String(thought));
            }
        }
    }
    changed
}
