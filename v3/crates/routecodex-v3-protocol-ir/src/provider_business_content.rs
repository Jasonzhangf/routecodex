//! Provider attempt business-content judgment and empty-provider failure policy.
//!
//! This module owns the protocol-neutral rules deciding whether a complete
//! provider attempt carries deliverable business content, how provider events
//! accumulate business facts, and the human-readable summary attached to an
//! internal empty-provider 502. Runtime keeps provider transport/observation
//! scheduling and maps the protocol/error types into its own facade.

use crate::gemini_terminal_semantics::{
    candidate_finish_reason_has_business_outcome, candidate_finish_reason_is_filter,
    prompt_block_reason,
};
use crate::provider_sse_outcome::has_non_empty_string;
use routecodex_v3_config::table_fsm::{contains_key, decide_one, ordered, select, DecisionError};
use serde_json::Value;
use std::sync::LazyLock;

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
const RESPONSES_COMPACT_ITEM_FAILURE_STATUSES: &[(&str, bool)] = &[
    ("failed", true),
    ("incomplete", true),
    ("in_progress", true),
    ("cancelled", true),
];

/// Provider wire protocol families admitted by the business-content tables.
/// `OpenAiImages` keeps its JSON-only image-array admission semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderBusinessProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}

// @table:decisions object=ProviderDeliverableTerminalReason module=provider-compat
const PROVIDER_DELIVERABLE_TERMINAL_REASON_TABLE: &[(ProviderBusinessProtocol, &str, bool)] = &[
    (ProviderBusinessProtocol::Responses, "content_filter", true),
    (
        ProviderBusinessProtocol::Responses,
        "max_output_tokens",
        true,
    ),
    (ProviderBusinessProtocol::OpenAiChat, "content_filter", true),
    (ProviderBusinessProtocol::OpenAiChat, "length", true),
    (ProviderBusinessProtocol::OpenAiChat, "max_tokens", true),
    (
        ProviderBusinessProtocol::OpenAiChat,
        "max_output_tokens",
        true,
    ),
    (ProviderBusinessProtocol::Anthropic, "refusal", true),
    (ProviderBusinessProtocol::Anthropic, "max_tokens", true),
];

fn is_deliverable_provider_terminal_reason(
    protocol: ProviderBusinessProtocol,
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

/// True when the text carries at least one character a client can display.
pub fn has_visible_content(text: &str) -> bool {
    VISIBLE_TEXT_PATTERN.is_match(text)
}

type ProviderAttemptAdapter = fn(&Value) -> bool;
type ProviderEventAdapter = fn(&Value) -> bool;
type ProviderEmptySummary = fn(&Value) -> String;
type ProviderBusinessContentHandlerRow = (
    ProviderBusinessProtocol,
    ProviderAttemptAdapter,
    ProviderEventAdapter,
    ProviderEmptySummary,
);

fn responses_event_has_deliverable_business_content(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("response.output_text.delta" | "response.refusal.delta") => {
            has_visible_text(event.get("delta"))
        }
        Some("response.output_text.done") => has_visible_text(event.get("text")),
        Some("response.output_item.added" | "response.output_item.done") => event
            .get("item")
            .is_some_and(responses_output_item_has_deliverable_content),
        Some("response.content_part.added" | "response.content_part.done") => {
            event.get("part").is_some_and(business_part_has_content)
        }
        Some("response.completed" | "response.incomplete" | "response.done") => event
            .get("response")
            .is_some_and(responses_attempt_has_deliverable_business_content),
        _ => false,
    }
}

fn anthropic_event_has_deliverable_business_content(event: &Value) -> bool {
    match event.get("type").and_then(Value::as_str) {
        Some("message_start") => event
            .get("message")
            .is_some_and(anthropic_message_has_deliverable_business_content),
        Some("content_block_start") => event
            .get("content_block")
            .is_some_and(anthropic_content_block_has_deliverable_content),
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

fn openai_chat_event_has_deliverable_business_content(event: &Value) -> bool {
    event
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                is_deliverable_provider_terminal_reason(
                    ProviderBusinessProtocol::OpenAiChat,
                    choice.get("finish_reason").and_then(Value::as_str),
                ) || choice
                    .get("delta")
                    .is_some_and(openai_chat_message_has_deliverable_content)
            })
        })
}

