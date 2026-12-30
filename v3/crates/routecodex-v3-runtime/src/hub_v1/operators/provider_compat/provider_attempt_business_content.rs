//! Runtime adapter for protocol-ir provider attempt business-content policy.
//!
//! Transport stream observation scheduling stays here; deliverable-content
//! judgment, event facts, empty-payload summaries and the provider adapter
//! tables are owned by `routecodex-v3-protocol-ir::provider_business_content`.

use serde_json::Value;

use super::V3HubProviderWireProtocol;
use futures_util::StreamExt;
use routecodex_v3_protocol_ir::provider_business_content::{
    self as protocol_rules, ProviderAttemptBusinessContent, ProviderBusinessProtocol,
};

fn business_protocol(protocol: V3HubProviderWireProtocol) -> ProviderBusinessProtocol {
    match protocol {
        V3HubProviderWireProtocol::Responses => ProviderBusinessProtocol::Responses,
        V3HubProviderWireProtocol::Anthropic => ProviderBusinessProtocol::Anthropic,
        V3HubProviderWireProtocol::Gemini => ProviderBusinessProtocol::Gemini,
        V3HubProviderWireProtocol::OpenAiChat => ProviderBusinessProtocol::OpenAiChat,
        V3HubProviderWireProtocol::OpenAiImages => ProviderBusinessProtocol::OpenAiImages,
    }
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
pub(crate) fn v3_provider_attempt_has_deliverable_business_content_for_source(
    source_protocol: V3HubProviderWireProtocol,
    semantic_protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    protocol_rules::provider_attempt_has_deliverable_business_content_for_source(
        business_protocol(source_protocol),
        business_protocol(semantic_protocol),
        response,
    )
}

#[allow(dead_code)]
pub(crate) fn v3_provider_attempt_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    protocol_rules::provider_attempt_has_deliverable_business_content(
        business_protocol(protocol),
        response,
    )
}

pub(crate) fn v3_gemini_prompt_feedback_is_terminal(response: &Value) -> bool {
    protocol_rules::gemini_prompt_feedback_is_terminal(response)
}

pub(crate) fn v3_gemini_candidate_finish_reason_is_filter(finish_reason: Option<&str>) -> bool {
    protocol_rules::gemini_candidate_finish_reason_is_filter(finish_reason)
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
    let reason = protocol_rules::empty_provider_attempt_failure_reason(
        business_protocol(protocol),
        response,
    );
    crate::hub_v1::V3ResponsesRelayRuntimeError::EmptyProviderAttempt(reason)
}

pub(crate) fn summarize_empty_provider_attempt(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> String {
    protocol_rules::summarize_empty_provider_attempt(business_protocol(protocol), response)
}

pub(crate) fn v3_provider_json_attempt_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    protocol_rules::provider_json_attempt_has_deliverable_business_content(
        business_protocol(protocol),
        response,
    )
}

pub(crate) fn v3_provider_json_attempt_has_deliverable_business_content_for_source(
    source_protocol: V3HubProviderWireProtocol,
    semantic_protocol: V3HubProviderWireProtocol,
    response: &Value,
) -> bool {
    protocol_rules::provider_json_attempt_has_deliverable_business_content_for_source(
        business_protocol(source_protocol),
        business_protocol(semantic_protocol),
        response,
    )
}

pub(crate) fn v3_provider_event_has_deliverable_business_content(
    protocol: V3HubProviderWireProtocol,
    event: &Value,
) -> bool {
    protocol_rules::provider_event_has_deliverable_business_content(
        business_protocol(protocol),
        event,
    )
}

/// True when the text carries at least one character a client can display.
pub(crate) fn v3_text_has_visible_content(text: &str) -> bool {
    protocol_rules::has_visible_content(text)
}

/// Complete post-governance facts. Reasoning is preserved but cannot authorize
/// success without a visible body or another independent result.
#[derive(Default)]
pub(crate) struct V3ProviderAttemptBusinessContent {
    inner: ProviderAttemptBusinessContent,
}

impl V3ProviderAttemptBusinessContent {
    pub(crate) fn observe_event(&mut self, protocol: V3HubProviderWireProtocol, event: &Value) {
        self.inner.observe_event(business_protocol(protocol), event);
    }

    pub(crate) fn has_deliverable_business_content(&self) -> bool {
        self.inner.has_deliverable_business_content()
    }
}

pub(crate) fn v3_responses_compact_summary_completed(response: &Value) -> bool {
    protocol_rules::responses_compact_summary_completed(response)
}

pub(super) fn v3_responses_output_item_has_deliverable_content(item: &Value) -> bool {
    protocol_rules::responses_output_item_has_deliverable_content(item)
}
