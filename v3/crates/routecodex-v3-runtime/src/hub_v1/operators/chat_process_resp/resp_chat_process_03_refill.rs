//! Chat Process refill operator: decision, continuation request, accumulation.
//!
//! Extracted from `resp_chat_process_03_governed` (P2-1). Resp03 governance owns
//! response normalization and hooks; this module owns the refill round only.
use crate::hub_v1::{
    V3HubEntryProtocol, V3HubRelayToolKind, V3HubReqChatProcess04Governed, V3HubResponseToolCall,
    V3RuntimeUsageSummary,
};
use crate::refill_history::provider_refill_reasoning_items;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

use super::{V3ChatProcessRefillDisposition, V3HubRelayResponseError};

/// Item types that prove the conversation is a tool session even when the
/// current turn does not repeat the declaration: a tool result or tool call
/// can only exist because tools were declared earlier.
const V3_CHAT_PROCESS_TOOL_SESSION_ITEM_TYPES: [&str; 6] = [
    "function_call",
    "function_call_output",
    "custom_tool_call",
    "custom_tool_call_output",
    "tool_use",
    "tool_result",
];

/// Whether the client request belongs to a tool-enabled conversation.
///
/// A declaration in this turn counts, and so does history evidence from an
/// earlier turn: a follow-up that carries the paired call/result is still a
/// tool request, so the bounded continuation stays available.
pub(crate) fn v3_chat_process_request_has_client_tools(request_payload: &Value) -> bool {
    request_payload
        .get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| !tools.is_empty())
        || request_payload
            .get("functions")
            .and_then(Value::as_array)
            .is_some_and(|functions| !functions.is_empty())
        || request_payload
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("tools")
                        .and_then(Value::as_array)
                        .is_some_and(|tools| !tools.is_empty())
                        || item
                            .get("type")
                            .and_then(Value::as_str)
                            .is_some_and(|item_type| {
                                V3_CHAT_PROCESS_TOOL_SESSION_ITEM_TYPES
                                    .iter()
                                    .any(|known| *known == item_type)
                            })
                })
            })
        || request_payload
            .get("messages")
            .and_then(Value::as_array)
            .is_some_and(|messages| {
                messages.iter().any(|message| {
                    message
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty())
                        || message
                            .get("role")
                            .and_then(Value::as_str)
                            .is_some_and(|role| role == "tool")
                        || message
                            .get("content")
                            .and_then(Value::as_array)
                            .is_some_and(|parts| {
                                parts.iter().any(|part| {
                                    part.get("type").and_then(Value::as_str).is_some_and(
                                        |part_type| {
                                            V3_CHAT_PROCESS_TOOL_SESSION_ITEM_TYPES
                                                .iter()
                                                .any(|known| *known == part_type)
                                        },
                                    )
                                })
                            })
                })
            })
        || request_payload
            .get("contents")
            .and_then(Value::as_array)
            .is_some_and(|contents| {
                contents.iter().any(|content| {
                    content
                        .get("parts")
                        .and_then(Value::as_array)
                        .is_some_and(|parts| {
                            parts.iter().any(|part| {
                                part.get("functionCall").is_some()
                                    || part.get("functionResponse").is_some()
                            })
                        })
                })
            })
}

/// Whether the finalized canonical response already contains a complete
/// nonempty deliverable business answer.
pub(crate) fn v3_chat_process_response_has_complete_nonempty_answer(
    finalized_response: &Value,
) -> bool {
    finalized_response
        .get("status")
        .and_then(Value::as_str)
        .map(str::trim)
        == Some("completed")
        && crate::hub_v1::v3_provider_json_attempt_has_deliverable_business_content(
            crate::hub_v1::V3HubProviderWireProtocol::Responses,
            finalized_response,
        )
}

