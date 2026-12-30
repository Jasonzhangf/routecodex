use super::{
    ChatProcessEntryProtocol, ChatProcessRespError as Error, ChatProcessToolCall,
    ChatProcessToolKind,
};
use crate::responses_request_inbound::{
    append_v3_openai_chat_message_preserving_tool_adjacency,
    build_v3_chat_assistant_message_from_responses_output_item,
    build_v3_chat_assistant_reasoning_message_from_responses_output_item, native_search_item,
};
use crate::responses_request_outbound::{
    build_responses_input_from_chat_messages, RESPONSES_REASONING_ITEMS_EXTENSION,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const REFILL_INSTRUCTION: &str =
    "继续执行尚未完成的任务；需要工具时直接调用工具；如果任务已完成，请给出完成总结。";
pub fn refill_max_consecutive() -> u32 {
    routecodex_v3_config::internal::v3_effective_chat_process_refill_max()
}

const TOOL_SESSION_ITEM_TYPES: [&str; 6] = [
    "function_call",
    "function_call_output",
    "custom_tool_call",
    "custom_tool_call_output",
    "tool_use",
    "tool_result",
];
const REFILL_TOOL_OUTPUT_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
    ("tool_search_output", true),
];
const REFILL_TEXT_PART_TYPES: &[(&str, bool)] = &[("output_text", true), ("text", true)];
const GEMINI_NATIVE_PART_KEYS: [&str; 4] = [
    "inlineData",
    "fileData",
    "executableCode",
    "codeExecutionResult",
];
fn nonempty_array(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}
fn is_tool_session_type(item_type: Option<&str>) -> bool {
    item_type.is_some_and(|kind| TOOL_SESSION_ITEM_TYPES.contains(&kind))
}
fn array_any(value: Option<&Value>, predicate: impl Fn(&Value) -> bool) -> bool {
    value
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().any(predicate))
}
pub fn request_has_client_tools(request_payload: &Value) -> bool {
    let input_evidence = array_any(request_payload.get("input"), |item| {
        nonempty_array(item.get("tools"))
            || is_tool_session_type(item.get("type").and_then(Value::as_str))
    });
    let message_evidence = array_any(request_payload.get("messages"), |message| {
        nonempty_array(message.get("tool_calls"))
            || message.get("role").and_then(Value::as_str) == Some("tool")
            || array_any(message.get("content"), |part| {
                is_tool_session_type(part.get("type").and_then(Value::as_str))
            })
    });
    let content_evidence = array_any(request_payload.get("contents"), |content| {
        array_any(content.get("parts"), |part| {
            part.get("functionCall").is_some() || part.get("functionResponse").is_some()
        })
    });
    nonempty_array(request_payload.get("tools"))
        || nonempty_array(request_payload.get("functions"))
        || input_evidence
        || message_evidence
        || content_evidence
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefillDecision {
    Deliver,
    Continue,
}

pub fn decide_refill(
    has_tool_calls: bool,
    has_source_summary: bool,
    response_completed: bool,
    _has_client_tools: bool,
    has_complete_nonempty_answer: bool,
    refill_used: u32,
    max_consecutive_refills: u32,
) -> RefillDecision {
    let deny = has_tool_calls
        || has_source_summary
        || !response_completed
        || refill_used >= max_consecutive_refills
        || has_complete_nonempty_answer;
    if deny {
        RefillDecision::Deliver
    } else {
        RefillDecision::Continue
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RefillGovernedFacts {
    pub has_tool_calls: bool,
    pub has_source_summary: bool,
}
#[derive(Clone, Copy)]
enum ResponseItemMatch {
    Exact(&'static str),
    Suffix(&'static str),
    Any,
}
pub fn classify_refill_tool_call_kind(
    item_type: &str,
) -> Result<Option<ChatProcessToolKind>, Error> {
    use ChatProcessToolKind::{Custom, Function, Mcp, Native};
    use ResponseItemMatch::{Any, Exact, Suffix};
    // @table:decisions object=RefillGovernedToolCallKind module=chat-process-resp
    const RULES: &[(ResponseItemMatch, i32, Option<ChatProcessToolKind>)] = &[
        (Exact("function_call"), 0, Some(Function)),
        (Exact("function"), 0, Some(Function)),
        (Exact("custom_tool_call"), 0, Some(Custom)),
        (Exact("custom"), 0, Some(Custom)),
        (Exact("tool_search_call"), 0, Some(Native)),
        (Exact("tool_search"), 0, Some(Native)),
        (Exact("web_search_call"), 0, Some(Native)),
        (Exact("web_search"), 0, Some(Native)),
        (Exact("mcp_call"), 0, Some(Mcp)),
        (Exact("mcp"), 0, Some(Mcp)),
        (Exact("computer_call"), 0, Some(Native)),
        (Exact("computer"), 0, Some(Native)),
        (Exact("code_interpreter_call"), 0, Some(Native)),
        (Exact("code_interpreter"), 0, Some(Native)),
        (Exact("local_shell_call"), 0, Some(Native)),
        (Exact("local_shell"), 0, Some(Native)),
        (Exact("image_generation_call"), 0, Some(Native)),
        (Exact("image_generation"), 0, Some(Native)),
        (Suffix("_output"), 1, None),
        (Suffix("_call"), 1, Some(Native)),
        (Any, 2, None),
    ];
    routecodex_v3_config::table_fsm::precedence(RULES, |(pattern, rank, _)| {
        match pattern {
            Exact(key) => item_type == *key,
            Suffix(suffix) => item_type.ends_with(suffix),
            Any => true,
        }
        .then_some(*rank)
    })
    .map_err(|_| Error::RefillRuleDecision {
        reason: "conflicting structural tool-call declarations before refill",
    })?
    .map(|row| row.2)
    .ok_or(Error::RefillRuleDecision {
        reason: "missing structural tool-call decision before refill",
    })
}
pub fn collect_refill_response_tool_calls(
    payload: &Value,
) -> Result<Vec<ChatProcessToolCall>, Error> {
    let mut calls = Vec::new();
    for item in payload
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(kind) = classify_refill_tool_call_kind(item_type)? else {
            continue;
        };
        let call_id = item
            .get("call_id")
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_default()
            .to_string();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(item_type)
            .to_string();
        calls.push(ChatProcessToolCall {
            call_id,
            name,
            kind,
        });
    }
    Ok(calls)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefillHistoryField {
    ResponsesDual,
    Messages,
    Input,
    Contents,
}
pub fn inbound_history_field(
    entry: ChatProcessEntryProtocol,
    payload: &Value,
) -> RefillHistoryField {
    match entry {
        ChatProcessEntryProtocol::Gemini => RefillHistoryField::Contents,
        ChatProcessEntryProtocol::Anthropic
        | ChatProcessEntryProtocol::OpenAiChat
        | ChatProcessEntryProtocol::OpenAiImages => RefillHistoryField::Messages,
        ChatProcessEntryProtocol::Responses => {
            let has_input = payload.get("input").is_some();
            let has_messages = payload.get("messages").and_then(Value::as_array).is_some();
            if has_input && has_messages {
                RefillHistoryField::ResponsesDual
            } else if has_input || !has_messages {
                RefillHistoryField::Input
            } else {
                RefillHistoryField::Messages
            }
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct RefillAcceptedChatContribution {
    pub messages: Vec<Value>,
    pub tools: Option<Value>,
}
#[derive(Debug, Clone)]
pub enum RefillAcceptedChat {
    Available(RefillAcceptedChatContribution),
    Unavailable,
}
pub fn build_continuation_request(
    entry: ChatProcessEntryProtocol,
    original: &Value,
    finalized: &Value,
    accepted_chat: Option<RefillAcceptedChat>,
) -> Result<Value, String> {
    let mut payload = original.clone();
    let Some(payload_object) = payload.as_object_mut() else {
        return Err("refill continuation requires an object request payload".to_string());
    };
    let history_field = inbound_history_field(entry, original);
    let mut use_messages_history = history_field == RefillHistoryField::Messages;
    if history_field == RefillHistoryField::ResponsesDual {
        match accepted_chat {
            Some(RefillAcceptedChat::Available(contribution)) => {
                if contribution
                    .messages
                    .iter()
                    .any(|message| native_search_item(message).is_some())
                {
                    let mut input =
                        build_responses_input_from_chat_messages(&contribution.messages)?;
                    for item in input.as_array_mut().expect("Responses input array") {
                        if !item["type"].as_str().is_some_and(|item_type| {
                            routecodex_v3_config::table_fsm::contains_key(
                                REFILL_TOOL_OUTPUT_ITEM_TYPES,
                                item_type,
                            )
                        }) {
                            continue;
                        }
                        if let Some(is_error) = contribution.messages.iter().find_map(|message| {
                            (message["role"] == "tool"
                                && item.get("call_id").is_some()
                                && item.get("call_id") == message.get("tool_call_id"))
                            .then(|| {
                                message.pointer(
                                    "/routecodex_chat_extension/anthropic_tool_result_is_error",
                                )
                            })
                            .flatten()
                        }) {
                            item["routecodex_chat_extension"] = json!({
                                "anthropic_tool_result_is_error": is_error
                            });
                        }
                    }
                    payload_object.remove("messages");
                    payload_object.insert("input".to_string(), input);
                } else {
                    payload_object.remove("input");
                    payload_object
                        .insert("messages".to_string(), Value::Array(contribution.messages));
                    use_messages_history = true;
                }
                if let Some(tools) = contribution.tools {
                    payload_object.insert("tools".to_string(), tools);
                }
            }
            Some(RefillAcceptedChat::Unavailable) => {
                payload_object.remove("messages");
            }
            None => {}
        }
    }
    if use_messages_history {
        let messages = payload_object
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation messages must be an array".to_string())?;
        let mut pending_tool_message_index: Option<usize> = None;
        let mut pending_tool_adjacent_deferred_messages: Vec<Value> = Vec::new();
        let mut turn_assistant_tail_index: Option<usize> = None;
        for item in collect_business_output_items(finalized)
            .into_iter()
            .map(refill_history_item)
        {
            match item.get("type").and_then(Value::as_str) {
                Some("message") => {
                    let message = build_v3_chat_assistant_message_from_responses_output_item(&item)
                        .map_err(|error| {
                            format!(
                                "refill continuation cannot convert a business Responses message to a Chat assistant message: {error}"
                            )
                        })?;
                    append_v3_openai_chat_message_preserving_tool_adjacency(
                        messages,
                        &mut pending_tool_message_index,
                        &mut pending_tool_adjacent_deferred_messages,
                        message,
                        turn_assistant_tail_index,
                    )?;
                    turn_assistant_tail_index = Some(messages.len() - 1);
                }
                Some("reasoning")
                    if item.get("id").and_then(Value::as_str).is_some_and(|id| {
                        !id.trim().is_empty() && !id.starts_with("rcc_reason_")
                    }) =>
                {
                    if let Some(message) =
                        build_v3_chat_assistant_reasoning_message_from_responses_output_item(&item)
                    {
                        append_v3_openai_chat_message_preserving_tool_adjacency(
                            messages,
                            &mut pending_tool_message_index,
                            &mut pending_tool_adjacent_deferred_messages,
                            message,
                            turn_assistant_tail_index,
                        )?;
                        turn_assistant_tail_index = Some(messages.len() - 1);
                    }
                }
                _ => {}
            }
        }
        messages.extend(std::mem::take(&mut pending_tool_adjacent_deferred_messages));
        messages.push(json!({
            "role": "user",
            "content": REFILL_INSTRUCTION,
        }));
        return Ok(payload);
    }
    if history_field == RefillHistoryField::Contents {
        let contents = payload_object
            .get_mut("contents")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation contents must be an array".to_string())?;
        let items = collect_business_output_items(finalized)
            .into_iter()
            .map(refill_history_item)
            .collect::<Vec<_>>();
        let mut append = |model_parts: Vec<Value>| {
            if !model_parts.is_empty() {
                contents.push(json!({"role": "model", "parts": model_parts}));
            }
        };
        if let Some(candidates) = finalized
            .get("gemini_candidate_outcomes")
            .and_then(Value::as_array)
        {
            for candidate in candidates {
                let mut parts = Vec::new();
                for index in candidate["output_indices"].as_array().into_iter().flatten() {
                    let item = index
                        .as_u64()
                        .and_then(|i| items.get(i as usize))
                        .ok_or_else(|| {
                            "Gemini refill output association is unavailable".to_string()
                        })?;
                    parts.extend(refill_gemini_parts(item));
                }
                append(parts);
            }
        } else {
            for item in &items {
                append(refill_gemini_parts(item));
            }
        }
        contents.push(json!({
            "role": "user",
            "parts": [{"text": REFILL_INSTRUCTION}],
        }));
        return Ok(payload);
    }
    let mut input = match payload_object.get("input") {
        Some(Value::Array(_)) => payload_object
            .get("input")
            .cloned()
            .unwrap_or_else(|| Value::Array(Vec::new())),
        Some(Value::String(text)) => json!([{
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": text}],
        }]),
        None => Value::Array(Vec::new()),
        Some(_) => {
            return Err("refill continuation input must be a string or an input array".to_string())
        }
    };
    let input_array = input
        .as_array_mut()
        .ok_or_else(|| "refill continuation input must normalize to an array".to_string())?;
    for item in collect_business_output_items(finalized)
        .into_iter()
        .map(refill_history_item)
    {
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        if item_type != "message" {
            let provider_origin_id = item
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.trim().is_empty() && !id.starts_with("rcc_reason_"));
            if item_type == "reasoning" && provider_origin_id.is_some() {
                input_array.push(item.clone());
            }
            continue;
        }
        let Some(content) = item
            .get("content")
            .filter(|value| value.is_array())
            .cloned()
        else {
            continue;
        };
        input_array.push(json!({
            "type": "message",
            "role": "assistant",
            "content": content,
        }));
    }
    input_array.push(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": REFILL_INSTRUCTION}],
    }));
    payload_object.insert("input".to_string(), input);
    Ok(payload)
}
#[derive(Clone, Copy)]
enum Association {
    Previous,
    Next,
}
fn refill_association(entry: ChatProcessEntryProtocol) -> (Association, bool) {
    use Association::*;
    // @table:decisions object=RefillReasoningAssociation module=chat-process-resp
    const RULES: &[(ChatProcessEntryProtocol, Association, bool)] = &[
        (ChatProcessEntryProtocol::Responses, Previous, false),
        (ChatProcessEntryProtocol::OpenAiChat, Previous, false),
        (ChatProcessEntryProtocol::Anthropic, Previous, true),
        (ChatProcessEntryProtocol::Gemini, Next, true),
    ];
    routecodex_v3_config::table_fsm::decide_one(RULES, |row| row.0 == entry, |row| (row.1, row.2))
        .expect("each refill ingress has one reasoning association")
}
pub fn refill_reasoning_positions(
    source: &Value,
    entry: ChatProcessEntryProtocol,
    prior_assistants: usize,
    reasoning_items: &[(usize, &Value)],
) -> Option<BTreeMap<usize, (usize, usize)>> {
    use Association::*;
    let (direction, _) = refill_association(entry);
    let messages: Vec<usize> = source
        .get("output")?
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, item)| item["type"] == "message")
        .map(|(index, _)| index)
        .collect();
    let last = messages.len().checked_sub(1)?;
    let mut positions = BTreeMap::new();
    let mut ordinals = vec![0; messages.len()];
    for (index, _) in reasoning_items {
        let before = messages.partition_point(|m| *m < *index);
        let assistant = match direction {
            Previous => before.saturating_sub(1),
            Next => before.min(last),
        };
        positions.insert(*index, (prior_assistants + assistant, ordinals[assistant]));
        ordinals[assistant] += 1;
    }
    Some(positions)
}
#[derive(Clone, Debug)]
pub struct RefillPlainReasoning(Vec<(usize, usize, Value)>);
impl RefillPlainReasoning {
    pub fn capture(
        finalized: &Value,
        entry: ChatProcessEntryProtocol,
        prior_assistants: usize,
        reasoning_items: &[(usize, &Value)],
    ) -> Option<Self> {
        let (_, restore_plain) = refill_association(entry);
        if !restore_plain {
            return None;
        }
        let positions =
            refill_reasoning_positions(finalized, entry, prior_assistants, reasoning_items)?;
        let mut items = Vec::new();
        for (index, item) in reasoning_items {
            let (assistant, ordinal) = positions[&index];
            let message =
                build_v3_chat_assistant_reasoning_message_from_responses_output_item(item)?;
            let association = message["routecodex_chat_extension"]
                [RESPONSES_REASONING_ITEMS_EXTENSION]
                .as_array()?
                .iter()
                .find(|entry| entry["id"] == item["id"])?;
            items.push((assistant, ordinal, association.clone()));
        }
        (!items.is_empty()).then_some(Self(items))
    }

    pub fn items(&self) -> &[(usize, usize, Value)] {
        &self.0
    }
}

fn refill_gemini_parts(business_message: &Value) -> Vec<Value> {
    let mut parts = Vec::new();
    if business_message["type"] != "message" {
        return parts;
    }
    for part in business_message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(row) = part.as_object() else {
            continue;
        };
        if row
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|part_type| {
                routecodex_v3_config::table_fsm::contains_key(REFILL_TEXT_PART_TYPES, part_type)
            })
        {
            let text = row.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                continue;
            }
            let mut part = row.clone();
            part.remove("type");
            parts.push(Value::Object(part));
            continue;
        }
        if routecodex_v3_config::table_fsm::matching(&GEMINI_NATIVE_PART_KEYS, |key| {
            row.contains_key(*key)
        })
        .next()
        .is_some()
        {
            parts.push(part.clone());
        }
    }
    parts
}

