//! Unified static protocol alias maps.
//!
//! The remaining protocol value/field maps now live with the unified protocol IR
//! crate instead of the legacy protocols crate. Lookup is ordered, read-only and
//! allocation-free.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3TableDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3TableKind {
    FinishReason,
    Role,
    PartType,
    Field,
    ToolChoice,
    ProviderResponseEvent,
}

#[derive(Debug, Clone, Copy)]
struct V3ValueRow {
    hub: &'static str,
    direction: Option<V3TableDirection>,
    cols: [Option<&'static str>; 4],
}

const fn row(
    hub: &'static str,
    direction: Option<V3TableDirection>,
    cols: [Option<&'static str>; 4],
) -> V3ValueRow {
    V3ValueRow {
        hub,
        direction,
        cols,
    }
}

const fn inbound(hub: &'static str, cols: [Option<&'static str>; 4]) -> V3ValueRow {
    row(hub, Some(V3TableDirection::Inbound), cols)
}

const fn outbound(hub: &'static str, cols: [Option<&'static str>; 4]) -> V3ValueRow {
    row(hub, Some(V3TableDirection::Outbound), cols)
}

impl V3ValueRow {
    fn direction_matches(&self, direction: V3TableDirection) -> bool {
        self.direction
            .is_none_or(|row_direction| row_direction == direction)
    }

