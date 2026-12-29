//! Responses request outbound projection from canonical Chat semantics.

use crate::outbound_projection::{is_non_assistant_role, is_system_instruction_role};
use crate::responses_input_items::{
    chat_content_to_responses_content, chat_tool_call_to_responses_input_item,
    chat_tool_result_to_responses_input_item,
};
use serde_json::{json, Map, Value};

pub const RESPONSES_REASONING_ITEMS_EXTENSION: &str = "responses_reasoning_items";
pub const RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION: &str = "responses_native_search_item";

const RESPONSES_OUTBOUND_COPY_FIELDS: &[&str] = &[
    "tools",
    "tool_choice",
    "routecodex_chat_extension",
    "instructions",
    "temperature",
    "top_p",
    "top_k",
    "max_output_tokens",
    "max_completion_tokens",
    "max_tokens",
    "top_logprobs",
    "logprobs",
    "stream",
    "stream_options",
    "parallel_tool_calls",
    "user",
    "logit_bias",
    "seed",
    "response_format",
    "include",
    "reasoning",
    "thinking",
    "metadata",
    "safety_identifier",
    "moderation",
    "stop",
    "service_tier",
    "prompt_cache_key",
    "prompt_cache_retention",
    "store",
    "background",
    "conversation",
    "max_tool_calls",
    "prompt",
    "text",
    "truncation",
    "web_search_options",
];

pub fn project_responses_request_from_projected_chat_canonical(
    projected_source: Value,
) -> Result<Value, String> {
    let messages = projected_source
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| "Responses provider wire requires Chat canonical messages".to_string())?;
    let mut responses_payload = Map::new();
    if let Some(model) = projected_source.get("model") {
        responses_payload.insert("model".to_string(), model.clone());
    }
    responses_payload.insert(
        "input".to_string(),
        build_responses_input_from_chat_messages(messages)?,
    );
    for key in RESPONSES_OUTBOUND_COPY_FIELDS {
        if let Some(value) = projected_source.get(*key) {
            responses_payload.insert((*key).to_string(), value.clone());
        }
    }
    let responses_payload = Value::Object(responses_payload);
    normalize_responses_payload_for_provider_standard(&responses_payload)
}

fn normalize_responses_payload_for_provider_standard(payload: &Value) -> Result<Value, String> {
    // The caller has already completed the adjacent Chat -> Responses projection.
    // Re-running it here would reapply public metadata limits to the provider
    // compatible slot. Client metadata is already consumed as local context.
    let mut normalized = payload.clone();
    let instructions = normalized
        .as_object_mut()
        .and_then(|row| row.remove("instructions"))
        .and_then(|value| value.as_str().map(str::to_string))
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    if let Some(instructions) = instructions {
        if responses_input_accepts_system_instruction_prefix(&normalized) {
            lift_responses_instructions_into_input(&mut normalized, instructions);
        } else if let Some(object) = normalized.as_object_mut() {
            object.insert("instructions".to_string(), Value::String(instructions));
        }
    }
    normalize_responses_input_content_parts(&mut normalized);
    normalize_responses_target_token_and_logprob_fields(&mut normalized);
    Ok(normalized)
}

pub fn normalize_responses_input_content_parts(payload: &mut Value) {
    let Some(items) = payload.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        let is_non_assistant_message = item
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(|role| is_non_assistant_role(&role.to_ascii_lowercase()));
        if !is_non_assistant_message {
            continue;
        }
        let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            let Some(row) = part.as_object_mut() else {
                continue;
            };
            if row.get("type").and_then(Value::as_str) == Some("text") {
                row.insert("type".to_string(), Value::String("input_text".to_string()));
            }
        }
    }
}

fn responses_input_accepts_system_instruction_prefix(payload: &Value) -> bool {
    payload
        .get("input")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("message")
                    || item
                        .get("role")
                        .and_then(Value::as_str)
                        .is_some_and(is_non_assistant_role)
            })
        })
}

