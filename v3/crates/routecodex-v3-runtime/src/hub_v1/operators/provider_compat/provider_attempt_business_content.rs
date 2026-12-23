use serde_json::Value;
use std::sync::LazyLock;

use super::provider_sse_json_codec::has_non_empty_string;
use super::V3HubProviderWireProtocol;
use futures_util::StreamExt;
use routecodex_v3_config::table_fsm::{decide_one, DecisionError};

// @table:decisions object=GeminiKnownBusinessPartFields module=provider-compat-business-content
const GEMINI_KNOWN_BUSINESS_PART_FIELDS: &[(&str, bool)] = &[
    ("text", true),
    ("functionCall", true),
    ("inlineData", true),
    ("executableCode", true),
    ("codeExecutionResult", true),
    ("thought", true),
    ("thoughtSignature", true),
    ("type", true),
];
// @table:decisions object=ResponsesCompactItemFailureStatuses module=provider-compat-business-content
const RESPONSES_COMPACT_ITEM_FAILURE_STATUSES: &[(&str, bool)] = &[
    ("failed", true),
    ("incomplete", true),
    ("in_progress", true),
    ("cancelled", true),
];

// @table:decisions object=ProviderDeliverableTerminalReason module=provider-compat
const PROVIDER_DELIVERABLE_TERMINAL_REASON_TABLE: &[(V3HubProviderWireProtocol, &str, bool)] = &[
    (V3HubProviderWireProtocol::Responses, "content_filter", true),
    (
        V3HubProviderWireProtocol::Responses,
        "max_output_tokens",
        true,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        "content_filter",
        true,
    ),
    (V3HubProviderWireProtocol::OpenAiChat, "length", true),
    (V3HubProviderWireProtocol::OpenAiChat, "max_tokens", true),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        "max_output_tokens",
        true,
    ),
    (V3HubProviderWireProtocol::Anthropic, "refusal", true),
    (V3HubProviderWireProtocol::Anthropic, "max_tokens", true),
];

fn is_deliverable_provider_terminal_reason(
    protocol: V3HubProviderWireProtocol,
    reason: Option<&str>,
) -> bool {
    let Some(reason) = reason else {
        return false;
    };
    match decide_one(
        PROVIDER_DELIVERABLE_TERMINAL_REASON_TABLE,
        |&(row_protocol, row_reason, _)| row_protocol == protocol && row_reason == reason,
        |&(_, _, deliverable)| deliverable,
    ) {
        Ok(deliverable) => deliverable,
        Err(DecisionError::NoMatch) => false,
        Err(DecisionError::Ambiguous) => {
            unreachable!("ProviderDeliverableTerminalReason table rows must be mutually exclusive")
        }
    }
}

static VISIBLE_TEXT_PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"[^\p{White_Space}\p{Cc}\p{Default_Ignorable_Code_Point}]")
        .expect("visible-text Unicode property expression must compile")
});

fn has_visible_text(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| VISIBLE_TEXT_PATTERN.is_match(text))
}

pub(super) fn observe_v3_provider_sse(
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    observation: super::V3RuntimeStreamObservation,
    protocol: V3HubProviderWireProtocol,
    request_id: String,
    provider_id: String,
) -> routecodex_v3_provider_responses::V3ProviderSseStream {
    let mut decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    Box::pin(stream.map(move |item| {
        if let Ok(chunk) = &item {
            if let Err(error) = observation.record_provider_raw_sse_chunk(chunk) {
                if let Err(receipt_error) = observation.record_observation_error(&format!(
                    "provider_raw_sse_observation_failed: {error}"
                )) {
                    eprintln!("V3 runtime observation failure could not be recorded: {receipt_error}; original: {error}");
                }
            }
            let facts = (|| -> Result<(), String> {
                let frames = decoder.push(routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(chunk))
                    .map_err(|error| error.to_string())?;
                for frame in frames {
                    if super::is_v3_provider_sse_transport_keepalive_frame(frame.frame().fields()) {
                        continue;
                    }
                    let data = super::normalize_v3_provider_sse_json_data_for_event_name(protocol, frame.frame().fields())?;
                    if let Some(event) = super::parse_v3_provider_sse_json_data(&data)? {
                        observation.record_provider_business_content(
                            v3_provider_event_has_deliverable_business_content(protocol, &event),
                        )?;
                    }
                }
                Ok(())
            })();
            if let Err(reason) = facts {
                return Err(routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
                    request_id: request_id.clone(), provider_id: provider_id.clone(),
                    reason,
                });
            }
        }
        item
    }))
}

/// Shared "complete provider attempt carries deliverable business content"
/// judgment for the Relay and Direct success-acceptance boundaries.
///
/// This is the single owner of the empty-attempt classification. It reads the
/// fully materialized canonical provider response (already accumulated for the
/// whole attempt) and returns `true` when the attempt carries visible text, a tool
/// call, refusal, audio, a legal `content_filter` terminal, an explicit
/// output-cap truncation terminal (`length` / `max_tokens` / `max_output_tokens`),
/// or another representable business output. Envelope-only fields (`id`, `model`,
/// `role`, `status`, `usage`, empty containers, a plain `end_turn` or `stop`) do
/// not count. Reasoning is preserved alongside results and on explicit
/// output-cap truncation terminals, but cannot authorize a normal terminal alone.
///
/// Each protocol supplies business facts. Missing output containers and
/// envelope-only objects do not establish a business result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderAttemptAdapterKind {
    Responses,
    OpenAiChat,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderEventAdapterKind {
    Responses,
    Anthropic,
    OpenAiChat,
    Gemini,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderEmptySummaryKind {
    Responses,
    Anthropic,
    OpenAiChat,
    Gemini,
}

type ProviderBusinessContentHandlerRow = (
    V3HubProviderWireProtocol,
    ProviderAttemptAdapterKind,
    ProviderEventAdapterKind,
    ProviderEmptySummaryKind,
);

fn v3_responses_event_has_deliverable_business_content(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("response.output_text.delta" | "response.refusal.delta") => {
            has_visible_text(event.get("delta"))
        }
        Some("response.output_text.done") => has_visible_text(event.get("text")),
        Some("response.output_item.added" | "response.output_item.done") => event
            .get("item")
            .is_some_and(v3_responses_output_item_has_deliverable_content),
        Some("response.content_part.added" | "response.content_part.done") => {
            event.get("part").is_some_and(business_part_has_content)
        }
        Some("response.completed" | "response.incomplete" | "response.done") => event
            .get("response")
            .is_some_and(v3_responses_attempt_has_deliverable_business_content),
        _ => false,
    }
}

