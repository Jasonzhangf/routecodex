//! Process-local identity of an aggregate diagnostic probe. Health state is
//! owned by `health::single_state`; this key only deduplicates explicit admin
//! diagnostics and never schedules background health probes.

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct V3ProviderDiagnosticProbeKey {
    pub provider_id: String,
    pub interface_id: String,
    pub auth_alias: Option<String>,
    pub model_id: Option<String>,
}
