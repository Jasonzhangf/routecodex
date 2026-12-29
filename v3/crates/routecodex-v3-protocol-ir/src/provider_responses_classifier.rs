use crate::provider_sse_outcome::{
    has_non_empty_string, ProviderSseFrameOutcome as V3ProviderResponsesJsonFrameOutcome,
};
use crate::sse_trees::sse_terminal_fsm::{
    classify_responses_sse_terminal_event, V3UpstreamSseTerminalKind as Terminal,
};
use crate::sse_trees::v3_responses_sse_content_kind;
use serde_json::Value;

/// Runtime-owned output detection hook used only for the Responses message
/// fallback shape; protocol classification itself stays in protocol-ir.
pub trait ResponsesProviderSseContentProbe {
    fn terminal_has_client_output(&self, event: &Value) -> Result<bool, String>;
    fn output_item_has_client_output(&self, item: &Value) -> Result<bool, String>;
    fn message_part_has_client_output(&self, part: &Value) -> Result<bool, String>;
}

#[rustfmt::skip]
const PROVIDER_SSE_KEEPALIVE_EVENT_TYPES: &[(&str, bool)] = &[
    ("ping", true),
    ("pong", true),
    ("keepalive", true),
    ("keep-alive", true),
    ("heartbeat", true),
];

pub fn is_v3_provider_sse_transport_keepalive_event_type(event_type: &str) -> bool {
    let normalized = event_type.trim().to_ascii_lowercase();
    routecodex_v3_config::table_fsm::enabled_key(
        PROVIDER_SSE_KEEPALIVE_EVENT_TYPES,
        normalized.as_str(),
    )
}

#[derive(Clone, Copy)]
enum ResponsesProviderEventRule {
    ErrorEvent,
    TerminalFailed,
    TerminalCompleted,
    OutputItem,
    ContentPart,
    TextPayloadDelta,
    RequiresAction,
    ContinueBuffering,
}

