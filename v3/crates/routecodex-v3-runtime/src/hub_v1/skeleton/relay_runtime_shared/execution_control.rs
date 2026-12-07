//! relay 交接入口状态与请求执行控制。

use routecodex_v3_config::V3Config05ManifestPublished;

use super::V3RelayCoreError;

pub(crate) fn relay_handoff_entry_state(
    handoff: Option<&crate::V3ResponsesProtocolRelayHandoff>,
) -> (
    crate::runtime_timing::V3RuntimeTimingState,
    std::collections::BTreeMap<String, u8>,
    std::collections::BTreeSet<String>,
    Option<routecodex_v3_target::V3Target10ConcreteProviderSelected>,
) {
    match handoff {
        Some(handoff) => (
            handoff.observability_accumulator.timing(),
            handoff.request_local_excluded_candidates.clone(),
            handoff.request_local_busy_candidates.clone(),
            Some(handoff.target.clone()),
        ),
        None => (
            crate::runtime_timing::V3RuntimeTimingState::start(),
            std::collections::BTreeMap::new(),
            std::collections::BTreeSet::new(),
            None,
        ),
    }
}

pub(crate) fn relay_request_execution_control(
    manifest: &V3Config05ManifestPublished,
    server_id: &str,
    handoff: Option<&crate::V3ResponsesProtocolRelayHandoff>,
) -> Result<crate::nodes::V3RequestExecutionControl, V3RelayCoreError> {
    match handoff {
        Some(handoff) => Ok(handoff.request_execution_control.clone()),
        None => crate::nodes::V3RequestExecutionControl::from_manifest(manifest, server_id)
            .map_err(|error| {
                V3RelayCoreError::Target(format!(
                    "V3ExecutionAttemptBudget rejected relay request: {error}"
                ))
            }),
    }
}
