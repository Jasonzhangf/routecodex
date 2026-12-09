use crate::operation_runner::V3Err01SourceInput;
use crate::provider_failure_global_probe::build_v3_provider_global_probe_target;
use crate::provider_failure_runtime_policy::{
    apply_v3_internal_provider_failure_policy, classify_v3_provider_health_source_via_err02,
    probe_v3_provider_global_target, raise_v3_source_via_err01, V3ProviderFailureRuntimeHealth,
    V3ProviderHealthProbeFailure, V3ProviderProbeCancellationGuard,
    V3_PROVIDER_HEALTH_PROBE_MAX_CONCURRENCY,
};
#[cfg(test)]
use crate::provider_failure_runtime_policy::{
    execute_provider_health_probe, v3_relay_provider_policy_now_epoch_ms,
};
use futures_util::stream::{FuturesUnordered, StreamExt};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{
    build_v3_provider_failure_action_from_v3_error_02, V3ErrorSourceKind, V3ExternalErrorKind,
    V3ExternalErrorLink,
};
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderFailureAction};
#[cfg(test)]
use routecodex_v3_target::V3TargetCandidate;
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

type V3ManagedProbe =
    std::pin::Pin<Box<dyn Future<Output = Result<V3ProbeCompletion, String>> + Send>>;

#[derive(Debug)]
pub(crate) enum V3ProbeCompletion {
    Superseded,
    Recovered,
    ProviderFailed,
    CapacityUnavailable,
}

// A probe is an observation, never a business attempt. Keep its real HTTP
// head separate from transport failures and classify through the same Error
// operators before the health owner consumes the observation.
fn classify_provider_probe_failure(
    error: V3ProviderError,
) -> Result<(Option<u16>, V3ProviderFailureAction), String> {
    let http = match &error {
        V3ProviderError::HttpStatus { response } => {
            Some((response.status, response.provider_id.clone()))
        }
        V3ProviderError::UnexpectedContentType {
            status,
            provider_id,
            ..
        }
        | V3ProviderError::ResponseBodyUnreadable {
            status,
            provider_id,
            ..
        } => Some((*status, provider_id.clone())),
        _ => None,
    };
    let status = http.as_ref().map(|(status, _)| *status);
    let probe_provider_id = http
        .as_ref()
        .map(|(_, provider_id)| provider_id.clone())
        .unwrap_or_else(|| "n/a".to_string());
    let source = if let Some((status, provider_id)) = http {
        let code = crate::hooks::source_code_for_external_provider_error(&error);
        let message = format!("{error:?}");
        raise_v3_source_via_err01(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            code.clone(),
            message.clone(),
            V3Err01SourceInput::External(V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: Some(status),
                code: Some(code),
                provider_id: Some(provider_id),
                upstream_request_id: None,
                message: Some(message),
            }),
        )
        .map(|(_, source)| source)
    } else {
        crate::hooks::build_v3_provider_error_source("V3ProviderResp14Raw", error)
    }
    .map_err(|error| format!("provider probe Error01 failed: {error:?}"))?;
    let projection = serde_json::to_value(&source).map_err(|error| error.to_string())?;
    let classified = classify_v3_provider_health_source_via_err02(projection, source)
        .map_err(|error| format!("provider probe Error02 failed: {error:?}"))?;
    eprintln!(
        "provider health probe error: provider={} status={} class={}",
        probe_provider_id,
        status.unwrap_or(0),
        classified.class,
    );
    let action = apply_v3_internal_provider_failure_policy(
        build_v3_provider_failure_action_from_v3_error_02(&classified),
        "V3ProviderResp14Raw",
        status.unwrap_or(502),
        "provider_probe_failure",
    );
    Ok((status, action))
}

#[cfg(test)]
mod probe_error_chain_tests {
    use super::*;

    #[test]
    fn probe_without_http_head_cannot_supply_non429_recovery_observation() {
        let (status, _) = classify_provider_probe_failure(V3ProviderError::Transport {
            request_id: "probe-no-head".into(),
            provider_id: "p".into(),
            reason: "connection closed before response head".into(),
        })
        .unwrap();
        assert_eq!(
            status, None,
            "a transport classification is not an upstream HTTP status"
        );
    }

