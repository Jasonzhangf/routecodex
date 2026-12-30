//! Pure request inbound normalization: history merge, caller-agent projection
//! key scrub, Responses accepted contribution and Anthropic canonicalization.

use crate::anthropic_codec::{
    encode_v3_anthropic_request_as_responses_semantic, ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION,
};
use crate::responses_request_inbound::{
    build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat,
    build_v3_chat_canonical_request_from_responses_semantic, native_search_item,
    RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION,
};
use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
use routecodex_v3_config::table_fsm::{contains_key, matching_map};
use serde_json::Value;

const INBOUND_OPAQUE_RESPONSES_INPUT_TYPES: &[(&str, bool)] = &[
    ("agent_message", true),
    ("web_search", true),
    ("web_search_call", true),
];

const INBOUND_CANONICAL_TOOL_DECLARATION_TYPES: &[(&str, bool)] =
    &[("namespace", true), ("function", true), ("custom", true)];

const CALLER_AGENT_PROJECTION_KEYS: &[(&str, bool)] = &[
    ("responses_agent_message", true),
    (RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION, true),
    ("responses_tool_input_order", true),
    (ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION, true),
];

/// The complete business contribution inbound accepts for a Responses payload.
pub struct ResponsesAcceptedChatContribution {
    pub messages: Vec<Value>,
    pub tools: Option<Value>,
}

fn has_projection_extension(row: &Value) -> bool {
    row.get("routecodex_chat_extension")
        .and_then(Value::as_object)
        .is_some_and(|extension| {
            CALLER_AGENT_PROJECTION_KEYS
                .iter()
                .any(|(key, _)| extension.contains_key(*key))
        })
}

/// Inspect protocol extension positions only; business data is opaque.
pub fn strip_caller_agent_projection_keys(payload: &mut Value) {
    fn strip_extension(row: &mut Value) {
        if let Some(extension) = row
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        {
            for (key, _) in CALLER_AGENT_PROJECTION_KEYS {
                extension.remove(*key);
            }
        }
    }
    fn strip(row: &mut Value) {
        strip_extension(row);
        if let Some(calls) = row.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                strip_extension(call);
            }
        }
    }
    strip(payload);
    for key in ["input", "messages"] {
        if let Some(rows) = payload.get_mut(key).and_then(Value::as_array_mut) {
            for row in rows {
                if key == "messages" || !is_opaque_responses_input_item(row) {
                    strip(row);
                }
            }
        }
    }
}

/// Report whether a caller-authored reserved projection carrier is present.
pub fn caller_agent_projection_keys_present(payload: &Value) -> bool {
    fn present(row: &Value) -> bool {
        has_projection_extension(row)
            || row
                .get("tool_calls")
                .and_then(Value::as_array)
                .is_some_and(|calls| calls.iter().any(present))
    }
    if present(payload) {
        return true;
    }
    ["input", "messages"].into_iter().any(|key| {
        payload
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter().any(|row| {
                    (key == "messages" || !is_opaque_responses_input_item(row)) && present(row)
                })
            })
    })
}

fn is_opaque_responses_input_item(item: &Value) -> bool {
    item.get("type")
        .and_then(Value::as_str)
        .is_some_and(|item_type| contains_key(INBOUND_OPAQUE_RESPONSES_INPUT_TYPES, item_type))
}