fn lift_responses_instructions_into_input(payload: &mut Value, instructions: String) {
    let Some(input) = payload.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    if input
        .iter()
        .any(|item| responses_system_message_contains(item, &instructions))
    {
        return;
    }
    if let Some(system_item) = input
        .iter_mut()
        .find(|item| responses_input_item_is_system_message(item))
    {
        append_responses_system_instruction(system_item, instructions);
        return;
    }
    input.insert(
        0,
        json!({
            "type": "message",
            "role": "system",
            "content": [{"type": "input_text", "text": instructions}]
        }),
    );
}

fn responses_input_item_is_system_message(item: &Value) -> bool {
    item.get("type").and_then(Value::as_str) == Some("message")
        && item
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(is_system_instruction_role)
}

fn responses_system_message_contains(item: &Value, needle: &str) -> bool {
    if !responses_input_item_is_system_message(item) {
        return false;
    }
    match item.get("content") {
        Some(Value::String(text)) => text.contains(needle),
        Some(Value::Array(parts)) => parts.iter().any(|part| {
            part.get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains(needle))
        }),
        _ => false,
    }
}

fn append_responses_system_instruction(item: &mut Value, instructions: String) {
    let Some(row) = item.as_object_mut() else {
        return;
    };
    match row.get_mut("content") {
        Some(Value::Array(parts)) => {
            parts.push(json!({"type": "input_text", "text": instructions}));
        }
        Some(Value::String(text)) => {
            if !text.trim().is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&instructions);
        }
        _ => {
            row.insert(
                "content".to_string(),
                Value::Array(vec![json!({"type": "input_text", "text": instructions})]),
            );
        }
    }
}

fn normalize_responses_target_token_and_logprob_fields(payload: &mut Value) {
    let Some(row) = payload.as_object_mut() else {
        return;
    };
    let max_output = row.remove("max_output_tokens");
    let max_completion = row.remove("max_completion_tokens");
    let legacy_max = row.remove("max_tokens");
    if let Some(value) = max_output.or(max_completion).or(legacy_max) {
        row.insert("max_output_tokens".to_string(), value);
    }
    let top_logprobs = row.remove("top_logprobs");
    let logprobs_enabled = row
        .remove("logprobs")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if logprobs_enabled {
        if let Some(value) = top_logprobs {
            row.insert("top_logprobs".to_string(), value);
        }
    }
}

pub fn build_responses_input_from_chat_messages(messages: &[Value]) -> Result<Value, String> {
    let mut output = Vec::new();
    let source_order = |item: &Value| {
        item.pointer("/routecodex_chat_extension/responses_tool_input_order")
            .and_then(Value::as_u64)
    };
    for message in messages {
        let Some(row) = message.as_object() else {
            continue;
        };
        if let Some(native_item) = message
            .get("routecodex_chat_extension")
            .and_then(|extension| {
                extension
                    .get("responses_agent_message")
                    .or_else(|| extension.get(RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION))
            })
        {
            output.push((source_order(message), native_item.clone()));
            continue;
        }
        let role = row
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .trim();
        if role.eq_ignore_ascii_case("tool")
            || message
                .pointer("/routecodex_chat_extension/responses_tool_output_name")
                .is_some()
        {
            if let Some(item) = chat_tool_result_to_responses_input_item(row)? {
                output.push((source_order(message), item));
            }
            continue;
        }
        if role.eq_ignore_ascii_case("assistant") {
            if let Some(reasoning) = chat_assistant_reasoning_to_responses_input_item(row)? {
                match reasoning {
                    Value::Array(reasoning_items) => output.extend(
                        reasoning_items
                            .into_iter()
                            .map(|item| (source_order(message), item)),
                    ),
                    reasoning_item => output.push((source_order(message), reasoning_item)),
                }
            }
        }
        let content_index = output.len();
        if let Some(tool_calls) = row
            .get("tool_calls")
            .and_then(Value::as_array)
            .filter(|_| role.eq_ignore_ascii_case("assistant"))
        {
            for call in tool_calls {
                if let Some(item) = chat_tool_call_to_responses_input_item(call)? {
                    output.push((source_order(call), item));
                }
            }
        }
        let content = row
            .get("content")
            .map(|content| chat_content_to_responses_content(content, role))
            .transpose()?
            .unwrap_or_else(|| Value::Array(Vec::new()));
        let has_content = row.get("content").and_then(Value::as_str) != Some("")
            && content.as_array().is_some_and(|parts| !parts.is_empty());
        if output.len() == content_index || has_content {
            output.insert(
                content_index,
                (
                    source_order(message),
                    Value::Object(Map::from_iter([
                        ("type".to_string(), Value::String("message".to_string())),
                        (
                            "role".to_string(),
                            Value::String(if role.is_empty() { "user" } else { role }.to_string()),
                        ),
                        ("content".to_string(), content),
                    ])),
                ),
            );
        }
    }
    // Canonical Chat groups pending calls, while Responses represents separate
    // items. Restore their source order within each native tool/agent run.
    for group in output.chunk_by_mut(|left, right| left.0.is_some() && right.0.is_some()) {
        group.sort_by_key(|(order, _)| *order);
    }
    Ok(Value::Array(
        output.into_iter().map(|(_, item)| item).collect(),
    ))
}