pub fn collect_business_output_items(finalized_response: &Value) -> Vec<Value> {
    finalized_response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn refill_history_item(item: Value) -> Value {
    match item.get("type").and_then(Value::as_str) {
        Some("output_text") => json!({
            "type": "message",
            "role": "assistant",
            "content": [item],
        }),
        _ => item,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefillUsageSummary {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub cache_read_input_tokens: Option<u64>,
    pub cache_creation_input_tokens: Option<u64>,
}

pub fn apply_refill_accumulation(
    finalized_response: &mut Value,
    accumulated_items: &[Value],
    accumulated_usage: Option<&RefillUsageSummary>,
    round_usage: Option<RefillUsageSummary>,
) {
    if accumulated_items.is_empty() {
        return;
    }
    let mut total = accumulated_usage.cloned();
    accumulate_refill_usage(&mut total, round_usage);
    merge_refill_output_items(finalized_response, accumulated_items);
    if let Some(total) = total.as_ref() {
        write_refill_usage(finalized_response, total);
    }
}

pub fn merge_refill_output_items(finalized_response: &mut Value, accumulated: &[Value]) {
    let Some(output) = finalized_response
        .get_mut("output")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    if accumulated.is_empty() {
        return;
    }
    let existing = std::mem::take(output);
    output.extend(accumulated.iter().cloned());
    output.extend(existing);
    rebase_candidate_output_indices(finalized_response, accumulated.len());
}

fn rebase_candidate_output_indices(finalized_response: &mut Value, prepended: usize) {
    if prepended == 0 {
        return;
    }
    let Some(outcomes) = finalized_response
        .get_mut("gemini_candidate_outcomes")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for (position, outcome) in outcomes.iter_mut().enumerate() {
        let Some(indices) = outcome
            .get_mut("output_indices")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        let mut rebased: Vec<Value> = if position == 0 {
            (0..prepended).map(|index| json!(index)).collect()
        } else {
            Vec::new()
        };
        rebased.extend(indices.iter().filter_map(|index| {
            index
                .as_u64()
                .map(|value| json!(value as usize + prepended))
        }));
        *indices = rebased;
    }
}

pub fn accumulate_refill_usage(
    accumulated: &mut Option<RefillUsageSummary>,
    round: Option<RefillUsageSummary>,
) {
    let Some(round) = round else {
        *accumulated = Some(RefillUsageSummary::default());
        return;
    };
    let Some(accumulated) = accumulated.as_mut() else {
        *accumulated = Some(round);
        return;
    };
    let (acc, r) = (accumulated, round);
    acc.input_tokens = acc.input_tokens.and(r.input_tokens);
    acc.cached_tokens = acc.cached_tokens.and(r.cached_tokens);
    acc.cache_read_input_tokens = acc.cache_read_input_tokens.and(r.cache_read_input_tokens);
    acc.cache_creation_input_tokens = acc
        .cache_creation_input_tokens
        .and(r.cache_creation_input_tokens);
    acc.output_tokens = acc
        .output_tokens
        .zip(r.output_tokens)
        .map(|(c, n)| c.saturating_add(n));
    let sum = acc
        .input_tokens
        .zip(acc.output_tokens)
        .map(|(i, o)| i.saturating_add(o));
    acc.total_tokens = acc
        .total_tokens
        .and(r.total_tokens)
        .and(sum.or(r.total_tokens));
}

pub fn write_refill_usage(finalized_response: &mut Value, usage: &RefillUsageSummary) {
    let Some(response_object) = finalized_response.as_object_mut() else {
        return;
    };
    let mut usage_object = Map::new();
    let mut insert = |key: &str, value: Option<u64>| {
        if let Some(value) = value {
            usage_object.insert(key.to_string(), Value::from(value));
        }
    };
    insert("input_tokens", usage.input_tokens);
    insert("output_tokens", usage.output_tokens);
    insert("total_tokens", usage.total_tokens);
    insert("cache_read_input_tokens", usage.cache_read_input_tokens);
    insert(
        "cache_creation_input_tokens",
        usage.cache_creation_input_tokens,
    );
    if let Some(value) = usage.cached_tokens {
        usage_object.insert(
            "input_tokens_details".to_string(),
            json!({"cached_tokens": value}),
        );
    }
    if usage_object.is_empty() {
        response_object.remove("usage");
    } else {
        response_object.insert("usage".to_string(), Value::Object(usage_object));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reasoning(id: &str) -> Value {
        json!({"type": "reasoning", "id": id})
    }

    #[test]
    fn request_detects_declared_and_history_tools() {
        assert!(request_has_client_tools(
            &json!({"tools": [{"type": "function"}]})
        ));
        assert!(request_has_client_tools(
            &json!({"functions": [{"name": "f"}]})
        ));
        assert!(request_has_client_tools(&json!({"input": [
            {"type": "function_call", "call_id": "c1"}
        ]})));
        assert!(request_has_client_tools(&json!({"messages": [
            {"role": "tool", "tool_call_id": "c1", "content": "ok"}
        ]})));
        assert!(request_has_client_tools(&json!({"messages": [
            {"role": "user", "content": [{"type": "function_call_output"}]}
        ]})));
        assert!(request_has_client_tools(&json!({"contents": [
            {"parts": [{"functionCall": {"name": "f"}}]}
        ]})));
        assert!(!request_has_client_tools(
            &json!({"messages": [{"role": "user", "content": "hi"}]})
        ));
        assert!(!request_has_client_tools(&json!({"input": []})));
        assert!(!request_has_client_tools(&json!(null)));
    }

    #[test]
    fn tool_call_kind_table_classifies_exact_and_suffix_rows() {
        use ChatProcessToolKind::*;
        assert_eq!(
            classify_refill_tool_call_kind("function_call").unwrap(),
            Some(Function)
        );
        assert_eq!(
            classify_refill_tool_call_kind("custom_tool_call").unwrap(),
            Some(Custom)
        );
        assert_eq!(
            classify_refill_tool_call_kind("mcp_call").unwrap(),
            Some(Mcp)
        );
        assert_eq!(
            classify_refill_tool_call_kind("tool_search_call").unwrap(),
            Some(Native)
        );
        assert_eq!(
            classify_refill_tool_call_kind("function_call_output").unwrap(),
            None
        );
        assert_eq!(
            classify_refill_tool_call_kind("some_local_call").unwrap(),
            Some(Native)
        );
        assert_eq!(classify_refill_tool_call_kind("mystery").unwrap(), None);
    }

    #[test]
    fn collect_tool_calls_fall_back_to_id_and_type_name() {
        let payload = json!({"output": [
            {"type": "function_call", "id": "c1", "name": "lookup"},
            {"type": "custom_tool_call", "call_id": "c2"},
            {"type": "function_call_output", "call_id": "c1"}
        ]});
        let calls = collect_refill_response_tool_calls(&payload).unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].call_id, "c1");
        assert_eq!(calls[0].name, "lookup");
        assert_eq!(calls[1].call_id, "c2");
        assert_eq!(calls[1].name, "custom_tool_call");
    }

    #[test]
    fn reasoning_positions_follow_previous_and_next_association() {
        // Messages at output indices 0 and 2; the reasoning item sits at 1.
        let source = json!({"output": [
            {"type": "message", "content": [{"type": "output_text", "text": "a"}]},
            reasoning("rs1"),
            {"type": "message", "content": [{"type": "output_text", "text": "b"}]}
        ]});
        let items: Vec<(usize, &Value)> = provider_reasoning_items_for_test(&source);
        // Previous association: reasoning binds to the assistant before it.
        let prev =
            refill_reasoning_positions(&source, ChatProcessEntryProtocol::Responses, 1, &items)
                .unwrap();
        assert_eq!(prev[&1], (1, 0));
        // Next association: reasoning binds to the assistant after it.
        let next = refill_reasoning_positions(&source, ChatProcessEntryProtocol::Gemini, 1, &items)
            .unwrap();
        assert_eq!(next[&1], (2, 0));
    }

    fn provider_reasoning_items_for_test(source: &Value) -> Vec<(usize, &Value)> {
        source
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, item)| {
                item["type"] == "reasoning"
                    && item["id"]
                        .as_str()
                        .is_some_and(|id| !id.starts_with("rcc_reason_"))
            })
            .collect()
    }

    #[test]
    fn refill_decision_allows_only_remaining_clean_rounds() {
        let base = (
            false, // has_tool_calls
            false, // has_source_summary
            true,  // response_completed
            true,  // has_client_tools
            false, // has_complete_nonempty_answer
            0,     // refill_used
            2,     // max
        );
        let go = RefillDecision::Continue;
        let deliver = RefillDecision::Deliver;
        assert_eq!(
            decide_refill(base.0, base.1, base.2, base.3, base.4, base.5, base.6),
            go
        );
        // Governed tool call stops the chain.
        assert_eq!(decide_refill(true, false, true, true, false, 0, 2), deliver);
        // Source summary stops the chain.
        assert_eq!(decide_refill(false, true, true, true, false, 0, 2), deliver);
        // Incomplete response stops the chain.
        assert_eq!(
            decide_refill(false, false, false, true, false, 0, 2),
            deliver
        );
        // Budget exhausted stops the chain.
        assert_eq!(
            decide_refill(false, false, true, true, false, 2, 2),
            deliver
        );
        // Toolless request with a complete nonempty answer stops the chain.
        assert_eq!(
            decide_refill(false, false, true, false, true, 0, 2),
            deliver
        );
        // Any complete nonempty answer stops the chain, even in a tool session.
        assert_eq!(decide_refill(false, false, true, true, true, 0, 2), deliver);
        // Zero budget disables refill entirely.
        assert_eq!(
            decide_refill(false, false, true, true, false, 0, 0),
            deliver
        );
    }

    #[test]
    fn messages_continuation_folds_assistant_content_and_instruction() {
        let original = json!({
            "model": "gpt-test",
            "messages": [{"role": "user", "content": "do it"}],
            "tools": [{"type": "function"}]
        });
        let finalized = json!({"output": [
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "partial answer"}]},
            reasoning("rs1")
        ]});
        let next = build_continuation_request(
            ChatProcessEntryProtocol::OpenAiChat,
            &original,
            &finalized,
            None,
        )
        .unwrap();
        let messages = next["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0], json!({"role": "user", "content": "do it"}));
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"], REFILL_INSTRUCTION);
        // Unrelated field kept verbatim.
        assert_eq!(next["model"], "gpt-test");
    }

    #[test]
    fn input_continuation_replays_provider_reasoning_and_omits_rcc_reasoning() {
        let original = json!({"input": [{"type": "message", "role": "user", "content": "go"}]});
        let finalized = json!({"output": [
            {"type": "message", "content": [{"type": "output_text", "text": "partial"}]},
            reasoning("rs1"),
            reasoning("rcc_reason_9")
        ]});
        let next = build_continuation_request(
            ChatProcessEntryProtocol::Responses,
            &original,
            &finalized,
            None,
        )
        .unwrap();
        let input = next["input"].as_array().unwrap();
        assert_eq!(input.len(), 4);
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[1]["role"], "assistant");
        // Provider-origin reasoning replays; RCC-synthesized reasoning is omitted.
        let reasoning_replayed = input
            .iter()
            .any(|item| item.get("type") == Some(&json!("reasoning")) && item["id"] == "rs1");
        assert!(reasoning_replayed);
        let rcc_replayed = input
            .iter()
            .any(|item| item["id"].as_str() == Some("rcc_reason_9"));
        assert!(!rcc_replayed);
        assert_eq!(input[3]["role"], "user");
    }

    #[test]
    fn contents_continuation_rebases_gemini_candidate_turns() {
        let original = json!({"contents": [{"role": "user", "parts": [{"text": "hi"}]}]});
        let finalized = json!({
            "gemini_candidate_outcomes": [{"output_indices": [0, 1]}],
            "output": [
                {"type": "message", "content": [{"type": "text", "text": "first"}]},
                {"type": "message", "content": [{"type": "text", "text": "second"}]}
            ]
        });
        let next = build_continuation_request(
            ChatProcessEntryProtocol::Gemini,
            &original,
            &finalized,
            None,
        )
        .unwrap();
        let contents = next["contents"].as_array().unwrap();
        assert_eq!(contents.len(), 3);
        assert_eq!(contents[1]["role"], "model");
        assert_eq!(contents[2]["role"], "user");
    }

    #[test]
    fn dual_continuation_keeps_merged_messages_and_tools() {
        let original = json!({
            "input": [{"type": "message", "role": "user", "content": "go"}],
            "messages": [{"role": "user", "content": "go"}],
            "tools": [{"type": "function"}]
        });
        let finalized = json!({"output": [
            {"type": "message", "content": [{"type": "output_text", "text": "partial"}]}
        ]});
        let contribution = RefillAcceptedChatContribution {
            messages: vec![json!({"role": "user", "content": "go"})],
            tools: Some(json!([{"type": "function", "name": "f"}])),
        };
        let next = build_continuation_request(
            ChatProcessEntryProtocol::Responses,
            &original,
            &finalized,
            Some(RefillAcceptedChat::Available(contribution)),
        )
        .unwrap();
        // Non-search contribution collapses onto messages; the input twin drops.
        assert!(next.get("input").is_none());
        assert!(next["messages"].as_array().is_some());
        assert_eq!(next["tools"], json!([{"type": "function", "name": "f"}]));
    }

    #[test]
    fn merge_prepends_items_and_rebases_candidate_indices() {
        let mut finalized = json!({
            "status": "completed",
            "gemini_candidate_outcomes": [{"output_indices": [0, 1]}, {"output_indices": [0]}],
            "output": [{"type": "message", "content": [{"type": "text", "text": "last"}]}]
        });
        let prior = vec![
            json!({"type": "message", "content": [{"type": "text", "text": "prior"}]}),
            json!({"type": "message", "content": [{"type": "text", "text": "prior2"}]}),
        ];
        merge_refill_output_items(&mut finalized, &prior);
        let output = finalized["output"].as_array().unwrap();
        assert_eq!(output.len(), 3);
        assert_eq!(output[0]["content"][0]["text"], "prior");
        let outcomes = finalized["gemini_candidate_outcomes"].as_array().unwrap();
        assert_eq!(outcomes[0]["output_indices"], json!([0, 1, 2, 3]));
        assert_eq!(outcomes[1]["output_indices"], json!([2]));
    }

    #[test]
    fn usage_accumulates_saturating_and_keeps_missing_fields_absent() {
        let mut accumulated: Option<RefillUsageSummary> = None;
        accumulate_refill_usage(
            &mut accumulated,
            Some(RefillUsageSummary {
                input_tokens: Some(10),
                output_tokens: Some(5),
                total_tokens: Some(15),
                cached_tokens: None,
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        );
        accumulate_refill_usage(
            &mut accumulated,
            Some(RefillUsageSummary {
                input_tokens: Some(20),
                output_tokens: None,
                total_tokens: Some(25),
                cached_tokens: Some(2),
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        );
        let usage = accumulated.unwrap();
        assert_eq!(usage.input_tokens, Some(20));
        assert_eq!(usage.output_tokens, None);
        assert_eq!(usage.total_tokens, Some(25));
        assert_eq!(usage.cached_tokens, None);

        let mut finalized = json!({"status": "completed"});
        write_refill_usage(&mut finalized, &usage);
        let written = finalized["usage"].as_object().unwrap();
        assert!(written.contains_key("input_tokens"));
        assert!(!written.contains_key("output_tokens"));
        assert!(written.contains_key("total_tokens"));
        assert!(!written.contains_key("input_tokens_details"));

        // A round with no usage evidence marks the chain as observed.
        let mut observed: Option<RefillUsageSummary> = None;
        accumulate_refill_usage(&mut observed, None);
        assert!(observed.is_some());
    }

    #[test]
    fn accumulation_folds_usage_and_merges_items() {
        let prior_usage = Some(RefillUsageSummary {
            input_tokens: Some(10),
            output_tokens: Some(4),
            total_tokens: Some(14),
            cached_tokens: None,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        });
        let mut finalized = json!({
            "status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "last"}]}],
            "usage": {"input_tokens": 3, "output_tokens": 2, "total_tokens": 5}
        });
        let prior_items =
            vec![json!({"type": "message", "content": [{"type": "output_text", "text": "prior"}]})];
        let round_usage = RefillUsageSummary {
            input_tokens: Some(3),
            output_tokens: Some(2),
            total_tokens: Some(5),
            cached_tokens: None,
            cache_read_input_tokens: None,
            cache_creation_input_tokens: None,
        };
        apply_refill_accumulation(
            &mut finalized,
            &prior_items,
            prior_usage.as_ref(),
            Some(round_usage),
        );
        let output = finalized["output"].as_array().unwrap();
        assert_eq!(output.len(), 2);
        assert_eq!(output[0]["content"][0]["text"], "prior");
        let usage = finalized["usage"].as_object().unwrap();
        assert_eq!(usage["input_tokens"], json!(3));
        assert_eq!(usage["output_tokens"], json!(6));
        assert_eq!(usage["total_tokens"], json!(9));
    }

    #[test]
    fn refill_usage_keeps_latest_prompt_and_cache_without_doubling() {
        let mut accumulated: Option<RefillUsageSummary> = None;
        accumulate_refill_usage(
            &mut accumulated,
            Some(RefillUsageSummary {
                input_tokens: Some(100_000),
                output_tokens: Some(200),
                total_tokens: Some(100_200),
                cached_tokens: Some(98_000),
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        );
        accumulate_refill_usage(
            &mut accumulated,
            Some(RefillUsageSummary {
                input_tokens: Some(100_500),
                output_tokens: Some(500),
                total_tokens: Some(101_000),
                cached_tokens: Some(99_800),
                cache_read_input_tokens: None,
                cache_creation_input_tokens: None,
            }),
        );
        let usage = accumulated.unwrap();
        assert_eq!(usage.input_tokens, Some(100_500));
        assert_eq!(usage.cached_tokens, Some(99_800));
        assert_eq!(usage.output_tokens, Some(700));
        assert_eq!(usage.total_tokens, Some(101_200));
    }

    #[test]
    fn empty_accumulation_leaves_finalized_response_untouched() {
        let mut finalized = json!({"status": "completed", "output": []});
        apply_refill_accumulation(&mut finalized, &[], None, None);
        assert!(finalized.get("usage").is_none());
        assert_eq!(finalized["output"].as_array().unwrap().len(), 0);
    }
}