    #[test]
    fn probe_unreadable_error_body_retains_real429_head_in_error_chain() {
        let (status, action) =
            classify_provider_probe_failure(V3ProviderError::ResponseBodyUnreadable {
                request_id: "probe-unfinished-429".into(),
                provider_id: "p".into(),
                status: 429,
                headers: Vec::new(),
                reason: "body disconnected after real429 head".into(),
            })
            .unwrap();
        assert_eq!(status, Some(429));
        assert_eq!(
            action.failure_fingerprint.unwrap().http_status,
            429,
            "a real error head cannot be rewritten as transport502 or a non429 recovery"
        );
    }
}

pub(crate) fn complete_v3_provider_health_probe(
    cancellation: &V3ProviderProbeCancellationGuard,
    result: Result<(), V3ProviderHealthProbeFailure>,
    now_ms: u64,
) -> Result<V3ProbeCompletion, String> {
    match result {
        Ok(()) => {
            let recovered = cancellation
                .store
                .complete_provider_cooldown_probe_success_if_current_with_permit(
                    &cancellation.permit,
                    now_ms,
                )
                .map_err(|error| error.to_string())?;
            if recovered {
                return Ok(V3ProbeCompletion::Recovered);
            }
            // A real 2xx can still be inside the committed cooldown minimum or
            // superseded by a newer failure. It must not reopen admission.
            Ok(V3ProbeCompletion::Superseded)
        }
        Err(V3ProviderHealthProbeFailure::ConcurrencyBusy) => {
            Ok(V3ProbeCompletion::CapacityUnavailable)
        }
        Err(error) => {
            if let V3ProviderHealthProbeFailure::Provider(error) = error {
                classify_provider_probe_failure(error)?;
                cancellation
                    .store
                    .complete_provider_cooldown_probe_failure_with_permit(
                        &cancellation.permit,
                        now_ms,
                    )
                    .map_err(|error| error.to_string())?;
                return Ok(V3ProbeCompletion::ProviderFailed);
            }
            cancellation
                .store
                .complete_provider_cooldown_probe_failure_with_permit(&cancellation.permit, now_ms)
                .map_err(|error| error.to_string())?;
            match error {
                V3ProviderHealthProbeFailure::Provider(_) => unreachable!(),
                V3ProviderHealthProbeFailure::Internal(error) => Err(error),
                V3ProviderHealthProbeFailure::ConcurrencyBusy => unreachable!(),
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct V3ManagedProbeSender {
    pub(crate) sender: tokio::sync::mpsc::Sender<V3ManagedProbe>,
    pub(crate) capacity: std::sync::Arc<tokio::sync::Semaphore>,
    diagnostics: Arc<
        std::sync::Mutex<BTreeSet<routecodex_v3_provider_responses::V3ProviderCooldownProbeKey>>,
    >,
}

/// Observation only: no diagnostic outcome settles business recovery.
#[derive(Debug, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum V3ProviderDiagnosticOutcome {
    Succeeded,
    Failed { http_status: Option<u16> },
    TimedOut,
    AlreadyOwned,
    CapacityUnavailable,
    OwnerUnavailable,
}

struct V3DiagnosticOwnership {
    active: Arc<
        std::sync::Mutex<BTreeSet<routecodex_v3_provider_responses::V3ProviderCooldownProbeKey>>,
    >,
    identity: routecodex_v3_provider_responses::V3ProviderCooldownProbeKey,
}

impl Drop for V3DiagnosticOwnership {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.identity);
        }
    }
}

#[cfg(test)]
#[derive(Debug)]
pub(crate) enum V3ProbeInitiation {
    Completed,
    Initiated,
    AlreadyOwned,
    CapacityUnavailable,
    OwnerUnavailable,
}