fn chat_assistant_reasoning_to_responses_input_item(
    row: &Map<String, Value>,
) -> Result<Option<Value>, String> {
    let extension = row.get("routecodex_chat_extension");
    let text = row
        .get("reasoning_content")
        .or_else(|| row.get("reasoning_text"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    let item_id = extension
        .and_then(|extension| extension.get("responses_reasoning_item_id"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty());
    let signature = extension
        .and_then(|extension| extension.get("responses_reasoning_encrypted_content"))
        .and_then(Value::as_str);
    let ordered_items = extension
        .and_then(|extension| extension.get(RESPONSES_REASONING_ITEMS_EXTENSION))
        .and_then(Value::as_array);
    let mut items = Vec::new();
    // Restore every provider-origin reasoning item in the order the Responses
    // output delivered it. The ordered list is authoritative; the scalar item
    // id/cipher fields remain legacy compatibility projections and are emitted
    // only when no ordered list exists.
    if let Some(ordered_items) = ordered_items {
        for entry in ordered_items {
            let Some(entry) = entry.as_object() else {
                return Err("responses_reasoning_items entry must be an object".to_string());
            };
            items.push(build_responses_reasoning_input_from_entry(entry));
        }
    } else if text.is_some() || item_id.is_some() || signature.is_some() {
        let mut entry = Map::new();
        if let Some(text) = text {
            // Legacy scalar Chat reasoning_content has no Responses top-level
            // `text` field. Build its only representable projection, the
            // summary, directly so the ordered-item `text` carrier below stays
            // distinct and is never used as a summary fallback.
            entry.insert(
                "summary".to_string(),
                Value::Array(vec![json!({"type":"summary_text","text":text})]),
            );
        }
        if let Some(item_id) = item_id {
            entry.insert("id".to_string(), Value::String(item_id.to_string()));
        }
        if let Some(signature) = signature {
            entry.insert(
                "encrypted_content".to_string(),
                Value::String(signature.to_string()),
            );
        }
        items.push(build_responses_reasoning_input_from_entry(&entry));
    }
    if items.is_empty() {
        return Ok(None);
    }
    if items.len() == 1 {
        return Ok(Some(items.into_iter().next().unwrap()));
    }
    Ok(Some(Value::Array(items)))
}

fn build_responses_reasoning_input_from_entry(entry: &Map<String, Value>) -> Value {
    let mut item = Map::new();
    item.insert("type".to_string(), Value::String("reasoning".to_string()));
    let summary = entry
        .get("summary")
        .and_then(Value::as_array)
        .filter(|value| !value.is_empty())
        .cloned();
    if let Some(summary) = summary {
        item.insert("summary".to_string(), Value::Array(summary));
    }
    if let Some(content) = entry.get("content").filter(|value| !value.is_null()) {
        item.insert("content".to_string(), content.clone());
    }
    if let Some(text) = entry.get("text").filter(|value| !value.is_null()) {
        item.insert("text".to_string(), text.clone());
    }
    if let Some(item_id) = entry.get("id").and_then(Value::as_str) {
        item.insert("id".to_string(), Value::String(item_id.to_string()));
    }
    if let Some(signature) = entry.get("encrypted_content").and_then(Value::as_str) {
        item.insert(
            "encrypted_content".to_string(),
            Value::String(signature.to_string()),
        );
    }
    Value::Object(item)
}