fn v3_anthropic_event_has_deliverable_business_content(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("message_start") => event
            .get("message")
            .is_some_and(v3_anthropic_message_has_deliverable_business_content),
        Some("content_block_start") => event
            .get("content_block")
            .is_some_and(v3_anthropic_content_block_has_deliverable_content),
        Some("content_block_delta") => event.get("delta").is_some_and(|delta| {
            has_visible_text(delta.get("text"))
                || has_non_empty_string(delta.get("partial_json"))
                || delta.get("citation").is_some()
        }),
        Some("message_delta") => event
            .get("delta")
            .is_some_and(anthropic_deliverable_terminal),
        _ => false,
    }
}

fn v3_openai_chat_event_has_deliverable_business_content(event: &Value) -> bool {
    event
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                is_deliverable_provider_terminal_reason(
                    V3HubProviderWireProtocol::OpenAiChat,
                    choice.get("finish_reason").and_then(Value::as_str),
                ) || choice
                    .get("delta")
                    .is_some_and(v3_openai_chat_message_has_deliverable_content)
            })
        })
}

// @table:decisions object=ProviderBusinessContentHandler module=provider-compat
const PROVIDER_BUSINESS_CONTENT_HANDLERS: &[ProviderBusinessContentHandlerRow] = &[
    // The Anthropic materializer already projects the complete message to a
    // canonical Responses response, so it shares the Responses attempt adapter.
    (
        V3HubProviderWireProtocol::Responses,
        ProviderAttemptAdapterKind::Responses,
        ProviderEventAdapterKind::Responses,
        ProviderEmptySummaryKind::Responses,
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        ProviderAttemptAdapterKind::Responses,
        ProviderEventAdapterKind::Anthropic,
        ProviderEmptySummaryKind::Anthropic,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        ProviderAttemptAdapterKind::OpenAiChat,
        ProviderEventAdapterKind::OpenAiChat,
        ProviderEmptySummaryKind::OpenAiChat,
    ),
    // Gemini is a real provider protocol on the Relay/Direct JSON and Direct
    // SSE boundaries, so it is judged from the Gemini codec facts rather than
    // a blanket "always deliverable".
    (
        V3HubProviderWireProtocol::Gemini,
        ProviderAttemptAdapterKind::Gemini,
        ProviderEventAdapterKind::Gemini,
        ProviderEmptySummaryKind::Gemini,
    ),
];

fn provider_business_content_handler(
    protocol: V3HubProviderWireProtocol,
) -> ProviderBusinessContentHandlerRow {
    *routecodex_v3_config::table_fsm::select(PROVIDER_BUSINESS_CONTENT_HANDLERS, |row| {
        row.0 == protocol
    })
    .expect("provider business content handler table must cover every provider wire protocol")
}

fn provider_attempt_adapter_accepts(kind: ProviderAttemptAdapterKind, response: &Value) -> bool {
    match kind {
        ProviderAttemptAdapterKind::Responses => {
            v3_responses_attempt_has_deliverable_business_content(response)
        }
        ProviderAttemptAdapterKind::OpenAiChat => {
            v3_openai_chat_attempt_has_deliverable_business_content(response)
        }
        ProviderAttemptAdapterKind::Gemini => {
            v3_gemini_attempt_has_deliverable_business_content(response)
        }
    }
}

fn provider_event_adapter_accepts(kind: ProviderEventAdapterKind, event: &Value) -> bool {
    match kind {
        ProviderEventAdapterKind::Responses => {
            v3_responses_event_has_deliverable_business_content(event)
        }
        ProviderEventAdapterKind::Anthropic => {
            v3_anthropic_event_has_deliverable_business_content(event)
        }
        ProviderEventAdapterKind::OpenAiChat => {
            v3_openai_chat_event_has_deliverable_business_content(event)
        }
        ProviderEventAdapterKind::Gemini => {
            v3_gemini_attempt_has_deliverable_business_content(event)
        }
    }
}

fn summarize_empty_provider_payload(kind: ProviderEmptySummaryKind, response: &Value) -> String {
    match kind {
        ProviderEmptySummaryKind::Responses => summarize_empty_responses_payload(response),
        ProviderEmptySummaryKind::Anthropic => summarize_empty_anthropic_payload(response),
        ProviderEmptySummaryKind::OpenAiChat => summarize_empty_openai_chat_payload(response),
        ProviderEmptySummaryKind::Gemini => summarize_empty_gemini_payload(response),
    }
}

/// The projected shape of an Anthropic `stop_reason=max_tokens` message. The
/// projection consumes the native `stop_reason`, so a zero-content output-cap
/// truncation reaches the admission boundary as a canonical Responses body with
/// `incomplete_details.reason=max_output_tokens` and an empty `output`. Only
/// `V3AnthropicTerminalKind::MaxTokens` produces that reason, i.e. the provider
/// itself declared the cap, so the truncation stays deliverable even when no
/// token was emitted before the cap. A Responses-origin `max_output_tokens`
/// attempt keeps the payload requirement, because there the reason alone is not
/// proof that the model produced anything.
fn v3_anthropic_projected_output_cap_truncation(response: &Value) -> bool {
    response.get("stop_reason").is_none()
        && v3_responses_incomplete_reason(response) == Some("max_output_tokens")
}

