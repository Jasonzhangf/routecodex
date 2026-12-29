use super::*;
use serde_json::Value;

pub(crate) fn build_v3_responses_provider_response_from_openai_chat_payload(
    payload: &Value,
    provider_semantic_body: &Value,
) -> Result<Value, V3ResponsesRelayRuntimeError> {
    routecodex_v3_protocol_ir::responses_response_inbound::build_v3_responses_provider_response_from_openai_chat_payload(
        payload,
        provider_semantic_body,
    )
    .map_err(|error| V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(error.0))
}
