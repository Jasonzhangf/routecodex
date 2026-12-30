//! Runtime facade for protocol-ir Chat Process refill rules.

use super::{V3ChatProcessRefillDisposition, V3HubRelayResponseError};
use crate::hub_v1::{
    V3HubEntryProtocol, V3HubReqChatProcess04Governed, V3HubResponseToolCall, V3RuntimeUsageSummary,
};
use crate::refill_history::provider_refill_reasoning_items;
use routecodex_v3_protocol_ir::chat_process_resp::refill as ir;
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) fn v3_chat_process_request_has_client_tools(request_payload: &Value) -> bool {
    ir::request_has_client_tools(request_payload)
}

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

pub(crate) fn decide_v3_chat_process_refill(
    has_tool_calls: bool,
    has_source_summary: bool,
    response_completed: bool,
    has_client_tools: bool,
    has_complete_nonempty_answer: bool,
    refill_used: u32,
    max_consecutive_refills: u32,
) -> V3ChatProcessRefillDisposition {
    match ir::decide_refill(
        has_tool_calls,
        has_source_summary,
        response_completed,
        has_client_tools,
        has_complete_nonempty_answer,
        refill_used,
        max_consecutive_refills,
    ) {
        ir::RefillDecision::Continue => V3ChatProcessRefillDisposition::RequestRefill,
        ir::RefillDecision::Deliver => V3ChatProcessRefillDisposition::Deliver,
    }
}

pub(crate) type V3ChatProcessGovernedFacts = ir::RefillGovernedFacts;

pub(crate) fn collect_v3_governed_response_tool_calls(
    payload: &Value,
) -> Result<Vec<V3HubResponseToolCall>, V3HubRelayResponseError> {
    ir::collect_refill_response_tool_calls(payload)?
        .into_iter()
        .map(|call| {
            Ok(V3HubResponseToolCall {
                call_id: call.call_id,
                name: call.name,
                kind: crate::hub_v1::tool_kind(call.kind),
            })
        })
        .collect()
}

pub(crate) fn v3_chat_process_refill_max_consecutive() -> u32 {
    ir::refill_max_consecutive()
}

pub(crate) fn build_v3_chat_process_refill_continuation_request(
    entry_protocol: V3HubEntryProtocol,
    original_request_payload: &Value,
    current_execution_finalized_response: &Value,
) -> Result<Value, String> {
    let entry = super::entry_protocol(entry_protocol);
    let accepted_chat = match ir::inbound_history_field(entry, original_request_payload) {
        ir::RefillHistoryField::ResponsesDual => {
            match crate::hub_v1::req_inbound_02_normalized::v3_hub_responses_accepted_chat_contribution(
                original_request_payload,
            ) {
                Ok(contribution) => Some(ir::RefillAcceptedChat::Available(
                    ir::RefillAcceptedChatContribution {
                        messages: contribution.messages,
                        tools: contribution.tools,
                    },
                )),
                Err(_) => Some(ir::RefillAcceptedChat::Unavailable),
            }
        }
        _ => None,
    };
    ir::build_continuation_request(
        entry,
        original_request_payload,
        current_execution_finalized_response,
        accepted_chat,
    )
}

pub(crate) fn collect_v3_chat_process_business_output_items(
    finalized_response: &Value,
) -> Vec<Value> {
    ir::collect_business_output_items(finalized_response)
}

fn neutral_usage(usage: &V3RuntimeUsageSummary) -> ir::RefillUsageSummary {
    ir::RefillUsageSummary {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        total_tokens: usage.total_tokens,
        cached_tokens: usage.cached_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
    }
}

fn runtime_usage(usage: &ir::RefillUsageSummary) -> V3RuntimeUsageSummary {
    V3RuntimeUsageSummary {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
        total_tokens: usage.total_tokens,
        cached_tokens: usage.cached_tokens,
        cache_read_input_tokens: usage.cache_read_input_tokens,
        cache_creation_input_tokens: usage.cache_creation_input_tokens,
    }
}

pub(crate) fn apply_v3_chat_process_refill_accumulation(
    finalized_response: &mut Value,
    accumulated_items: &[Value],
    accumulated_usage: Option<&V3RuntimeUsageSummary>,
) {
    let round_usage = crate::hub_v1::responses_relay_runtime::extract_v3_runtime_usage_summary(
        finalized_response,
    )
    .as_ref()
    .map(neutral_usage);
    ir::apply_refill_accumulation(
        finalized_response,
        accumulated_items,
        accumulated_usage.map(neutral_usage).as_ref(),
        round_usage,
    )
}

pub(crate) fn merge_v3_chat_process_refill_output_items(
    finalized_response: &mut Value,
    accumulated: &[Value],
) {
    ir::merge_refill_output_items(finalized_response, accumulated)
}

pub(crate) fn accumulate_v3_chat_process_refill_usage(
    accumulated: &mut Option<V3RuntimeUsageSummary>,
    round: Option<V3RuntimeUsageSummary>,
) {
    let mut neutral = accumulated.as_ref().map(neutral_usage);
    ir::accumulate_refill_usage(&mut neutral, round.as_ref().map(neutral_usage));
    *accumulated = neutral.as_ref().map(runtime_usage);
}

pub(crate) fn write_v3_chat_process_refill_usage(
    finalized_response: &mut Value,
    usage: &V3RuntimeUsageSummary,
) {
    ir::write_refill_usage(finalized_response, &neutral_usage(usage))
}

fn refill_request_association(
    request: &V3HubReqChatProcess04Governed,
) -> Option<(
    routecodex_v3_protocol_ir::chat_process_resp::ChatProcessEntryProtocol,
    usize,
)> {
    let entry = super::entry_protocol(request.previous.previous.entry_protocol);
    let prior_assistants = request
        .governed_payload()
        .get("messages")?
        .as_array()?
        .iter()
        .filter(|message| message["role"] == "assistant")
        .count();
    Some((entry, prior_assistants))
}

pub(crate) fn refill_reasoning_positions(
    source: &Value,
    request: &V3HubReqChatProcess04Governed,
) -> Option<BTreeMap<usize, (usize, usize)>> {
    let (entry, prior_assistants) = refill_request_association(request)?;
    let reasoning_items: Vec<(usize, &Value)> = provider_refill_reasoning_items(source).collect();
    ir::refill_reasoning_positions(source, entry, prior_assistants, &reasoning_items)
}

#[derive(Clone, Debug)]
pub(crate) struct V3RefillPlainReasoning(ir::RefillPlainReasoning);

impl V3RefillPlainReasoning {
    pub(crate) fn capture(
        finalized: &Value,
        request: &V3HubReqChatProcess04Governed,
    ) -> Option<Self> {
        let (entry, prior_assistants) = refill_request_association(request)?;
        let reasoning_items: Vec<(usize, &Value)> =
            provider_refill_reasoning_items(finalized).collect();
        Some(Self(ir::RefillPlainReasoning::capture(
            finalized,
            entry,
            prior_assistants,
            &reasoning_items,
        )?))
    }

    pub(crate) fn restore(
        &self,
        request: &mut V3HubReqChatProcess04Governed,
    ) -> Result<(), String> {
        for (assistant, ordinal, association) in self.0.items() {
            request.insert_refill_reasoning(*assistant, *ordinal, association.clone())?;
        }
        Ok(())
    }
}
