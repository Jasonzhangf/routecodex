use crate::types::V3EntryProtocolExecutionMode;

// @table:decisions object=EntryProtocolEndpoint module=config
const ENDPOINTS: &[(&str, &[&str])] = &[
    ("responses", &["/v1/responses", "/v1/responses/compact"]),
    ("anthropic", &["/v1/messages"]),
    ("openai_chat", &["/v1/chat/completions"]),
    ("gemini", &["/v1beta/models/:model/generateContent"]),
    (
        "openai_images",
        &["/v1/images/generations", "/v1/images/edits"],
    ),
];

pub(crate) fn endpoint_patterns(protocol: &str) -> Vec<String> {
    crate::table_fsm::select(ENDPOINTS, |row| row.0 == protocol)
        .expect("closed protocol has a unique endpoint declaration")
        .1
        .iter()
        .map(|path| (*path).to_owned())
        .collect()
}

// @table:decisions object=EntryProtocolExecutionMode module=config
pub(crate) const EXECUTION_MODES: &[(&str, V3EntryProtocolExecutionMode)] = &[
    ("direct", V3EntryProtocolExecutionMode::Direct),
    ("relay", V3EntryProtocolExecutionMode::Relay),
];