impl V3ProviderFailureRuntimeHealth {
    /// One explicitly requested, potentially billable diagnostic, owned by this
    /// listener's aggregate. It never acquires or completes a health permit.
    pub async fn diagnose_provider_once(
        &self,
        manifest: &V3Config05ManifestPublished,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
    ) -> Result<V3ProviderDiagnosticOutcome, String> {
        let target = build_v3_provider_global_probe_target(
            manifest,
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
        )?;
        let owner = self
            .probe_owner
            .lock()
            .map_err(|error| error.to_string())?
            .clone();
        let Some(owner) = owner.filter(|owner| !owner.sender.is_closed()) else {
            return Ok(V3ProviderDiagnosticOutcome::OwnerUnavailable);
        };
        let identity = routecodex_v3_provider_responses::V3ProviderCooldownProbeKey {
            provider_id: target.provider_id.clone(),
            interface_id: target.interface_id.clone(),
            auth_alias: Some(target.auth.alias.clone()),
            model_id: Some(target.canonical_model_id.clone()),
        };
        let ownership = {
            let mut active = owner
                .diagnostics
                .lock()
                .map_err(|error| error.to_string())?;
            if !active.insert(identity.clone()) {
                return Ok(V3ProviderDiagnosticOutcome::AlreadyOwned);
            }
            V3DiagnosticOwnership {
                active: owner.diagnostics.clone(),
                identity,
            }
        };
        let Ok(slot) = owner.capacity.clone().try_acquire_owned() else {
            return Ok(V3ProviderDiagnosticOutcome::CapacityUnavailable);
        };
        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(target.request_timeout_ms);
        let (completed, result) = tokio::sync::oneshot::channel();
        let work: V3ManagedProbe = Box::pin(async move {
            let outcome =
                match tokio::time::timeout_at(deadline, probe_v3_provider_global_target(target))
                    .await
                {
                    Ok(Ok(())) => V3ProviderDiagnosticOutcome::Succeeded,
                    Ok(Err(V3ProviderHealthProbeFailure::ConcurrencyBusy)) => {
                        V3ProviderDiagnosticOutcome::CapacityUnavailable
                    }
                    Ok(Err(V3ProviderHealthProbeFailure::Provider(
                        V3ProviderError::Transport { .. },
                    ))) if tokio::time::Instant::now() >= deadline => {
                        V3ProviderDiagnosticOutcome::TimedOut
                    }
                    Ok(Err(V3ProviderHealthProbeFailure::Provider(error))) => {
                        match classify_provider_probe_failure(error) {
                            Ok((http_status, _)) => {
                                V3ProviderDiagnosticOutcome::Failed { http_status }
                            }
                            Err(error) => {
                                let _ = completed.send(V3ProviderDiagnosticOutcome::Failed {
                                    http_status: None,
                                });
                                return Err(error);
                            }
                        }
                    }
                    Ok(Err(V3ProviderHealthProbeFailure::Internal(error))) => {
                        let _ = completed
                            .send(V3ProviderDiagnosticOutcome::Failed { http_status: None });
                        return Err(error);
                    }
                    Err(_) => V3ProviderDiagnosticOutcome::TimedOut,
                };
            // Release ownership before publishing completion, including timeout.
            drop(ownership);
            drop(slot);
            let _ = completed.send(outcome);
            Ok(V3ProbeCompletion::Superseded)
        });
        match owner.sender.try_send(work) {
            Ok(()) => Ok(result
                .await
                .unwrap_or(V3ProviderDiagnosticOutcome::OwnerUnavailable)),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                Ok(V3ProviderDiagnosticOutcome::CapacityUnavailable)
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                Ok(V3ProviderDiagnosticOutcome::OwnerUnavailable)
            }
        }
    }

    // Registration is synchronous. The aggregate retains and joins the returned
    // future's task; requests never spawn their own probe tasks.
    pub fn aggregate_provider_probe_lifecycle(
        &self,
        manifest: std::sync::Arc<V3Config05ManifestPublished>,
        shutdown: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<impl Future<Output = ()> + Send + 'static, String> {
        self.aggregate_provider_probe_scheduler(manifest, shutdown)
    }

    // A retained aggregate resumes explicit diagnostics without a startup sweep.
    pub fn aggregate_provider_probe_lifecycle_resume(
        &self,
        manifest: std::sync::Arc<V3Config05ManifestPublished>,
        shutdown: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<impl Future<Output = ()> + Send + 'static, String> {
        self.aggregate_provider_probe_scheduler(manifest, shutdown)
    }

    fn aggregate_provider_probe_scheduler(
        &self,
        _manifest: std::sync::Arc<V3Config05ManifestPublished>,
        mut shutdown: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<impl Future<Output = ()> + Send + 'static, String> {
        let (sender, mut receiver) =
            tokio::sync::mpsc::channel(V3_PROVIDER_HEALTH_PROBE_MAX_CONCURRENCY);
        let capacity = std::sync::Arc::new(tokio::sync::Semaphore::new(
            V3_PROVIDER_HEALTH_PROBE_MAX_CONCURRENCY,
        ));
        let mut owner = self.probe_owner.lock().map_err(|error| error.to_string())?;
        if owner
            .as_ref()
            .is_some_and(|owner| !owner.sender.is_closed())
        {
            return Err("provider probe aggregate owner already registered".into());
        }
        *owner = Some(V3ManagedProbeSender {
            sender,
            capacity: capacity.clone(),
            diagnostics: Default::default(),
        });
        drop(owner);
        Ok(async move {
            let mut pending = FuturesUnordered::<V3ManagedProbe>::new();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut shutdown => break,
                    work = receiver.recv() => match work {
                        Some(work) => pending.push(work),
                        None => break,
                    },
                    completion = pending.next(), if !pending.is_empty() => {
                        if let Some(Err(error)) = completion {
                            eprintln!("provider managed probe failed: {error}");
                        }
                    },
                }
            }
            // Close admission before dropping both received and queued work.
            receiver.close();
            drop(pending);
            drop(receiver);
        })
    }

    #[cfg(test)]
    fn managed_probe(
        &self,
        manifest: &V3Config05ManifestPublished,
        permit: routecodex_v3_provider_responses::V3ProviderHealthProbePermit,
        slot: tokio::sync::OwnedSemaphorePermit,
    ) -> V3ManagedProbe {
        let target = build_v3_provider_global_probe_target(
            manifest,
            permit.provider_id(),
            permit.interface_id(),
            permit.auth_alias(),
            permit.model_id(),
        );
        // The shared execution primitive guards the permit before first poll.
        let execution =
            execute_provider_health_probe(self.store.clone(), permit, move |_, _, _, _| {
                let target = target.clone();
                async move {
                    match target {
                        Ok(target) => probe_v3_provider_global_target(target).await,
                        Err(error) => Err(V3ProviderHealthProbeFailure::Internal(error)),
                    }
                }
            });
        let health = self.clone();
        Box::pin(async move {
            let _slot = slot;
            let (cancellation, result) = execution.await;
            let now_ms = health.observation_now_ms(v3_relay_provider_policy_now_epoch_ms()?);
            complete_v3_provider_health_probe(&cancellation, result, now_ms)
        })
    }

    #[cfg(test)]
    pub(crate) async fn initiate_cooldown_rescue_probe(
        &self,
        manifest: &V3Config05ManifestPublished,
        candidate: &V3TargetCandidate,
        now_ms: u64,
    ) -> Result<V3ProbeInitiation, String> {
        let owner = self
            .probe_owner
            .lock()
            .map_err(|error| error.to_string())?
            .clone();
        let Some(owner) = owner.filter(|owner| !owner.sender.is_closed()) else {
            return Ok(V3ProbeInitiation::OwnerUnavailable);
        };
        let Ok(slot) = owner.capacity.clone().try_acquire_owned() else {
            return Ok(V3ProbeInitiation::CapacityUnavailable);
        };
        let permit = self
            .store
            .acquire_provider_cooldown_rescue_probe_for_interface(
                &candidate.provider_id,
                &candidate.interface_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
            )
            .map_err(|error| error.to_string())?;
        let permit = match permit {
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
        let Some(permit) = permit else {
            return Ok(V3ProbeInitiation::AlreadyOwned);
        };
        let mut work = self.managed_probe(manifest, permit, slot);
        // One poll starts admitted transport locally. Pending DNS/headers/body
        // are transferred; no remote observation is an admission prerequisite.
        let completed = futures_util::future::poll_fn(|cx| {
            std::task::Poll::Ready(match work.as_mut().poll(cx) {
                std::task::Poll::Ready(result) => Some(result),
                std::task::Poll::Pending => None,
            })
        })
        .await;
        if let Some(result) = completed {
            return result.map(|_| V3ProbeInitiation::Completed);
        }
        match owner.sender.try_send(work) {
            Ok(()) => Ok(V3ProbeInitiation::Initiated),
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                Ok(V3ProbeInitiation::CapacityUnavailable)
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                Ok(V3ProbeInitiation::OwnerUnavailable)
            }
        }
    }
}
