use crate::*;
use axum::http::HeaderMap;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;
use std::fmt;

pub(crate) struct V3ResponsesEntryFacts {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) has_function_call_output: bool,
    pub(crate) has_unpaired_function_call_output: bool,
}

impl V3ResponsesEntryFacts {
    pub(crate) fn project(payload: &Value) -> Self {
        Self {
            has_function_call_output: payload_input_has_function_call_output(payload.get("input")),
            has_unpaired_function_call_output: payload_input_has_unpaired_function_call_output(
                payload.get("input"),
            ),
        }
    }
}

pub(crate) fn responses_entry_facts_allow_fresh_protocol_plan(
    entry_facts: &V3ResponsesEntryFacts,
) -> bool {
    !entry_facts.has_unpaired_function_call_output
}

pub(crate) fn responses_effective_execution_mode_for_entry_facts(
    configured_mode: V3EntryProtocolExecutionMode,
    entry_facts: &V3ResponsesEntryFacts,
) -> V3EntryProtocolExecutionMode {
    match configured_mode {
        V3EntryProtocolExecutionMode::PendingNotImplemented => configured_mode,
        V3EntryProtocolExecutionMode::Direct | V3EntryProtocolExecutionMode::Relay
            if responses_entry_facts_allow_fresh_protocol_plan(entry_facts) =>
        {
            V3EntryProtocolExecutionMode::Relay
        }
        V3EntryProtocolExecutionMode::Direct | V3EntryProtocolExecutionMode::Relay => {
            configured_mode
        }
    }
}

#[cfg(test)]
pub(crate) fn responses_effective_execution_mode_for_request_purpose(
    configured_mode: V3EntryProtocolExecutionMode,
    entry_facts: &V3ResponsesEntryFacts,
    request_purpose: V3RequestPurpose,
) -> V3EntryProtocolExecutionMode {
    if request_purpose.is_compaction() {
        return configured_mode;
    }
    responses_effective_execution_mode_for_entry_facts(configured_mode, entry_facts)
}

pub(crate) fn responses_control_scope_headers(
    headers: &HeaderMap,
    payload: Option<&Value>,
) -> Result<(Option<String>, Option<String>), String> {
    let direct_session_id = first_header_text(
        headers,
        &[
            "session-id",
            "session_id",
            "x-session-id",
            "x-routecodex-session-id",
            "x-rcc-session-id",
        ],
    )?;
    let direct_conversation_id = first_header_text(
        headers,
        &[
            "thread-id",
            "thread_id",
            "conversation-id",
            "conversation_id",
            "x-conversation-id",
        ],
    )?;
    if direct_session_id.is_some() && direct_conversation_id.is_some() {
        return Ok((direct_session_id, direct_conversation_id));
    }
    let turn_metadata = parse_codex_turn_metadata(headers)?;
    let session_id = direct_session_id
        .or_else(|| read_first_scope_value(turn_metadata.as_ref(), TURN_METADATA_SESSION_PATHS))
        .or_else(|| read_first_scope_value(payload, BODY_SESSION_PATHS));
    let conversation_id = direct_conversation_id
        .or_else(|| {
            read_first_scope_value(turn_metadata.as_ref(), TURN_METADATA_CONVERSATION_PATHS)
        })
        .or_else(|| read_first_scope_value(payload, BODY_CONVERSATION_PATHS));
    Ok((session_id, conversation_id))
}

pub(crate) const BODY_PROMPT_CACHE_KEY_PATHS: &[&[&str]] = &[
    &["prompt_cache_key"],
    &["client_metadata", "prompt_cache_key"],
    &["clientMetadata", "prompt_cache_key"],
    &["metadata", "prompt_cache_key"],
];