/// Admission that keeps the source protocol's terminal witness when a native
/// provider attempt has already been projected into the canonical Responses
/// shape. The projection consumes the Anthropic `stop_reason`, so judging the
/// projected body as a Responses attempt would lose the fact that the provider
/// declared an output cap.
pub(crate) fn v3_provider_attempt_has_deliverable_business_content_for_source(
    source_protocol: V3HubProviderWireProtocol,
    semantic_protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    v3_provider_attempt_has_deliverable_business_content(semantic_protocol, response)
        || (source_protocol == V3HubProviderWireProtocol::Anthropic
            && semantic_protocol == V3HubProviderWireProtocol::Responses
            && v3_anthropic_projected_output_cap_truncation(response))
}

pub(crate) fn v3_provider_attempt_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    provider_attempt_adapter_accepts(provider_business_content_handler(protocol).1, response)
}

/// Gemini business content lives in `candidates[].content.parts[]`. This mirrors
/// the Gemini codec's own `has_output` facts (`text`, `functionCall`,
/// `inlineData`, `executableCode`, `codeExecutionResult`). Explicit provider
/// filtering is also a business result; usage alone is not.
pub(crate) fn v3_gemini_prompt_feedback_is_terminal(response: &Value) -> bool {
    super::gemini_terminal_semantics::prompt_block_reason(response).is_some()
}

/// The declared Gemini `finishReason` values that mean the provider filtered
/// the candidate. The terminal interpreter owns the filter-reason set, shared
/// by the business-content judgment and the response codec.
pub(crate) fn v3_gemini_candidate_finish_reason_is_filter(finish_reason: Option<&str>) -> bool {
    super::gemini_terminal_semantics::candidate_finish_reason_is_filter(finish_reason)
}

pub(crate) fn v3_gemini_attempt_has_deliverable_business_content(response: &Value) -> bool {
    if v3_gemini_prompt_feedback_is_terminal(response) {
        return true;
    }
    let Some(candidates) = response.get("candidates").and_then(Value::as_array) else {
        return false;
    };
    candidates.iter().any(|candidate| {
        super::gemini_terminal_semantics::candidate_finish_reason_has_business_outcome(
            candidate.get("finishReason").and_then(Value::as_str),
        ) || candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .is_some_and(|parts| parts.iter().any(v3_gemini_part_has_deliverable_content))
    })
}

fn v3_gemini_part_has_deliverable_content(part: &Value) -> bool {
    (part.get("thought").and_then(Value::as_bool) != Some(true)
        && has_visible_text(part.get("text")))
        || part
            .get("functionCall")
            .and_then(Value::as_object)
            .is_some_and(|call| !call.is_empty())
        || part
            .get("inlineData")
            .and_then(Value::as_object)
            .is_some_and(|data| !data.is_empty())
        || part
            .get("executableCode")
            .and_then(Value::as_object)
            .is_some_and(|code| !code.is_empty())
        || part
            .get("codeExecutionResult")
            .and_then(Value::as_object)
            .is_some_and(|result| !result.is_empty())
        || part.as_object().is_some_and(|row| {
            row.iter().any(|(key, value)| {
                !routecodex_v3_config::table_fsm::contains_key(
                    GEMINI_KNOWN_BUSINESS_PART_FIELDS,
                    key.as_str(),
                ) && opaque_gemini_value_has_content(value)
            })
        })
}

fn opaque_gemini_value_has_content(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(values) => values.iter().any(opaque_gemini_value_has_content),
        Value::Object(row) => row.values().any(opaque_gemini_value_has_content),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

/// Typed internal 502 for a complete provider attempt with no deliverable
/// business content. It is classified by the Error chain (Error01-06) and the
/// existing candidate policy; it is never projected to the model client.
pub(crate) fn empty_provider_attempt_failure(
    protocol: V3HubProviderWireProtocol,
) -> crate::hub_v1::V3ResponsesRelayRuntimeError {
    empty_provider_attempt_failure_with_response(protocol, None)
}

pub(crate) fn empty_provider_attempt_failure_with_response(
    protocol: V3HubProviderWireProtocol,
    response: Option<&Value>,
) -> crate::hub_v1::V3ResponsesRelayRuntimeError {
    let summary = response
        .map(|value| summarize_empty_provider_attempt(protocol, value))
        .unwrap_or_default();
    crate::hub_v1::V3ResponsesRelayRuntimeError::ProviderResponseSemanticFailure {
        status: 502,
        code: "provider_response_empty".to_string(),
        message: format!(
            "provider returned a complete {protocol:?} response with no deliverable business content{summary}"
        ),
    }
}

pub(crate) fn summarize_empty_provider_attempt(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> String {
    summarize_empty_provider_payload(provider_business_content_handler(protocol).3, response)
}

fn summarize_empty_openai_chat_payload(response: &Value) -> String {
    let choices = response.get("choices").and_then(Value::as_array);
    let choice_count = choices.map(|c| c.len()).unwrap_or(0);
    let mut finish_reasons = Vec::new();
    let mut content_chars = 0usize;
    let mut reasoning_chars = 0usize;
    let mut tool_calls = 0usize;
    if let Some(choices) = choices {
        for choice in choices {
            if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                finish_reasons.push(reason);
            }
            if let Some(msg) = choice.get("message") {
                if let Some(text) = msg.get("content").and_then(Value::as_str) {
                    content_chars += text.chars().count();
                }
                for key in ["reasoning_content", "reasoning", "reasoning_text"] {
                    if let Some(text) = msg.get(key).and_then(Value::as_str) {
                        reasoning_chars += text.chars().count();
                    }
                }
                if let Some(calls) = msg.get("tool_calls").and_then(Value::as_array) {
                    tool_calls += calls.len();
                }
            }
        }
    }
    let reasons = if finish_reasons.is_empty() {
        "none".to_string()
    } else {
        finish_reasons.join(",")
    };
    format!(
        " (choices={choice_count} finish_reason={reasons} content_chars={content_chars} reasoning_chars={reasoning_chars} tool_calls={tool_calls})"
    )
}

fn summarize_empty_anthropic_payload(response: &Value) -> String {
    if response.get("content").is_some() && response.get("output").is_none() {
        let stop_reason = response
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("none");
        let blocks = response.get("content").and_then(Value::as_array);
        let block_count = blocks.map(|b| b.len()).unwrap_or(0);
        let mut block_types = Vec::new();
        let mut thinking_chars = 0usize;
        if let Some(blocks) = blocks {
            for block in blocks {
                let block_type = block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                block_types.push(block_type);
                if block_type == "thinking" {
                    if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                        thinking_chars += text.chars().count();
                    }
                }
            }
        }
        let types = if block_types.is_empty() {
            "none".to_string()
        } else {
            block_types.join(",")
        };
        format!(
            " (stop_reason={stop_reason} content_blocks={block_count} block_types={types} thinking_chars={thinking_chars})"
        )
    } else {
        summarize_empty_responses_payload(response)
    }
}

