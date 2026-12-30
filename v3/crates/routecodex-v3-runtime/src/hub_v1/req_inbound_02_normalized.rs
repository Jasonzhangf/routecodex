use super::{V3HubEntryProtocol, V3HubReqInbound01ClientRaw, V3HubRequestSemanticProtocol};
use routecodex_v3_protocol_ir::protocol_json_normalize as ir_json;
use routecodex_v3_protocol_ir::request_inbound_normalize as ir_req;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct V3HubReqInbound02Normalized {
    pub(crate) previous: V3HubReqInbound01ClientRaw,
    pub(crate) semantic_protocol: V3HubRequestSemanticProtocol,
    pub(crate) canonicalized_from_responses: bool,
    pub(crate) memory_raw_capture_guidance_injected: bool,
}

/// The accepted Chat history plus effective tool declarations for a Responses payload.
/// Runtime facade over the protocol-ir contribution; retained for existing callers.
pub(crate) struct V3HubResponsesAcceptedChatContribution {
    pub(crate) messages: Vec<Value>,
    pub(crate) tools: Option<Value>,
}

pub fn build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(
    mut input: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, String> {
    // Reserved Responses projection carriers are runtime-owned. Remove any
    // caller-authored copy at every client ingress before a decoder can add a
    // trusted native association from the source protocol.
    if ir_req::caller_agent_projection_keys_present(&input.payload.0) {
        ir_req::strip_caller_agent_projection_keys(Arc::make_mut(&mut input.payload.0));
    }
    normalize_v3_hub_req_inbound_02_payload(input)
}

fn take_payload(input: &mut V3HubReqInbound01ClientRaw) -> Value {
    let raw = std::mem::replace(&mut input.payload.0, Arc::new(Value::Null));
    Arc::try_unwrap(raw).unwrap_or_else(|payload| (*payload).clone())
}

fn set_payload(input: &mut V3HubReqInbound01ClientRaw, payload: Value) {
    input.payload.0 = Arc::new(payload);
}

fn normalize_v3_hub_req_inbound_02_payload(
    mut input: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, String> {
    if !input.payload.0.is_object() {
        return Err("normalize_request_losslessly canonical execution failed: request payload must be an object".to_string());
    }
    let entry = input.entry_protocol;
    let canonicalized = match entry {
        V3HubEntryProtocol::Responses
            if input.payload.0.get("input").is_some()
                || input
                    .payload
                    .0
                    .get("messages")
                    .and_then(Value::as_array)
                    .is_none() =>
        {
            let raw = take_payload(&mut input);
            let canonical = ir_req::responses_merged_chat_canonical(raw)?;
            set_payload(&mut input, canonical);
            true
        }
        V3HubEntryProtocol::Anthropic => {
            let raw = take_payload(&mut input);
            let canonical = ir_req::canonicalize_anthropic_inbound_request(&raw)?;
            set_payload(&mut input, canonical);
            true
        }
        V3HubEntryProtocol::Gemini => {
            // Gemini 客户端请求经相邻 production codec 无损归一化为 canonical Chat +
            // 已登记扩展。归一化后 standard outbound 直接消费 `messages`，不再需要
            // Gemini→X 成对 converter；工具历史交给既有 Chat Process 治理。
            let raw = take_payload(&mut input);
            let canonical =
                routecodex_v3_protocol_ir::gemini_request_inbound::build_v3_chat_canonical_request_from_gemini_payload(
                    &raw,
                )
                .map_err(|error| format!("Gemini inbound Chat canonicalization failed: {error}"))?;
            set_payload(&mut input, canonical);
            true
        }
        V3HubEntryProtocol::OpenAiChat => {
            let raw = take_payload(&mut input);
            let normalized = ir_json::normalize_v3_openai_chat_request_json(&raw)?;
            set_payload(&mut input, normalized);
            false
        }
        _ => false,
    };
    Ok(V3HubReqInbound02Normalized {
        previous: input,
        semantic_protocol: V3HubRequestSemanticProtocol::Chat,
        canonicalized_from_responses: canonicalized,
        memory_raw_capture_guidance_injected: false,
    })
}

/// The complete business contribution inbound accepts for a Responses payload.
pub(crate) fn v3_hub_responses_accepted_chat_contribution(
    payload: &Value,
) -> Result<V3HubResponsesAcceptedChatContribution, String> {
    let contribution = ir_req::responses_accepted_chat_contribution(payload)?;
    Ok(V3HubResponsesAcceptedChatContribution {
        messages: contribution.messages,
        tools: contribution.tools,
    })
}
