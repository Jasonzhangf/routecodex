use crate::outbound_projection::{json_path_child, OutboundProjectionDrop};
use serde_json::{Map, Value};

const REASONING_EFFORT_DISABLED_VALUES: &[(&str, bool)] = &[
    ("none", true),
    ("off", true),
    ("disabled", true),
    ("disable", true),
    ("false", true),
];
const REASONING_CONTEXT_POLICIES: &[(&str, bool)] =
    &[("auto", true), ("current_turn", true), ("all_turns", true)];

// @table:decisions object=OpenAiChatReasoningSummaryPolicyEffort module=outbound-format
const OPENAI_CHAT_REASONING_SUMMARY_POLICY_EFFORT: &[(&str, &str)] =
    &[("auto", "medium"), ("concise", "low"), ("detailed", "high")];
// @table:decisions object=ReasoningEffortRanks module=outbound-format
const REASONING_EFFORT_RANKS: &[(&str, u8)] = &[
    ("none", 0),
    ("minimal", 0),
    ("low", 1),
    ("medium", 2),
    ("high", 3),
    ("xhigh", 4),
    ("ultra", 5),
    ("max", 5),
];
// Registered client-local metadata keys that stay local and never project to provider wire.
const REGISTERED_CLIENT_METADATA_KEYS: &[&str] = &[
    "user_id",
    "session_id",
    "thread_id",
    "turn_id",
    "forked_from_thread_id",
    "parent_turn_id",
    "root_turn_id",
    "x-codex-installation-id",
    "x-codex-turn-metadata",
    "x-codex-window-id",
    "x-codex-parent-thread-id",
    "x-openai-subagent",
];

fn contains_key<T>(table: &[(&str, T)], value: &str) -> bool {
    table.iter().any(|(key, _)| *key == value)
}

fn select<'a, 'b, T>(
    table: &'a [(&'b str, T)],
    mut accepts: impl FnMut(&(&'b str, T)) -> bool,
) -> Option<&'a (&'b str, T)> {
    table.iter().find(|row| accepts(row))
}

pub fn is_supported_client_metadata_key(key: &str) -> bool {
    REGISTERED_CLIENT_METADATA_KEYS
        .iter()
        .any(|field| *field == key)
}

pub fn unsupported_client_metadata_paths(client_metadata: &Map<String, Value>) -> Vec<String> {
    client_metadata
        .keys()
        .filter(|key| !is_supported_client_metadata_key(key))
        .map(|key| format!("$.request.client_metadata.{key}"))
        .collect()
}

pub fn project_openai_client_metadata_to_metadata(
    projected: &mut Value,
    target_protocol: &str,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(());
    };
    let Some(client_metadata) = row.remove("client_metadata") else {
        return Ok(());
    };
    let client_metadata = client_metadata.as_object().ok_or_else(|| {
        format!("MalformedOutboundField target_protocol={target_protocol} path=$.client_metadata")
    })?;
    for (key, value) in client_metadata {
        if !is_supported_client_metadata_key(key) {
            drops.push(OutboundProjectionDrop::new(
                target_protocol,
                json_path_child("$.client_metadata", key),
                "unmapped_target_protocol_field_unrepresentable",
                value.clone(),
                "project_openai_client_metadata_to_metadata",
            ));
        }
    }
    let Some(user_id) = client_metadata.get("user_id") else {
        return Ok(());
    };
    let user_id = user_id
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            format!("MalformedOutboundField target_protocol={target_protocol} path=$.client_metadata.user_id")
        })?;
    let metadata = row
        .entry("metadata".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| {
            format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata")
        })?;
    if metadata
        .get("user_id")
        .is_some_and(|existing| existing != user_id)
    {
        return Err(format!(
            "ConflictingOutboundFields target_protocol={target_protocol} paths=$.metadata.user_id,$.client_metadata.user_id"
        ));
    }
    metadata.insert("user_id".to_string(), Value::String(user_id.to_string()));
    Ok(())
}