/// Merge raw Responses `messages` with the history decoded from `input`.
pub fn merge_responses_chat_histories(
    source: &[Value],
    decoded: &[Value],
) -> Result<Vec<Value>, String> {
    if source.len() == decoded.len() {
        if let Some(merged) = source
            .iter()
            .zip(decoded)
            .map(|(source, decoded)| merge_equivalent_chat_value(source, decoded))
            .collect::<Option<Vec<_>>>()
        {
            return Ok(merged);
        }
    }
    if decoded
        .iter()
        .filter(|message| native_search_item(message).is_none())
        .count()
        == source.len()
    {
        let mut source_rows = source.iter();
        if let Some(merged) = decoded
            .iter()
            .map(|message| {
                if native_search_item(message).is_some() {
                    Some(message.clone())
                } else {
                    merge_equivalent_chat_value(source_rows.next()?, message)
                }
            })
            .collect::<Option<Vec<_>>>()
        {
            return Ok(merged);
        }
    }
    // Legacy public hook callers supply preceding Chat calls and current
    // Responses results. Decode the results first; Req04 still owns id/kind pairing.
    if decoded.iter().all(|message| message["role"] == "tool") {
        let mut merged = source.to_vec();
        for result in decoded {
            if let Some(existing) = merged.iter_mut().find(|message| {
                message["role"] == "tool"
                    && message.get("tool_call_id") == result.get("tool_call_id")
            }) {
                *existing = merge_equivalent_chat_value(existing, result).ok_or_else(|| {
                    "Responses inbound canonicalization failed: conflicting tool output representations".to_string()
                })?;
            } else {
                merged.push(result.clone());
            }
        }
        return Ok(merged);
    }
    Err(
        "Responses inbound canonicalization failed: conflicting input and messages representations"
            .to_string(),
    )
}

fn merge_equivalent_chat_value(source: &Value, decoded: &Value) -> Option<Value> {
    match (source, decoded) {
        (Value::Object(source), Value::Object(decoded)) => {
            let empty_assistant_content = |object: &serde_json::Map<String, Value>| {
                object.get("role").is_some_and(|role| role == "assistant")
                    && object
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty())
                    && object
                        .get("content")
                        .is_none_or(|content| content.is_null() || content.as_str() == Some(""))
            };
            let semantic_keys = |object: &serde_json::Map<String, Value>| {
                object
                    .keys()
                    .filter(|key| {
                        key.as_str() != "routecodex_chat_extension"
                            && !(key.as_str() == "content" && empty_assistant_content(object))
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            };
            if semantic_keys(source) != semantic_keys(decoded) {
                return None;
            }
            let mut merged = source.clone();
            for (key, value) in decoded {
                if key == "routecodex_chat_extension" {
                    let mut fields = match source.get(key) {
                        Some(source) => source.as_object()?.clone(),
                        None => serde_json::Map::new(),
                    };
                    for (field, value) in value.as_object()? {
                        if let Some(existing) = fields.get(field) {
                            if existing != value {
                                return None;
                            }
                        } else {
                            fields.insert(field.clone(), value.clone());
                        }
                    }
                    merged.insert(key.clone(), Value::Object(fields));
                } else if key == "content"
                    && empty_assistant_content(source)
                    && empty_assistant_content(decoded)
                {
                    // Chat assistant tool calls permit absent/null content; the
                    // Responses codec spells that same empty content as "".
                } else if key == "content"
                    && comparable_chat_content(&source[key]) == comparable_chat_content(value)
                {
                    // Preserve the source representation; only singleton plain text
                    // is equivalent to its scalar Chat spelling.
                } else {
                    merged.insert(
                        key.clone(),
                        merge_equivalent_chat_value(&source[key], value)?,
                    );
                }
            }
            Some(Value::Object(merged))
        }
        (Value::Array(source), Value::Array(decoded)) if source.len() == decoded.len() => source
            .iter()
            .zip(decoded)
            .map(|(source, decoded)| merge_equivalent_chat_value(source, decoded))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        _ if source == decoded => Some(source.clone()),
        _ => None,
    }
}

fn comparable_chat_content(content: &Value) -> &Value {
    if let Some(parts) = content.as_array() {
        if parts.len() == 1
            && parts[0].as_object().is_some_and(|part| part.len() == 2)
            && parts[0]["type"] == "text"
            && parts[0]["text"].is_string()
        {
            return &parts[0]["text"];
        }
    }
    content
}

/// Canonicalize a raw Responses payload into the Chat canonical request, merging
/// the dual `input`/`messages` history representation when both are present.
pub fn responses_merged_chat_canonical(mut raw: Value) -> Result<Value, String> {
    strip_caller_agent_projection_keys(&mut raw);
    let raw = &raw;
    let mut canonical =
        build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat(raw)
            .map_err(|error| format!("Responses inbound canonicalization failed: {error}"))?;
    if let Some(source) = raw.get("messages").filter(|value| !value.is_null()) {
        let source = source.as_array().ok_or_else(|| {
            "Responses inbound canonicalization failed: messages must be an array".to_string()
        })?;
        let decoded = canonical["messages"]
            .as_array()
            .expect("codec Chat messages");
        canonical["messages"] = Value::Array(merge_responses_chat_histories(source, decoded)?);
    }
    Ok(canonical)
}

/// Effective tool declarations for a collapsed dual Responses request.
pub fn responses_effective_tool_declarations(
    payload: &Value,
    canonical: &Value,
) -> Result<Option<Value>, String> {
    let mut hosted: Vec<Value> = Vec::new();
    for tool in canonical
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if tool
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|tool_type| {
                contains_key(INBOUND_CANONICAL_TOOL_DECLARATION_TYPES, tool_type)
            })
        {
            continue;
        }
        if !hosted.iter().any(|seen| seen == tool) {
            hosted.push(tool.clone());
        }
    }
    let registry = NamespaceToolIdentityRegistry::from_request(payload, "openai-responses")?;
    let declarations = registry.source_tools(&hosted);
    Ok((!declarations.is_empty()).then_some(Value::Array(declarations)))
}

