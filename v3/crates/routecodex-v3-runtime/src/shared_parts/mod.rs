use routecodex_v3_target::V3TargetCandidate;

pub(crate) mod attempt_stream;
pub(crate) mod stream_idle_budget;

pub(crate) use attempt_stream::V3SharedProviderAttemptSseStream;
pub(crate) use stream_idle_budget::*;

/// Canonical concrete-candidate identity string for one Target candidate.
///
/// Direct planning, Relay admission and health keys all refer to the same
/// concrete Target identity; keep one formatter so a candidate key can never
/// drift between those owners.
pub(crate) fn v3_provider_candidate_key(candidate: &V3TargetCandidate) -> String {
    format!(
        "{}:{}:{}:{}",
        candidate.provider_id, candidate.interface_id, candidate.auth_alias, candidate.model_id
    )
}
