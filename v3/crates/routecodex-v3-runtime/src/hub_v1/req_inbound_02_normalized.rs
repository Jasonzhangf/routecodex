use super::responses_openai_codec::native_search_item;
use super::{
    encode_v3_anthropic_request_as_responses_semantic, V3HubEntryProtocol,
    V3HubReqInbound01ClientRaw, V3HubRequestSemanticProtocol,
};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubReqInbound02Normalized {
    pub(crate) previous: V3HubReqInbound01ClientRaw,
    pub(crate) semantic_protocol: V3HubRequestSemanticProtocol,
    pub(crate) canonicalized_from_responses: bool,
    pub(crate) memory_raw_capture_guidance_injected: bool,
}

/// Which request field carries the conversation history this stage will read.
///
/// Inbound canonicalization is the sole owner of that decision, because it
/// chooses the canonicalizer by entry protocol but also handles a Responses
/// request that carries the Chat shape. The refill continuation builder reads
/// this same answer, so a continuation always extends the field the next
/// execution will actually read instead of guessing from field names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3HubInboundHistoryField {
    /// The request carries both `input` and a derived Chat `messages` twin.
    /// `input` is the complete history, so the refill continuation keeps it and
    /// drops the twin instead of maintaining two competing representations.
    ResponsesDual,
    Messages,
    Input,
    Contents,
}

/// The single decision that maps a request to the field inbound will read as
/// the conversation history. Owned here so the canonicalizer and the refill
/// continuation construction cannot diverge.
// @table:decisions object=InboundOpaqueResponsesInputTypes module=runtime-inbound-normalized
const INBOUND_OPAQUE_RESPONSES_INPUT_TYPES: &[(&str, bool)] = &[
    ("agent_message", true),
    ("web_search", true),
    ("web_search_call", true),
];
// @table:decisions object=InboundCanonicalToolDeclarationTypes module=runtime-inbound-normalized
const INBOUND_CANONICAL_TOOL_DECLARATION_TYPES: &[(&str, bool)] =
    &[("namespace", true), ("function", true), ("custom", true)];

pub(crate) fn v3_hub_inbound_history_field(
    entry_protocol: V3HubEntryProtocol,
    payload: &Value,
) -> V3HubInboundHistoryField {
    match entry_protocol {
        V3HubEntryProtocol::Gemini => V3HubInboundHistoryField::Contents,
        V3HubEntryProtocol::Anthropic
        | V3HubEntryProtocol::OpenAiChat
        | V3HubEntryProtocol::OpenAiImages => V3HubInboundHistoryField::Messages,
        V3HubEntryProtocol::Responses => {
            let has_input = payload.get("input").is_some();
            let has_messages = payload.get("messages").and_then(Value::as_array).is_some();
            if has_input && has_messages {
                V3HubInboundHistoryField::ResponsesDual
            } else if has_input || !has_messages {
                V3HubInboundHistoryField::Input
            } else {
                V3HubInboundHistoryField::Messages
            }
        }
    }
}

