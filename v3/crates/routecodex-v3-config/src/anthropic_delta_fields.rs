// @table:decisions object=AnthropicDeltaField module=config
pub const ANTHROPIC_DELTA_FIELD_TABLE: &[(&str, &str, bool)] = &[
    ("text_delta", "text", true),
    ("thinking_delta", "thinking", true),
    ("input_json_delta", "partial_json", true),
    ("signature_delta", "signature", false),
];