/// The single shared refill policy for Direct-registered hooks and Relay.
/// Contract: no governed tool call AND no source-explicit non-empty summary AND
/// not (toolless client request with complete nonempty answer) AND a remaining
/// consecutive-refill budget ask for one more execution. A real error never
/// reaches this decision (it is handled by the Error chain first).
/// 0 disables refill; N allows at most N new executions beyond the original.
pub(crate) fn decide_v3_chat_process_refill(
    has_tool_calls: bool,
    has_source_summary: bool,
    response_completed: bool,
    has_client_tools: bool,
    has_complete_nonempty_answer: bool,
    refill_used: u32,
    max_consecutive_refills: u32,
) -> V3ChatProcessRefillDisposition {
    let ctx = crate::operation_runner::V3RefillOpContext {
        has_tool_calls,
        has_source_summary,
        response_completed,
        deliver_immediately: false,
        has_client_tools,
        has_complete_nonempty_answer,
        refill_used,
        max_consecutive_refills,
        has_finalized_response: true,
        deadline_active: true,
    };
    let state = if refill_used == 0 {
        crate::operation_runner::V3RefillChainState::InitialRound
    } else {
        crate::operation_runner::V3RefillChainState::RefillRound { used: refill_used }
    };
    match crate::operation_runner::evaluate_refill_round(state, &ctx) {
        crate::operation_runner::V3RefillTransitionPlan::ContinueRefill { .. } => {
            V3ChatProcessRefillDisposition::RequestRefill
        }
        crate::operation_runner::V3RefillTransitionPlan::DeliverFinal => {
            V3ChatProcessRefillDisposition::Deliver
        }
    }
}

