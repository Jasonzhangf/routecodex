use super::provider_compat_shared::build_v3_provider_transport_request;
use super::V3ProviderReqOutbound08WirePayload;
use routecodex_v3_provider_responses::{
    V3ProviderRequestHeader, V3Transport13ResponsesHttpRequest,
};

pub fn build_v3_provider_req_outbound_09_transport_from_wire(
    input: V3ProviderReqOutbound08WirePayload,
    provider_headers: Vec<V3ProviderRequestHeader>,
) -> Result<V3Transport13ResponsesHttpRequest, String> {
    build_v3_provider_transport_request(input.protocol, input.wire, provider_headers, true)
}