// @table:decisions object=ResponsesProviderEventTable module=runtime-sse
const RESPONSES_PROVIDER_EVENT_TABLE: &[(&str, ResponsesProviderEventRule)] = &[
    ("error", ResponsesProviderEventRule::ErrorEvent),
    ("response.error", ResponsesProviderEventRule::ErrorEvent),
    (
        "response.created",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.output_item.added",
        ResponsesProviderEventRule::OutputItem,
    ),
    (
        "response.output_item.done",
        ResponsesProviderEventRule::OutputItem,
    ),
    (
        "response.content_part.added",
        ResponsesProviderEventRule::ContentPart,
    ),
    (
        "response.content_part.done",
        ResponsesProviderEventRule::ContentPart,
    ),
    (
        "response.mcp_call.arguments.delta",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.mcp_call.arguments.done",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.code_interpreter_call_code.delta",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.code_interpreter_call_code.done",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.audio.delta",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.audio_transcript.delta",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.audio_transcript.done",
        ResponsesProviderEventRule::TextPayloadDelta,
    ),
    (
        "response.requires_action",
        ResponsesProviderEventRule::RequiresAction,
    ),
    (
        "response.reasoning_signature.delta",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.reasoning_image.delta",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.reasoning_summary_part.added",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.reasoning_summary_part.done",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.output_text.annotation.added",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.web_search_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.web_search_call.searching",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.web_search_call.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.file_search_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.file_search_call.searching",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.file_search_call.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.mcp_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.mcp_call.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.computer_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.computer_call_output.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.computer_call_output.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.code_interpreter_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.code_interpreter_call.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.image_generation_call.in_progress",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.image_generation_call.partial_image",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.image_generation_call.completed",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.audio.done",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
    (
        "response.done",
        ResponsesProviderEventRule::ContinueBuffering,
    ),
];

const TEXT_PAYLOAD_FIELDS: &[(&str, bool)] = &[
    ("delta", true),
    ("text", true),
    ("refusal", true),
    ("arguments", true),
    ("input", true),
    ("code", true),
    ("transcript", true),
];

const ANTHROPIC_CROSS_PROTOCOL_EVENTS: &[(&str, bool)] = &[
    ("message_start", true),
    ("content_block_start", true),
    ("content_block_delta", true),
    ("content_block_stop", true),
    ("message_delta", true),
    ("message_stop", true),
];

pub fn classify_provider_responses_sse_json_event(
    event: &Value,
    probe: &impl ResponsesProviderSseContentProbe,
) -> Result<V3ProviderResponsesJsonFrameOutcome, String> {
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "provider Responses JSON event requires a non-empty type".to_string())?;

    if is_v3_provider_sse_transport_keepalive_event_type(event_type) {
        return Ok(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering);
    }

    let rule = match classify_responses_sse_terminal_event(event_type) {
        Some(Terminal::Failed | Terminal::Cancelled) => {
            Some(ResponsesProviderEventRule::TerminalFailed)
        }
        Some(Terminal::Completed | Terminal::Incomplete) => {
            Some(ResponsesProviderEventRule::TerminalCompleted)
        }
        _ => v3_responses_sse_content_kind(event_type)
            .map(|_| ResponsesProviderEventRule::TextPayloadDelta)
            .or_else(|| {
                routecodex_v3_config::table_fsm::lookup_value(
                    RESPONSES_PROVIDER_EVENT_TABLE,
                    event_type,
                )
            }),
    };
    if let Some(rule) = rule {
        return match rule {
            ResponsesProviderEventRule::ErrorEvent => {
                let error = event
                    .get("error")
                    .and_then(Value::as_object)
                    .unwrap_or_else(|| event.as_object().expect("JSON event is an object"));
                let code = error
                    .get("code")
                    .or_else(|| error.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or(event_type);
                let message = error
                    .get("message")
                    .or_else(|| error.get("detail"))
                    .and_then(Value::as_str)
                    .unwrap_or("provider emitted a JSON error event");
                Ok(V3ProviderResponsesJsonFrameOutcome::Failure {
                    code: code.to_string(),
                    message: message.to_string(),
                })
            }
            ResponsesProviderEventRule::TerminalFailed => {
                let error = event
                    .pointer("/response/error")
                    .or_else(|| event.get("error"))
                    .and_then(Value::as_object)
                    .ok_or_else(|| format!("{event_type} requires a response error object"))?;
                let code = error
                    .get("code")
                    .or_else(|| error.get("type"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{event_type} requires a non-empty error code"))?;
                let message = error
                    .get("message")
                    .or_else(|| error.get("detail"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| format!("{event_type} requires a non-empty error message"))?;
                Ok(V3ProviderResponsesJsonFrameOutcome::Failure {
                    code: code.to_string(),
                    message: message.to_string(),
                })
            }
            ResponsesProviderEventRule::TerminalCompleted => {
                Ok(if probe.terminal_has_client_output(event)? {
                    V3ProviderResponsesJsonFrameOutcome::Terminal
                } else {
                    V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput
                })
            }
            ResponsesProviderEventRule::OutputItem => {
                let item = event
                    .get("item")
                    .ok_or_else(|| format!("{event_type} requires an item object"))?;
                Ok(if probe.output_item_has_client_output(item)? {
                    V3ProviderResponsesJsonFrameOutcome::StartClientStream
                } else {
                    V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
                })
            }
            ResponsesProviderEventRule::ContentPart => {
                let part = event
                    .get("part")
                    .ok_or_else(|| format!("{event_type} requires a part object"))?;
                Ok(if probe.message_part_has_client_output(part)? {
                    V3ProviderResponsesJsonFrameOutcome::StartClientStream
                } else {
                    V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
                })
            }
            ResponsesProviderEventRule::TextPayloadDelta => {
                let has_output =
                    routecodex_v3_config::table_fsm::matching(TEXT_PAYLOAD_FIELDS, |(field, _)| {
                        has_non_empty_string(event.get(*field))
                    })
                    .next()
                    .is_some();
                Ok(if has_output {
                    V3ProviderResponsesJsonFrameOutcome::StartClientStream
                } else {
                    V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
                })
            }
            ResponsesProviderEventRule::RequiresAction => {
                if event.get("required_action").is_none()
                    && event.pointer("/response/required_action").is_none()
                {
                    return Err("response.requires_action requires required_action".to_string());
                }
                Ok(V3ProviderResponsesJsonFrameOutcome::StartClientStream)
            }
            ResponsesProviderEventRule::ContinueBuffering => {
                Ok(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
            }
        };
    }

    let registered_event = crate::protocol_maps::map_value(
        crate::protocol_maps::V3TableKind::ProviderResponseEvent,
        "responses",
        event_type,
        crate::protocol_maps::V3TableDirection::Inbound,
    )?;
    if registered_event.is_some() {
        return Ok(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering);
    }
    if is_v3_cross_protocol_anthropic_sse_event_type(event_type) {
        return Err(format!(
            "provider Responses SSE event type {event_type:?} belongs to Anthropic protocol"
        ));
    }
    eprintln!(
        "[v3-sse-warning] protocol=responses stage=provider_responses_event_classification event_type={event_type:?} reason=unregistered_event_ignored"
    );
    Ok(V3ProviderResponsesJsonFrameOutcome::ContinueBuffering)
}

pub fn is_v3_cross_protocol_anthropic_sse_event_type(event_type: &str) -> bool {
    routecodex_v3_config::table_fsm::select(ANTHROPIC_CROSS_PROTOCOL_EVENTS, |(event, _)| {
        *event == event_type
    })
    .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestProbe;

    impl ResponsesProviderSseContentProbe for TestProbe {
        fn terminal_has_client_output(&self, _event: &Value) -> Result<bool, String> {
            Ok(false)
        }

        fn output_item_has_client_output(&self, _item: &Value) -> Result<bool, String> {
            Ok(false)
        }

        fn message_part_has_client_output(&self, _part: &Value) -> Result<bool, String> {
            Ok(false)
        }
    }

    #[test]
    fn shared_content_keys_keep_provider_commit_boundaries() {
        use V3ProviderResponsesJsonFrameOutcome::{ContinueBuffering, StartClientStream};
        for event in [
            serde_json::json!({"type":"response.unknown.delta","delta":"x"}),
            serde_json::json!({"type":"response.refusal.delta","delta":null}),
            serde_json::json!({"type":"response.output_text.done"}),
        ] {
            assert_eq!(
                classify_provider_responses_sse_json_event(&event, &TestProbe),
                Ok(ContinueBuffering),
                "{event}"
            );
        }
        for key in [
            "output_text",
            "refusal",
            "reasoning_text",
            "reasoning_summary_text",
            "function_call_arguments",
            "custom_tool_call_input",
        ] {
            for suffix in ["delta", "done"] {
                let name = format!("response.{key}.{suffix}");
                for (delta, expected) in [("", ContinueBuffering), ("x", StartClientStream)] {
                    let event = serde_json::json!({"type": name, "delta": delta});
                    assert_eq!(
                        classify_provider_responses_sse_json_event(&event, &TestProbe),
                        Ok(expected),
                        "{event}"
                    );
                }
            }
        }
    }

    #[test]
    fn cancellation_spellings_preserve_the_provider_error() {
        for name in ["response.canceled", "response.cancelled"] {
            let outcome = classify_provider_responses_sse_json_event(
                &serde_json::json!({
                    "type": name,
                    "response": {"error":{"code":"cancelled","message":"stopped by provider"}}
                }),
                &TestProbe,
            )
            .unwrap();
            assert_eq!(
                outcome,
                V3ProviderResponsesJsonFrameOutcome::Failure {
                    code: "cancelled".into(),
                    message: "stopped by provider".into(),
                }
            );
        }
    }

    #[test]
    fn transport_keepalive_is_not_rejected_as_unknown_event() {
        for event_type in ["ping", "pong", "keepalive", "keep-alive", "heartbeat"] {
            let outcome = classify_provider_responses_sse_json_event(
                &serde_json::json!({"type": event_type, "heartbeat": true}),
                &TestProbe,
            )
            .expect("transport keepalive must be accepted");
            assert_eq!(
                outcome,
                V3ProviderResponsesJsonFrameOutcome::ContinueBuffering
            );
        }
    }
}