pub(crate) fn extract_claude_code_session_id(payload: Option<&Value>) -> Option<String> {
    let user_id = read_scope_value_at_path(payload?, &["metadata", "user_id"])?;
    if let Some((_, suffix)) = user_id.rsplit_once("_session_") {
        let trimmed = suffix.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if user_id.starts_with('{') {
        if let Ok(parsed) = serde_json::from_str::<Value>(&user_id) {
            if let Some(session_id) = read_first_scope_value(Some(&parsed), BODY_SESSION_PATHS) {
                return Some(session_id);
            }
        }
    }
    None
}

/// Resolve the stable client session/conversation identity across all primary
/// entry points (codex, dsh, claude code, humanagent) without mutating the
/// business payload.
pub(crate) fn resolve_client_affinity_session_id(
    headers: &HeaderMap,
    payload: Option<&Value>,
) -> Result<Option<String>, String> {
    let (session_id, conversation_id) = responses_control_scope_headers(headers, payload)?;
    let combined = match (session_id, conversation_id) {
        (Some(session), Some(conversation)) if session == conversation => Some(session),
        (Some(session), Some(conversation)) => Some(format!("{session}::{conversation}")),
        (Some(session), None) => Some(session),
        (None, Some(conversation)) => Some(conversation),
        (None, None) => read_first_scope_value(payload, BODY_PROMPT_CACHE_KEY_PATHS)
            .or_else(|| extract_claude_code_session_id(payload)),
    };
    Ok(combined)
}

pub(crate) fn payload_input_has_function_call_output(input: Option<&Value>) -> bool {
    match input {
        Some(Value::Array(items)) => items
            .iter()
            .any(|item| item.get("type").and_then(Value::as_str) == Some("function_call_output")),
        Some(Value::Object(item)) => {
            item.get("type").and_then(Value::as_str) == Some("function_call_output")
        }
        _ => false,
    }
}

pub(crate) fn payload_input_has_unpaired_function_call_output(input: Option<&Value>) -> bool {
    let Some(input) = input else {
        return false;
    };
    let Some(items) = input.as_array() else {
        return input
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|item_type| {
                matches!(
                    item_type,
                    "function_call_output" | "custom_tool_call_output" | "tool_call_output"
                )
            });
    };
    let paired_call_ids: Vec<&str> = items
        .iter()
        .filter_map(|item| {
            let item_type = item.get("type").and_then(Value::as_str)?;
            if !matches!(
                item_type,
                "function_call" | "custom_tool_call" | "tool_call"
            ) {
                return None;
            }
            item.get("call_id")
                .or_else(|| item.get("id"))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
        })
        .collect();
    items.iter().any(|item| {
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            return false;
        };
        if !matches!(
            item_type,
            "function_call_output" | "custom_tool_call_output" | "tool_call_output"
        ) {
            return false;
        }
        let Some(call_id) = item
            .get("call_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        else {
            return false;
        };
        !paired_call_ids.iter().any(|paired| paired == &call_id)
    })
}

pub(crate) const TURN_METADATA_SESSION_PATHS: &[&[&str]] =
    &[&["session_id"], &["sessionId"], &["session-id"]];

pub(crate) const TURN_METADATA_CONVERSATION_PATHS: &[&[&str]] = &[
    &["thread_id"],
    &["threadId"],
    &["thread-id"],
    &["conversation_id"],
    &["conversationId"],
    &["conversation-id"],
];

pub(crate) const TURN_METADATA_TMUX_PATHS: &[&[&str]] = &[
    &["clientTmuxSessionId"],
    &["client_tmux_session_id"],
    &["rccSessionClientTmuxSessionId"],
    &["rcc_session_client_tmux_session_id"],
    &["tmux_session"],
    &["tmuxSession"],
    &["tmuxSessionId"],
    &["tmux_session_id"],
    &["scope", "clientTmuxSessionId"],
    &["scope", "client_tmux_session_id"],
    &["scope", "rccSessionClientTmuxSessionId"],
    &["scope", "rcc_session_client_tmux_session_id"],
    &["scope", "tmux_session"],
    &["scope", "tmuxSession"],
    &["scope", "tmuxSessionId"],
    &["scope", "tmux_session_id"],
];

pub(crate) const TURN_METADATA_WORKDIR_PATHS: &[&[&str]] = &[
    &["workdir"],
    &["cwd"],
    &["workingDirectory"],
    &["working_directory"],
];