pub fn build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(
    mut input: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, String> {
    // Reserved Responses projection carriers are runtime-owned. Remove any
    // caller-authored copy at every client ingress before a decoder can add a
    // trusted native association from the source protocol.
    if v3_caller_agent_projection_keys_present(&input.payload.0) {
        strip_caller_agent_projection_keys(Arc::make_mut(&mut input.payload.0));
    }
    normalize_v3_hub_req_inbound_02_payload(input)
}

fn normalize_v3_hub_req_inbound_02_payload(
    mut input: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, String> {
    if !input.payload.0.is_object() {
        return Err("normalize_request_losslessly canonical execution failed: request payload must be an object".to_string());
    }
    if input.entry_protocol == V3HubEntryProtocol::Responses
        && (input.payload.0.get("input").is_some()
            || input
                .payload
                .0
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .is_none())
    {
        let raw = std::mem::replace(&mut input.payload.0, Arc::new(Value::Null));
        let raw = Arc::try_unwrap(raw).unwrap_or_else(|payload| (*payload).clone());
        let canonical = responses_merged_chat_canonical(raw)?;
        input.payload.0 = Arc::new(canonical);
        return Ok(V3HubReqInbound02Normalized {
            previous: input,
            semantic_protocol: V3HubRequestSemanticProtocol::Chat,
            canonicalized_from_responses: true,
            memory_raw_capture_guidance_injected: false,
        });
    }
    if input.entry_protocol == V3HubEntryProtocol::Anthropic {
        let source_payload = std::mem::replace(&mut input.payload.0, Arc::new(Value::Null));
        let source_payload = Arc::try_unwrap(source_payload).unwrap_or_else(|arc| (*arc).clone());
        let mut responses_semantic = if source_payload.get("messages").is_none()
            && source_payload
                .get("input")
                .and_then(Value::as_array)
                .is_some()
        {
            source_payload
        } else {
            encode_v3_anthropic_request_as_responses_semantic(source_payload)
                .map_err(|error| format!("Anthropic inbound semantic projection failed: {error}"))?
        };
        let mut anthropic_preserved_fields = Vec::new();
        let mut anthropic_reasoning_effort = None;
        let mut anthropic_request_extension = None;
        if let Some(object) = responses_semantic.as_object_mut() {
            anthropic_reasoning_effort = object.remove("reasoning_effort");
            anthropic_request_extension = object.remove("routecodex_chat_extension");
            anthropic_preserved_fields.extend(routecodex_v3_config::table_fsm::matching_map(
                &[
                    "context_management",
                    "output_config",
                    "reasoning_budget_tokens",
                    "reasoning_display_policy",
                    "reasoning_thinking_mode",
                ],
                |&key| object.remove(key).map(|value| (key.to_string(), value)),
            ));
        }
        let mut canonical =
            super::responses_openai_codec::build_v3_chat_canonical_request_from_responses_semantic(
                &responses_semantic,
                input.entry_protocol,
            )
            .map_err(|error| format!("Anthropic inbound Chat canonicalization failed: {error}"))?;
        if let Some(canonical_object) = canonical.as_object_mut() {
            for (key, value) in anthropic_preserved_fields {
                canonical_object.insert(key, value);
            }
            if let Some(value) = anthropic_reasoning_effort {
                canonical_object.insert("reasoning_effort".to_string(), value);
            }
            if let Some(value) = anthropic_request_extension {
                if canonical_object.contains_key("routecodex_chat_extension") {
                    return Err(
                        "Anthropic inbound produced conflicting registered Chat extensions"
                            .to_string(),
                    );
                }
                canonical_object.insert("routecodex_chat_extension".to_string(), value);
            }
        }
        input.payload.0 = Arc::new(canonical);
        return Ok(V3HubReqInbound02Normalized {
            previous: input,
            semantic_protocol: V3HubRequestSemanticProtocol::Chat,
            canonicalized_from_responses: true,
            memory_raw_capture_guidance_injected: false,
        });
    }
    if input.entry_protocol == V3HubEntryProtocol::Gemini {
        // Gemini 客户端请求经相邻 production codec 无损归一化为 canonical Chat +
        // 已登记扩展。归一化后 standard outbound 直接消费 `messages`，不再需要
        // Gemini→X 成对 converter；工具历史交给既有 Chat Process 治理。
        let source_payload = std::mem::replace(&mut input.payload.0, Arc::new(Value::Null));
        let source_payload = Arc::try_unwrap(source_payload).unwrap_or_else(|arc| (*arc).clone());
        let canonical =
            super::gemini_request_normalization::build_v3_chat_canonical_request_from_gemini_payload(
                &source_payload,
            )
            .map_err(|error| format!("Gemini inbound Chat canonicalization failed: {error}"))?;
        input.payload.0 = Arc::new(canonical);
        return Ok(V3HubReqInbound02Normalized {
            previous: input,
            semantic_protocol: V3HubRequestSemanticProtocol::Chat,
            canonicalized_from_responses: true,
            memory_raw_capture_guidance_injected: false,
        });
    }
    if input.entry_protocol == V3HubEntryProtocol::OpenAiChat {
        use crate::protocol_tables::stage_tables::{
            run_stage, stage_tables, V3Stage, V3StageOp,
        };
        let identity_table = stage_tables()
            .and_then(|tables| tables.rules(V3Stage::RequestInbound, "openai_chat"))
            .is_ok_and(|rules| {
                !rules.is_empty() && rules.iter().all(|rule| rule.op == V3StageOp::Preserve)
            });
        if !identity_table {
            let source_payload = std::mem::replace(&mut input.payload.0, Arc::new(Value::Null));
            let source_payload =
                Arc::try_unwrap(source_payload).unwrap_or_else(|arc| (*arc).clone());
            let projected = run_stage(
                V3Stage::RequestInbound,
                "openai_chat",
                &source_payload,
                &(),
            )
            .map_err(|error| format!("OpenAI Chat inbound stage projection failed: {error}"))?;
            input.payload.0 = Arc::new(projected);
        }
        return Ok(V3HubReqInbound02Normalized {
            previous: input,
            semantic_protocol: V3HubRequestSemanticProtocol::Chat,
            canonicalized_from_responses: false,
            memory_raw_capture_guidance_injected: false,
        });
    }
    Ok(V3HubReqInbound02Normalized {
        previous: input,
        semantic_protocol: V3HubRequestSemanticProtocol::Chat,
        canonicalized_from_responses: false,
        memory_raw_capture_guidance_injected: false,
    })
}

fn merge_responses_chat_histories(
    source: &[Value],
    decoded: &[Value],
) -> Result<Vec<Value>, String> {
    if source.len() == decoded.len() {
        if let Some(merged) = source
            .iter()
            .zip(decoded)
            .map(|(source, decoded)| merge_equivalent_chat_value(source, decoded))
            .collect::<Option<Vec<_>>>()
        {
            return Ok(merged);
        }
    }
    if decoded
        .iter()
        .filter(|message| native_search_item(message).is_none())
        .count()
        == source.len()
    {
        let mut source_rows = source.iter();
        if let Some(merged) = decoded
            .iter()
            .map(|message| {
                if native_search_item(message).is_some() {
                    Some(message.clone())
                } else {
                    merge_equivalent_chat_value(source_rows.next()?, message)
                }
            })
            .collect::<Option<Vec<_>>>()
        {
            return Ok(merged);
        }
    }
    // Legacy public hook callers supply preceding Chat calls and current Responses
    // results. Decode the results first; Req04 still owns id/kind pairing.
    if decoded.iter().all(|message| message["role"] == "tool") {
        let mut merged = source.to_vec();
        for result in decoded {
            if let Some(existing) = merged.iter_mut().find(|message| {
                message["role"] == "tool"
                    && message.get("tool_call_id") == result.get("tool_call_id")
            }) {
                *existing = merge_equivalent_chat_value(existing, result).ok_or_else(|| {
                    "Responses inbound canonicalization failed: conflicting tool output representations".to_string()
                })?;
            } else {
                merged.push(result.clone());
            }
        }
        return Ok(merged);
    }
    Err(
        "Responses inbound canonicalization failed: conflicting input and messages representations"
            .to_string(),
    )
}

fn merge_equivalent_chat_value(source: &Value, decoded: &Value) -> Option<Value> {
    match (source, decoded) {
        (Value::Object(source), Value::Object(decoded)) => {
            let empty_assistant_content = |object: &serde_json::Map<String, Value>| {
                object.get("role").is_some_and(|role| role == "assistant")
                    && object
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty())
                    && object
                        .get("content")
                        .is_none_or(|content| content.is_null() || content.as_str() == Some(""))
            };
            let semantic_keys = |object: &serde_json::Map<String, Value>| {
                object
                    .keys()
                    .filter(|key| {
                        key.as_str() != "routecodex_chat_extension"
                            && !(key.as_str() == "content" && empty_assistant_content(object))
                    })
                    .cloned()
                    .collect::<Vec<_>>()
            };
            if semantic_keys(source) != semantic_keys(decoded) {
                return None;
            }
            let mut merged = source.clone();
            for (key, value) in decoded {
                if key == "routecodex_chat_extension" {
                    let mut fields = match source.get(key) {
                        Some(source) => source.as_object()?.clone(),
                        None => serde_json::Map::new(),
                    };
                    for (field, value) in value.as_object()? {
                        if let Some(existing) = fields.get(field) {
                            if existing != value {
                                return None;
                            }
                        } else {
                            fields.insert(field.clone(), value.clone());
                        }
                    }
                    merged.insert(key.clone(), Value::Object(fields));
                } else if key == "content"
                    && empty_assistant_content(source)
                    && empty_assistant_content(decoded)
                {
                    // Chat assistant tool calls permit absent/null content; the
                    // Responses codec spells that same empty content as "".
                } else if key == "content"
                    && comparable_chat_content(&source[key]) == comparable_chat_content(value)
                {
                    // Preserve the source representation; only singleton plain text
                    // is equivalent to its scalar Chat spelling.
                } else {
                    merged.insert(
                        key.clone(),
                        merge_equivalent_chat_value(&source[key], value)?,
                    );
                }
            }
            Some(Value::Object(merged))
        }
        (Value::Array(source), Value::Array(decoded)) if source.len() == decoded.len() => source
            .iter()
            .zip(decoded)
            .map(|(source, decoded)| merge_equivalent_chat_value(source, decoded))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array),
        _ if source == decoded => Some(source.clone()),
        _ => None,
    }
}