fn summarize_empty_gemini_payload(_response: &Value) -> String {
    String::new()
}

fn summarize_empty_responses_payload(response: &Value) -> String {
    let payload = response.get("response").unwrap_or(response);
    let status = payload
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("none");
    let incomplete_reason = payload
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
        .unwrap_or("none");
    let output = payload.get("output").and_then(Value::as_array);
    let output_count = output.map(|items| items.len()).unwrap_or(0);
    let mut item_types = Vec::new();
    let mut reasoning_chars = 0usize;
    if let Some(output) = output {
        for item in output {
            let item_type = item
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            item_types.push(item_type);
            if item_type == "reasoning" {
                for key in ["summary", "content"] {
                    if let Some(parts) = item.get(key).and_then(Value::as_array) {
                        for part in parts {
                            if let Some(text) = part.get("text").and_then(Value::as_str) {
                                reasoning_chars += text.chars().count();
                            }
                        }
                    }
                }
            }
        }
    }
    let types = if item_types.is_empty() {
        "none".to_string()
    } else {
        item_types.join(",")
    };
    format!(
        " (status={status} incomplete_reason={incomplete_reason} output_items={output_count} item_types={types} reasoning_chars={reasoning_chars})"
    )
}

/// Complete-attempt judgment for a buffered provider JSON body on the Direct
/// path. Unlike the Relay materializer, Direct does not project the Anthropic
/// Messages object into the canonical Responses shape before admission, so the
/// raw Anthropic shape is accepted here as well. Responses and Chat share the
/// canonical adapters used by Relay.
pub(crate) fn v3_provider_json_attempt_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    if protocol == V3HubProviderWireProtocol::OpenAiImages {
        return response
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
    }
    if protocol == V3HubProviderWireProtocol::Anthropic {
        if response.get("content").is_some() && response.get("output").is_none() {
            return v3_anthropic_message_has_deliverable_business_content(response);
        }
        // The Relay materializer projects the Anthropic message into the
        // canonical Responses shape before admission, which consumes the native
        // `stop_reason`. Judging that projected body with the Anthropic adapter
        // would look for `content`, find none, and reselect a real
        // provider-declared output-cap truncation as an empty attempt.
        if v3_anthropic_projected_output_cap_truncation(response) {
            return true;
        }
    }
    v3_provider_attempt_has_deliverable_business_content(protocol, response)
}

/// Source-aware variant of the JSON admission judge. The Relay materializer
/// projects a native Anthropic message into the canonical Responses shape before
/// this boundary, which replaces `semantic_protocol` with `Responses` and
/// consumes the native `stop_reason`. A boundary that still knows the source wire
/// protocol keeps a provider-declared output-cap truncation deliverable instead
/// of reselecting it as an empty attempt.
pub(crate) fn v3_provider_json_attempt_has_deliverable_business_content_for_source(
    source_protocol: V3HubProviderWireProtocol,
    semantic_protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    v3_provider_json_attempt_has_deliverable_business_content(semantic_protocol, response)
        || (source_protocol == V3HubProviderWireProtocol::Anthropic
            && semantic_protocol == V3HubProviderWireProtocol::Responses
            && v3_anthropic_projected_output_cap_truncation(response))
}

/// Business facts from a single validated provider event. The attempt owner
/// accumulates these monotonically, without retaining a second payload copy.
pub(crate) fn v3_provider_event_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    event: &Value,
) -> bool {
    provider_event_adapter_accepts(provider_business_content_handler(protocol).2, event)
}

fn anthropic_deliverable_terminal(message: &Value) -> bool {
    is_deliverable_provider_terminal_reason(
        V3HubProviderWireProtocol::Anthropic,
        message.get("stop_reason").and_then(Value::as_str),
    ) || message
        .pointer("/stop_details/type")
        .and_then(Value::as_str)
        == Some("refusal")
}

fn v3_anthropic_message_has_deliverable_business_content(message: &Value) -> bool {
    if anthropic_deliverable_terminal(message) {
        return true;
    }
    match message.get("content").and_then(Value::as_array) {
        Some(content) => content
            .iter()
            .any(v3_anthropic_content_block_has_deliverable_content),
        None => false,
    }
}

fn v3_anthropic_content_block_has_deliverable_content(block: &Value) -> bool {
    match block.get("type").and_then(Value::as_str) {
        Some("text") => block
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| VISIBLE_TEXT_PATTERN.is_match(text)),
        Some("tool_use") => true,
        Some("thinking" | "redacted_thinking") => false,
        // Image, document, server-tool, or an unmodeled block type is a
        // business payload; keep it deliverable rather than fabricate a 502.
        Some(_) => true,
        None => false,
    }
}

