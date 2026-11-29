use super::{
    anthropic_codec::encode_v3_anthropic_request_as_responses_semantic,
    build_v3_hub_req_inbound_01_client_raw,
    build_v3_hub_req_inbound_02_result_from_v3_hub_req_inbound_01,
    try_build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_projector,
    validate_v3_anthropic_hub_response_payload_for_client_projection, V3AnthropicCodecError,
    V3HubEntryProtocol, V3HubExecutionMode, V3HubOpaquePayload, V3HubProviderWireProtocol,
    V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized, V3HubRespChatProcess03Governed,
    V3HubRespOutbound05ClientSemantic, V3HubTransportIntent,
};
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum V3AnthropicRelayProtocolHookError {
    #[error("Anthropic Relay hook accepts only the Anthropic entry protocol")]
    EntryProtocolNotAnthropic,
    #[error("Anthropic Relay hook accepts only Relay execution")]
    ExecutionModeNotRelay,
    #[error("Anthropic Relay hook keeps Responses as the provider wire protocol")]
    ProviderWireProtocolNotResponses,
    #[error("Anthropic Relay inbound normalization failed: {0}")]
    Normalization(String),
    #[error(transparent)]
    Codec(#[from] V3AnthropicCodecError),
    #[error("operation runner failed: {0}")]
    OperationRunner(String),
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

impl V3HubRespOutbound05ClientSemantic {
    pub fn payload(&self) -> &Value {
        self.previous.previous.provider_raw().payload.0.as_ref()
    }

    pub fn entry_protocol(&self) -> V3HubEntryProtocol {
        self.previous.previous.provider_raw().entry_protocol
    }

    pub fn execution_mode(&self) -> V3HubExecutionMode {
        self.previous.previous.provider_raw().execution
    }

    pub fn provider_wire_protocol(&self) -> V3HubProviderWireProtocol {
        self.previous.previous.provider_raw().provider_protocol
    }

    pub fn transport_intent(&self) -> V3HubTransportIntent {
        self.previous.previous.provider_raw().transport_intent
    }

    pub fn node_id(&self) -> &'static str {
        "V3HubRespOutbound05ClientSemantic"
    }
}

pub fn run_v3_anthropic_relay_runtime_req_inbound(
    raw: V3HubReqInbound01ClientRaw,
) -> Result<V3HubReqInbound02Normalized, V3AnthropicRelayProtocolHookError> {
    assert_anthropic_relay_responses_axes(
        raw.entry_protocol,
        V3HubExecutionMode::Relay,
        V3HubProviderWireProtocol::Responses,
    )?;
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

/// Anthropic relay 05 构建的受控路径：校验 Anthropic/Relay/Responses 轴 +
/// 客户端投影 payload 校验后，以 resp04 finalized 构建 05（identity 投影）。
/// runtime 侧 Anthropic 格式投影由相邻闭包经
/// `build_v3_hub_resp_outbound_05_..._with_client_payload` 完成。
pub fn run_v3_anthropic_relay_client_projection_hook(
    governed: V3HubRespChatProcess03Governed,
) -> Result<V3HubRespOutbound05ClientSemantic, V3AnthropicRelayProtocolHookError> {
    let raw = governed.provider_raw();
    let entry_protocol = raw.entry_protocol;
    let execution = raw.execution;
    let provider_wire_protocol = raw.provider_protocol;
    let transport_intent = raw.transport_intent;
    assert_anthropic_relay_responses_axes(entry_protocol, execution, provider_wire_protocol)?;
    validate_v3_anthropic_hub_response_payload_for_client_projection(
        &raw.payload.0,
        entry_protocol,
        transport_intent,
    )?;
    try_build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_projector(governed, Ok)
        .map_err(|error| V3AnthropicRelayProtocolHookError::OperationRunner(error.to_string()))
}

fn assert_anthropic_relay_responses_axes(
    entry_protocol: V3HubEntryProtocol,
    execution: V3HubExecutionMode,
    provider_wire_protocol: V3HubProviderWireProtocol,
) -> Result<(), V3AnthropicRelayProtocolHookError> {
    if entry_protocol != V3HubEntryProtocol::Anthropic {
        return Err(V3AnthropicRelayProtocolHookError::EntryProtocolNotAnthropic);
    }
    if execution != V3HubExecutionMode::Relay {
        return Err(V3AnthropicRelayProtocolHookError::ExecutionModeNotRelay);
    }
    if provider_wire_protocol != V3HubProviderWireProtocol::Responses {
        return Err(V3AnthropicRelayProtocolHookError::ProviderWireProtocolNotResponses);
    }
    Ok(())
}