/// The accepted Chat history plus effective tool declarations for a Responses payload.
pub fn responses_accepted_chat_contribution(
    payload: &Value,
) -> Result<ResponsesAcceptedChatContribution, String> {
    let canonical = responses_merged_chat_canonical(payload.clone())?;
    let messages = canonical
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "Responses accepted history must be an array".to_string())?;
    let tools = responses_effective_tool_declarations(payload, &canonical)?;
    Ok(ResponsesAcceptedChatContribution { messages, tools })
}

/// Canonicalize an Anthropic inbound request into the Chat canonical request.
pub fn canonicalize_anthropic_inbound_request(source: &Value) -> Result<Value, String> {
    let mut responses_semantic = if source.get("messages").is_none()
        && source.get("input").and_then(Value::as_array).is_some()
    {
        source.clone()
    } else {
        encode_v3_anthropic_request_as_responses_semantic(source.clone())
            .map_err(|error| format!("Anthropic inbound semantic projection failed: {error}"))?
    };
    let mut anthropic_preserved_fields = Vec::new();
    let mut anthropic_reasoning_effort = None;
    let mut anthropic_request_extension = None;
    if let Some(object) = responses_semantic.as_object_mut() {
        anthropic_reasoning_effort = object.remove("reasoning_effort");
        anthropic_request_extension = object.remove("routecodex_chat_extension");
        anthropic_preserved_fields.extend(matching_map(
            &[
                "context_management",
                "output_config",
                "reasoning_budget_tokens",
                "reasoning_display_policy",
                "reasoning_thinking_mode",
            ],
            |&key| object.remove(key).map(|value| (key.to_string(), value)),
        ));
    }
    let mut canonical =
        build_v3_chat_canonical_request_from_responses_semantic(&responses_semantic, false)
            .map_err(|error| format!("Anthropic inbound Chat canonicalization failed: {error}"))?;
    if let Some(canonical_object) = canonical.as_object_mut() {
        for (key, value) in anthropic_preserved_fields {
            canonical_object.insert(key, value);
        }
        if let Some(value) = anthropic_reasoning_effort {
            canonical_object.insert("reasoning_effort".to_string(), value);
        }
        if let Some(value) = anthropic_request_extension {
            if canonical_object.contains_key("routecodex_chat_extension") {
                return Err(
                    "Anthropic inbound produced conflicting registered Chat extensions".to_string(),
                );
            }
            canonical_object.insert("routecodex_chat_extension".to_string(), value);
        }
    }
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scrub_removes_caller_projection_keys_from_messages_and_tool_calls() {
        let mut payload = json!({
            "model": "gpt-5",
            "messages": [{
                "role": "assistant",
                "tool_calls": [{"id": "call_1", "routecodex_chat_extension": {
                    "responses_agent_message": {"opaque": true},
                    "responses_tool_input_order": 3
                }}],
                "routecodex_chat_extension": {
                    "responses_agent_message": {"opaque": true},
                    "responses_native_search_item": {"opaque": true},
                    "responses_tool_input_order": 1,
                    "anthropic_native_history_layout": [{"content": true}]
                }
            }]
        });
        assert!(caller_agent_projection_keys_present(&payload));
        strip_caller_agent_projection_keys(&mut payload);
        assert!(!caller_agent_projection_keys_present(&payload));
        assert!(payload["messages"][0]["routecodex_chat_extension"]
            .as_object()
            .unwrap()
            .is_empty());
        assert!(
            payload["messages"][0]["tool_calls"][0]["routecodex_chat_extension"]
                .as_object()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn scrub_skips_opaque_responses_input_items() {
        let mut payload = json!({
            "input": [{
                "type": "agent_message",
                "routecodex_chat_extension": {
                    "responses_agent_message": {"keep": true}
                }
            }]
        });
        assert!(!caller_agent_projection_keys_present(&payload));
        strip_caller_agent_projection_keys(&mut payload);
        assert_eq!(
            payload["input"][0]["routecodex_chat_extension"]["responses_agent_message"],
            json!({"keep": true})
        );
    }

    #[test]
    fn merge_equal_length_histories_keep_source_representation() {
        let source = json!([
            {"role": "user", "content": "hello"},
            {"role": "assistant", "tool_calls": [{"id": "c1", "function": {"name": "lookup", "arguments": "{}"}}], "content": ""}
        ]);
        let decoded = json!([
            {"role": "user", "content": "hello"},
            {"role": "assistant", "tool_calls": [{"id": "c1", "function": {"name": "lookup", "arguments": "{}"}}], "content": null}
        ]);
        let merged =
            merge_responses_chat_histories(source.as_array().unwrap(), decoded.as_array().unwrap())
                .unwrap();
        assert_eq!(merged[1]["content"], json!(""));
    }

    #[test]
    fn merge_appends_tool_results_with_matching_tool_call_id() {
        let source = json!([
            {"role": "tool", "tool_call_id": "c1", "content": "one"}
        ]);
        let decoded = json!([
            {"role": "tool", "tool_call_id": "c1", "content": "one"},
            {"role": "tool", "tool_call_id": "c2", "content": "other"}
        ]);
        let merged =
            merge_responses_chat_histories(source.as_array().unwrap(), decoded.as_array().unwrap())
                .unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["content"], json!("one"));
        assert_eq!(merged[1]["tool_call_id"], json!("c2"));
    }

    #[test]
    fn merge_rejects_conflicting_representations() {
        let source = json!([{"role": "user", "content": "one"}]);
        let decoded = json!([{"role": "user", "content": "two"}]);
        let error =
            merge_responses_chat_histories(source.as_array().unwrap(), decoded.as_array().unwrap())
                .expect_err("conflicting twins must fail");
        assert!(error.contains("conflicting input and messages representations"));
    }

    #[test]
    fn accepted_contribution_extracts_messages_and_hosted_tools() {
        let payload = json!({
            "model": "gpt-5",
            "input": [{
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "hello"}]
            }],
            "tools": [{
                "type": "function",
                "name": "lookup",
                "parameters": {"type": "object"}
            }]
        });
        let contribution = responses_accepted_chat_contribution(&payload).unwrap();
        assert_eq!(contribution.messages.len(), 1);
        assert!(contribution.tools.is_some());
    }

    #[test]
    fn anthropic_canonicalization_projects_plain_user_message_to_chat() {
        let source = json!({
            "model": "claude",
            "messages": [{"role": "user", "content": "hi"}]
        });
        let canonical = canonicalize_anthropic_inbound_request(&source).unwrap();
        let messages = canonical["messages"]
            .as_array()
            .expect("canonical messages");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], json!("user"));
        assert_eq!(messages[0]["content"], json!("hi"));
    }
}