pub fn validate_openai_metadata(projected: &Value, target_protocol: &str) -> Result<(), String> {
    let Some(metadata) = projected.get("metadata") else {
        return Ok(());
    };
    let metadata = metadata.as_object().ok_or_else(|| {
        format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata")
    })?;
    if metadata.len() > 16 {
        return Err(format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata reason=max_16_pairs"));
    }
    for (key, value) in metadata {
        if key.chars().count() > 64 {
            return Err(format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata[{key:?}] reason=key_max_64"));
        }
        let value = value.as_str().ok_or_else(|| format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata[{key:?}] reason=value_must_be_string"))?;
        if value.chars().count() > 512 {
            return Err(format!("MalformedOutboundField target_protocol={target_protocol} path=$.metadata[{key:?}] reason=value_max_512"));
        }
    }
    Ok(())
}

pub fn project_openai_chat_reasoning_summary_policy(projected: &mut Value) -> Result<(), String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(());
    };
    let Some(summary) = row.remove("reasoning_summary_policy") else {
        return Ok(());
    };
    let summary_effort = summary
        .as_str()
        .and_then(|policy| {
            select(OPENAI_CHAT_REASONING_SUMMARY_POLICY_EFFORT, |row| {
                row.0 == policy
            })
            .map(|row| row.1)
        })
        .ok_or_else(|| {
            "MalformedOutboundField target_protocol=openai_chat path=$.request.reasoning_summary_policy"
                .to_string()
        })?;
    let selected = match row.get("reasoning_effort") {
        None => summary_effort,
        Some(Value::String(value)) => {
            let explicit = value.trim().to_ascii_lowercase();
            let explicit = if reasoning_effort_rank(explicit.as_str()).is_some() {
                explicit
            } else {
                "medium".to_string()
            };
            if reasoning_effort_rank(explicit.as_str()) >= reasoning_effort_rank(summary_effort) {
                row.insert("reasoning_effort".to_string(), Value::String(explicit));
                return Ok(());
            }
            summary_effort
        }
        Some(_) => return Err(
            "MalformedOutboundField target_protocol=openai_chat path=$.request.reasoning_effort"
                .to_string(),
        ),
    };
    row.insert(
        "reasoning_effort".to_string(),
        Value::String(selected.to_string()),
    );
    Ok(())
}

pub fn project_openai_chat_reasoning_effort_from_reasoning(
    row: &mut Map<String, Value>,
) -> Option<Value> {
    let reasoning = row.remove("reasoning")?;
    let effort = reasoning
        .get("effort")
        .and_then(Value::as_str)
        .or_else(|| reasoning.as_str())
        .map(str::trim)
        .filter(|effort| !effort.is_empty())?
        .to_ascii_lowercase();
    (!contains_key(REASONING_EFFORT_DISABLED_VALUES, effort.as_str()))
        .then_some(Value::String(effort))
}

pub fn project_openai_chat_reasoning_context_policy(projected: &mut Value) -> Result<(), String> {
    let Some(row) = projected.as_object_mut() else {
        return Ok(());
    };
    let Some(context) = row.remove("reasoning_context_policy") else {
        return Ok(());
    };
    let valid = context
        .as_str()
        .is_some_and(|value| contains_key(REASONING_CONTEXT_POLICIES, value));
    if !valid {
        return Err(
            "MalformedOutboundField target_protocol=openai_chat path=$.request.reasoning_context_policy"
                .to_string(),
        );
    }
    Ok(())
}

fn reasoning_effort_rank(value: &str) -> Option<u8> {
    select(REASONING_EFFORT_RANKS, |row| row.0 == value).map(|row| row.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_client_local_metadata_keys_are_registered() {
        let metadata = json!({
            "user_id": "u1",
            "parent_turn_id": "turn_123",
            "x-codex-parent-thread-id": "thread_456",
            "x-openai-subagent": "true",
            "x-codex-window-id": "win_1"
        });
        let paths = unsupported_client_metadata_paths(metadata.as_object().unwrap());
        assert!(
            paths.is_empty(),
            "Codex client-local metadata keys must be registered (silent projection, not fail-fast): {paths:?}"
        );
    }

    #[test]
    fn codex_root_turn_id_is_registered_client_local_metadata() {
        let metadata = json!({
            "root_turn_id": "01a01a18-7c4b-7411-8d6b-07edd690529a"
        });
        let paths = unsupported_client_metadata_paths(metadata.as_object().unwrap());
        assert!(
            paths.is_empty(),
            "Codex root_turn_id is local request context and must not be projected to provider wire: {paths:?}"
        );
    }

    #[test]
    fn unknown_client_metadata_keys_are_classified_as_unsupported() {
        let metadata = json!({
            "some_future_opaque_key": {"a": 1}
        });
        let paths = unsupported_client_metadata_paths(metadata.as_object().unwrap());
        assert_eq!(
            paths,
            vec!["$.request.client_metadata.some_future_opaque_key"]
        );
    }
}
