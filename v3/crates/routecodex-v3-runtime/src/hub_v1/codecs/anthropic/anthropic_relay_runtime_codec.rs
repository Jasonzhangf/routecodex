use super::{V3HubProviderWireProtocol, V3HubTransportIntent};
use serde_json::Value;

use routecodex_v3_protocol_ir::ProtocolId;

pub use routecodex_v3_protocol_ir::anthropic_response_outbound::{
    anthropic_response_has_native_search_result, project_v3_anthropic_client_events,
    project_v3_openai_chat_completion_as_anthropic_message,
    project_v3_responses_error_as_anthropic_error, project_v3_responses_json_as_anthropic_events,
    project_v3_responses_json_as_anthropic_message,
};

fn client_provider_protocol_id(provider_protocol: V3HubProviderWireProtocol) -> ProtocolId {
    match provider_protocol {
        V3HubProviderWireProtocol::OpenAiChat => ProtocolId::OpenaiChat,
        V3HubProviderWireProtocol::Anthropic => ProtocolId::Anthropic,
        _ => ProtocolId::Responses,
    }
}

pub fn project_v3_anthropic_client_response_for_provider(
    semantic: &Value,
    provider_protocol: V3HubProviderWireProtocol,
    transport_intent: V3HubTransportIntent,
) -> Result<Value, routecodex_v3_protocol_ir::anthropic_codec::V3AnthropicCodecError> {
    routecodex_v3_protocol_ir::anthropic_response_outbound::
        project_v3_anthropic_client_response_for_provider_with_protocol(
            semantic,
            client_provider_protocol_id(provider_protocol),
            transport_intent == V3HubTransportIntent::Sse,
        )
}

pub(super) fn project_v3_anthropic_client_response_with_refill_prefix(
    semantic: &Value,
    provider_protocol: V3HubProviderWireProtocol,
    transport_intent: V3HubTransportIntent,
    prior_output_items: usize,
) -> Result<Value, routecodex_v3_protocol_ir::anthropic_codec::V3AnthropicCodecError> {
    routecodex_v3_protocol_ir::anthropic_response_outbound::
        project_v3_anthropic_client_response_with_refill_prefix_for_protocol(
            semantic,
            client_provider_protocol_id(provider_protocol),
            transport_intent == V3HubTransportIntent::Sse,
            prior_output_items,
        )
}
