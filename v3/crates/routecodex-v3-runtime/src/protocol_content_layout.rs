// @chip:circuit-pure
//! Pure protocol wire content-layout operator shared by history projection and
//! default-text image placeholder compat. The table is the single owner for
//! messages/parts field names and default/assistant text part types.

use crate::protocol_contract::V3HubProviderWireProtocol;
use routecodex_v3_config::table_fsm::select;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct V3ProtocolContentLayout {
    pub(crate) messages_field: &'static str,
    pub(crate) parts_field: &'static str,
    pub(crate) default_text_type: &'static str,
    pub(crate) assistant_text_type: &'static str,
}

// @table:decisions object=ProviderWireContentLayout module=provider-wire
const PROTOCOL_CONTENT_LAYOUT_TABLE: &[(V3HubProviderWireProtocol, &str, &str, &str, &str)] = &[
    (
        V3HubProviderWireProtocol::Responses,
        "input",
        "content",
        "input_text",
        "output_text",
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        "messages",
        "content",
        "text",
        "text",
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        "messages",
        "content",
        "text",
        "text",
    ),
    (
        V3HubProviderWireProtocol::Gemini,
        "contents",
        "parts",
        "text",
        "text",
    ),
    (
        V3HubProviderWireProtocol::OpenAiImages,
        "input",
        "content",
        "input_text",
        "output_text",
    ),
];

pub(crate) fn protocol_content_layout(
    protocol: V3HubProviderWireProtocol,
) -> V3ProtocolContentLayout {
    let row = select(PROTOCOL_CONTENT_LAYOUT_TABLE, |row| row.0 == protocol)
        .expect("provider wire content layout table must cover every protocol");
    V3ProtocolContentLayout {
        messages_field: row.1,
        parts_field: row.2,
        default_text_type: row.3,
        assistant_text_type: row.4,
    }
}