pub(crate) const BODY_SESSION_PATHS: &[&[&str]] = &[
    &["session_id"],
    &["sessionId"],
    &["sessionID"],
    &["session-id"],
    &["client_metadata", "sessionID"],
    &["client_metadata", "session_id"],
    &["client_metadata", "sessionId"],
    &["client_metadata", "session-id"],
    &["clientMetadata", "session_id"],
    &["clientMetadata", "sessionId"],
    &["metadata", "session_id"],
    &["metadata", "sessionId"],
    &["metadata", "client_metadata", "session_id"],
    &["metadata", "client_metadata", "sessionId"],
    &["metadata", "clientMetadata", "session_id"],
    &["metadata", "clientMetadata", "sessionId"],
];

pub(crate) const BODY_WORKDIR_PATHS: &[&[&str]] = &[
    &["workdir"],
    &["cwd"],
    &["workingDirectory"],
    &["working_directory"],
    &["metadata", "workdir"],
    &["metadata", "cwd"],
    &["metadata", "workingDirectory"],
    &["metadata", "working_directory"],
];

pub(crate) const BODY_CONVERSATION_PATHS: &[&[&str]] = &[
    &["thread_id"],
    &["threadId"],
    &["threadID"],
    &["thread-id"],
    &["conversation_id"],
    &["conversationId"],
    &["conversationID"],
    &["conversation-id"],
    &["client_metadata", "threadID"],
    &["client_metadata", "thread_id"],
    &["client_metadata", "threadId"],
    &["client_metadata", "thread-id"],
    &["client_metadata", "conversation_id"],
    &["client_metadata", "conversationId"],
    &["client_metadata", "conversationID"],
    &["client_metadata", "conversation-id"],
    &["clientMetadata", "thread_id"],
    &["clientMetadata", "threadId"],
    &["clientMetadata", "conversation_id"],
    &["clientMetadata", "conversationId"],
    &["metadata", "thread_id"],
    &["metadata", "threadId"],
    &["metadata", "conversation_id"],
    &["metadata", "conversationId"],
    &["metadata", "client_metadata", "thread_id"],
    &["metadata", "client_metadata", "threadId"],
    &["metadata", "client_metadata", "conversation_id"],
    &["metadata", "client_metadata", "conversationId"],
    &["metadata", "clientMetadata", "thread_id"],
    &["metadata", "clientMetadata", "threadId"],
    &["metadata", "clientMetadata", "conversation_id"],
    &["metadata", "clientMetadata", "conversationId"],
];

pub(crate) fn parse_codex_turn_metadata(headers: &HeaderMap) -> Result<Option<Value>, String> {
    let Some(text) = header_text(headers, "x-codex-turn-metadata")? else {
        return Ok(None);
    };
    let mut last_error = match serde_json::from_str::<Value>(&text) {
        Ok(value) => return Ok(Some(value)),
        Err(error) => error.to_string(),
    };
    if let Some(decoded) = percent_decode_header_value(&text)? {
        match serde_json::from_str::<Value>(&decoded) {
            Ok(value) => return Ok(Some(value)),
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(format!(
        "x-codex-turn-metadata is not valid JSON: {last_error}"
    ))
}

pub(crate) fn percent_decode_header_value(value: &str) -> Result<Option<String>, String> {
    if !value.as_bytes().contains(&b'%') {
        return Ok(None);
    }
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return Err("x-codex-turn-metadata has incomplete percent escape".to_string());
        }
        let high = decode_hex(bytes[index + 1])
            .ok_or_else(|| "x-codex-turn-metadata has invalid percent escape".to_string())?;
        let low = decode_hex(bytes[index + 2])
            .ok_or_else(|| "x-codex-turn-metadata has invalid percent escape".to_string())?;
        decoded.push((high << 4) | low);
        index += 3;
    }
    String::from_utf8(decoded).map(Some).map_err(|error| {
        format!("x-codex-turn-metadata percent-decoded value is not UTF-8: {error}")
    })
}

