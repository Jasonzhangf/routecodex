use routecodex_v3_sse::SseField;
use serde_json::Value;

use super::{V3HubProviderWireProtocol, V3RuntimeStreamObservation};
use routecodex_v3_protocol_ir::provider_responses_classifier::ResponsesProviderSseContentProbe;

pub(crate) use routecodex_v3_protocol_ir::provider_sse_json_codec::{
    collect_v3_provider_sse_json_data_cow, is_v3_provider_sse_keepalive_candidate,
    is_v3_provider_sse_keepalive_text, is_v3_provider_sse_transport_keepalive_data,
    is_v3_provider_sse_transport_keepalive_frame, normalize_v3_responses_function_call_arguments,
    parse_v3_provider_sse_json_data, ProviderSseCodecProbe, ProviderSseProtocol,
};
pub(crate) use routecodex_v3_protocol_ir::provider_sse_outcome::ProviderSseFrameOutcome as V3ProviderResponsesJsonFrameOutcome;

struct RuntimeResponsesSseContentProbe;

impl ResponsesProviderSseContentProbe for RuntimeResponsesSseContentProbe {
    fn terminal_has_client_output(&self, event: &Value) -> Result<bool, String> {
        response_terminal_has_client_output(event)
    }

    fn output_item_has_client_output(&self, item: &Value) -> Result<bool, String> {
        response_output_item_has_client_output(item)
    }

    fn message_part_has_client_output(&self, part: &Value) -> Result<bool, String> {
        response_message_part_has_client_output(part)
    }
}

impl ProviderSseCodecProbe for RuntimeResponsesSseContentProbe {
    fn gemini_prompt_feedback_terminal(&self, event: &Value) -> bool {
        super::v3_gemini_prompt_feedback_is_terminal(event)
    }

    fn classify_responses_event(
        &self,
        event: &Value,
    ) -> Result<routecodex_v3_protocol_ir::provider_sse_outcome::ProviderSseFrameOutcome, String>
    {
        routecodex_v3_protocol_ir::provider_responses_classifier::classify_provider_responses_sse_json_event(
            event, self,
        )
    }
}

pub(crate) fn provider_sse_protocol(
    protocol: V3HubProviderWireProtocol,
) -> Option<ProviderSseProtocol> {
    match protocol {
        V3HubProviderWireProtocol::Responses => Some(ProviderSseProtocol::Responses),
        V3HubProviderWireProtocol::Anthropic => Some(ProviderSseProtocol::Anthropic),
        V3HubProviderWireProtocol::Gemini => Some(ProviderSseProtocol::Gemini),
        V3HubProviderWireProtocol::OpenAiChat => Some(ProviderSseProtocol::OpenAiChat),
        V3HubProviderWireProtocol::OpenAiImages => None,
    }
}

fn expect_provider_sse_protocol(protocol: V3HubProviderWireProtocol) -> ProviderSseProtocol {
    provider_sse_protocol(protocol)
        .expect("provider SSE JSON classifier table must cover every provider wire protocol")
}

pub(crate) fn classify_v3_sse_first_frame_fields(
    provider_protocol: V3HubProviderWireProtocol,
    fields: &[SseField],
    allow_responses_incomplete: bool,
    validate_responses_event: bool,
) -> routecodex_v3_protocol_ir::provider_sse_json_codec::ProviderSseFirstFrameDecision {
    routecodex_v3_protocol_ir::provider_sse_json_codec::classify_provider_sse_first_frame_fields(
        expect_provider_sse_protocol(provider_protocol),
        fields,
        allow_responses_incomplete,
        validate_responses_event,
        &RuntimeResponsesSseContentProbe,
    )
}

pub(crate) fn normalize_v3_provider_sse_json_data_for_event_name(
    provider_protocol: V3HubProviderWireProtocol,
    fields: &[SseField],
) -> Result<String, String> {
    routecodex_v3_protocol_ir::provider_sse_json_codec::normalize_v3_provider_sse_json_data_for_event_name(
        expect_provider_sse_protocol(provider_protocol),
        fields,
    )
}

