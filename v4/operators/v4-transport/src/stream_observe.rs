// @chip:circuit-pure
//! Pure SSE observation, terminal error detection, and pre-commit deliverable
//! frame classification across all 4 wire protocols.

use crate::sse_fold::ANTHROPIC_EVENTS;
pub use crate::stream_usage::extract_usage_from_value;
pub(crate) use crate::stream_usage::StreamUsageAccumulator;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde_json::Value;

const RESPONSES_DELIVERABLE_RULES: &[(&str, fn(&Value) -> bool)] = &[
    ("response.output_text.delta", has_delta_str),
    ("response.refusal.delta", has_delta_str),
    ("response.function_call_arguments.delta", has_delta_str),
    ("response.custom_tool_call_input.delta", has_delta_str),
    ("response.output_text.done", has_text_str),
    ("response.refusal.done", has_refusal_str),
    ("response.function_call_arguments.done", has_arguments_str),
    ("response.custom_tool_call_input.done", has_input_str),
    ("response.output_item.added", has_deliverable_added_item),
    ("response.output_item.done", has_deliverable_done_item),
    ("response.completed", has_deliverable_response_output),
    ("response.incomplete", has_deliverable_response_output),
];

const RESPONSES_ITEM_RULES: &[(&str, &str)] = &[
    ("function_call", "arguments"),
    ("custom_tool_call", "input"),
    ("mcp_call", ""),
    ("web_search_call", ""),
    ("agent_message", ""),
    ("message", "@content"),
];

fn has_non_empty_str(obj: &Value, key: &str) -> bool {
    obj.get(key)
        .and_then(Value::as_str)
        .is_some_and(|s| logic::not(s.is_empty()))
}

fn has_delta_str(chunk: &Value) -> bool {
    has_non_empty_str(chunk, "delta")
}

fn has_text_str(chunk: &Value) -> bool {
    has_non_empty_str(chunk, "text")
}

fn has_refusal_str(chunk: &Value) -> bool {
    has_non_empty_str(chunk, "refusal")
}

fn has_arguments_str(chunk: &Value) -> bool {
    has_non_empty_str(chunk, "arguments")
}

fn has_input_str(chunk: &Value) -> bool {
    has_non_empty_str(chunk, "input")
}

fn has_deliverable_added_item(chunk: &Value) -> bool {
    chunk
        .get("item")
        .is_some_and(is_deliverable_responses_added_item)
}

fn has_deliverable_done_item(chunk: &Value) -> bool {
    chunk.get("item").is_some_and(is_deliverable_responses_item)
}

fn has_deliverable_response_output(chunk: &Value) -> bool {
    chunk
        .get("response")
        .and_then(|r| r.get("output"))
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .fold(false, |acc, it| logic::or(acc, is_deliverable_responses_item(it)))
        })
}

fn check_message_item(item: &Value) -> bool {
    item.get("content")
        .and_then(Value::as_array)
        .is_some_and(|parts| {
            parts.iter().fold(false, |acc, p| {
                logic::or3(
                    acc,
                    has_non_empty_str(p, "text"),
                    has_non_empty_str(p, "refusal"),
                )
            })
        })
}

fn check_responses_item(item: &Value, require_payload: bool) -> bool {
    let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
    lut::lookup_unique(RESPONSES_ITEM_RULES, |(k, _)| cmp::eq(*k, kind))
        .map(|(_, rule)| {
            let is_msg = cmp::eq(*rule, "@content");
            let is_unloaded = rule.is_empty();
            mux::mux2(
                is_msg,
                check_message_item(item),
                mux::mux2(
                    is_unloaded,
                    logic::not(require_payload),
                    logic::or(logic::not(require_payload), has_non_empty_str(item, rule)),
                ),
            )
        })
        .unwrap_or(false)
}

/// Return true if a Responses API output item represents deliverable assistant output.
pub fn is_deliverable_responses_item(item: &Value) -> bool {
    check_responses_item(item, false)
}

/// Return true if a Responses `output_item.added` item already carries deliverable payload.
pub fn is_deliverable_responses_added_item(item: &Value) -> bool {
    check_responses_item(item, true)
}

/// Extract a terminal SSE failure message from `response.failed` / `error` events.
pub fn extract_terminal_sse_error(event_name: Option<&str>, chunk: &Value) -> Option<String> {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    let resp_failed = cmp::eq(
        chunk
            .get("response")
            .and_then(|r| r.get("status"))
            .and_then(Value::as_str),
        Some("failed"),
    );
    let is_error = logic::or4(
        cmp::eq(ev, "response.failed"),
        cmp::eq(ev, "error"),
        cmp::eq(event_name, Some("error")),
        resp_failed,
    );
    mux::gate_opt(is_error, chunk).map(|c| c.get("response").unwrap_or(c).to_string())
}

fn is_deliverable_responses_event(ev: &str, chunk: &Value) -> bool {
    lut::lookup_unique(RESPONSES_DELIVERABLE_RULES, |(k, _)| cmp::eq(*k, ev))
        .map(|(_, check)| check(chunk))
        .unwrap_or(false)
}