#[derive(Debug)]
enum ResponseItemMatch {
    Exact(&'static str),
    Suffix(&'static str),
    Any,
}

/// Direct and Relay refill share the structural item-type decision. The lowest
/// rank wins uniquely. An output carrying a call_id is not a new call.
fn v3_governed_tool_call_kind(
    item_type: &str,
) -> Result<Option<V3HubRelayToolKind>, V3HubRelayResponseError> {
    use ResponseItemMatch::{Any, Exact, Suffix};
    use V3HubRelayToolKind::{Custom, Function, Mcp, Native};
    // @table:decisions object=GovernedToolCallKind module=chat-process-resp
    const RULES: &[(ResponseItemMatch, i32, Option<V3HubRelayToolKind>)] = &[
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
    .map_err(|_| V3HubRelayResponseError::RefillRuleDecision {
        reason: "conflicting structural tool-call declarations before refill",
    })?
    .map(|row| row.2)
    .ok_or(V3HubRelayResponseError::RefillRuleDecision {
        reason: "missing structural tool-call decision before refill",
    })
}

/// Structural tool-call facts for Direct response payloads.
///
/// Direct does not run the Relay `Resp03` governance stage, so the refill
/// decision still needs one source for "has a real tool call". Only emptiness
/// is consumed by the policy; call identity fields are populated for the
/// shared `V3HubResponseToolCall` shape and must not be projected into any
/// business payload.
pub(crate) fn collect_v3_governed_response_tool_calls(
    payload: &Value,
) -> Result<Vec<V3HubResponseToolCall>, V3HubRelayResponseError> {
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
        let Some(kind) = v3_governed_tool_call_kind(item_type)? else {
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
        calls.push(V3HubResponseToolCall {
            call_id,
            name,
            kind,
        });
    }
    Ok(calls)
}

/// The explicit continuation instruction appended as the last user turn of a
/// bounded refill request. It asks the model to keep going and to call a tool
/// when the task still needs one, so a silent stop can recover without the
/// proxy inventing any business content.
pub(crate) const V3_CHAT_PROCESS_REFILL_INSTRUCTION: &str =
    "继续执行尚未完成的任务；需要工具时直接调用工具；如果任务已完成，请给出完成总结。";

/// Compiled request-local refill budget. This is the single runtime accessor so
/// the selection decision and the launch decision cannot drift. The compiled
/// `internal.toml` value is the only production source; the config crate's
/// effective accessor exists so public-entry tests can inject the same typed
/// policy input.
pub(crate) fn v3_chat_process_refill_max_consecutive() -> u32 {
    routecodex_v3_config::internal::v3_effective_chat_process_refill_max()
}

/// Facts the Chat Process owner hands back to the Relay response-hook caller so
/// Runtime can apply the shared refill policy without re-reading the governed
/// payload or duplicating a decision.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct V3ChatProcessGovernedFacts {
    pub(crate) has_tool_calls: bool,
    /// Source-explicit non-empty summary captured BEFORE governance could
    /// synthesize RCC reasoning summary content.
    pub(crate) has_source_summary: bool,
}

/// Build the standard continuation request for one refill execution.
///
/// The original payload is cloned and every unrelated field is kept verbatim
/// (model, instructions, tools, tool_choice, reasoning, parallel tool calls and
/// unknown business extensions). The entry protocol decides which field carries
/// the conversation history: `messages` for Chat and Anthropic, `input` for
/// Responses, `contents` for Gemini. That is the same field the next execution's
/// inbound canonicalization reads, so the appended history actually becomes the
/// next provider request. Each collected business item of the just-finished
/// execution is appended as an assistant turn; a provider-origin reasoning item
/// with real identity and opaque continuation material is appended verbatim
/// because the target protocol can express it, while RCC-synthesized reasoning
/// is not replayable source material and is omitted. The refill instruction is
/// appended as a new user turn. No counter, state or control field ever enters
/// the payload.
pub(crate) fn build_v3_chat_process_refill_continuation_request(
    entry_protocol: V3HubEntryProtocol,
    original_request_payload: &Value,
    current_execution_finalized_response: &Value,
) -> Result<Value, String> {
    let mut payload = original_request_payload.clone();
    let Some(payload_object) = payload.as_object_mut() else {
        return Err("refill continuation requires an object request payload".to_string());
    };
    // Inbound canonicalization owns the representation decision, including the
    // Responses entry that carries the Chat shape. Ask it instead of sniffing
    // field names: extending a field the next execution will not read leaves
    // the provider request unchanged, and writing a second history form makes
    // canonicalization fail on conflicting histories.
    let history_field = crate::hub_v1::req_inbound_02_normalized::v3_hub_inbound_history_field(
        entry_protocol,
        original_request_payload,
    );
    // `ResponsesDual` means the request carried both `input` and a `messages`
    // twin. Which side owns the history is not decidable from field presence:
    // inbound merges the decoded `input` with the twin, and the merge is a
    // single complete history that carries business extensions contributed by
    // either side (for example a provider-origin reasoning id and encrypted
    // content on the input side, or a `routecodex_chat_extension` carried only
    // by the messages twin). Use that accepted merged history when inbound
    // accepts it. When the twins are not equivalent (the Responses Direct
    // entry decodes `input` only and never merges), keep `input` as the single
    // owner and drop the derived twin; extending one raw field while the
    // other still exists would make the next inbound reject the request.
    let mut use_messages_history = history_field
        == crate::hub_v1::req_inbound_02_normalized::V3HubInboundHistoryField::Messages;
    if history_field
        == crate::hub_v1::req_inbound_02_normalized::V3HubInboundHistoryField::ResponsesDual
    {
        match crate::hub_v1::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
            original_request_payload,
        ) {
            Ok(contribution) => {
                if contribution.messages.iter().any(|message| {
                    crate::hub_v1::responses_openai_codec::native_search_item(message).is_some()
                }) {
                    // Re-enter through native input so the next ingress decodes
                    // the search history again at its normal trust boundary.
                    let mut input =
                        crate::hub_v1::request_outbound_format::build_responses_input_from_chat_messages(
                            &contribution.messages,
                        )?;
                    // This is a new ingress payload, not provider wire. Keep
                    // the accepted ordinary result's explicit Anthropic error
                    // marker in its existing Responses business representation.
                    // Native associations still come only from decoding input.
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
                // The decoded `input` can lift tool declarations that only its
                // items carry (for example `additional_tools`) into the
                // canonical tool set, with the same refresh priority a root
                // declaration has for the next execution. Dropping `input`
                // must not drop that contribution.
                if let Some(tools) = contribution.tools {
                    payload_object.insert("tools".to_string(), tools);
                }
            }
            Err(_) => {
                payload_object.remove("messages");
            }
        }
    }
    if use_messages_history {
        let messages = payload_object
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation messages must be an array".to_string())?;
        // Fold same-turn provider reasoning and assistant content exactly like
        // the inbound Responses->Chat canonicalizer. A standalone reasoning
        // carrier row would otherwise project an extra empty assistant message
        // and split one assistant turn into several messages.
        let mut pending_tool_message_index: Option<usize> = None;
        let mut pending_tool_adjacent_deferred_messages: Vec<Value> = Vec::new();
        let mut turn_assistant_tail_index: Option<usize> = None;
        for item in
            collect_v3_chat_process_business_output_items(current_execution_finalized_response)
                .into_iter()
                .map(v3_chat_process_refill_history_item)
        {
            match item.get("type").and_then(Value::as_str) {
                Some("message") => {
                    let message = crate::hub_v1::
                        build_v3_chat_assistant_message_from_responses_output_item(&item)
                        .map_err(|error| {
                            format!(
                                "refill continuation cannot convert a business Responses message to a Chat assistant message: {error}"
                            )
                        })?;
                    crate::hub_v1::responses_openai_codec::
                        append_v3_openai_chat_message_preserving_tool_adjacency(
                            messages,
                            &mut pending_tool_message_index,
                            &mut pending_tool_adjacent_deferred_messages,
                            message,
                            turn_assistant_tail_index,
                        )?;
                    turn_assistant_tail_index = Some(messages.len() - 1);
                }
                // A provider-origin reasoning item carries the real `id` and
                // opaque fields such as `encrypted_content`. RCC-synthesized
                // reasoning (`rcc_reason_*`) has no provider identity and must
                // not be replayed as if it were source material.
                Some("reasoning")
                    if item
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| {
                            !id.trim().is_empty() && !id.starts_with("rcc_reason_")
                        }) =>
                {
                    if let Some(message) = crate::hub_v1::
                        build_v3_chat_assistant_reasoning_message_from_responses_output_item(
                            &item,
                        )
                    {
                        crate::hub_v1::responses_openai_codec::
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
            "content": V3_CHAT_PROCESS_REFILL_INSTRUCTION,
        }));
        return Ok(payload);
    }
    // A Gemini client request carries its history under `contents`, and the
    // Gemini inbound canonicalization rebuilds `messages` from `contents`
    // only. The continuation must therefore extend that same representation;
    // writing `input` here would leave the next provider request identical to
    // the first one, without the answer and without the instruction.
    if history_field == crate::hub_v1::req_inbound_02_normalized::V3HubInboundHistoryField::Contents
    {
        let contents = payload_object
            .get_mut("contents")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation contents must be an array".to_string())?;
        let items =
            collect_v3_chat_process_business_output_items(current_execution_finalized_response)
                .into_iter()
                .map(v3_chat_process_refill_history_item)
                .collect::<Vec<_>>();
        let mut append = |model_parts: Vec<Value>| {
            if !model_parts.is_empty() {
                contents.push(json!({"role": "model", "parts": model_parts}));
            }
        };
        // Each native Gemini Part was projected into its own output item.
        // Recover the original model turn using the canonical candidate indices.
        // Independent Responses messages retain their own reasoning boundaries.
        if let Some(candidates) = current_execution_finalized_response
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
                    parts.extend(v3_chat_process_refill_gemini_parts(item));
                }
                append(parts);
            }
        } else {
            for item in &items {
                append(v3_chat_process_refill_gemini_parts(item));
            }
        }
        contents.push(json!({
            "role": "user",
            "parts": [{"text": V3_CHAT_PROCESS_REFILL_INSTRUCTION}],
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
    for item in collect_v3_chat_process_business_output_items(current_execution_finalized_response)
        .into_iter()
        .map(v3_chat_process_refill_history_item)
    {
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        if item_type != "message" {
            // A provider-origin reasoning item carries the real `id` and
            // opaque fields such as `encrypted_content`, so it is valid
            // continuation input for the target protocol. RCC-synthesized
            // reasoning (`rcc_reason_*`) has no provider identity and must not
            // be replayed as if it were source material. Tool calls stay out:
            // their result belongs to the client's next turn, not to this
            // message-only continuation.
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
        "content": [{"type": "input_text", "text": V3_CHAT_PROCESS_REFILL_INSTRUCTION}],
    }));
    payload_object.insert("input".to_string(), input);
    Ok(payload)
}

#[derive(Clone, Copy)]
enum Association {
    Previous,
    Next,
}

/// Chat folds reasoning into the previous assistant. Native Gemini contents
/// keep separate turns, with reasoning before text. Native histories need
/// the governed Responses association restored alongside private IDs.
// @table:decisions object=RefillToolOutputItemTypes module=runtime-resp03-refill
const REFILL_TOOL_OUTPUT_ITEM_TYPES: &[(&str, bool)] = &[
    ("function_call_output", true),
    ("custom_tool_call_output", true),
    ("tool_search_output", true),
];
// @table:decisions object=RefillTextPartTypes module=runtime-resp03-refill
const REFILL_TEXT_PART_TYPES: &[(&str, bool)] = &[("output_text", true), ("text", true)];

fn refill_association(entry: V3HubEntryProtocol) -> (Association, bool) {
    use Association::*;
    use V3HubEntryProtocol::*;
    // @table:decisions object=RefillReasoningAssociation module=chat-process-resp
    const RULES: &[(V3HubEntryProtocol, Association, bool)] = &[
        (Responses, Previous, false),
        (OpenAiChat, Previous, false),
        (Anthropic, Previous, true),
        (Gemini, Next, true),
    ];
    routecodex_v3_config::table_fsm::decide_one(RULES, |row| row.0 == entry, |row| (row.1, row.2))
        .expect("each refill ingress has one reasoning association")
}

/// Bind each provider item to an absolute assistant turn and its position
/// within that turn, independent of later additions to the conversation.
pub(crate) fn refill_reasoning_positions(
    source: &Value,
    request: &V3HubReqChatProcess04Governed,
) -> Option<BTreeMap<usize, (usize, usize)>> {
    use Association::*;
    let (direction, _) = refill_association(request.previous.previous.entry_protocol);
    let prior_assistants = request
        .governed_payload()
        .get("messages")?
        .as_array()?
        .iter()
        .filter(|message| message["role"] == "assistant")
        .count();
    let messages: Vec<_> = source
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
    for (index, _) in provider_refill_reasoning_items(source) {
        let before = messages.partition_point(|m| *m < index);
        let assistant = match direction {
            Previous => before.saturating_sub(1),
            Next => before.min(last),
        };
        positions.insert(index, (prior_assistants + assistant, ordinals[assistant]));
        ordinals[assistant] += 1;
    }
    Some(positions)
}

/// Keep the governed business association on the refill carrier, never in
/// a native text part.
#[derive(Clone, Debug)]
pub(crate) struct V3RefillPlainReasoning(Vec<(usize, usize, Value)>);

impl V3RefillPlainReasoning {
    pub(crate) fn capture(
        finalized: &Value,
        request: &V3HubReqChatProcess04Governed,
    ) -> Option<Self> {
        use crate::hub_v1::responses_openai_codec::RESPONSES_REASONING_ITEMS_EXTENSION;
        let (_, restore_plain) = refill_association(request.previous.previous.entry_protocol);
        if !restore_plain {
            return None;
        }
        let positions = refill_reasoning_positions(finalized, request)?;
        let mut items = Vec::new();
        for (index, item) in provider_refill_reasoning_items(finalized) {
            let (assistant, ordinal) = positions[&index];
            let message = crate::hub_v1::build_v3_chat_assistant_reasoning_message_from_responses_output_item(item)?;
            let association = message["routecodex_chat_extension"]
                [RESPONSES_REASONING_ITEMS_EXTENSION]
                .as_array()?
                .iter()
                .find(|entry| entry["id"] == item["id"])?;
            items.push((assistant, ordinal, association.clone()));
        }
        (!items.is_empty()).then_some(Self(items))
    }

    pub(crate) fn restore(
        &self,
        request: &mut V3HubReqChatProcess04Governed,
    ) -> Result<(), String> {
        for (assistant, ordinal, item) in &self.0 {
            request.insert_refill_reasoning(*assistant, *ordinal, item.clone())?;
        }
        Ok(())
    }
}

/// Native Gemini business parts the governed projection keeps verbatim.
const V3_GEMINI_NATIVE_PART_KEYS: [&str; 4] = [
    "inlineData",
    "fileData",
    "executableCode",
    "codeExecutionResult",
];

/// Project one governed business message into representable Gemini `Parts`.
///
/// Governance keeps the provider's parts and only adds canonical framing: a
/// text part arrives as `output_text` while still carrying its native siblings
/// (for example `thoughtSignature`), and a native part such as `inlineData`
/// arrives verbatim. Only the canonical framing field is removed. Dropping the
/// native parts would silently shrink the continuation history of a round that
/// delivered multimodal business content, and an empty text part is not a valid
/// Gemini Part.
fn v3_chat_process_refill_gemini_parts(business_message: &Value) -> Vec<Value> {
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
                // A sibling native part in the same message still carries the
                // real business content, so skip only this empty Part.
                continue;
            }
            let mut part = row.clone();
            part.remove("type");
            parts.push(Value::Object(part));
            continue;
        }
        if routecodex_v3_config::table_fsm::matching(&V3_GEMINI_NATIVE_PART_KEYS, |key| {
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

/// Collect the business output items of one execution response, in order.
///
/// Every item shape is kept verbatim, including reasoning items: an earlier
/// round's reasoning is real business content that the final standard result
/// must still carry. Only the continuation *request* replays messages (see
/// `build_v3_chat_process_refill_continuation_request`), because a provider
/// regenerates its own reasoning for the next round and cannot accept an
/// invented reasoning item without source identity.
pub(crate) fn collect_v3_chat_process_business_output_items(
    finalized_response: &Value,
) -> Vec<Value> {
    finalized_response
        .get("output")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Fold one round's business item into the assistant-message shape the
/// continuation replay reads.
///
/// A canonical shape can carry assistant text as a bare `output_text` item:
/// that is what the OpenAI Chat provider canonicalization produces for
/// `message.content`, and the same row the Responses, Gemini and Anthropic
/// canonical shapes wrap inside a `message` item's `content`. The replay folds
/// assistant business content from `message` items, so leaving the bare form
/// untouched silently drops the answer that the next round has to continue.
/// Normalizing here keeps that rule in its single owner rather than teaching
/// every history branch a second item shape.
fn v3_chat_process_refill_history_item(item: Value) -> Value {
    match item.get("type").and_then(Value::as_str) {
        Some("output_text") => json!({
            "type": "message",
            "role": "assistant",
            "content": [item],
        }),
        _ => item,
    }
}

/// Fold prior-round business items and usage into this execution's governed
/// payload, before it is projected to the client protocol.
///
/// Only a refill round calls this: the continuation decision already proved
/// this execution produced no real tool call, so prior rounds carry message
/// business content only. The last execution stays authoritative for its own
/// item order, status and terminal fields; prior items only extend the front of
/// `output`. Usage keeps the latest round's prompt/cache snapshot while summing
/// `output_tokens` across rounds and recomputing `total_tokens`.
pub(crate) fn apply_v3_chat_process_refill_accumulation(
    finalized_response: &mut Value,
    accumulated_items: &[Value],
    accumulated_usage: Option<&V3RuntimeUsageSummary>,
) {
    if accumulated_items.is_empty() {
        return;
    }
    // The delivered total must cover every round, so the final execution's own
    // usage is folded in here before write-back.
    let mut total = accumulated_usage.cloned();
    accumulate_v3_chat_process_refill_usage(
        &mut total,
        crate::hub_v1::responses_relay_runtime::extract_v3_runtime_usage_summary(
            finalized_response,
        ),
    );
    merge_v3_chat_process_refill_output_items(finalized_response, accumulated_items);
    if let Some(total) = total.as_ref() {
        write_v3_chat_process_refill_usage(finalized_response, total);
    }
}

/// Merge prior-round business items in front of the last execution's output.
///
/// The last execution stays authoritative for its own item order, ids, status
/// and terminal fields; accumulated items only extend the front of `output`.
/// A missing or non-array `output` is left untouched.
pub(crate) fn merge_v3_chat_process_refill_output_items(
    finalized_response: &mut Value,
    accumulated: &[Value],
) {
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
    rebase_v3_chat_process_refill_candidate_output_indices(finalized_response, accumulated.len());
}

/// Keep the native Gemini candidate association valid after the merge.
///
/// A Gemini provider response records which `output` positions each candidate
/// produced (`gemini_candidate_outcomes[].output_indices`), and the native
/// Gemini client projection emits business content by following those
/// positions. Prepending prior rounds therefore has two consequences: every
/// index of this round moves past the prepended prefix, and the prefix itself
/// must stay reachable or the earlier rounds would never reach the client.
/// The prefix joins the first candidate, which is the candidate a Gemini
/// client reads as the answer.
fn rebase_v3_chat_process_refill_candidate_output_indices(
    finalized_response: &mut Value,
    prepended: usize,
) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillUsageFieldKind {
    InputTokens,
    CachedTokens,
    CacheReadInputTokens,
    CacheCreationInputTokens,
    OutputTokens,
    TotalTokens,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefillUsageFoldMode {
    LatestRoundSnapshot,
    SumAcrossRounds,
    RecomputeFromLatestPromptAndSummedOutput,
}

// @table:decisions object=RefillUsageFoldPolicy module=chat-process-resp
const REFILL_USAGE_FOLD_POLICY: &[(RefillUsageFieldKind, RefillUsageFoldMode)] = &[
    (
        RefillUsageFieldKind::InputTokens,
        RefillUsageFoldMode::LatestRoundSnapshot,
    ),
    (
        RefillUsageFieldKind::CachedTokens,
        RefillUsageFoldMode::LatestRoundSnapshot,
    ),
    (
        RefillUsageFieldKind::CacheReadInputTokens,
        RefillUsageFoldMode::LatestRoundSnapshot,
    ),
    (
        RefillUsageFieldKind::CacheCreationInputTokens,
        RefillUsageFoldMode::LatestRoundSnapshot,
    ),
    (
        RefillUsageFieldKind::OutputTokens,
        RefillUsageFoldMode::SumAcrossRounds,
    ),
    (
        RefillUsageFieldKind::TotalTokens,
        RefillUsageFoldMode::RecomputeFromLatestPromptAndSummedOutput,
    ),
];

fn refill_usage_field_value(
    summary: &V3RuntimeUsageSummary,
    field: RefillUsageFieldKind,
) -> Option<u64> {
    match field {
        RefillUsageFieldKind::InputTokens => summary.input_tokens,
        RefillUsageFieldKind::CachedTokens => summary.cached_tokens,
        RefillUsageFieldKind::CacheReadInputTokens => summary.cache_read_input_tokens,
        RefillUsageFieldKind::CacheCreationInputTokens => summary.cache_creation_input_tokens,
        RefillUsageFieldKind::OutputTokens => summary.output_tokens,
        RefillUsageFieldKind::TotalTokens => summary.total_tokens,
    }
}

fn refill_usage_field_mut(
    summary: &mut V3RuntimeUsageSummary,
    field: RefillUsageFieldKind,
) -> &mut Option<u64> {
    match field {
        RefillUsageFieldKind::InputTokens => &mut summary.input_tokens,
        RefillUsageFieldKind::CachedTokens => &mut summary.cached_tokens,
        RefillUsageFieldKind::CacheReadInputTokens => &mut summary.cache_read_input_tokens,
        RefillUsageFieldKind::CacheCreationInputTokens => &mut summary.cache_creation_input_tokens,
        RefillUsageFieldKind::OutputTokens => &mut summary.output_tokens,
        RefillUsageFieldKind::TotalTokens => &mut summary.total_tokens,
    }
}

/// Accumulate one completed refill round's usage into the running summary.
///
/// Prompt and cache fields (`input_tokens`, `cached_tokens`,
/// `cache_read_input_tokens`, `cache_creation_input_tokens`) represent the
/// latest round's context snapshot rather than sums across rounds, so refill
/// rounds never double-count the conversation prompt or distort cache hit rate.
/// `output_tokens` sums across all completed rounds, and `total_tokens` is
/// recomputed from the latest round's prompt portion plus summed output.
///
/// Missing stays missing: if any round lacks usage evidence entirely, the
/// final round being `None` marks every field unknown; if an earlier round
/// lacked usage, latest prompt/cache snapshots remain from the latest round
/// while cumulative `output_tokens` and `total_tokens` remain `None`.
pub(crate) fn accumulate_v3_chat_process_refill_usage(
    accumulated: &mut Option<V3RuntimeUsageSummary>,
    round: Option<V3RuntimeUsageSummary>,
) {
    let Some(round) = round else {
        // One completed round was observed and carried no usage evidence: every
        // field is unknown for the chain. Keeping `Some(default)` records that
        // fact instead of leaving the state indistinguishable from "not
        // started", which would let the next round be adopted as round one.
        *accumulated = Some(V3RuntimeUsageSummary::default());
        return;
    };
    let Some(accumulated) = accumulated.as_mut() else {
        *accumulated = Some(round);
        return;
    };
    for &(field, mode) in REFILL_USAGE_FOLD_POLICY {
        let round_value = refill_usage_field_value(&round, field);
        let next_value = match mode {
            RefillUsageFoldMode::LatestRoundSnapshot => round_value,
            RefillUsageFoldMode::SumAcrossRounds => {
                match (*refill_usage_field_mut(accumulated, field), round_value) {
                    (Some(current), Some(value)) => Some(current.saturating_add(value)),
                    _ => None,
                }
            }
            RefillUsageFoldMode::RecomputeFromLatestPromptAndSummedOutput => round
                .total_tokens
                .zip(round.output_tokens)
                .zip(accumulated.output_tokens)
                .map(|((round_total, round_out), sum_out)| {
                    round_total
                        .saturating_sub(round_out)
                        .saturating_add(sum_out)
                }),
        };
        *refill_usage_field_mut(accumulated, field) = next_value;
    }
}

/// Write an accumulated usage summary into a finalized response.
///
/// Only fields that are actually `Some` are written. The object is rebuilt from
/// the accumulated evidence so a field missing in any round never reappears
/// from the last round's usage.
pub(crate) fn write_v3_chat_process_refill_usage(
    finalized_response: &mut Value,
    usage: &V3RuntimeUsageSummary,
) {
    let Some(response_object) = finalized_response.as_object_mut() else {
        return;
    };
    let mut usage_object = Map::new();
    if let Some(value) = usage.input_tokens {
        usage_object.insert("input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.output_tokens {
        usage_object.insert("output_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.total_tokens {
        usage_object.insert("total_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cached_tokens {
        usage_object.insert(
            "input_tokens_details".to_string(),
            json!({"cached_tokens": value}),
        );
    }
    if let Some(value) = usage.cache_read_input_tokens {
        usage_object.insert("cache_read_input_tokens".to_string(), Value::from(value));
    }
    if let Some(value) = usage.cache_creation_input_tokens {
        usage_object.insert(
            "cache_creation_input_tokens".to_string(),
            Value::from(value),
        );
    }
    if usage_object.is_empty() {
        // No observed field: keep usage absent rather than fabricating 0s.
        response_object.remove("usage");
    } else {
        response_object.insert("usage".to_string(), Value::Object(usage_object));
    }
}
