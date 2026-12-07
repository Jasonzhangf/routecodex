//! refill 请求构造：把本轮业务历史追加成下一次执行的续写请求。

use serde_json::{json, Value};

use super::*;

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
    let history_field = super::req_inbound_02_normalized::v3_hub_inbound_history_field(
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
    let mut use_messages_history =
        history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::Messages;
    if history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::ResponsesDual {
        match super::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
            original_request_payload,
        ) {
            Ok(contribution) => {
                if contribution.messages.iter().any(|message| {
                    super::responses_openai_codec::native_search_item(message).is_some()
                }) {
                    // Re-enter through native input so the next ingress decodes
                    // the search history again at its normal trust boundary.
                    let mut input =
                        super::request_outbound_format::build_responses_input_from_chat_messages(
                            &contribution.messages,
                        )?;
                    // This is a new ingress payload, not provider wire. Keep
                    // the accepted ordinary result's explicit Anthropic error
                    // marker in its existing Responses business representation.
                    // Native associations still come only from decoding input.
                    for item in input.as_array_mut().expect("Responses input array") {
                        if !matches!(
                            item["type"].as_str(),
                            Some(
                                "function_call_output"
                                    | "custom_tool_call_output"
                                    | "tool_search_output"
                            )
                        ) {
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
    if history_field == super::req_inbound_02_normalized::V3HubInboundHistoryField::Contents {
        let contents = payload_object
            .get_mut("contents")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| "refill continuation contents must be an array".to_string())?;
        let mut model_parts: Vec<Value> = Vec::new();
        for item in
            collect_v3_chat_process_business_output_items(current_execution_finalized_response)
                .into_iter()
                .map(v3_chat_process_refill_history_item)
        {
            // Refill only runs when the round produced no real tool call, so
            // the replayable business content is the assistant message parts.
            if item.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            model_parts.extend(v3_chat_process_refill_gemini_parts(&item));
        }
        if !model_parts.is_empty() {
            contents.push(json!({"role": "model", "parts": model_parts}));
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
    for part in business_message
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(row) = part.as_object() else {
            continue;
        };
        if matches!(
            row.get("type").and_then(Value::as_str),
            Some("output_text" | "text")
        ) {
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
        if V3_GEMINI_NATIVE_PART_KEYS
            .iter()
            .any(|key| row.contains_key(*key))
        {
            parts.push(part.clone());
        }
    }
    parts
}
