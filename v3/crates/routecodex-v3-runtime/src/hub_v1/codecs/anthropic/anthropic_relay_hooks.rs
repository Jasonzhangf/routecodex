use super::{
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01, V3AnthropicCodecError,
    V3HubEntryProtocol, V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized,
    V3HubTransportIntent,
};
use serde_json::Value;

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
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01(raw)
        .map_err(V3AnthropicRelayProtocolHookError::Normalization)
}
