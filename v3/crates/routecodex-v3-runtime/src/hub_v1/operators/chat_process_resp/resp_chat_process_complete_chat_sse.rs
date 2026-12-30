//! Runtime facade for protocol-ir complete Chat SSE governance.
use super::resp_chat_process_03_governed::{
    V3HubRelayResponseError, V3HubRelaySerializedToolContext,
};
use super::{V3HubProviderWireProtocol, V3ProviderAttemptBusinessContent};
use routecodex_v3_protocol_ir::chat_process_resp::complete_chat_sse::{self, CompleteChatSseError};
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub(crate) enum V3RelayCompleteResponseError {
    #[error(transparent)]
    Governance(#[from] V3HubRelayResponseError),
    #[error("complete Relay SSE processing failed: {0}")]
    Processing(String),
    #[error("complete Relay SSE store failed: {0}")]
    Store(crate::nodes::V3AttemptStoreError),
}

impl From<crate::nodes::V3AttemptStoreError> for V3RelayCompleteResponseError {
    fn from(error: crate::nodes::V3AttemptStoreError) -> Self {
        Self::Store(error)
    }
}

impl From<CompleteChatSseError> for V3RelayCompleteResponseError {
    fn from(error: CompleteChatSseError) -> Self {
        match error {
            CompleteChatSseError::Governance(error) => Self::Governance(error.into()),
            CompleteChatSseError::Processing(reason) => Self::Processing(reason),
        }
    }
}

pub(crate) fn projected_sse_frame_input<T: AsRef<[u8]>>(
    protocol: V3HubProviderWireProtocol,
    frames: &[T],
) -> Result<Option<(Value, V3ProviderAttemptBusinessContent)>, String> {
    let mut facts = V3ProviderAttemptBusinessContent::default();
    let mut final_event = None;
    for (_, value) in complete_chat_sse::decode(frames)? {
        if let Some(value) = value {
            if value.is_object() {
                if let Some(previous) = final_event.replace(value) {
                    facts.observe_event(protocol, &previous);
                }
            } else {
                facts.observe_event(protocol, &value);
            }
        }
    }
    Ok(final_event.map(|event| (event, facts)))
}

#[cfg(test)]
fn projected_sse_has_business_content<T: AsRef<[u8]>>(
    protocol: V3HubProviderWireProtocol,
    frames: &[T],
) -> Result<bool, String> {
    Ok(
        projected_sse_frame_input(protocol, frames)?.is_some_and(|(event, mut facts)| {
            facts.observe_event(protocol, &event);
            facts.has_deliverable_business_content()
        }),
    )
}

type V3CompleteChatSseResult = Result<Option<(Vec<Vec<u8>>, usize)>, V3RelayCompleteResponseError>;

pub(crate) fn govern_complete_chat_sse_with_context(
    frames: &[impl AsRef<[u8]>],
    source_terminal: Option<usize>,
    context: &V3HubRelaySerializedToolContext,
) -> V3CompleteChatSseResult {
    complete_chat_sse::govern_complete_chat_sse_with_context(frames, source_terminal, context)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn govern_complete_chat_sse(
        frames: &[Vec<u8>],
        source_terminal: Option<usize>,
    ) -> V3CompleteChatSseResult {
        govern_complete_chat_sse_with_context(
            frames,
            source_terminal,
            &V3HubRelaySerializedToolContext::default(),
        )
    }

    fn chunk(delta: serde_json::Value, finish_reason: serde_json::Value) -> Vec<u8> {
        format!(
            "data: {}\n\n",
            serde_json::json!({
                "id": "chatcmpl_complete_governance",
                "object": "chat.completion.chunk",
                "model": "wire-test",
                "choices": [{
                    "index": 0,
                    "delta": delta,
                    "finish_reason": finish_reason
                }]
            })
        )
        .into_bytes()
    }

    fn usage() -> Vec<u8> {
        format!(
            "data: {}\n\n",
            serde_json::json!({
                "id": "chatcmpl_complete_governance",
                "object": "chat.completion.chunk",
                "model": "wire-test",
                "choices": [],
                "usage": {"prompt_tokens": 1, "completion_tokens": 0, "total_tokens": 1}
            })
        )
        .into_bytes()
    }

    fn done() -> Vec<u8> {
        b"data: [DONE]\n\n".to_vec()
    }

    fn values(frames: &[Vec<u8>]) -> Vec<Value> {
        complete_chat_sse::decode(frames)
            .expect("test Chat SSE frames must decode")
            .into_iter()
            .filter_map(|(_, value)| value)
            .collect()
    }

    fn text(frames: &[Vec<u8>]) -> String {
        values(frames)
            .iter()
            .filter_map(|value| {
                value
                    .pointer("/choices/0/delta/content")
                    .and_then(Value::as_str)
            })
            .collect()
    }

    #[test]
    fn issuee63d2f2_fragmented_control_label_is_stripped_across_delta_events() {
        let frames = vec![
            chunk(
                serde_json::json!({"content": "alpha\n<|end_of_"}),
                Value::Null,
            ),
            chunk(
                serde_json::json!({"content": "analysis|>\nomega"}),
                Value::Null,
            ),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        let (governed, terminal) = govern_complete_chat_sse(&frames, Some(2))
            .expect("fragmented label governance must not process-fail")
            .expect("fragmented label must be rewritten");
        assert_eq!(terminal, 2);
        assert_eq!(text(&governed), "alpha\nomega");
        assert!(projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &governed
        )
        .expect("governed frames decode"));
    }

    #[test]
    fn issuee63d2f2_fragmented_orphan_close_is_unharvestable_after_aggregation() {
        let frames = vec![
            chunk(
                serde_json::json!({"content": "must-not-leak\n\n</｜DSML｜tool_"}),
                Value::Null,
            ),
            chunk(serde_json::json!({"content": "calls>"}), Value::Null),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        let error = govern_complete_chat_sse(&frames, Some(2))
            .expect_err("a completed orphan close must discard the whole attempt");
        assert!(matches!(
            error,
            V3RelayCompleteResponseError::Governance(
                V3HubRelayResponseError::UnharvestableToolMarkup
            )
        ));
    }

    #[test]
    fn issuee63d2f2_literal_marker_contexts_stay_visible() {
        let literal = "Inline `<|end_of_analysis|>` and `<|DSML|tool_calls>` examples.\n\n```text\n</｜DSML｜tool_calls>\n```\n多语言保留: café 日本語 <|end_of_analysis|> tail";
        let frames = vec![
            chunk(serde_json::json!({"content": literal}), Value::Null),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        assert!(
            govern_complete_chat_sse(&frames, Some(1))
                .expect("literal context governance must pass")
                .is_none(),
            "literal markers are not standalone control labels"
        );
        assert_eq!(text(&frames), literal);
        assert!(
            projected_sse_has_business_content(V3HubProviderWireProtocol::OpenAiChat, &frames)
                .expect("literal frames decode")
        );
    }

    #[test]
    fn issuee63d2f2_native_tool_delta_and_terminal_survive_rewrite() {
        let tool_delta = serde_json::json!({
            "tool_calls": [{
                "index": 0,
                "id": "call_complete_governance",
                "type": "function",
                "function": {"name": "lookup", "arguments": "{\"q\":\"hello\"}"}
            }]
        });
        let frames = vec![
            chunk(
                serde_json::json!({"content": "<|end_of_analysis|>"}),
                Value::Null,
            ),
            chunk(tool_delta.clone(), Value::Null),
            chunk(serde_json::json!({}), serde_json::json!("tool_calls")),
            done(),
        ];
        let (governed, terminal) = govern_complete_chat_sse(&frames, Some(2))
            .expect("native tool governance must pass")
            .expect("the label carrier is rewritten");
        assert_eq!(terminal, 2);
        let governed_values = values(&governed);
        assert_eq!(
            governed_values
                .iter()
                .filter_map(|value| value.pointer("/choices/0/delta/tool_calls"))
                .next(),
            Some(&tool_delta["tool_calls"]),
            "native call bytes and association must not change"
        );
        assert_eq!(
            governed_values
                .iter()
                .filter_map(|value| value.pointer("/choices/0/finish_reason"))
                .find(|value| value.is_string()),
            Some(&serde_json::json!("tool_calls")),
            "the source terminal reason must not change"
        );
        assert!(projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &governed
        )
        .expect("native tool frames decode"));
    }

    #[test]
    fn issuee63d2f2_envelope_only_frames_are_empty_but_content_filter_is_business() {
        let envelope_only = vec![
            chunk(serde_json::json!({"role": "assistant"}), Value::Null),
            usage(),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        assert!(!projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &envelope_only
        )
        .expect("envelope-only frames decode"));
        assert!(govern_complete_chat_sse(&envelope_only, Some(2))
            .expect("ungoverned frames pass")
            .is_none());

        let content_filter = vec![
            chunk(serde_json::json!({}), serde_json::json!("content_filter")),
            done(),
        ];
        assert!(projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &content_filter
        )
        .expect("content_filter frames decode"));
    }

    #[test]
    fn issuee63d2f2_reasoning_alone_is_not_an_empty_processing_failure() {
        let frames = vec![
            chunk(
                serde_json::json!({"reasoning_content": "private plan"}),
                Value::Null,
            ),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        assert!(!projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &frames
        )
        .expect("reasoning frames decode"));
        assert!(govern_complete_chat_sse(&frames, Some(1))
            .expect("reasoning alone is not processing damage")
            .is_none());
    }

    #[test]
    fn issuee63d2f2_label_only_rewrite_is_empty_not_processing_damage() {
        let frames = vec![
            chunk(
                serde_json::json!({"content": "<|end_of_analysis|>"}),
                Value::Null,
            ),
            chunk(serde_json::json!({}), serde_json::json!("stop")),
            done(),
        ];
        let (governed, _) = govern_complete_chat_sse(&frames, Some(1))
            .expect("label governance itself succeeds")
            .expect("label carrier is rewritten");
        assert!(
            !projected_sse_has_business_content(V3HubProviderWireProtocol::OpenAiChat, &governed)
                .expect("rewritten frames decode"),
            "a label-only attempt is governed-empty (502), not processing damage (599)"
        );
    }

    #[test]
    fn issuee63d2f2_reasonless_terminal_with_marker_uses_typed_witness() {
        let frames = vec![
            chunk(
                serde_json::json!({"content": "<|end_of_analysis|>\nREASONLESS_OK"}),
                Value::Null,
            ),
            chunk(serde_json::json!({}), Value::Null),
            done(),
        ];
        let (governed, terminal) = govern_complete_chat_sse(&frames, Some(1))
            .expect("a reason-less protocol terminal must not become processing damage")
            .expect("the removable standalone marker is rewritten");
        assert_eq!(terminal, 1);
        assert_eq!(text(&governed), "REASONLESS_OK");
        assert!(projected_sse_has_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &governed
        )
        .expect("governed frames decode"));
    }

    #[test]
    fn issuee63d2f2_malformed_projected_json_is_processing_failure() {
        let frames = vec![b"data: {not-json}\n\n".to_vec()];
        let error = govern_complete_chat_sse(&frames, Some(0))
            .expect_err("semantic damage must stay a processing failure");
        assert!(matches!(error, V3RelayCompleteResponseError::Processing(_)));
    }
}