fn comparable_chat_content(content: &Value) -> &Value {
    if let Some(parts) = content.as_array() {
        if parts.len() == 1
            && parts[0].as_object().is_some_and(|part| part.len() == 2)
            && parts[0]["type"] == "text"
            && parts[0]["text"].is_string()
        {
            return &parts[0]["text"];
        }
    }
    content
}

fn responses_merged_chat_canonical(mut raw: Value) -> Result<Value, String> {
    strip_caller_agent_projection_keys(&mut raw);
    let raw = &raw;
    let mut canonical =
        super::responses_openai_codec::build_v3_chat_canonical_request_from_responses_payload_for_req_inbound_compat(raw)
            .map_err(|error| format!("Responses inbound canonicalization failed: {error}"))?;
    if let Some(source) = raw.get("messages").filter(|value| !value.is_null()) {
        let source = source.as_array().ok_or_else(|| {
            "Responses inbound canonicalization failed: messages must be an array".to_string()
        })?;
        let decoded = canonical["messages"]
            .as_array()
            .expect("codec Chat messages");
        canonical["messages"] = Value::Array(merge_responses_chat_histories(source, decoded)?);
    }
    Ok(canonical)
}

/// Inspect protocol extension positions only. Native agent business data,
/// tool arguments/results and arbitrary similarly named nested keys are opaque.
fn strip_caller_agent_projection_keys(payload: &mut Value) {
    fn strip(row: &mut Value) {
        if let Some(extension) = row
            .get_mut("routecodex_chat_extension")
            .and_then(Value::as_object_mut)
        {
            extension.remove("responses_agent_message");
            extension.remove(super::responses_openai_codec::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION);
            extension.remove("responses_tool_input_order");
            extension.remove(super::anthropic_codec::ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION);
        }
        if let Some(calls) = row.get_mut("tool_calls").and_then(Value::as_array_mut) {
            for call in calls {
                if let Some(extension) = call
                    .get_mut("routecodex_chat_extension")
                    .and_then(Value::as_object_mut)
                {
                    extension.remove("responses_agent_message");
                    extension.remove(
                        super::responses_openai_codec::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION,
                    );
                    extension.remove("responses_tool_input_order");
                    extension
                        .remove(super::anthropic_codec::ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION);
                }
            }
        }
    }
    strip(payload);
    for key in ["input", "messages"] {
        if let Some(rows) = payload.get_mut(key).and_then(Value::as_array_mut) {
            for row in rows {
                if key == "messages" || !is_opaque_responses_input_item(row) {
                    strip(row);
                }
            }
        }
    }
}