/// True when the text carries at least one character a client can display.
/// This is the same visibility judgment the complete-attempt business content
/// facts use, exposed so the Direct first-frame commit gate cannot drift from
/// the blank/invisible-final contract.
pub(crate) fn v3_text_has_visible_content(text: &str) -> bool {
    VISIBLE_TEXT_PATTERN.is_match(text)
}

/// Complete post-governance facts. Reasoning is preserved but cannot authorize
/// success without a visible body or another independent result.
#[derive(Default)]
pub(crate) struct V3ProviderAttemptBusinessContent {
    visible_text: bool,
    /// Reasoning is preserved but cannot authorize a normal terminal alone. It
    /// is still provider payload, so an explicit output-cap truncation may
    /// deliver it; the attempt owner records it from events as well, because a
    /// reasoning delta never rewrites the materialized terminal `response`.
    reasoning_payload: bool,
    independent_result: bool,
}

impl V3ProviderAttemptBusinessContent {
    fn text(&mut self, value: Option<&Value>) {
        if let Some(text) = value.and_then(Value::as_str) {
            self.visible_text |= VISIBLE_TEXT_PATTERN.is_match(text);
        } else if value.is_some_and(|value| !value.is_null()) {
            // Representable structured model content stays opaque business.
            self.independent_result = true;
        }
    }

    fn part(&mut self, part: &Value) {
        if part.get("thought").and_then(Value::as_bool) == Some(true) {
            self.independent_result |= v3_gemini_part_has_deliverable_content(part);
            return;
        }
        match part.get("type").and_then(Value::as_str) {
            Some("text" | "output_text") => self.text(part.get("text")),
            Some("reasoning_text" | "summary_text") => self.reasoning_part(part),
            _ if part.is_string() => self.text(Some(part)),
            _ => self.independent_result |= business_part_has_content(part),
        }
    }

    fn reasoning_part(&mut self, part: &Value) {
        self.reasoning_payload |= has_visible_text(part.get("text"))
            || has_visible_text(part.get("summary_text"))
            || has_visible_text(part.get("reasoning_text"));
    }

    fn reasoning_item(&mut self, item: &Value) {
        for key in ["summary", "content"] {
            if let Some(parts) = item.get(key).and_then(Value::as_array) {
                for part in parts {
                    self.reasoning_part(part);
                }
            }
        }
        self.reasoning_payload |= has_visible_text(item.get("text"));
    }

    fn item(&mut self, item: &Value) {
        let business = v3_responses_output_item_has_deliverable_content(item);
        match item.get("type").and_then(Value::as_str) {
            Some("reasoning") => self.reasoning_item(item),
            Some("message") => {
                self.text(item.get("text"));
                if let Some(parts) = item.get("content").and_then(Value::as_array) {
                    for part in parts {
                        self.part(part);
                    }
                }
            }
            Some("output_text") => self.part(item),
            _ => self.independent_result |= business,
        }
    }

    fn response(&mut self, response: &Value) {
        // An output-cap truncation terminal means "the model produced partial
        // output and then hit the cap", so it only authorizes delivery when this
        // attempt really carried provider payload. A zero-content truncation is
        // still an empty attempt: it classifies as `provider_response_empty` and
        // reselects instead of committing an empty client body. Payload already
        // observed on earlier events counts, because a text or reasoning delta
        // never rewrites the materialized terminal `response`.
        let carried_payload =
            self.has_provider_payload() || attempt_carries_provider_payload(response);
        self.response_payload(response);
        let responses_terminal_reason = v3_responses_incomplete_reason(response);
        self.independent_result |= (is_deliverable_provider_terminal_reason(
            V3HubProviderWireProtocol::Responses,
            responses_terminal_reason,
        ) && (!responses_terminal_requires_payload(
            responses_terminal_reason,
        ) || carried_payload))
            || is_deliverable_provider_terminal_reason(
                V3HubProviderWireProtocol::Anthropic,
                response.get("stop_reason").and_then(Value::as_str),
            )
            || response
                .pointer("/stop_details/type")
                .and_then(Value::as_str)
                == Some("refusal")
            || response
                .get("gemini_candidate_outcomes")
                .and_then(Value::as_array)
                .is_some_and(|outcomes| {
                    outcomes.iter().any(|outcome| {
                    super::gemini_terminal_semantics::candidate_finish_reason_has_business_outcome(
                        outcome.get("finishReason").and_then(Value::as_str),
                    )
                })
                });
    }

    /// Payload carried by the response body itself, without any terminal-reason
    /// contribution.
    fn response_payload(&mut self, response: &Value) {
        self.text(response.get("output_text"));
        if let Some(output) = response.get("output").and_then(Value::as_array) {
            for item in output {
                self.item(item);
            }
        }
    }

    pub(crate) fn observe_event(&mut self, protocol: V3HubProviderWireProtocol, event: &Value) {
        if protocol != V3HubProviderWireProtocol::Responses {
            self.independent_result |=
                v3_provider_event_has_deliverable_business_content(protocol, event);
            return;
        }
        match event.get("type").and_then(Value::as_str) {
            Some("response.completed" | "response.incomplete" | "response.done") => {
                if let Some(response) = event.get("response") {
                    self.response(response);
                }
            }
            Some("response.output_item.added" | "response.output_item.done") => {
                if let Some(item) = event.get("item") {
                    self.item(item);
                }
            }
            Some("response.output_text.delta") => self.text(event.get("delta")),
            Some("response.output_text.done") => self.text(event.get("text")),
            Some(
                "response.reasoning_text.delta"
                | "response.reasoning_text.done"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_summary_text.done",
            ) => self.reasoning_part(event),
            Some("response.content_part.added" | "response.content_part.done") => {
                if let Some(part) = event.get("part") {
                    self.part(part);
                }
            }
            Some("response.refusal.delta" | "response.refusal.done") => {
                self.independent_result |= has_non_empty_string(event.get("delta"))
                    || has_non_empty_string(event.get("refusal"));
            }
            _ => {}
        }
    }