pub(crate) fn normalize_v3_provider_sse_json_value_with_event_name(
    provider_protocol: V3HubProviderWireProtocol,
    event: Value,
    event_name: Option<&str>,
) -> Result<Value, String> {
    routecodex_v3_protocol_ir::provider_sse_json_codec::normalize_v3_provider_sse_json_value_with_event_name(
        expect_provider_sse_protocol(provider_protocol),
        event,
        event_name,
    )
}

pub(crate) fn classify_v3_provider_sse_json_data(
    provider_protocol: V3HubProviderWireProtocol,
    data: &str,
) -> Result<Option<V3ProviderResponsesJsonFrameOutcome>, String> {
    routecodex_v3_protocol_ir::provider_sse_json_codec::classify_v3_provider_sse_json_data(
        expect_provider_sse_protocol(provider_protocol),
        data,
        &RuntimeResponsesSseContentProbe,
    )
}

pub(crate) fn classify_v3_provider_sse_json_event(
    provider_protocol: V3HubProviderWireProtocol,
    event: &Value,
) -> Result<Option<V3ProviderResponsesJsonFrameOutcome>, String> {
    routecodex_v3_protocol_ir::provider_sse_json_codec::classify_v3_provider_sse_json_event(
        expect_provider_sse_protocol(provider_protocol),
        event,
        &RuntimeResponsesSseContentProbe,
    )
}
pub(super) fn response_terminal_has_client_output(event: &Value) -> Result<bool, String> {
    let output = event
        .pointer("/response/output")
        .or_else(|| event.get("output"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut has_output = false;
    for item in output {
        has_output |= response_output_item_has_client_output(item)?;
    }
    Ok(has_output)
}

const RESPONSES_MESSAGE_FALLBACK_TEXT_FIELDS: &[(&str, bool)] = &[
    ("text", true),
    ("reasoning", true),
    ("reasoning_content", true),
    ("reasoning_text", true),
];
const RESPONSES_REASONING_OUTPUT_FIELDS: &[(&str, bool)] = &[("content", true), ("summary", true)];
const RESPONSES_REMOTE_CALL_ITEM_TYPES: &[(&str, bool)] = &[
    ("web_search_call", true),
    ("file_search_call", true),
    ("mcp_call", true),
    ("computer_call", true),
];
const RESPONSES_CALL_IDENTITY_FIELDS: &[(&str, bool)] = &[("id", true), ("call_id", true)];

pub(super) fn response_output_item_has_client_output(item: &Value) -> Result<bool, String> {
    let item_value = item;
    let item = item
        .as_object()
        .ok_or_else(|| "provider Responses output item must be an object".to_string())?;
    let item_type = item
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match item_type {
        Some("message") => {
            if item.get("content").is_none()
                && RESPONSES_MESSAGE_FALLBACK_TEXT_FIELDS
                    .iter()
                    .any(|&(field, _)| item.get(field).is_some())
            {
                return Ok(super::provider_attempt_business_content::v3_responses_output_item_has_deliverable_content(item_value));
            }
            let content = item
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    "provider Responses message output requires content array".to_string()
                })?;
            let mut has_output = false;
            for part in content {
                has_output |= response_message_part_has_client_output(part)?;
            }
            Ok(has_output)
        }
        Some("reasoning") => {
            let mut has_output = has_non_empty_string(item.get("encrypted_content"));
            for &(field, _) in RESPONSES_REASONING_OUTPUT_FIELDS {
                let Some(parts) = item.get(field) else {
                    continue;
                };
                let parts = parts.as_array().ok_or_else(|| {
                    format!("provider Responses reasoning output requires {field} array")
                })?;
                for part in parts {
                    has_output |= response_reasoning_part_has_client_output(part)?;
                }
            }
            Ok(has_output)
        }
        Some("output_text") => {
            let text = item.get("text").and_then(Value::as_str).ok_or_else(|| {
                "provider Responses output_text item requires string field text".to_string()
            })?;
            Ok(!text.trim().is_empty())
        }
        Some("refusal") => {
            let refusal = item.get("refusal").and_then(Value::as_str).ok_or_else(|| {
                "provider Responses refusal item requires string field refusal".to_string()
            })?;
            Ok(!refusal.trim().is_empty())
        }
        Some("function_call") => {
            require_non_empty_output_string(item, "function_call", "call_id")?;
            require_non_empty_output_string(item, "function_call", "name")?;
            Ok(true)
        }
        Some("custom_tool_call") => {
            require_non_empty_output_string(item, "custom_tool_call", "call_id")?;
            require_non_empty_output_string(item, "custom_tool_call", "name")?;
            Ok(true)
        }
        Some("function_call_output") => Ok(true),
        Some("tool_search_call") => {
            require_non_empty_output_string(item, "tool_search_call", "call_id")?;
            if !item.get("arguments").is_some_and(Value::is_object) {
                return Err(
                    "provider Responses tool_search_call output requires arguments object"
                        .to_string(),
                );
            }
            Ok(true)
        }
        Some(output_type)
            if routecodex_v3_config::table_fsm::enabled_key(
                RESPONSES_REMOTE_CALL_ITEM_TYPES,
                output_type,
            ) =>
        {
            Ok(RESPONSES_CALL_IDENTITY_FIELDS
                .iter()
                .any(|&(field, _)| has_non_empty_string(item.get(field))))
        }
        Some(output_type) => {
            eprintln!(
                "[v3-sse-warning] protocol=responses stage=response_output_item output_type={output_type:?} reason=unregistered_item_ignored"
            );
            Ok(false)
        }
        None => Err("provider Responses output item requires a non-empty type".to_string()),
    }
}

