//! Responses canonical response -> Gemini client wire projection.
//!
//! This owns the production Gemini client response projection inside the unified
//! protocol IR crate. Runtime passes through the source-protocol distinction and
//! keeps no duplicate conversion body.

use crate::protocol_maps::{map_value, V3TableDirection, V3TableKind};
use serde_json::{json, Map, Value};

const GEMINI_USAGE_FIELDS: &[(&str, &str, Option<&str>)] = &[
    ("promptTokenCount", "input_tokens", Some("prompt_tokens")),
    (
        "candidatesTokenCount",
        "output_tokens",
        Some("completion_tokens"),
    ),
    ("totalTokenCount", "total_tokens", None),
];

const GEMINI_FINISH_REASON_PROJECTION: &[(&str, &str)] = &[
    ("length", "max_tokens"),
    ("max_output_tokens", "max_tokens"),
    ("end_turn", "stop"),
    ("tool_calls", "stop"),
];

const GEMINI_OUTPUT_TEXT_ITEM_TYPES: &[&str] = &["output_text", "text"];
const GEMINI_TOOL_CALL_ITEM_TYPES: &[&str] = &["function_call", "custom_tool_call", "tool_call"];
const GEMINI_TOOL_CALL_STRIP_FIELDS: &[&str] = &["type", "call_id"];

pub fn project_responses_to_gemini_client(
    payload: &Value,
    source_is_gemini: bool,
) -> Result<Value, String> {
    let root = payload
        .as_object()
        .ok_or("governed response must be an object")?;
    let mut output = root.clone();
    for key in [
        "id",
        "object",
        "output",
        "output_text",
        "status",
        "incomplete_details",
        "usage",
        "gemini_candidate_outcomes",
        "finishReason",
    ] {
        output.remove(key);
    }
    output.insert(
        "candidates".into(),
        project_gemini_response_candidates(root, source_is_gemini)?,
    );
    if let Some(usage) = payload.get("usage") {
        output.insert("usageMetadata".into(), project_gemini_usage_metadata(usage));
    }
    if !source_is_gemini {
        if let Some(id) = payload.get("id") {
            output.insert("responseId".into(), id.clone());
        }
    }
    Ok(Value::Object(output))
}

fn project_gemini_response_candidates(
    root: &Map<String, Value>,
    source_is_gemini: bool,
) -> Result<Value, String> {
    let output_items = root.get("output").and_then(Value::as_array);
    let mut candidates = Vec::new();
    if source_is_gemini {
        if let Some(outcomes) = root
            .get("gemini_candidate_outcomes")
            .and_then(Value::as_array)
        {
            for outcome in outcomes {
                let mut candidate = outcome
                    .as_object()
                    .cloned()
                    .ok_or("Gemini candidate outcome must be an object")?;
                candidate.remove("candidate_index");
                candidate.remove("output_indices");
                let mut parts = Vec::new();
                for index in outcome
                    .get("output_indices")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let item = index
                        .as_u64()
                        .and_then(|i| output_items.and_then(|items| items.get(i as usize)))
                        .ok_or("Gemini output association is unavailable")?;
                    parts.extend(gemini_parts_from_governed_item(item, source_is_gemini)?);
                }
                if !parts.is_empty() || candidate.get("content").is_some() {
                    let content = candidate.entry("content").or_insert_with(|| json!({}));
                    let content = content
                        .as_object_mut()
                        .ok_or("Gemini content must be an object")?;
                    content.insert("parts".into(), Value::Array(parts));
                }
                candidates.push(Value::Object(candidate));
            }
        }
    } else {
        let mut parts = Vec::new();
        for item in output_items.into_iter().flatten() {
            parts.extend(gemini_parts_from_governed_item(item, source_is_gemini)?);
        }
        let mut candidate = json!({"content":{"role":"model","parts":parts}});
        let reason = root
            .get("finishReason")
            .and_then(Value::as_str)
            .or_else(|| root.get("finish_reason").and_then(Value::as_str))
            .or_else(|| {
                root.get("incomplete_details")
                    .and_then(|details| details.get("reason"))
                    .and_then(Value::as_str)
            });
        let hub_reason = match reason {
            Some(reason) => Some(
                GEMINI_FINISH_REASON_PROJECTION
                    .iter()
                    .find(|row| row.0 == reason)
                    .map(|row| row.1)
                    .unwrap_or(reason),
            ),
            None if root.get("status").and_then(Value::as_str) == Some("completed") => Some("stop"),
            None => None,
        };
        if let Some(reason) = hub_reason {
            let mapped = map_value(
                V3TableKind::FinishReason,
                "gemini",
                reason,
                V3TableDirection::Outbound,
            )?;
            candidate["finishReason"] = json!(mapped.unwrap_or(reason));
        }
        candidates.push(candidate);
    }
    Ok(Value::Array(candidates))
}