    pub(crate) fn has_deliverable_business_content(&self) -> bool {
        self.independent_result || self.visible_text
    }

    /// Payload this attempt already carried, regardless of terminal reason.
    /// Reasoning counts here but never in `has_deliverable_business_content`,
    /// so it can only ride an explicit output-cap truncation terminal.
    fn has_provider_payload(&self) -> bool {
        self.independent_result || self.visible_text || self.reasoning_payload
    }
}

fn v3_responses_attempt_has_deliverable_business_content(response: &Value) -> bool {
    let mut facts = V3ProviderAttemptBusinessContent::default();
    facts.response(response);
    facts.has_deliverable_business_content()
}

pub(crate) fn v3_responses_compact_summary_completed(response: &Value) -> bool {
    let usable = |item: &Value| {
        item["type"] != "refusal"
            && item["refusal"].is_null()
            && !item["status"].as_str().is_some_and(|status| {
                routecodex_v3_config::table_fsm::contains_key(
                    RESPONSES_COMPACT_ITEM_FAILURE_STATUSES,
                    status,
                )
            })
    };
    if response["status"] != "completed"
        || !response["incomplete_details"].is_null()
        || !usable(response)
    {
        return false;
    }
    let mut has_summary = has_visible_text(response.get("output_text"));
    if let Some(items) = response["output"].as_array() {
        for item in items {
            if !usable(item) {
                return false;
            }
            has_summary |= item["type"] == "output_text" && has_visible_text(item.get("text"));
            if let Some(parts) = item["content"].as_array() {
                for part in parts {
                    if !usable(part) {
                        return false;
                    }
                    has_summary |=
                        part["type"] == "output_text" && has_visible_text(part.get("text"));
                }
            }
        }
    }
    has_summary
}

pub(super) fn v3_responses_output_item_has_deliverable_content(item: &Value) -> bool {
    if let Some(text) = item.as_str() {
        return VISIBLE_TEXT_PATTERN.is_match(text);
    }
    match item.get("type").and_then(Value::as_str) {
        Some("message") => {
            has_non_empty_string(item.get("text"))
                || item
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| parts.iter().any(business_part_has_content))
        }
        Some("reasoning") => false,
        Some("output_text" | "refusal") => business_part_has_content(item),
        // Tool results and other typed output items are business objects. Their
        // argument validity belongs to the model/client correction flow.
        Some(_) => true,
        None => item.as_object().is_some_and(|object| {
            object.iter().any(|(field, value)| {
                // Membership only: repeated exclusions still exclude the field.
                // @table:decisions object=BusinessContentNonPayloadField module=provider-compat
                const BUSINESS_CONTENT_NON_PAYLOAD_FIELDS: &[(&str, bool)] = &[
                    ("id", true),
                    ("model", true),
                    ("object", true),
                    ("role", true),
                    ("status", true),
                    ("output_index", true),
                    ("metadata", true),
                    ("usage", true),
                ];
                routecodex_v3_config::table_fsm::ordered(
                    BUSINESS_CONTENT_NON_PAYLOAD_FIELDS,
                    |&(key, _)| key == field,
                )
                .is_none()
                    && match value {
                        Value::Null => false,
                        Value::String(text) => !text.is_empty(),
                        Value::Array(items) => !items.is_empty(),
                        Value::Object(fields) => !fields.is_empty(),
                        _ => true,
                    }
            })
        }),
    }
}

fn business_part_has_content(part: &Value) -> bool {
    if part.get("thought").and_then(Value::as_bool) == Some(true) {
        return v3_gemini_part_has_deliverable_content(part);
    }
    if let Some(text) = part.as_str() {
        return VISIBLE_TEXT_PATTERN.is_match(text);
    }
    match part.get("type").and_then(Value::as_str) {
        Some("text" | "output_text") => {
            let mut facts = V3ProviderAttemptBusinessContent::default();
            facts.text(part.get("text"));
            facts.has_deliverable_business_content()
        }
        Some("reasoning_text" | "summary_text") => false,
        Some("refusal") => part
            .get("refusal")
            .is_some_and(|value| !value.is_null() && value != ""),
        Some(_) => true,
        // Gemini and opaque extensions can retain untagged multimodal parts
        // in canonical Responses content. Their independent payload survives.
        None => v3_gemini_part_has_deliverable_content(part),
    }
}

fn v3_responses_incomplete_reason(response: &Value) -> Option<&str> {
    response
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
}

/// Whether the materialized terminal `response` body itself carries provider
/// payload (business output or preserved reasoning). Event-only accumulation is
/// handled by `V3ProviderAttemptBusinessContent`, because text and reasoning
/// deltas never rewrite this body.
fn attempt_carries_provider_payload(response: &Value) -> bool {
    let mut facts = V3ProviderAttemptBusinessContent::default();
    facts.response_payload(response);
    facts.has_provider_payload()
}

/// The Responses output-cap terminal only authorizes delivery when the attempt
/// carried provider payload; every other deliverable terminal keeps its own
/// unconditional semantics.
fn responses_terminal_requires_payload(reason: Option<&str>) -> bool {
    reason == Some("max_output_tokens")
}

fn v3_openai_chat_attempt_has_deliverable_business_content(response: &Value) -> bool {
    let Some(choices) = response.get("choices").and_then(Value::as_array) else {
        return false;
    };
    choices.iter().any(|choice| {
        is_deliverable_provider_terminal_reason(
            V3HubProviderWireProtocol::OpenAiChat,
            choice.get("finish_reason").and_then(Value::as_str),
        ) || v3_openai_chat_choice_has_deliverable_content(choice)
    })
}