// @table:decisions object=ResponsesMessagePartField module=provider-sse
#[rustfmt::skip]
const RESPONSES_MESSAGE_PART_FIELDS: &[(&str, &str, bool)] = &[
    ("output_text", "text", false),
    ("reasoning_text", "text", false),
    ("summary_text", "text", false),
    ("refusal", "refusal", false),
    ("output_audio", "transcript", false),
    ("encrypted_content", "", true),
];

#[rustfmt::skip]
const RESPONSES_REASONING_PART_TYPES: &[(&str, bool)] = &[
    ("reasoning_text", true),
    ("summary_text", true),
];

fn responses_message_part_field(part_type: &str) -> Option<(&'static str, bool)> {
    routecodex_v3_config::table_fsm::select(RESPONSES_MESSAGE_PART_FIELDS, |row| row.0 == part_type)
        .map(|row| (row.1, row.2))
}

pub(super) fn response_message_part_has_client_output(part: &Value) -> Result<bool, String> {
    if let Some(text) = part.as_str() {
        return Ok(!text.trim().is_empty());
    }
    let part = part
        .as_object()
        .ok_or_else(|| "provider Responses message content part must be an object".to_string())?;
    let part_type = part
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "provider Responses message content part requires type".to_string())?;
    let Some((field, ignored)) = responses_message_part_field(part_type) else {
        eprintln!(
            "[v3-sse-warning] protocol=responses stage=response_message_part part_type={part_type:?} reason=unregistered_part_ignored"
        );
        return Ok(false);
    };
    if ignored {
        return Ok(false);
    }
    let text = part.get(field).and_then(Value::as_str).ok_or_else(|| {
        format!("provider Responses {part_type} content part requires string field {field}")
    })?;
    Ok(!text.trim().is_empty())
}