// @table:decisions object=ProviderBusinessContentHandler module=provider-compat
const PROVIDER_BUSINESS_CONTENT_HANDLERS: &[ProviderBusinessContentHandlerRow] = &[
    // The Anthropic materializer already projects the complete message to a
    // canonical Responses response, so it shares the Responses attempt adapter.
    (
        ProviderBusinessProtocol::Responses,
        responses_attempt_has_deliverable_business_content,
        responses_event_has_deliverable_business_content,
        summarize_empty_responses_payload,
    ),
    (
        ProviderBusinessProtocol::Anthropic,
        responses_attempt_has_deliverable_business_content,
        anthropic_event_has_deliverable_business_content,
        summarize_empty_anthropic_payload,
    ),
    (
        ProviderBusinessProtocol::OpenAiChat,
        openai_chat_attempt_has_deliverable_business_content,
        openai_chat_event_has_deliverable_business_content,
        summarize_empty_openai_chat_payload,
    ),
    // Gemini is a real provider protocol on the Relay/Direct JSON and Direct
    // SSE boundaries, so it is judged from the Gemini codec facts rather than
    // a blanket "always deliverable".
    (
        ProviderBusinessProtocol::Gemini,
        gemini_attempt_has_deliverable_business_content,
        gemini_attempt_has_deliverable_business_content,
        summarize_empty_gemini_payload,
    ),
];

fn provider_business_content_handler(
    protocol: ProviderBusinessProtocol,
) -> ProviderBusinessContentHandlerRow {
    *select(PROVIDER_BUSINESS_CONTENT_HANDLERS, |row| row.0 == protocol)
        .expect("provider business content handler table must cover every provider wire protocol")
}

/// The projected shape of an Anthropic `stop_reason=max_tokens` message. The
/// projection consumes the native `stop_reason`, so a zero-content output-cap
/// truncation reaches the admission boundary as a canonical Responses body with
/// `incomplete_details.reason=max_output_tokens` and an empty `output`. Only
/// the provider itself declaring the cap produces that reason, so the
/// truncation stays deliverable even when no token was emitted before the cap.
/// A Responses-origin `max_output_tokens` attempt keeps the payload
/// requirement, because there the reason alone is not proof that the model
/// produced anything.
fn anthropic_projected_output_cap_truncation(response: &Value) -> bool {
    response.get("stop_reason").is_none()
        && responses_incomplete_reason(response) == Some("max_output_tokens")
}

/// Admission that keeps the source protocol's terminal witness when a native
/// provider attempt has already been projected into the canonical Responses
/// shape.
pub fn provider_attempt_has_deliverable_business_content_for_source(
    source_protocol: ProviderBusinessProtocol,
    semantic_protocol: ProviderBusinessProtocol,
    response: &Value,
) -> bool {
    provider_attempt_has_deliverable_business_content(semantic_protocol, response)
        || (source_protocol == ProviderBusinessProtocol::Anthropic
            && semantic_protocol == ProviderBusinessProtocol::Responses
            && anthropic_projected_output_cap_truncation(response))
}

pub fn provider_attempt_has_deliverable_business_content(
    protocol: ProviderBusinessProtocol,
    response: &Value,
) -> bool {
    (provider_business_content_handler(protocol).1)(response)
}

/// Gemini business content lives in `candidates[].content.parts[]`. Explicit
/// provider filtering is also a business result; usage alone is not.
pub fn gemini_prompt_feedback_is_terminal(response: &Value) -> bool {
    prompt_block_reason(response).is_some()
}