fn v3_openai_chat_choice_has_deliverable_content(choice: &Value) -> bool {
    let Some(message) = choice.get("message") else {
        return false;
    };
    v3_openai_chat_message_has_deliverable_content(message)
}

fn v3_openai_chat_message_has_deliverable_content(message: &Value) -> bool {
    if has_visible_text(message.get("content")) || has_non_empty_string(message.get("refusal")) {
        return true;
    }
    if message.get("audio").is_some_and(|audio| !audio.is_null()) {
        return true;
    }
    if message
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|tool_calls| !tool_calls.is_empty())
    {
        return true;
    }
    if message
        .get("function_call")
        .is_some_and(|call| !call.is_null())
    {
        return true;
    }
    // Multimodal content parts carry business content beyond plain text.
    if let Some(parts) = message.get("content").and_then(Value::as_array) {
        return parts.iter().any(business_part_has_content);
    }
    false
}

#[cfg(test)]
mod provider_attempt_business_content_tests {
    use super::*;

    #[test]
    fn issuee63d2f2_anthropic_event_facts_distinguish_text_from_tool_arguments() {
        for text in ["   ", "\u{200b}"] {
            assert!(!v3_provider_event_has_deliverable_business_content(
                V3HubProviderWireProtocol::Anthropic,
                &serde_json::json!({"type":"content_block_delta","delta":{"type":"text_delta","text":text}}),
            ));
        }
        for delta in [
            serde_json::json!({"type":"text_delta","text":"visible"}),
            serde_json::json!({"type":"input_json_delta","partial_json":" "}),
        ] {
            assert!(v3_provider_event_has_deliverable_business_content(
                V3HubProviderWireProtocol::Anthropic,
                &serde_json::json!({"type":"content_block_delta","delta":delta}),
            ));
        }
    }

    fn deliverable(protocol: V3HubProviderWireProtocol, data: &str) -> bool {
        let value: Value = serde_json::from_str(data).expect("fixture must be JSON");
        v3_provider_attempt_has_deliverable_business_content(protocol, &value)
    }

    #[test]
    fn untyped_responses_metadata_is_not_a_business_result_but_opaque_content_is() {
        let protocol = V3HubProviderWireProtocol::Responses;
        for (item, expected) in [
            (serde_json::json!({"metadata":{"trace":"sample"}}), false),
            (
                serde_json::json!({"id":"opaque","usage":{"tokens":1},"role":"assistant","status":"done","output_index":0}),
                false,
            ),
            (
                serde_json::json!({"metadata":{"trace":"sample"},"extension":{"result":42}}),
                true,
            ),
        ] {
            let response = serde_json::json!({"status":"completed","output":[item]});
            assert_eq!(
                v3_provider_attempt_has_deliverable_business_content(protocol, &response),
                expected,
                "{response}"
            );
            let event = serde_json::json!({"type":"response.output_item.done","item":item});
            let mut facts = V3ProviderAttemptBusinessContent::default();
            facts.observe_event(protocol, &event);
            assert_eq!(
                facts.has_deliverable_business_content(),
                expected,
                "{event}"
            );
        }
    }