pub(super) fn response_reasoning_part_has_client_output(part: &Value) -> Result<bool, String> {
    let part = part
        .as_object()
        .ok_or_else(|| "provider Responses reasoning content part must be an object".to_string())?;
    let part_type = part
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| "provider Responses reasoning content part requires type".to_string())?;
    if routecodex_v3_config::table_fsm::select(RESPONSES_REASONING_PART_TYPES, |row| {
        row.0 == part_type
    })
    .is_none()
    {
        eprintln!(
            "[v3-sse-warning] protocol=responses stage=response_reasoning_part part_type={part_type:?} reason=unregistered_part_ignored"
        );
        return Ok(false);
    }
    let text = part.get("text").and_then(Value::as_str).ok_or_else(|| {
        format!("provider Responses {part_type} content part requires string field text")
    })?;
    Ok(!text.trim().is_empty())
}

pub(super) fn require_non_empty_output_string(
    item: &serde_json::Map<String, Value>,
    output_type: &str,
    field: &str,
) -> Result<(), String> {
    if !has_non_empty_string(item.get(field)) {
        return Err(format!(
            "provider Responses {output_type} output requires non-empty {field}"
        ));
    }
    Ok(())
}

pub(super) fn has_non_empty_string(value: Option<&Value>) -> bool {
    routecodex_v3_protocol_ir::provider_sse_outcome::has_non_empty_string(value)
}

pub(crate) fn record_v3_provider_sse_json_event_for_protocol(
    event: &Value,
    stream_observation: &V3RuntimeStreamObservation,
    provider_protocol: V3HubProviderWireProtocol,
) -> Result<(), String> {
    if provider_protocol == V3HubProviderWireProtocol::Responses {
        // This observer runs before the registered Direct complete hooks. It
        // owns explicit provider reasons and generic typed terminal facts only;
        // a missing Direct reason is inferred later from the governed sealed
        // result that actually reaches client/attempt settlement.
        stream_observation.record_provider_event_json_without_generic_requires_action(event)?;
        stream_observation.record_direct_responses_finish_reason(
            read_direct_responses_explicit_reason(event),
            None,
            direct_responses_completion_is_terminal(event),
        )
    } else {
        stream_observation.record_provider_event_json(event)
    }
}

impl V3RuntimeStreamObservation {
    /// classified from its own output so text and tool terminals stay distinct.
    pub fn record_direct_responses_payload_observation(
        &self,
        payload: &Value,
    ) -> Result<(), String> {
        // The generic writer remains the owner of typed semantic-terminal state
        // and receives the original frame unchanged, exactly as before Direct
        // reason inference existed. Reason inference writes the diagnostic
        // snapshot only, so it cannot alter terminal or generic state.
        self.record_provider_event_json(payload)?;
        self.record_direct_responses_finish_reason(
            read_direct_responses_explicit_reason(payload),
            v3_direct_responses_finish_reason(payload),
            direct_responses_completion_is_terminal(payload),
        )
    }
}

const DIRECT_RESPONSES_COMPLETED_STATUSES: &[(&str, bool)] = &[("completed", true), ("done", true)];
const DIRECT_RESPONSES_TOOL_CALL_ITEM_TYPES: &[(&str, bool)] =
    &[("function_call", true), ("custom_tool_call", true)];
const DIRECT_RESPONSES_TEXT_ITEM_TYPES: &[(&str, bool)] = &[("text", true), ("output_text", true)];

fn direct_responses_status_is_completed(status: &str) -> bool {
    routecodex_v3_config::table_fsm::enabled_key(DIRECT_RESPONSES_COMPLETED_STATUSES, status)
}

fn direct_responses_completion_is_terminal(payload: &Value) -> bool {
    let event_type = payload.get("type").and_then(Value::as_str).map(str::trim);
    if let Some(event_type) = event_type {
        return event_type == "response.completed";
    }
    let semantic = payload.get("response").unwrap_or(payload);
    let status = semantic
        .get("status")
        .and_then(Value::as_str)
        .or_else(|| payload.get("status").and_then(Value::as_str))
        .map(str::trim);
    status.is_some_and(direct_responses_status_is_completed)
}

