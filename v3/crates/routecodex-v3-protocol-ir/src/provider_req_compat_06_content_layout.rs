// @chip:circuit-pure
//! Pure protocol wire content-layout operator shared by history projection and
//! default-text image placeholder compat. The table is the single owner for
//! messages/parts field names and default/assistant text part types.

use routecodex_v3_config::table_fsm::select;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolContentLayout {
    pub messages_field: &'static str,
    pub parts_field: &'static str,
    pub default_text_type: &'static str,
    pub assistant_text_type: &'static str,
}

// @table:decisions object=ProviderWireContentLayout module=provider-wire
const PROTOCOL_CONTENT_LAYOUT_TABLE: &[(&str, &str, &str, &str, &str)] = &[
    ("responses", "input", "content", "input_text", "output_text"),
    ("openai_chat", "messages", "content", "text", "text"),
    ("anthropic", "messages", "content", "text", "text"),
    ("gemini", "contents", "parts", "text", "text"),
    (
        "openai_images",
        "input",
        "content",
        "input_text",
        "output_text",
    ),
];

pub fn protocol_content_layout(protocol: &str) -> ProtocolContentLayout {
    let row = select(PROTOCOL_CONTENT_LAYOUT_TABLE, |row| row.0 == protocol)
        .expect("provider wire content layout table must cover every protocol");
    ProtocolContentLayout {
        messages_field: row.1,
        parts_field: row.2,
        default_text_type: row.3,
        assistant_text_type: row.4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_layout_table_covers_every_protocol() {
        assert_eq!(
            protocol_content_layout("responses"),
            ProtocolContentLayout {
                messages_field: "input",
                parts_field: "content",
                default_text_type: "input_text",
                assistant_text_type: "output_text",
            }
        );
        assert_eq!(
            protocol_content_layout("openai_chat"),
            ProtocolContentLayout {
                messages_field: "messages",
                parts_field: "content",
                default_text_type: "text",
                assistant_text_type: "text",
            }
        );
        assert_eq!(
            protocol_content_layout("anthropic"),
            ProtocolContentLayout {
                messages_field: "messages",
                parts_field: "content",
                default_text_type: "text",
                assistant_text_type: "text",
            }
        );
        assert_eq!(
            protocol_content_layout("gemini"),
            ProtocolContentLayout {
                messages_field: "contents",
                parts_field: "parts",
                default_text_type: "text",
                assistant_text_type: "text",
            }
        );
        assert_eq!(
            protocol_content_layout("openai_images"),
            ProtocolContentLayout {
                messages_field: "input",
                parts_field: "content",
                default_text_type: "input_text",
                assistant_text_type: "output_text",
            }
        );
    }
}