    #[test]
    fn shared_predicate_reads_complete_attempt_business_content() {
        // Responses: an accumulated text carrier or output item is deliverable,
        // a legal content_filter terminal is deliverable, and an empty output is
        // empty. A shape without the canonical output array is not the empty
        // shape and is left deliverable.
        assert!(!deliverable(
            V3HubProviderWireProtocol::Responses,
            r#"{"id":"resp_empty","status":"completed","output":[]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Responses,
            r#"{"id":"resp_text","status":"completed","output_text":"hi"}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Responses,
            r#"{"id":"resp_call","status":"completed","output":[{"type":"function_call","call_id":"c1","name":"lookup","arguments":"{}"}]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Responses,
            r#"{"id":"resp_filter","status":"incomplete","incomplete_details":{"reason":"content_filter"},"output":[]}"#
        ));
        assert!(!deliverable(
            V3HubProviderWireProtocol::Responses,
            r#"{"id":"resp_shell","status":"completed"}"#
        ));

        // OpenAI Chat: content_filter and tool_calls are deliverable; an empty
        // stop choice is empty.
        assert!(!deliverable(
            V3HubProviderWireProtocol::OpenAiChat,
            r#"{"choices":[{"message":{"role":"assistant","content":""},"finish_reason":"stop"}]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::OpenAiChat,
            r#"{"choices":[{"message":{"role":"assistant","content":""},"finish_reason":"content_filter"}]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::OpenAiChat,
            r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"lookup","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#
        ));

        // Anthropic shares the Responses adapter because the relay materializer
        // already projects the complete message to the canonical Responses shape.
        assert!(!deliverable(
            V3HubProviderWireProtocol::Anthropic,
            r#"{"id":"msg_empty","status":"completed","output":[]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Anthropic,
            r#"{"id":"msg_text","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"done"}]}]}"#
        ));

        // Gemini: a business part is deliverable; empty parts are empty; a
        // non-canonical shape is left deliverable.
        assert!(!deliverable(
            V3HubProviderWireProtocol::Gemini,
            r#"{"candidates":[{"content":{"role":"model","parts":[]},"finishReason":"STOP"}]}"#
        ));
        assert!(!deliverable(
            V3HubProviderWireProtocol::Gemini,
            r#"{"candidates":[]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Gemini,
            r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"hi"}]},"finishReason":"STOP"}]}"#
        ));
        assert!(deliverable(
            V3HubProviderWireProtocol::Gemini,
            r#"{"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"name":"lookup","args":{}}}]},"finishReason":"STOP"}]}"#
        ));
        assert!(!deliverable(
            V3HubProviderWireProtocol::Gemini,
            r#"{"usageMetadata":{"totalTokenCount":0}}"#
        ));
    }

    #[test]
    fn anthropic_raw_json_boundary_distinguishes_empty_from_business() {
        // The Direct JSON boundary accepts the raw Anthropic Messages shape
        // before canonicalization, so it must apply the same empty judgment.
        let empty: Value = serde_json::from_str(
            r#"{"id":"m","type":"message","content":[],"stop_reason":"end_turn"}"#,
        )
        .unwrap();
        assert!(!v3_provider_json_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Anthropic,
            &empty
        ));
        let text: Value = serde_json::from_str(
            r#"{"id":"m","type":"message","content":[{"type":"text","text":"done"}],"stop_reason":"end_turn"}"#,
        )
        .unwrap();
        assert!(v3_provider_json_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Anthropic,
            &text
        ));
    }

    #[test]
    fn empty_provider_attempt_failure_includes_openai_chat_shape_summary() {
        let body = serde_json::json!({
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "reasoning_content": "thinking only"
                }
            }]
        });
        let err = empty_provider_attempt_failure_with_response(
            V3HubProviderWireProtocol::OpenAiChat,
            Some(&body),
        );
        let msg = err.to_string();
        assert!(msg.contains("no deliverable business content"), "{msg}");
        assert!(
            msg.contains(
                "choices=1 finish_reason=stop content_chars=0 reasoning_chars=13 tool_calls=0"
            ),
            "{msg}"
        );
    }

    #[test]
    fn empty_provider_attempt_failure_includes_responses_and_anthropic_shape_summaries() {
        let responses_body = serde_json::json!({
            "type": "response.completed",
            "response": {
                "status": "completed",
                "output": [{
                    "type": "reasoning",
                    "summary": [{"type": "summary_text", "text": "plan"}],
                    "content": [{"type": "reasoning_text", "text": "think"}]
                }]
            }
        });
        let responses_msg = empty_provider_attempt_failure_with_response(
            V3HubProviderWireProtocol::Responses,
            Some(&responses_body),
        )
        .to_string();
        assert!(
            responses_msg.contains(
                "status=completed incomplete_reason=none output_items=1 item_types=reasoning reasoning_chars=9"
            ),
            "{responses_msg}"
        );

        let anthropic_body = serde_json::json!({
            "type": "message",
            "stop_reason": "end_turn",
            "content": [{"type": "thinking", "thinking": "reason"}]
        });
        let anthropic_msg = empty_provider_attempt_failure_with_response(
            V3HubProviderWireProtocol::Anthropic,
            Some(&anthropic_body),
        )
        .to_string();
        assert!(
            anthropic_msg.contains(
                "stop_reason=end_turn content_blocks=1 block_types=thinking thinking_chars=6"
            ),
            "{anthropic_msg}"
        );
    }

    #[test]
    fn deliverable_terminal_table_admits_output_cap_truncation_and_rejects_normal_empty() {
        // OpenAI Chat: length / max_tokens / max_output_tokens are deliverable
        // even when only reasoning_content is present; stop remains empty.
        for reason in ["length", "max_tokens", "max_output_tokens"] {
            let body = serde_json::json!({
                "choices": [{
                    "index": 0,
                    "finish_reason": reason,
                    "message": {
                        "role": "assistant",
                        "content": "",
                        "reasoning_content": "thinking hard"
                    }
                }]
            });
            assert!(
                v3_provider_attempt_has_deliverable_business_content(
                    V3HubProviderWireProtocol::OpenAiChat,
                    &body,
                ),
                "OpenAiChat finish_reason={reason} must be deliverable"
            );
            let event = serde_json::json!({
                "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]
            });
            assert!(
                v3_provider_event_has_deliverable_business_content(
                    V3HubProviderWireProtocol::OpenAiChat,
                    &event,
                ),
                "OpenAiChat SSE finish_reason={reason} must be deliverable"
            );
        }
        let normal_stop = serde_json::json!({
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "reasoning_content": "thinking only"
                }
            }]
        });
        assert!(!v3_provider_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::OpenAiChat,
            &normal_stop,
        ));

        // Responses: incomplete/max_output_tokens is deliverable; completed reasoning-only is not.
        let responses_truncated = serde_json::json!({
            "id": "resp_cap",
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "plan"}]}]
        });
        assert!(v3_provider_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Responses,
            &responses_truncated,
        ));
        let responses_completed_empty = serde_json::json!({
            "id": "resp_done",
            "status": "completed",
            "output": [{"type": "reasoning", "summary": [{"type": "summary_text", "text": "plan"}]}]
        });
        assert!(!v3_provider_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Responses,
            &responses_completed_empty,
        ));

        // Anthropic: stop_reason=max_tokens is deliverable (JSON and SSE); end_turn thinking-only is not.
        let anthropic_truncated = serde_json::json!({
            "id": "msg_cap",
            "type": "message",
            "stop_reason": "max_tokens",
            "content": [{"type": "thinking", "thinking": "reason"}]
        });
        assert!(v3_provider_json_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Anthropic,
            &anthropic_truncated,
        ));
        let anthropic_delta = serde_json::json!({
            "type": "message_delta",
            "delta": {"stop_reason": "max_tokens"}
        });
        assert!(v3_provider_event_has_deliverable_business_content(
            V3HubProviderWireProtocol::Anthropic,
            &anthropic_delta,
        ));
        let anthropic_end_turn = serde_json::json!({
            "id": "msg_end",
            "type": "message",
            "stop_reason": "end_turn",
            "content": [{"type": "thinking", "thinking": "reason"}]
        });
        assert!(!v3_provider_json_attempt_has_deliverable_business_content(
            V3HubProviderWireProtocol::Anthropic,
            &anthropic_end_turn,
        ));
    }
}