fn v3_caller_agent_projection_keys_present(payload: &Value) -> bool {
    fn present(row: &Value) -> bool {
        if row
            .get("routecodex_chat_extension")
            .and_then(Value::as_object)
            .is_some_and(|extension| {
                extension.contains_key("responses_agent_message")
                    || extension.contains_key(
                        super::responses_openai_codec::RESPONSES_NATIVE_SEARCH_ITEM_EXTENSION,
                    )
                    || extension.contains_key("responses_tool_input_order")
                    || extension.contains_key(
                        super::anthropic_codec::ANTHROPIC_NATIVE_HISTORY_LAYOUT_EXTENSION,
                    )
            })
        {
            return true;
        }
        row.get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|calls| calls.iter().any(present))
    }
    if present(payload) {
        return true;
    }
    ["input", "messages"].into_iter().any(|key| {
        payload
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|rows| {
                rows.iter().any(|row| {
                    (key == "messages" || !is_opaque_responses_input_item(row)) && present(row)
                })
            })
    })
}

fn is_opaque_responses_input_item(item: &Value) -> bool {
    item.get("type")
        .and_then(Value::as_str)
        .is_some_and(|item_type| {
            routecodex_v3_config::table_fsm::contains_key(
                INBOUND_OPAQUE_RESPONSES_INPUT_TYPES,
                item_type,
            )
        })
}

