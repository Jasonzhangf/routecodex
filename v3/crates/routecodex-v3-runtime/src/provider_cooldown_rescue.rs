#[cfg(test)]
use crate::provider_failure_global_probe::build_v3_provider_global_probe_target;
#[cfg(test)]
use crate::provider_failure_runtime_policy::{
    probe_v3_provider_global_target, v3_relay_provider_policy_now_epoch_ms,
    V3ProviderFailureRuntimeHealth, V3ProviderHealthProbeFailure, V3ProviderProbeCancellationGuard,
};
#[cfg(test)]
use routecodex_v3_config::V3Config05ManifestPublished;
#[cfg(test)]
use routecodex_v3_target::{V3Target09CandidateSetExpanded, V3TargetCandidate};
#[cfg(test)]
use std::collections::BTreeSet;

// V3 request admission to a provider transport attempt is a typed, unbounded
// send: every request immediately uses the first declared eligible candidate.
// The former business capacity lease, permit handoff and Busy reacquisition
// are removed here together with their request-bound recovery waits. Recovery
// probes only publish health; they never gate a request.

#[cfg(test)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct V3CooldownRescueProbeOutcome {
    pub(crate) completed_all: bool,
    pub(crate) did_work: bool,
}

#[cfg(test)]
impl V3ProviderFailureRuntimeHealth {
    async fn run_cooldown_rescue_probes_for_candidates(
        &self,
        manifest: &V3Config05ManifestPublished,
        candidates: &[V3TargetCandidate],
        now_ms: u64,
    ) -> Result<V3CooldownRescueProbeOutcome, String> {
        let mut identities = BTreeSet::new();
        let mut probes = Vec::new();
        for candidate in candidates {
            let identity = (
                &candidate.provider_id,
                &candidate.interface_id,
                &candidate.auth_alias,
                &candidate.model_id,
            );
            if !identities.insert(identity) {
                continue;
            }
            // A cooled model whose availability window has closed must not be
            // reached by a real rescue probe outside its free window.
            if !routecodex_v3_target::V3TargetInterpreter::candidate_in_availability_window(
                candidate, now_ms,
            ) {
                continue;
            }
            let rescue_permit = self
                .store
                .acquire_provider_cooldown_rescue_probe_for_interface(
                    &candidate.provider_id,
                    &candidate.interface_id,
                    Some(&candidate.auth_alias),
                    Some(&candidate.model_id),
                )
                .map_err(|error| error.to_string())?;
            let permit = match rescue_permit {
                Some(permit) => Some(permit),
                None => self
                    .store
                    .acquire_provider_cooldown_probe_if_due_for_interface(
                        &candidate.provider_id,
                        &candidate.interface_id,
                        Some(&candidate.auth_alias),
                        Some(&candidate.model_id),
                        now_ms,
                    )
                    .map_err(|error| error.to_string())?,
            };
            let health = self.clone();
            let provider_id = candidate.provider_id.clone();
            let auth_alias = candidate.auth_alias.clone();
            let target = permit
                .as_ref()
                .map(|permit| {
                    build_v3_provider_global_probe_target(
                        manifest,
                        permit.provider_id(),
                        permit.interface_id(),
                        permit.auth_alias(),
                        permit.model_id(),
                    )
                })
                .transpose();
            probes.push(async move {
                let Some(permit) = permit else {
                    // Keep the candidate cooled while another request owns its
                    // probe, then let target selection use a later tier.
                    return Ok(V3CooldownRescueProbeOutcome { completed_all: true, did_work: false });
                };
                let permit_interface_id = permit.interface_id().to_string();
                let cancellation = V3ProviderProbeCancellationGuard {
                    store: health.store.clone(),
                    permit,
                };
                let did_work = matches!(&target, Ok(Some(_)));
                let result = match target {
                    Ok(Some(target)) => probe_v3_provider_global_target(target).await,
                    Ok(None) => Err(V3ProviderHealthProbeFailure::Internal(format!(
                        "provider cooldown rescue probe target missing for {provider_id}:{permit_interface_id}:{auth_alias}"
                    ))),
                    Err(error) => Err(V3ProviderHealthProbeFailure::Internal(error)),
                };
                let completion = match result {
                    Ok(()) => health
                        .store
                        .complete_provider_cooldown_probe_success_with_permit(
                            &cancellation.permit,
                            v3_relay_provider_policy_now_epoch_ms()?,
                        )
                        .map(|()| true)
                        .map_err(|error| error.to_string()),
                    Err(V3ProviderHealthProbeFailure::ConcurrencyBusy) => {
                        drop(cancellation);
                        return Ok(V3CooldownRescueProbeOutcome { completed_all: false, did_work: false });
                    }
                    Err(_error) => {
                        health
                            .store
                            .complete_provider_cooldown_probe_failure_with_permit(
                                &cancellation.permit,
                                v3_relay_provider_policy_now_epoch_ms()?,
                            )
                            .map_err(|store_error| store_error.to_string())?;
                        Ok(true)
                    }
                };
                drop(cancellation);
                completion.map(|completed_all| V3CooldownRescueProbeOutcome { completed_all, did_work })
            });
        }
        let mut outcome = V3CooldownRescueProbeOutcome {
            completed_all: true,
            did_work: false,
        };
        for result in futures_util::future::join_all(probes).await {
            let result = result?;
            outcome.completed_all &= result.completed_all;
            outcome.did_work |= result.did_work;
        }
        Ok(outcome)
    }

    pub(crate) async fn run_exhaustion_rescue_probes(
        &self,
        manifest: &V3Config05ManifestPublished,
        expanded: &V3Target09CandidateSetExpanded,
        now_ms: u64,
    ) -> Result<V3CooldownRescueProbeOutcome, String> {
        self.run_cooldown_rescue_probes_for_candidates(manifest, &expanded.candidates, now_ms)
            .await
    }
}
