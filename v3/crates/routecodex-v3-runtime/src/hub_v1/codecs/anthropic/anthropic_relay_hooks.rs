use super::{
    anthropic_codec::encode_v3_anthropic_request_as_responses_semantic,
    build_v3_hub_req_inbound_01_client_raw,
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01, V3AnthropicCodecError,
    V3HubEntryProtocol, V3HubOpaquePayload, V3HubReqInbound01ClientRaw,
    V3HubReqInbound02Normalized, V3HubTransportIntent,
};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3AnthropicRelayProtocolHookError {
    #[error("Anthropic Relay hook accepts only the Anthropic entry protocol")]
    EntryProtocolNotAnthropic,
    #[error("Anthropic Relay inbound normalization failed: {0}")]
    Normalization(String),
    #[error(transparent)]
    Codec(#[from] V3AnthropicCodecError),
}

impl V3HubReqInbound02Normalized {
    pub fn payload(&self) -> &Value {
        &self.previous.payload.0
    }

    pub fn entry_protocol(&self) -> V3HubEntryProtocol {
        self.previous.entry_protocol
    }

    pub fn transport_intent(&self) -> V3HubTransportIntent {
        self.previous.transport_intent
    }

    pub fn node_id(&self) -> &'static str {
        "V3HubReqInbound02Normalized"
    }
}

pub fn run_v3_anthropic_relay_runtime_req_inbound(
    raw: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, V3AnthropicRelayProtocolHookError> {
    if raw.entry_protocol != V3HubEntryProtocol::Anthropic {
        return Err(V3AnthropicRelayProtocolHookError::EntryProtocolNotAnthropic);
    }
    let V3HubReqInbound01ClientRaw {
        payload,
        entry_protocol,
        invocation_source,
        transport_intent,
    } = raw;
    let V3HubOpaquePayload(payload) = payload;
    let payload = Arc::try_unwrap(payload).unwrap_or_else(|arc| (*arc).clone());
    let payload = encode_v3_anthropic_request_as_responses_semantic(payload)?;
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(
        build_v3_hub_req_inbound_01_client_raw(
            payload,
            entry_protocol,
            invocation_source,
            transport_intent,
        ),
    )
    .map_err(V3AnthropicRelayProtocolHookError::Normalization)
}
