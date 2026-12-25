use crate::types::V3EntryProtocolExecutionMode;

pub(crate) fn endpoint_patterns(protocol: &str) -> Vec<String> {
    crate::governance_tables::endpoint_patterns_for_protocol(protocol)
        .expect("closed protocol has a unique endpoint declaration")
        .iter()
        .map(|path| (*path).to_owned())
        .collect()
}

// @table:decisions object=EntryProtocolExecutionMode module=config
pub(crate) const EXECUTION_MODES: &[(&str, V3EntryProtocolExecutionMode)] = &[
    ("direct", V3EntryProtocolExecutionMode::Direct),
    ("relay", V3EntryProtocolExecutionMode::Relay),
];
