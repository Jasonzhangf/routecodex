//! Runtime facade over protocol-ir's pure wire content-layout table.

use crate::protocol_contract::{provider_wire_protocol_name, V3HubProviderWireProtocol};
pub(crate) use routecodex_v3_protocol_ir::provider_req_compat_06_content_layout::ProtocolContentLayout as V3ProtocolContentLayout;

pub(crate) fn protocol_content_layout(
    protocol: V3HubProviderWireProtocol,
) -> V3ProtocolContentLayout {
    routecodex_v3_protocol_ir::provider_req_compat_06_content_layout::protocol_content_layout(
        provider_wire_protocol_name(protocol),
    )
}