/// The declared Gemini `finishReason` values that mean the provider filtered
/// the candidate. The terminal interpreter owns the filter-reason set.
pub fn gemini_candidate_finish_reason_is_filter(finish_reason: Option<&str>) -> bool {
    candidate_finish_reason_is_filter(finish_reason)
}

pub fn gemini_attempt_has_deliverable_business_content(response: &Value) -> bool {
    if gemini_prompt_feedback_is_terminal(response) {
        return true;
    }
    let Some(candidates) = response.get("candidates").and_then(Value::as_array) else {
        return false;
    };
    candidates.iter().any(|candidate| {
        candidate_finish_reason_has_business_outcome(
            candidate.get("finishReason").and_then(Value::as_str),
        ) || candidate
            .get("content")
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array)
            .is_some_and(|parts| parts.iter().any(gemini_part_has_deliverable_content))
    })
}

fn gemini_part_has_deliverable_content(part: &Value) -> bool {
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
                !contains_key(GEMINI_KNOWN_BUSINESS_PART_FIELDS, key.as_str())
                    && opaque_gemini_value_has_content(value)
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

/// Human-readable failure reason for a complete provider attempt with no
/// deliverable business content. Runtime wraps this into its typed internal 502
/// `EmptyProviderAttempt` error without changing error classification.
pub fn empty_provider_attempt_failure_reason(
    protocol: ProviderBusinessProtocol,
    response: Option<&Value>,
) -> String {
    let summary = response
        .map(|value| summarize_empty_provider_attempt(protocol, value))
        .unwrap_or_default();
    format!(
        "provider returned a complete {protocol:?} response with no deliverable business content{summary}"
    )
}

pub fn summarize_empty_provider_attempt(
    protocol: ProviderBusinessProtocol,
    response: &Value,
) -> String {
    (provider_business_content_handler(protocol).3)(response)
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

fn summarize_typed_payload_entries(
    entries: Option<&[Value]>,
    entry_type: impl Fn(&Value) -> String,
    entry_chars: impl Fn(&Value) -> usize,
) -> (usize, String, usize) {
    let count = entries.map(|entries| entries.len()).unwrap_or(0);
    let mut types = Vec::new();
    let mut chars = 0usize;
    if let Some(entries) = entries {
        for entry in entries {
            types.push(entry_type(entry));
            chars += entry_chars(entry);
        }
    }
    let types = if types.is_empty() {
        "none".to_string()
    } else {
        types.join(",")
    };
    (count, types, chars)
}

fn summarize_empty_anthropic_payload(response: &Value) -> String {
    if response.get("content").is_some() && response.get("output").is_none() {
        let stop_reason = response
            .get("stop_reason")
            .and_then(Value::as_str)
            .unwrap_or("none");
        let blocks = response
            .get("content")
            .and_then(Value::as_array)
            .map(Vec::as_slice);
        let (block_count, types, thinking_chars) = summarize_typed_payload_entries(
            blocks,
            |block| {
                block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string()
            },
            |block| {
                if block.get("type").and_then(Value::as_str) != Some("thinking") {
                    return 0;
                }
                block
                    .get("thinking")
                    .and_then(Value::as_str)
                    .map(|text| text.chars().count())
                    .unwrap_or(0)
            },
        );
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
    let output = payload
        .get("output")
        .and_then(Value::as_array)
        .map(Vec::as_slice);
    let (output_count, types, reasoning_chars) = summarize_typed_payload_entries(
        output,
        |item| {
            item.get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string()
        },
        |item| {
            if item.get("type").and_then(Value::as_str) != Some("reasoning") {
                return 0;
            }
            ["summary", "content"]
                .iter()
                .filter_map(|key| item.get(*key).and_then(Value::as_array))
                .flatten()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .map(|text| text.chars().count())
                .sum()
        },
    );
    format!(
        " (status={status} incomplete_reason={incomplete_reason} output_items={output_count} item_types={types} reasoning_chars={reasoning_chars})"
    )
}

/// Complete-attempt judgment for a buffered provider JSON body on the Direct
/// path. Unlike the Relay materializer, Direct does not project the Anthropic
/// Messages object into the canonical Responses shape before admission, so the
/// raw Anthropic shape is accepted here as well. Responses and Chat share the
/// canonical adapters used by Relay.
pub fn provider_json_attempt_has_deliverable_business_content(
    protocol: ProviderBusinessProtocol,
    response: &Value,
) -> bool {
    if protocol == ProviderBusinessProtocol::OpenAiImages {
        return response
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
    }
    if protocol == ProviderBusinessProtocol::Anthropic {
        if response.get("content").is_some() && response.get("output").is_none() {
            return anthropic_message_has_deliverable_business_content(response);
        }
        // The Relay materializer projects the Anthropic message into the
        // canonical Responses shape before admission, which consumes the native
        // `stop_reason`. Judging that projected body with the Anthropic adapter
        // would look for `content`, find none, and reselect a real
        // provider-declared output-cap truncation as an empty attempt.
        if anthropic_projected_output_cap_truncation(response) {
            return true;
        }
    }
    provider_attempt_has_deliverable_business_content(protocol, response)
}

/// Source-aware variant of the JSON admission judge. The Relay materializer
/// projects a native Anthropic message into the canonical Responses shape before
/// this boundary, which replaces `semantic_protocol` with `Responses` and
/// consumes the native `stop_reason`. A boundary that still knows the source wire
/// protocol keeps a provider-declared output-cap truncation deliverable instead
/// of reselecting it as an empty attempt.
pub fn provider_json_attempt_has_deliverable_business_content_for_source(
    source_protocol: ProviderBusinessProtocol,
    semantic_protocol: ProviderBusinessProtocol,
    response: &Value,
) -> bool {
    provider_json_attempt_has_deliverable_business_content(semantic_protocol, response)
        || (source_protocol == ProviderBusinessProtocol::Anthropic
            && semantic_protocol == ProviderBusinessProtocol::Responses
            && anthropic_projected_output_cap_truncation(response))
}

/// Business facts from a single validated provider event. The attempt owner
/// accumulates these monotonically, without retaining a second payload copy.
pub fn provider_event_has_deliverable_business_content(
    protocol: ProviderBusinessProtocol,
    event: &Value,
) -> bool {
    (provider_business_content_handler(protocol).2)(event)
}

fn anthropic_deliverable_terminal(message: &Value) -> bool {
    is_deliverable_provider_terminal_reason(
        ProviderBusinessProtocol::Anthropic,
        message.get("stop_reason").and_then(Value::as_str),
    ) || message
        .pointer("/stop_details/type")
        .and_then(Value::as_str)
        == Some("refusal")
}

fn anthropic_message_has_deliverable_business_content(message: &Value) -> bool {
    if anthropic_deliverable_terminal(message) {
        return true;
    }
    match message.get("content").and_then(Value::as_array) {
        Some(content) => content
            .iter()
            .any(anthropic_content_block_has_deliverable_content),
        None => false,
    }
}

fn anthropic_content_block_has_deliverable_content(block: &Value) -> bool {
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

/// Complete post-governance facts. Reasoning is preserved but cannot authorize
/// success without a visible body or another independent result.
#[derive(Default)]
pub struct ProviderAttemptBusinessContent {
    visible_text: bool,
    /// Reasoning is preserved but cannot authorize a normal terminal alone. It
    /// is still provider payload, so an explicit output-cap truncation may
    /// deliver it; the attempt owner records it from events as well, because a
    /// reasoning delta never rewrites the materialized terminal `response`.
    reasoning_payload: bool,
    independent_result: bool,
}

impl ProviderAttemptBusinessContent {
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
            self.independent_result |= gemini_part_has_deliverable_content(part);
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
        let business = responses_output_item_has_deliverable_content(item);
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
        let responses_terminal_reason = responses_incomplete_reason(response);
        self.independent_result |= (is_deliverable_provider_terminal_reason(
            ProviderBusinessProtocol::Responses,
            responses_terminal_reason,
        ) && (!responses_terminal_requires_payload(
            responses_terminal_reason,
        ) || carried_payload))
            || is_deliverable_provider_terminal_reason(
                ProviderBusinessProtocol::Anthropic,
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
                        candidate_finish_reason_has_business_outcome(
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

    pub fn observe_event(&mut self, protocol: ProviderBusinessProtocol, event: &Value) {
        if protocol != ProviderBusinessProtocol::Responses {
            self.independent_result |=
                provider_event_has_deliverable_business_content(protocol, event);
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

    pub fn has_deliverable_business_content(&self) -> bool {
        self.independent_result || self.visible_text
    }

    /// Payload this attempt already carried, regardless of terminal reason.
    /// Reasoning counts here but never in `has_deliverable_business_content`,
    /// so it can only ride an explicit output-cap truncation terminal.
    fn has_provider_payload(&self) -> bool {
        self.independent_result || self.visible_text || self.reasoning_payload
    }
}

fn responses_attempt_has_deliverable_business_content(response: &Value) -> bool {
    let mut facts = ProviderAttemptBusinessContent::default();
    facts.response(response);
    facts.has_deliverable_business_content()
}

pub fn responses_compact_summary_completed(response: &Value) -> bool {
    let usable = |item: &Value| {
        item["type"] != "refusal"
            && item["refusal"].is_null()
            && !item["status"]
                .as_str()
                .is_some_and(|status| contains_key(RESPONSES_COMPACT_ITEM_FAILURE_STATUSES, status))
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

pub fn responses_output_item_has_deliverable_content(item: &Value) -> bool {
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
                ordered(BUSINESS_CONTENT_NON_PAYLOAD_FIELDS, |&(key, _)| {
                    key == field
                })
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
        return gemini_part_has_deliverable_content(part);
    }
    if let Some(text) = part.as_str() {
        return VISIBLE_TEXT_PATTERN.is_match(text);
    }
    match part.get("type").and_then(Value::as_str) {
        Some("text" | "output_text") => {
            let mut facts = ProviderAttemptBusinessContent::default();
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
        None => gemini_part_has_deliverable_content(part),
    }
}

fn responses_incomplete_reason(response: &Value) -> Option<&str> {
    response
        .pointer("/incomplete_details/reason")
        .and_then(Value::as_str)
}

/// Whether the materialized terminal `response` body itself carries provider
/// payload (business output or preserved reasoning). Event-only accumulation is
/// handled by `ProviderAttemptBusinessContent`, because text and reasoning
/// deltas never rewrite this body.
fn attempt_carries_provider_payload(response: &Value) -> bool {
    let mut facts = ProviderAttemptBusinessContent::default();
    facts.response_payload(response);
    facts.has_provider_payload()
}

/// The Responses output-cap terminal only authorizes delivery when the attempt
/// carried provider payload; every other deliverable terminal keeps its own
/// unconditional semantics.
fn responses_terminal_requires_payload(reason: Option<&str>) -> bool {
    reason == Some("max_output_tokens")
}

fn openai_chat_attempt_has_deliverable_business_content(response: &Value) -> bool {
    let Some(choices) = response.get("choices").and_then(Value::as_array) else {
        return false;
    };
    choices.iter().any(|choice| {
        is_deliverable_provider_terminal_reason(
            ProviderBusinessProtocol::OpenAiChat,
            choice.get("finish_reason").and_then(Value::as_str),
        ) || openai_chat_choice_has_deliverable_content(choice)
    })
}

fn openai_chat_choice_has_deliverable_content(choice: &Value) -> bool {
    let Some(message) = choice.get("message") else {
        return false;
    };
    openai_chat_message_has_deliverable_content(message)
}

fn openai_chat_message_has_deliverable_content(message: &Value) -> bool {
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
