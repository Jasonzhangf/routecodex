//! Runtime adapter for protocol-ir provider attempt business-content policy.
//!
//! Transport stream observation scheduling, runtime protocol enum bridging and
//! typed runtime-error wrapping stay here; deliverable-content judgment, event
//! facts, empty-payload summaries and provider adapter tables are owned by
//! `routecodex-v3-protocol-ir::provider_business_content`.

use futures_util::StreamExt;
use routecodex_v3_protocol_ir::provider_business_content::{
    self as protocol_rules, ProviderAttemptBusinessContent, ProviderBusinessProtocol,
};
use serde_json::Value;

use super::V3HubProviderWireProtocol;

impl From<V3HubProviderWireProtocol> for ProviderBusinessProtocol {
    fn from(protocol: V3HubProviderWireProtocol) -> Self {
        match protocol {
            V3HubProviderWireProtocol::Responses => Self::Responses,
            V3HubProviderWireProtocol::Anthropic => Self::Anthropic,
            V3HubProviderWireProtocol::Gemini => Self::Gemini,
            V3HubProviderWireProtocol::OpenAiChat => Self::OpenAiChat,
            V3HubProviderWireProtocol::OpenAiImages => Self::OpenAiImages,
        }
    }
}

pub(crate) use protocol_rules::{
    gemini_candidate_finish_reason_is_filter as v3_gemini_candidate_finish_reason_is_filter,
    gemini_prompt_feedback_is_terminal as v3_gemini_prompt_feedback_is_terminal,
    has_visible_content as v3_text_has_visible_content,
    responses_compact_summary_completed as v3_responses_compact_summary_completed,
    responses_output_item_has_deliverable_content as v3_responses_output_item_has_deliverable_content,
};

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
                let frames = decoder
                    .push(routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(chunk))
                    .map_err(|error| error.to_string())?;
                for frame in frames {
                    if super::is_v3_provider_sse_transport_keepalive_frame(frame.frame().fields()) {
                        continue;
                    }
                    let data = super::normalize_v3_provider_sse_json_data_for_event_name(
                        protocol,
                        frame.frame().fields(),
                    )?;
                    if let Some(event) = super::parse_v3_provider_sse_json_data(&data)? {
                        observation.record_provider_business_content(
                            protocol_rules::provider_event_has_deliverable_business_content(
                                protocol.into(),
                                &event,
                            ),
                        )?;
                    }
                }
                Ok(())
            })();
            if let Err(reason) = facts {
                return Err(routecodex_v3_provider_responses::V3ProviderError::ResponseBody {
                    request_id: request_id.clone(),
                    provider_id: provider_id.clone(),
                    reason,
                });
            }
        }
        item
    }))
}

pub(crate) fn v3_provider_event_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    event: &Value,
) -> bool {
    protocol_rules::provider_event_has_deliverable_business_content(protocol.into(), event)
}

pub(crate) fn v3_provider_json_attempt_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    protocol_rules::provider_json_attempt_has_deliverable_business_content(
        protocol.into(),
        response,
    )
}

/// Typed internal 502 for a complete provider attempt with no deliverable
/// business content. The failure reason is owned by protocol-ir; runtime keeps
/// the existing `V3ResponsesRelayRuntimeError` classification.
pub(crate) fn empty_provider_attempt_failure(
    protocol: V3HubProviderWireProtocol,
) -> crate::hub_v1::V3ResponsesRelayRuntimeError {
    empty_provider_attempt_failure_with_response(protocol, None)
}

pub(crate) fn empty_provider_attempt_failure_with_response(
    protocol: V3HubProviderWireProtocol,
    response: Option<&Value>,
) -> crate::hub_v1::V3ResponsesRelayRuntimeError {
    let reason = protocol_rules::empty_provider_attempt_failure_reason(protocol.into(), response);
    crate::hub_v1::V3ResponsesRelayRuntimeError::EmptyProviderAttempt(reason)
}

pub(crate) fn summarize_empty_provider_attempt(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> String {
    protocol_rules::summarize_empty_provider_attempt(protocol.into(), response)
}

/// Complete post-governance facts. Reasoning is preserved but cannot authorize
/// success without a visible body or another independent result.
#[derive(Default)]
pub(crate) struct V3ProviderAttemptBusinessContent {
    inner: ProviderAttemptBusinessContent,
}

impl V3ProviderAttemptBusinessContent {
    pub(crate) fn observe_event(&mut self, protocol: V3HubProviderWireProtocol, event: &Value) {
        self.inner.observe_event(protocol.into(), event);
    }

    pub(crate) fn has_deliverable_business_content(&self) -> bool {
        self.inner.has_deliverable_business_content()
    }
}
