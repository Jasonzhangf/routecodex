use crate::types::V3EntryProtocolExecutionMode;

// @table:decisions object=EntryProtocolEndpoint module=config
const ENDPOINTS: &[(&str, &[&str])] = &[
    ("responses", &["/v1/responses", "/v1/responses/compact"]),
    ("anthropic", &["/v1/messages"]),
    ("openai_chat", &["/v1/chat/completions"]),
    ("gemini", &["/v1beta/models/:model/generateContent"]),
];

pub(crate) fn endpoint_patterns(protocol: &str) -> Vec<String> {
    crate::table_fsm::select(ENDPOINTS, |row| row.0 == protocol)
        .expect("closed protocol has a unique endpoint declaration")
        .1
        .iter()
        .map(|path| (*path).to_owned())
        .collect()
}

pub(crate) const EXECUTION_MODES: &[V3EntryProtocolExecutionMode] = &[
    V3EntryProtocolExecutionMode::Direct,
    V3EntryProtocolExecutionMode::Relay,
];