fn project_gemini_usage_metadata(usage: &Value) -> Value {
    let Some(fields) = usage.as_object() else {
        return usage.clone();
    };
    let mut projected = fields.clone();
    for &(native, canonical, alias) in GEMINI_USAGE_FIELDS {
        let value = alias
            .and_then(|key| fields.get(key))
            .or_else(|| fields.get(canonical));
        if let Some(value) = value {
            projected.insert(native.into(), value.clone());
            projected.remove(canonical);
            if let Some(alias) = alias {
                projected.remove(alias);
            }
        }
    }
    if let Some(value) = usage.pointer("/input_tokens_details/cached_tokens") {
        projected.insert("cachedContentTokenCount".into(), value.clone());
    }
    if let Some(value) = usage.pointer("/output_tokens_details/reasoning_tokens") {
        projected.insert("thoughtsTokenCount".into(), value.clone());
    }
    Value::Object(projected)
}

fn gemini_parts_from_governed_item(
    item: &Value,
    source_is_gemini: bool,
) -> Result<Vec<Value>, String> {
    match item.get("type").and_then(Value::as_str) {
        Some("message") => {
            let mut parts = Vec::new();
            for part in item
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let mut part = part.clone();
                if part
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|value| GEMINI_OUTPUT_TEXT_ITEM_TYPES.contains(&value))
                {
                    part.as_object_mut().unwrap().remove("type");
                }
                parts.push(part);
            }
            Ok(parts)
        }
        Some(item_type) if GEMINI_OUTPUT_TEXT_ITEM_TYPES.contains(&item_type) => {
            let mut part = item.clone();
            part.as_object_mut().unwrap().remove("type");
            Ok(vec![part])
        }
        Some(item_type) if GEMINI_TOOL_CALL_ITEM_TYPES.contains(&item_type) => {
            let mut call = item
                .as_object()
                .cloned()
                .ok_or("tool item must be an object")?;
            let args = call.remove("arguments").or_else(|| call.remove("input"));
            if let Some(args) = args {
                let args = match args {
                    Value::String(text) => {
                        serde_json::from_str(&text).unwrap_or(Value::String(text))
                    }
                    value => value,
                };
                call.insert("args".into(), args);
            }
            if !source_is_gemini {
                if let Some(id) = call.get("call_id").cloned() {
                    call.insert("id".into(), id);
                }
            }
            for field in GEMINI_TOOL_CALL_STRIP_FIELDS {
                call.remove(*field);
            }
            let signature = call.remove("thought_signature");
            let mut part = json!({"functionCall":call});
            if let Some(signature) = signature {
                part["thoughtSignature"] = signature;
            }
            Ok(vec![part])
        }
        Some("reasoning") => {
            let mut parts = Vec::new();
            for content in item
                .get("summary")
                .or_else(|| item.get("content"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let mut part = content.clone();
                if let Some(part) = part.as_object_mut() {
                    part.remove("type");
                    part.insert("thought".into(), json!(true));
                }
                parts.push(part);
            }
            if let Some(signature) = item
                .get("encrypted_content")
                .or_else(|| item.get("thought_signature"))
            {
                if parts.is_empty() {
                    parts.push(json!({"thought":true}));
                }
                parts[0]["thoughtSignature"] = signature.clone();
            }
            Ok(parts)
        }
        _ => Ok(vec![item.clone()]),
    }
}