/// Console finish reason for a Direct Responses payload. The provider's own
/// explicit reason wins. A completed payload without one maps to `tool_calls`
/// only when its output carries a completed function/custom call. Completed
/// text maps to `stop`; unrelated or unfinished output supplies no inference.
pub fn v3_direct_responses_finish_reason(payload: &Value) -> Option<String> {
    if let Some(explicit) = read_direct_responses_explicit_reason(payload) {
        return Some(explicit);
    }
    v3_direct_responses_inferred_finish_reason(payload)
}

pub(crate) fn v3_direct_responses_inferred_finish_reason(payload: &Value) -> Option<String> {
    let event_type = payload.get("type").and_then(Value::as_str).map(str::trim);
    let completed_event = event_type == Some("response.completed");
    if event_type.is_some() && !completed_event {
        return None;
    }
    let semantic = payload.get("response").unwrap_or(payload);
    let status = semantic
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .or_else(|| payload.get("status").and_then(Value::as_str).map(str::trim));
    let completed = completed_event || status.is_some_and(direct_responses_status_is_completed);
    if !completed || status.is_some_and(|status| !direct_responses_status_is_completed(status)) {
        return None;
    }
    let output = semantic
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if output.iter().any(|item| {
        item.get("type")
            .and_then(Value::as_str)
            .is_some_and(|item_type| {
                routecodex_v3_config::table_fsm::enabled_key(
                    DIRECT_RESPONSES_TOOL_CALL_ITEM_TYPES,
                    item_type,
                )
            })
            && item
                .get("status")
                .and_then(Value::as_str)
                .is_none_or(|status| status == "completed")
    }) {
        return Some("tool_calls".to_owned());
    }
    if semantic
        .get("output_text")
        .and_then(Value::as_str)
        .is_some_and(super::v3_text_has_visible_content)
    {
        return Some("stop".to_owned());
    }
    output
        .iter()
        .any(direct_responses_item_has_visible_text)
        .then(|| "stop".to_owned())
}

fn direct_responses_item_is_complete(value: &Value) -> bool {
    value
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        .is_none_or(|status| status == "completed")
}

fn direct_responses_text_part_has_visible_text(part: &Value) -> bool {
    direct_responses_item_is_complete(part)
        && part
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|part_type| {
                routecodex_v3_config::table_fsm::enabled_key(
                    DIRECT_RESPONSES_TEXT_ITEM_TYPES,
                    part_type,
                )
            })
        && part
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(super::v3_text_has_visible_content)
}

fn direct_responses_item_has_visible_text(item: &Value) -> bool {
    if !direct_responses_item_is_complete(item) {
        return false;
    }
    let item_type = item
        .get("type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match item_type {
        Some(item_type)
            if routecodex_v3_config::table_fsm::enabled_key(
                DIRECT_RESPONSES_TEXT_ITEM_TYPES,
                item_type,
            ) =>
        {
            item.get("text")
                .and_then(Value::as_str)
                .is_some_and(super::v3_text_has_visible_content)
        }
        Some("message") => {
            item.get("text")
                .and_then(Value::as_str)
                .is_some_and(super::v3_text_has_visible_content)
                || item
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts
                            .iter()
                            .any(direct_responses_text_part_has_visible_text)
                    })
        }
        _ => false,
    }
}

const DIRECT_RESPONSES_REASON_POINTERS: &[(&str, bool)] = &[
    ("/finish_reason", true),
    ("/finishReason", true),
    ("/stop_reason", true),
    ("/stopReason", true),
    ("/delta/stop_reason", true),
    ("/message/stop_reason", true),
    ("/response/finish_reason", true),
    ("/response/finishReason", true),
    ("/response/stop_reason", true),
    ("/response/stopReason", true),
    ("/choices/0/finish_reason", true),
    ("/candidates/0/finishReason", true),
];

fn read_direct_responses_explicit_reason(payload: &Value) -> Option<String> {
    // Match the existing outer-first protocol helper priority, but retain the
    // provider's complete string. This does not change generic/Relay reading.
    routecodex_v3_config::table_fsm::matching_map(DIRECT_RESPONSES_REASON_POINTERS, |&(path, _)| {
        payload
            .pointer(path)
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    })
    .next()
}