    fn by_protocol(&self, protocol: &str) -> Option<&'static str> {
        match protocol {
            "responses" => self.cols[0],
            "openai_chat" => self.cols[1],
            "anthropic" => self.cols[2],
            "gemini" => self.cols[3],
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct V3FieldEntry {
    hub_field: &'static str,
    protocol: &'static str,
    protocol_field: &'static str,
}

const fn field(
    hub_field: &'static str,
    protocol: &'static str,
    protocol_field: &'static str,
) -> V3FieldEntry {
    V3FieldEntry {
        hub_field,
        protocol,
        protocol_field,
    }
}

const FINISH_REASON_ROWS: &[V3ValueRow] = &[
    row(
        "stop",
        None,
        [
            Some("end_turn"),
            Some("stop"),
            Some("end_turn"),
            Some("STOP"),
        ],
    ),
    row(
        "max_tokens",
        None,
        [
            Some("max_tokens"),
            Some("length"),
            Some("max_tokens"),
            Some("MAX_TOKENS"),
        ],
    ),
    row(
        "tool_calls",
        None,
        [None, Some("tool_calls"), Some("tool_use"), None],
    ),
    row(
        "stop_sequence",
        None,
        [Some("stop_sequence"), None, Some("stop_sequence"), None],
    ),
    outbound("stop_sequence", [None, Some("stop_sequence"), None, None]),
    row(
        "pause_turn",
        None,
        [Some("pause_turn"), None, Some("pause_turn"), None],
    ),
    row(
        "content_filter",
        None,
        [
            Some("content_filter"),
            Some("content_filter"),
            Some("refusal"),
            None,
        ],
    ),
    row(
        "context_window_exceeded",
        None,
        [
            Some("model_context_window_exceeded"),
            None,
            Some("model_context_window_exceeded"),
            None,
        ],
    ),
    inbound("stop", [Some("stop"), None, None, None]),
    inbound("max_tokens", [Some("length"), None, None, None]),
    inbound("tool_calls", [Some("tool_use"), None, None, None]),
    inbound("tool_calls", [Some("tool_calls"), None, None, None]),
];

const ROLE_ROWS: &[V3ValueRow] = &[
    row(
        "system",
        None,
        [Some("system"), Some("system"), Some("system"), None],
    ),
    row(
        "developer",
        None,
        [Some("developer"), Some("developer"), None, None],
    ),
    row(
        "user",
        None,
        [Some("user"), Some("user"), Some("user"), Some("user")],
    ),
    row(
        "assistant",
        None,
        [
            Some("assistant"),
            Some("assistant"),
            Some("assistant"),
            Some("model"),
        ],
    ),
    row(
        "tool",
        None,
        [Some("tool"), Some("tool"), Some("tool"), None],
    ),
];

const PART_TYPE_ROWS: &[V3ValueRow] = &[
    outbound(
        "text",
        [
            Some("output_text"),
            Some("text"),
            Some("text"),
            Some("text"),
        ],
    ),
    inbound(
        "input_text",
        [Some("input_text"), Some("text"), Some("text"), Some("text")],
    ),
    inbound(
        "input_image",
        [
            Some("input_image"),
            Some("image_url"),
            Some("image"),
            Some("inlineData"),
        ],
    ),
    outbound(
        "reasoning",
        [Some("reasoning"), None, Some("thinking"), None],
    ),
    outbound(
        "function_call",
        [
            Some("function_call"),
            Some("tool_calls"),
            Some("tool_use"),
            Some("functionCall"),
        ],
    ),
    inbound(
        "function_call_output",
        [
            Some("function_call_output"),
            Some("tool"),
            Some("tool_result"),
            Some("functionResponse"),
        ],
    ),
    outbound(
        "refusal",
        [Some("refusal"), Some("text"), Some("text"), None],
    ),
];

const TOOL_CHOICE_ROWS: &[V3ValueRow] = &[
    row(
        "auto",
        None,
        [Some("auto"), None, Some("auto"), Some("AUTO")],
    ),
    row(
        "none",
        None,
        [Some("none"), None, Some("none"), Some("NONE")],
    ),
    outbound(
        "required",
        [Some("required"), None, Some("any"), Some("ANY")],
    ),
    inbound(
        "required",
        [Some("required"), None, Some("any"), Some("ANY")],
    ),
    outbound("tool", [Some("function"), None, Some("tool"), Some("ANY")]),
    inbound("tool", [Some("function"), None, None, None]),
    inbound("tool", [Some("tool"), None, None, None]),
    inbound("tool", [Some("custom"), None, None, None]),
    inbound("tool", [None, None, Some("tool"), None]),
    outbound("any", [None, None, None, Some("ANY")]),
    outbound("function", [None, None, None, Some("ANY")]),
];

const PROVIDER_RESPONSE_EVENT_ROWS: &[V3ValueRow] = &[
    inbound(
        "provider_owned_codex_rate_limits",
        [Some("codex.rate_limits"), None, None, None],
    ),
    inbound(
        "provider_owned_codex_response_metadata",
        [Some("codex.response.metadata"), None, None, None],
    ),
    inbound(
        "provider_owned_responses_response_metadata",
        [Some("response.metadata"), None, None, None],
    ),
    inbound(
        "provider_owned_responsesapi_websocket_timing",
        [Some("responsesapi.websocket_timing"), None, None, None],
    ),
];

const RESPONSES_ITEM_EXTENSION_PAIRS: &[(&str, &str)] = &[
    ("responses_item_id", "id"),
    ("responses_status", "status"),
    ("responses_execution", "execution"),
];

const FIELD_ENTRIES: &[V3FieldEntry] = &[
    field("responses_item_id", "openai_chat", "id"),
    field("responses_status", "openai_chat", "status"),
    field("responses_execution", "openai_chat", "execution"),
    field("temperature", "gemini", "temperature"),
    field("top_p", "gemini", "topP"),
    field("top_k", "gemini", "topK"),
    field("max_completion_tokens", "gemini", "maxOutputTokens"),
    field("stop", "gemini", "stopSequences"),
    field("frequency_penalty", "gemini", "frequencyPenalty"),
    field("presence_penalty", "gemini", "presencePenalty"),
    field("logprobs", "gemini", "responseLogprobs"),
    field("top_logprobs", "gemini", "logprobs"),
    field("seed", "gemini", "seed"),
];

fn value_rows(kind: V3TableKind) -> &'static [V3ValueRow] {
    match kind {
        V3TableKind::FinishReason => FINISH_REASON_ROWS,
        V3TableKind::Role => ROLE_ROWS,
        V3TableKind::PartType => PART_TYPE_ROWS,
        V3TableKind::ToolChoice => TOOL_CHOICE_ROWS,
        V3TableKind::ProviderResponseEvent => PROVIDER_RESPONSE_EVENT_ROWS,
        V3TableKind::Field => &[],
    }
}

/// 值映射查询。
///
/// - Inbound：协议值 -> hub 值（查表归一化）；未命中返回 `Ok(None)`。
/// - Outbound：hub 值 -> 协议值（反向投影）；协议列缺省（该协议不支持此 hub
///   值）返回 `Ok(None)`。
pub fn map_value(
    kind: V3TableKind,
    protocol: &str,
    value: &str,
    direction: V3TableDirection,
) -> Result<Option<&'static str>, String> {
    if kind == V3TableKind::Field {
        return Err("table 'field_map' is not a value map".to_string());
    }
    let rows = value_rows(kind);
    Ok(match direction {
        V3TableDirection::Inbound => rows
            .iter()
            .find(|row| {
                row.direction_matches(direction) && row.by_protocol(protocol) == Some(value)
            })
            .map(|row| row.hub),
        V3TableDirection::Outbound => rows
            .iter()
            .find(|row| row.hub == value && row.direction_matches(direction))
            .and_then(|row| row.by_protocol(protocol)),
    })
}