fn is_deliverable_anthropic_event(ev: &str, chunk: &Value) -> bool {
    let is_delta = cmp::eq(ev, "content_block_delta");
    let is_start = cmp::eq(ev, "content_block_start");
    let delta_ok = chunk.get("delta").is_some_and(|d| {
        let kind = d.get("type").and_then(Value::as_str).unwrap_or("");
        logic::or(
            logic::and(cmp::eq(kind, "text_delta"), has_non_empty_str(d, "text")),
            logic::and(
                cmp::eq(kind, "input_json_delta"),
                has_non_empty_str(d, "partial_json"),
            ),
        )
    });
    let start_ok = chunk.get("content_block").is_some_and(|b| {
        let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
        logic::or(
            logic::and(cmp::eq(kind, "text"), has_non_empty_str(b, "text")),
            cmp::eq(kind, "tool_use"),
        )
    });
    logic::or(logic::and(is_delta, delta_ok), logic::and(is_start, start_ok))
}

fn is_deliverable_gemini_part(part: &Value) -> bool {
    let is_thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);
    logic::or(
        logic::and(logic::not(is_thought), has_non_empty_str(part, "text")),
        part.get("functionCall").is_some_and(Value::is_object),
    )
}

fn is_deliverable_gemini_chunk(chunk: &Value) -> bool {
    chunk
        .get("candidates")
        .and_then(Value::as_array)
        .is_some_and(|cands| {
            cands.iter().fold(false, |acc, cand| {
                let cand_ok = cand
                    .get("content")
                    .and_then(|c| c.get("parts"))
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().fold(false, |p_acc, part| {
                            logic::or(p_acc, is_deliverable_gemini_part(part))
                        })
                    });
                logic::or(acc, cand_ok)
            })
        })
}

fn is_deliverable_chat_delta(delta: &Value) -> bool {
    let text_ok = logic::or(
        has_non_empty_str(delta, "content"),
        has_non_empty_str(delta, "refusal"),
    );
    let tool_calls_ok = delta
        .get("tool_calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| {
            calls.iter().fold(false, |acc, call| {
                let fn_ok = call.get("function").is_some_and(|f| {
                    logic::or(has_non_empty_str(f, "name"), has_non_empty_str(f, "arguments"))
                });
                logic::or3(acc, has_non_empty_str(call, "id"), fn_ok)
            })
        });
    let fn_call_ok = delta.get("function_call").is_some_and(|f| {
        logic::or(has_non_empty_str(f, "name"), has_non_empty_str(f, "arguments"))
    });
    logic::or3(text_ok, tool_calls_ok, fn_call_ok)
}

fn is_deliverable_chat_chunk(chunk: &Value) -> bool {
    chunk
        .get("choices")
        .and_then(Value::as_array)
        .is_some_and(|choices| {
            choices.iter().fold(false, |acc, choice| {
                logic::or(acc, choice.get("delta").is_some_and(is_deliverable_chat_delta))
            })
        })
}

/// Return true if a parsed SSE JSON event carries deliverable assistant output.
pub fn is_deliverable_sse_chunk(event_name: Option<&str>, chunk: &Value) -> bool {
    let ev = chunk
        .get("type")
        .and_then(Value::as_str)
        .or(event_name)
        .unwrap_or("");
    let is_ant = lut::lookup_unique(ANTHROPIC_EVENTS, |c| cmp::eq(*c, ev)).is_ok();
    mux::mux2(
        ev.starts_with("response."),
        is_deliverable_responses_event(ev, chunk),
        mux::mux2(
            is_ant,
            is_deliverable_anthropic_event(ev, chunk),
            mux::mux2(
                cmp::is_some(&chunk.get("candidates")),
                is_deliverable_gemini_chunk(chunk),
                is_deliverable_chat_chunk(chunk),
            ),
        ),
    )
}

#[derive(Debug, Default)]
pub(crate) struct SsePreCommitScan {
    pub(crate) deliverable: bool,
    pub(crate) terminal_error: Option<String>,
}

pub(crate) fn observe_sse_line_scan(
    current_event: &mut Option<String>,
    usage_acc: Option<&mut StreamUsageAccumulator>,
    line: &str,
) -> SsePreCommitScan {
    let trimmed = line.trim();
    let is_empty = trimmed.is_empty();
    let ev_prefix = trimmed.strip_prefix("event:");
    let data_prefix = trimmed.strip_prefix("data:");
    *current_event = mux::mux2_lazy(
        is_empty,
        current_event.take(),
        |_| None,
        |curr| {
            ev_prefix
                .map(str::trim)
                .filter(|n| logic::not(n.is_empty()))
                .map(str::to_owned)
                .or(curr)
        },
    );
    let payload = data_prefix.map(str::trim).unwrap_or("");
    let skip = logic::or3(
        is_empty,
        cmp::is_some(&ev_prefix),
        logic::or(payload.is_empty(), cmp::eq(payload, "[DONE]")),
    );
    mux::mux2_lazy(
        skip,
        (current_event, usage_acc),
        |_| SsePreCommitScan::default(),
        |(ev, acc)| observe_sse_json_payload(ev.as_deref(), acc, payload),
    )
}

fn observe_sse_json_payload(
    event_name: Option<&str>,
    usage_acc: Option<&mut StreamUsageAccumulator>,
    payload: &str,
) -> SsePreCommitScan {
    serde_json::from_str::<Value>(payload)
        .ok()
        .map(|chunk| {
            usage_acc
                .into_iter()
                .for_each(|acc| acc.observe_value(&chunk));
            SsePreCommitScan {
                deliverable: is_deliverable_sse_chunk(event_name, &chunk),
                terminal_error: extract_terminal_sse_error(event_name, &chunk),
            }
        })
        .unwrap_or_default()
}

/// Update SSE event tracking with one line and return true if it carries
/// deliverable non-`[DONE]` JSON payload.
pub fn detect_deliverable_sse_line(current_event: &mut Option<String>, line: &str) -> bool {
    observe_sse_line_scan(current_event, None, line).deliverable
}
