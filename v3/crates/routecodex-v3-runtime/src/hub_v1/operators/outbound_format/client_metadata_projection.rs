use serde_json::Map;

// @table:decisions object=RegisteredClientMetadataKey module=outbound-format
const REGISTERED_CLIENT_METADATA_KEYS: &[(&str, bool)] = &[
    ("user_id", true),
    ("session_id", true),
    ("thread_id", true),
    ("turn_id", true),
    ("forked_from_thread_id", true),
    ("parent_turn_id", true),
    ("root_turn_id", true),
    ("x-codex-installation-id", true),
    ("x-codex-turn-metadata", true),
    ("x-codex-window-id", true),
    ("x-codex-parent-thread-id", true),
    ("x-openai-subagent", true),
];

pub(super) fn is_supported_client_metadata_key(key: &str) -> bool {
    routecodex_v3_config::table_fsm::select(REGISTERED_CLIENT_METADATA_KEYS, |(field, _)| {
        *field == key
    })
    .map(|(_, keep)| *keep)
    .unwrap_or(false)
}

pub(super) fn unsupported_client_metadata_paths(
    client_metadata: &Map<String, serde_json::Value>,
) -> Vec<String> {
    client_metadata
        .keys()
        .filter(|key| !is_supported_client_metadata_key(key))
        .map(|key| format!("$.request.client_metadata.{key}"))
        .collect()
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