pub(crate) fn decode_hex(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

pub(crate) fn first_header_text(
    headers: &HeaderMap,
    names: &[&str],
) -> Result<Option<String>, String> {
    for name in names {
        if let Some(value) = header_text(headers, name)? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

pub(crate) fn read_first_scope_value(source: Option<&Value>, paths: &[&[&str]]) -> Option<String> {
    let source = source?;
    routecodex_v3_config::table_fsm::matching_map(paths, |path| {
        read_scope_value_at_path(source, path)
    })
    .next()
}

pub(crate) fn read_v3_header_codex_turn_metadata_text(headers: &HeaderMap) -> Option<String> {
    let text = header_text(headers, "x-codex-turn-metadata")
        .ok()
        .flatten()?;
    if serde_json::from_str::<Value>(&text).is_ok() {
        return Some(text);
    }
    if let Some(decoded) = percent_decode_header_value(&text).ok().flatten() {
        if serde_json::from_str::<Value>(&decoded).is_ok() {
            return Some(decoded);
        }
    }
    Some(text)
}

pub(crate) fn read_v3_body_codex_turn_metadata_text(payload: &Value) -> Option<String> {
    read_first_scope_value(
        Some(payload),
        &[
            &["client_metadata", "x-codex-turn-metadata"],
            &["clientMetadata", "x-codex-turn-metadata"],
            &["metadata", "client_metadata", "x-codex-turn-metadata"],
            &["metadata", "clientMetadata", "x-codex-turn-metadata"],
        ],
    )
}

pub(crate) fn read_v3_turn_metadata_workspaces_root_text(text: &str) -> Option<String> {
    let mut deserializer = serde_json::Deserializer::from_str(text);
    V3TurnMetadataFirstWorkspaceKey::deserialize(&mut deserializer)
        .ok()
        .and_then(|value| value.0)
}

struct V3TurnMetadataFirstWorkspaceKey(Option<String>);

impl<'de> Deserialize<'de> for V3TurnMetadataFirstWorkspaceKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_map(V3TurnMetadataFirstWorkspaceKeyVisitor)
    }
}

struct V3TurnMetadataFirstWorkspaceKeyVisitor;

impl<'de> Visitor<'de> for V3TurnMetadataFirstWorkspaceKeyVisitor {
    type Value = V3TurnMetadataFirstWorkspaceKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a codex turn metadata JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut first_key = None;
        while let Some(key) = map.next_key::<String>()? {
            if key == "workspaces" {
                first_key = map.next_value::<V3WorkspacesFirstKey>()?.0;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(V3TurnMetadataFirstWorkspaceKey(first_key))
    }
}

struct V3WorkspacesFirstKey(Option<String>);

impl<'de> Deserialize<'de> for V3WorkspacesFirstKey {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_map(V3WorkspacesFirstKeyVisitor)
    }
}

struct V3WorkspacesFirstKeyVisitor;

impl<'de> Visitor<'de> for V3WorkspacesFirstKeyVisitor {
    type Value = V3WorkspacesFirstKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a workspaces JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut first_key = None;
        while let Some(key) = map.next_key::<String>()? {
            if first_key.is_none() {
                first_key = Some(key);
            }
            map.next_value::<IgnoredAny>()?;
        }
        Ok(V3WorkspacesFirstKey(first_key))
    }
}

pub(crate) fn read_scope_value_at_path(source: &Value, path: &[&str]) -> Option<String> {
    let mut current = source;
    for segment in path {
        current = current.get(*segment)?;
    }
    let value = current.as_str()?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

pub(crate) fn header_text(headers: &HeaderMap, name: &str) -> Result<Option<String>, String> {
    headers
        .get(name)
        .map(|value| {
            value
                .to_str()
                .map(str::trim)
                .map(ToOwned::to_owned)
                .map_err(|error| format!("{name} is not UTF-8: {error}"))
        })
        .transpose()
        .map(|value| value.filter(|value| !value.is_empty()))
}
