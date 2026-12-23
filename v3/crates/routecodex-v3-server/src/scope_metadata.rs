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

// @table:decisions object=ResponsesEffectiveExecutionMode module=server-scope
// Row output `None` keeps the configured mode; `Some(mode)` overrides it.
const RESPONSES_EFFECTIVE_EXECUTION_MODES: &[(
    V3EntryProtocolExecutionMode,
    Option<bool>,
    Option<V3EntryProtocolExecutionMode>,
)] = &[
    (
        V3EntryProtocolExecutionMode::PendingNotImplemented,
        None,
        None,
    ),
    (
        V3EntryProtocolExecutionMode::Direct,
        Some(true),
        Some(V3EntryProtocolExecutionMode::Relay),
    ),
    (
        V3EntryProtocolExecutionMode::Relay,
        Some(true),
        Some(V3EntryProtocolExecutionMode::Relay),
    ),
    (V3EntryProtocolExecutionMode::Direct, Some(false), None),
    (V3EntryProtocolExecutionMode::Relay, Some(false), None),
];

pub(crate) fn responses_effective_execution_mode_for_entry_facts(
    configured_mode: V3EntryProtocolExecutionMode,
    entry_facts: &V3ResponsesEntryFacts,
) -> V3EntryProtocolExecutionMode {
    let allows_fresh_plan = responses_entry_facts_allow_fresh_protocol_plan(entry_facts);
    routecodex_v3_config::table_fsm::decide_one(
        RESPONSES_EFFECTIVE_EXECUTION_MODES,
        |&(row_mode, rule_allows, _)| {
            row_mode == configured_mode && rule_allows.is_none_or(|v| v == allows_fresh_plan)
        },
        |&(_, _, effective)| effective,
    )
    .ok()
    .flatten()
    .unwrap_or(configured_mode)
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
    // @table:decisions object=ScopeSessionHeader module=server-scope
    const SCOPE_SESSION_HEADER_NAMES: &[(&str, bool)] = &[
        ("session-id", true),
        ("session_id", true),
        ("x-session-id", true),
        ("x-routecodex-session-id", true),
        ("x-rcc-session-id", true),
    ];
    // @table:decisions object=ScopeConversationHeader module=server-scope
    const SCOPE_CONVERSATION_HEADER_NAMES: &[(&str, bool)] = &[
        ("thread-id", true),
        ("thread_id", true),
        ("conversation-id", true),
        ("conversation_id", true),
        ("x-conversation-id", true),
    ];
    let direct_session_id = first_header_text_table(headers, SCOPE_SESSION_HEADER_NAMES)?;
    let direct_conversation_id = first_header_text_table(headers, SCOPE_CONVERSATION_HEADER_NAMES)?;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3AffinityIdentityMode {
    SessionScope,
    ResponsesRouteAffinity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3AffinityIdentitySource {
    PromptCacheKey,
    SessionAndConversation,
    SessionOnly,
    ConversationOnly,
    ClaudeCodeSession,
    None,
}

type ClientAffinityKeyRule = (
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3AffinityIdentitySource,
);

// @table:decisions object=ClientAffinityIdentity module=server-scope
const CLIENT_AFFINITY_KEY_RULES: &[ClientAffinityKeyRule] = &[
    (
        Some(true),
        Some(true),
        None,
        None,
        None,
        V3AffinityIdentitySource::PromptCacheKey,
    ),
    (
        Some(true),
        Some(false),
        Some(true),
        Some(true),
        None,
        V3AffinityIdentitySource::SessionAndConversation,
    ),
    (
        Some(true),
        Some(false),
        Some(true),
        Some(false),
        None,
        V3AffinityIdentitySource::SessionOnly,
    ),
    (
        Some(true),
        Some(false),
        Some(false),
        Some(true),
        None,
        V3AffinityIdentitySource::ConversationOnly,
    ),
    (
        Some(true),
        Some(false),
        Some(false),
        Some(false),
        Some(true),
        V3AffinityIdentitySource::ClaudeCodeSession,
    ),
    (
        Some(true),
        Some(false),
        Some(false),
        Some(false),
        Some(false),
        V3AffinityIdentitySource::None,
    ),
    (
        Some(false),
        None,
        Some(true),
        Some(true),
        None,
        V3AffinityIdentitySource::SessionAndConversation,
    ),
    (
        Some(false),
        None,
        Some(true),
        Some(false),
        None,
        V3AffinityIdentitySource::SessionOnly,
    ),
    (
        Some(false),
        None,
        Some(false),
        Some(true),
        None,
        V3AffinityIdentitySource::ConversationOnly,
    ),
    (
        Some(false),
        Some(true),
        Some(false),
        Some(false),
        None,
        V3AffinityIdentitySource::PromptCacheKey,
    ),
    (
        Some(false),
        Some(false),
        Some(false),
        Some(false),
        Some(true),
        V3AffinityIdentitySource::ClaudeCodeSession,
    ),
    (
        Some(false),
        Some(false),
        Some(false),
        Some(false),
        Some(false),
        V3AffinityIdentitySource::None,
    ),
];

pub(crate) fn select_client_affinity_identity_source(
    mode: V3AffinityIdentityMode,
    has_prompt_cache_key: bool,
    has_session: bool,
    has_conversation: bool,
    has_claude_code: bool,
) -> V3AffinityIdentitySource {
    let prefer_pck = matches!(mode, V3AffinityIdentityMode::ResponsesRouteAffinity);
    routecodex_v3_config::table_fsm::decide_one(
        CLIENT_AFFINITY_KEY_RULES,
        |&(rule_prefer, rule_pck, rule_sess, rule_conv, rule_cc, _)| {
            rule_prefer.is_none_or(|v| v == prefer_pck)
                && rule_pck.is_none_or(|v| v == has_prompt_cache_key)
                && rule_sess.is_none_or(|v| v == has_session)
                && rule_conv.is_none_or(|v| v == has_conversation)
                && rule_cc.is_none_or(|v| v == has_claude_code)
        },
        |&(_, _, _, _, _, source)| source,
    )
    .expect("ClientAffinityIdentity table must cover all boolean combinations uniquely")
}

fn materialize_affinity_identity(
    source: V3AffinityIdentitySource,
    prompt_cache_key: Option<&str>,
    session_id: Option<&str>,
    conversation_id: Option<&str>,
    claude_code: Option<&str>,
) -> Option<String> {
    match source {
        V3AffinityIdentitySource::PromptCacheKey => prompt_cache_key.map(str::to_owned),
        V3AffinityIdentitySource::SessionAndConversation => match (session_id, conversation_id) {
            (Some(session), Some(conversation)) if session == conversation => {
                Some(session.to_owned())
            }
            (Some(session), Some(conversation)) => Some(format!("{session}::{conversation}")),
            _ => None,
        },
        V3AffinityIdentitySource::SessionOnly => session_id.map(str::to_owned),
        V3AffinityIdentitySource::ConversationOnly => conversation_id.map(str::to_owned),
        V3AffinityIdentitySource::ClaudeCodeSession => claude_code.map(str::to_owned),
        V3AffinityIdentitySource::None => None,
    }
}

pub(crate) fn resolve_client_scope_and_route_affinity(
    entry_protocol: Option<&str>,
    headers: &HeaderMap,
    payload: Option<&Value>,
) -> Result<(Option<String>, Option<String>), String> {
    let (session_id, conversation_id) = responses_control_scope_headers(headers, payload)?;
    let prompt_cache_key = read_first_scope_value(payload, BODY_PROMPT_CACHE_KEY_PATHS);
    let claude_code = extract_claude_code_session_id(payload);
    let session_source = select_client_affinity_identity_source(
        V3AffinityIdentityMode::SessionScope,
        prompt_cache_key.is_some(),
        session_id.is_some(),
        conversation_id.is_some(),
        claude_code.is_some(),
    );
    let affinity_mode = if entry_protocol == Some("responses") {
        V3AffinityIdentityMode::ResponsesRouteAffinity
    } else {
        V3AffinityIdentityMode::SessionScope
    };
    let affinity_source = select_client_affinity_identity_source(
        affinity_mode,
        prompt_cache_key.is_some(),
        session_id.is_some(),
        conversation_id.is_some(),
        claude_code.is_some(),
    );
    let session_scope = materialize_affinity_identity(
        session_source,
        prompt_cache_key.as_deref(),
        session_id.as_deref(),
        conversation_id.as_deref(),
        claude_code.as_deref(),
    );
    let route_affinity = materialize_affinity_identity(
        affinity_source,
        prompt_cache_key.as_deref(),
        session_id.as_deref(),
        conversation_id.as_deref(),
        claude_code.as_deref(),
    );
    Ok((session_scope, route_affinity))
}

/// Resolve the stable client session/conversation identity across all primary
/// entry points (codex, dsh, claude code, humanagent) without mutating the
/// business payload.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn resolve_client_affinity_session_id(
    headers: &HeaderMap,
    payload: Option<&Value>,
) -> Result<Option<String>, String> {
    let (session_scope, _) = resolve_client_scope_and_route_affinity(None, headers, payload)?;
    Ok(session_scope)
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

// @table:decisions object=ResponsesToolCallItemType module=server-scope
const RESPONSES_TOOL_CALL_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call", true),
    ("custom_tool_call", true),
    ("tool_call", true),
];
// @table:decisions object=ResponsesToolOutputItemType module=server-scope
const RESPONSES_TOOL_OUTPUT_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
    ("tool_call_output", true),
];

pub(crate) fn payload_input_has_unpaired_function_call_output(input: Option<&Value>) -> bool {
    let Some(input) = input else {
        return false;
    };
    let Some(items) = input.as_array() else {
        return input
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|item_type| {
                routecodex_v3_config::table_fsm::enabled_key(
                    RESPONSES_TOOL_OUTPUT_ITEM_TYPES,
                    item_type,
                )
            });
    };
    let paired_call_ids: Vec<&str> = items
        .iter()
        .filter_map(|item| {
            let item_type = item.get("type").and_then(Value::as_str)?;
            if !routecodex_v3_config::table_fsm::enabled_key(
                RESPONSES_TOOL_CALL_ITEM_TYPES,
                item_type,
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
        if !routecodex_v3_config::table_fsm::enabled_key(
            RESPONSES_TOOL_OUTPUT_ITEM_TYPES,
            item_type,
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

fn first_header_text_table(
    headers: &HeaderMap,
    names: &[(&str, bool)],
) -> Result<Option<String>, String> {
    for &(name, enabled) in names {
        if !enabled {
            continue;
        }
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
