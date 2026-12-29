//! OpenAI Chat client response outbound projection.
//!
//! Responses-shaped canonical response -> OpenAI Chat `chat.completion` envelope.

use crate::responses_request_inbound::project_v3_responses_tool_call_to_openai_chat;
use crate::responses_response_inbound::build_v3_responses_reasoning_item_from_openai_chat_message;
use crate::usage_normalization::project_v3_chat_usage_from_canonical;
use serde_json::{json, Map, Value};

const OPENAI_CHAT_FINISH_REASON_ALIASES: &[(&str, &str)] = &[
    ("end_turn", "stop"),
    ("STOP", "stop"),
    ("tool_use", "tool_calls"),
    ("max_tokens", "length"),
    ("MAX_TOKENS", "length"),
    ("refusal", "content_filter"),
];

/// Read the canonical Responses tool-item identity used for OpenAI Chat
/// `tool_calls[].id`. Canonical items are keyed by `call_id`, but providers may
/// only carry `id`/`tool_call_id`; a present-but-empty field must not win over a
/// later non-empty one, otherwise the projected `tool_calls[].id` is empty and
/// the next turn's `tool_call_id` is rejected as an orphan. If no field carries a
/// non-empty identity the projection yields an empty id, which the request-side
/// governance rejects explicitly rather than fabricating one.
const OPENAI_CHAT_TOOL_IDENTITY_FIELDS: &[&str] = &["call_id", "tool_call_id", "id"];

fn read_v3_openai_chat_tool_identity(item: &Map<String, Value>) -> &str {
    OPENAI_CHAT_TOOL_IDENTITY_FIELDS
        .iter()
        .find_map(|key| {
            item.get(*key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })
        .unwrap_or("")
}

/// Project the governed canonical Responses-shaped response into the OpenAI
/// Chat client contract at RespOutbound05.
pub fn project_v3_openai_chat_client_response_from_canonical(
    canonical: &Value,
) -> Result<Value, String> {
    project_v3_openai_chat_client_response_with_source_terminal(canonical, None, false)
}

pub fn project_v3_openai_chat_client_response_with_source_terminal(
    canonical: &Value,
    source_terminal_reason: Option<&str>,
    source_terminal_completed: bool,
) -> Result<Value, String> {
    canonical
        .as_object()
        .ok_or_else(|| "canonical response must be an object".to_string())?;
    let choices = project_openai_chat_choices_from_canonical_output(
        canonical,
        source_terminal_reason,
        source_terminal_completed,
    )?;
    let mut response = Map::new();
    let id = canonical
        .get("id")
        .cloned()
        .unwrap_or_else(|| json!("chatcmpl_relay"));
    response.insert("id".to_string(), id);
    response.insert("object".to_string(), json!("chat.completion"));
    if let Some(model) = canonical.get("model") {
        response.insert("model".to_string(), model.clone());
    }
    response.insert("choices".to_string(), choices);
    if let Some(usage) = canonical
        .get("usage")
        .and_then(project_v3_chat_usage_from_canonical)
    {
        response.insert("usage".to_string(), usage);
    }
    Ok(Value::Object(response))
}

pub fn project_openai_chat_choices_from_canonical_output(
    canonical: &Value,
    source_terminal_reason: Option<&str>,
    source_terminal_completed: bool,
) -> Result<Value, String> {
    let object = canonical
        .as_object()
        .ok_or_else(|| "canonical response must be an object".to_string())?;
    let output_items = object.get("output").and_then(Value::as_array);
    let mut content = String::new();
    let mut refusal = None::<String>;
    let mut reasoning_content = String::new();
    let mut tool_calls = Vec::new();
    for item in output_items.into_iter().flatten() {
        let message_reasoning = if item.get("type").and_then(Value::as_str) == Some("message") {
            item.as_object()
                .and_then(build_v3_responses_reasoning_item_from_openai_chat_message)
        } else {
            None
        };
        let reasoning = if item.get("type").and_then(Value::as_str) == Some("reasoning") {
            Some(item)
        } else {
            message_reasoning.as_ref()
        };
        for part in reasoning
            .and_then(|item| item.get("summary"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if !reasoning_content.is_empty() {
                    reasoning_content.push('\n');
                }
                reasoning_content.push_str(text);
            }
        }
        match item.get("type").and_then(Value::as_str) {
            Some("output_text") => {
                if let Some(text) = item.get("text").and_then(Value::as_str) {
                    content.push_str(text);
                }
            }
            Some("message") => {
                let content_start = content.len();
                for part in item
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    match part.get("type").and_then(Value::as_str) {
                        Some("output_text") => {
                            if let Some(text) = part.get("text").and_then(Value::as_str) {
                                content.push_str(text);
                            }
                        }
                        Some("refusal") => {
                            if let Some(text) = part.get("refusal").and_then(Value::as_str) {
                                refusal.get_or_insert_with(String::new).push_str(text);
                            }
                        }
                        _ => {}
                    }
                }
                // Compact text is the message's text representation when no
                // content text was projected; mixed shapes must emit it once.
                if content.len() == content_start {
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        content.push_str(text);
                    }
                }
            }
            Some("function_call" | "custom_tool_call") => {
                let call_id = item
                    .as_object()
                    .map(read_v3_openai_chat_tool_identity)
                    .unwrap_or_default();
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                if let Some(item) = item.as_object() {
                    tool_calls.push(project_v3_responses_tool_call_to_openai_chat(
                        item, call_id, name,
                    ));
                }
            }
            Some("refusal") => {
                if let Some(text) = item.get("refusal").and_then(Value::as_str) {
                    refusal.get_or_insert_with(String::new).push_str(text);
                }
            }
            _ => {}
        }
    }
    let finish_reason = responses_as_chat_finish_reason(
        !tool_calls.is_empty(),
        source_terminal_completed,
        object
            .get("incomplete_details")
            .and_then(|details| details.get("reason"))
            .and_then(Value::as_str)
            .or_else(|| {
                source_terminal_reason.map(|reason| {
                    OPENAI_CHAT_FINISH_REASON_ALIASES
                        .iter()
                        .find_map(|(candidate, alias)| (*candidate == reason).then_some(*alias))
                        .unwrap_or(reason)
                })
            }),
    );
    let mut message = Map::new();
    message.insert("role".to_string(), Value::String("assistant".to_string()));
    if !content.is_empty() {
        message.insert("content".to_string(), Value::String(content));
    } else if tool_calls.is_empty() {
        message.insert("content".to_string(), Value::String(String::new()));
    }
    if !reasoning_content.is_empty() {
        message.insert(
            "reasoning_content".to_string(),
            Value::String(reasoning_content),
        );
    }
    if let Some(refusal) = refusal {
        message.insert("refusal".to_string(), Value::String(refusal));
    }
    if !tool_calls.is_empty() {
        message.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }
    Ok(json!([{"index": 0, "message": Value::Object(message), "finish_reason": finish_reason}]))
}

pub fn responses_as_chat_finish_reason(
    has_tool_calls: bool,
    completed: bool,
    reason: Option<&str>,
) -> Option<&str> {
    if has_tool_calls && matches!(reason, None | Some("stop")) {
        return Some("tool_calls");
    }
    match reason {
        Some("max_output_tokens") => Some("length"),
        Some(reason) => Some(reason),
        None if completed => Some("stop"),
        None => None,
    }
}