/// 字段映射查询（bidi field map）。
///
/// - Inbound：协议字段 -> hub 字段。
/// - Outbound：hub 字段 -> 协议字段。
pub fn map_field(
    protocol: &str,
    field: &str,
    direction: V3TableDirection,
) -> Result<Option<&'static str>, String> {
    Ok(match direction {
        V3TableDirection::Inbound => FIELD_ENTRIES
            .iter()
            .find(|entry| entry.protocol == protocol && entry.protocol_field == field)
            .map(|entry| entry.hub_field),
        V3TableDirection::Outbound => FIELD_ENTRIES
            .iter()
            .find(|entry| entry.protocol == protocol && entry.hub_field == field)
            .map(|entry| entry.protocol_field),
    })
}

/// 按登记行序返回 Responses item 扩展的互逆字段对。
pub fn responses_item_extension_field_pairs(
) -> Result<impl Iterator<Item = (&'static str, &'static str)>, String> {
    Ok(RESPONSES_ITEM_EXTENSION_PAIRS.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_reason_bidi_mapping_preserves_direction_rows() {
        assert_eq!(
            map_value(
                V3TableKind::FinishReason,
                "openai_chat",
                "length",
                V3TableDirection::Inbound
            ),
            Ok(Some("max_tokens"))
        );
        assert_eq!(
            map_value(
                V3TableKind::FinishReason,
                "openai_chat",
                "max_tokens",
                V3TableDirection::Outbound
            ),
            Ok(Some("length"))
        );
        assert_eq!(
            map_value(
                V3TableKind::FinishReason,
                "anthropic",
                "tool_use",
                V3TableDirection::Outbound
            ),
            Ok(None)
        );
    }

    #[test]
    fn field_and_extension_pairs_are_bidirectional() {
        let pairs: Vec<_> = responses_item_extension_field_pairs().unwrap().collect();
        assert_eq!(
            pairs,
            vec![
                ("responses_item_id", "id"),
                ("responses_status", "status"),
                ("responses_execution", "execution"),
            ]
        );
        for (hub_field, protocol_field) in pairs {
            assert_eq!(
                map_field("openai_chat", protocol_field, V3TableDirection::Inbound),
                Ok(Some(hub_field))
            );
            assert_eq!(
                map_field("openai_chat", hub_field, V3TableDirection::Outbound),
                Ok(Some(protocol_field))
            );
        }
        assert_eq!(
            map_field("gemini", "temperature", V3TableDirection::Inbound),
            Ok(Some("temperature"))
        );
        assert_eq!(
            map_field("gemini", "top_p", V3TableDirection::Outbound),
            Ok(Some("topP"))
        );
        assert_eq!(
            map_field("openai_chat", "unknown_field", V3TableDirection::Inbound),
            Ok(None)
        );
    }

    #[test]
    fn role_part_and_tool_choice_rows_match_runtime_contract() {
        assert_eq!(
            map_value(
                V3TableKind::Role,
                "gemini",
                "model",
                V3TableDirection::Inbound
            ),
            Ok(Some("assistant"))
        );
        assert_eq!(
            map_value(
                V3TableKind::PartType,
                "responses",
                "text",
                V3TableDirection::Outbound
            ),
            Ok(Some("output_text"))
        );
        assert_eq!(
            map_value(
                V3TableKind::ToolChoice,
                "gemini",
                "required",
                V3TableDirection::Outbound
            ),
            Ok(Some("ANY"))
        );
        assert_eq!(
            map_value(
                V3TableKind::ToolChoice,
                "responses",
                "function",
                V3TableDirection::Inbound
            ),
            Ok(Some("tool"))
        );
        assert_eq!(
            map_value(
                V3TableKind::ProviderResponseEvent,
                "responses",
                "codex.rate_limits",
                V3TableDirection::Inbound
            ),
            Ok(Some("provider_owned_codex_rate_limits"))
        );
    }
}
