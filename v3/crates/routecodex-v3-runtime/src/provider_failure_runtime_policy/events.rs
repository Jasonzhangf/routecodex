use crate::provider_failure_runtime_policy::V3RelayProviderFailurePolicyEvent;
use routecodex_v3_error::V3Error01SourceRaised;
use routecodex_v3_provider_responses::V3ProviderFailureRecord;
use routecodex_v3_target::V3TargetCandidate;

pub(crate) struct V3RelayProviderFailurePolicyEventInput {
    pub(crate) candidate: V3TargetCandidate,
    pub(crate) status: u16,
    pub(crate) error_type: Option<String>,
    pub(crate) message: String,
    pub(crate) health_record: V3ProviderFailureRecord,
    pub(crate) action: &'static str,
    pub(crate) next_provider_key: Option<String>,
    pub(crate) wait_ms: Option<u64>,
    pub(crate) diagnostic_source: V3Error01SourceRaised,
}

pub(crate) fn build_v3_relay_provider_failure_policy_event(
    input: V3RelayProviderFailurePolicyEventInput,
) -> V3RelayProviderFailurePolicyEvent {
    V3RelayProviderFailurePolicyEvent {
        candidate: input.candidate,
        status: input.status,
        // Populated by the relay handler that owns the real upstream status; the
        // policy event itself has no access to it.
        provider_status: None,
        error_type: input.error_type,
        message: input.message,
        health_record: input.health_record,
        action: input.action.to_string(),
        next_provider_key: input.next_provider_key,
        wait_ms: input.wait_ms,
        diagnostic_source: input.diagnostic_source,
        failed_attempt_evidence: None,
    }
}

pub(crate) fn v3_relay_provider_policy_now_epoch_ms() -> Result<u64, String> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .map_err(|error| format!("system time precedes Unix epoch: {error}"))
}