/// The complete business contribution inbound accepts for a Responses payload.
///
/// A Responses request may carry both `input` and a `messages` twin. Which side
/// owns the history is not decidable from field presence: the merge in
/// [`merge_responses_chat_histories`] contributes business extensions from
/// either side, accepts a Chat history plus decoded tool results, and rejects
/// twins that are not equivalent. The decoded `input` also lifts declarations
/// that live only in its items, such as `additional_tools`, into the effective
/// tool set. Collapsing the dual representation into one must therefore carry
/// this whole contribution, not a single raw field.
pub(crate) struct V3HubResponsesAcceptedChatContribution {
    /// The merged Chat history ReqInbound02 accepts.
    pub(crate) messages: Vec<Value>,
    /// The effective tool declarations, including those lifted out of `input`
    /// items. `None` means the request declares no tools at all.
    pub(crate) tools: Option<Value>,
}

pub(crate) fn v3_hub_responses_accepted_chat_contribution(
    payload: &Value,
) -> Result<V3HubResponsesAcceptedChatContribution, String> {
    let canonical = responses_merged_chat_canonical(payload.clone())?;
    let messages = canonical
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| "Responses accepted history must be an array".to_string())?;
    let tools = v3_hub_responses_effective_tool_declarations(payload, &canonical)?;
    Ok(V3HubResponsesAcceptedChatContribution { messages, tools })
}

/// The effective tool declarations a collapsed dual Responses request must keep.
///
/// Two things have to hold at once. Hosted and MCP declarations carry no tool
/// identity, so they must be copied from every accepted declaration source;
/// the canonical Chat request already lifts them out of `additional_tools`
/// items and standalone `web_search` items, which is why they are read from
/// there. Declarations that do carry an identity must be emitted once with the
/// final refresh winning, because the next execution feeds the whole root
/// `tools` array in as a single source and rejects two schemas for one
/// identity. Resolving through the identity registry satisfies both, and the
/// result is re-entrant for the next round.
fn v3_hub_responses_effective_tool_declarations(
    payload: &Value,
    canonical: &Value,
) -> Result<Option<Value>, String> {
    let mut hosted: Vec<Value> = Vec::new();
    for tool in canonical
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if tool
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|tool_type| {
                routecodex_v3_config::table_fsm::contains_key(
                    INBOUND_CANONICAL_TOOL_DECLARATION_TYPES,
                    tool_type,
                )
            })
        {
            continue;
        }
        if !hosted.iter().any(|seen| seen == tool) {
            hosted.push(tool.clone());
        }
    }
    let registry =
        provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry::from_request(
            payload,
            "openai-responses",
        )?;
    let declarations = registry.source_tools(&hosted);
    Ok((!declarations.is_empty()).then_some(Value::Array(declarations)))
}

#[cfg(test)]
mod tests;
