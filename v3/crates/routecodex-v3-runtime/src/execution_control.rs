use bytes::Bytes;
use futures_util::Stream;
use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use routecodex_v3_error::{V3Error01SourceRaised, V3ExternalHttpWitness};
use routecodex_v3_provider_responses::{
    V3ProviderBusinessRecoveryAcquisition, V3ProviderHealthProbePermit, V3ProviderHealthStore,
};
use routecodex_v3_target::{V3ActiveKeyIdentity, V3Target10ConcreteProviderSelected};

pub(crate) struct V3SharedProviderAttemptSseStream {
    inner: Pin<Box<dyn Stream<Item = crate::shared_parts::V3DirectSourceResult<Bytes>> + Send>>,
}

impl V3SharedProviderAttemptSseStream {
    pub(crate) fn new<S, B>(inner: S) -> Self
    where
        S: Stream<Item = crate::shared_parts::V3DirectSourceResult<B>> + Send + 'static,
        B: Into<Bytes> + 'static,
    {
        use futures_util::StreamExt;
        Self {
            inner: Box::pin(inner.map(|item| item.map(Into::into))),
        }
    }
}

impl Stream for V3SharedProviderAttemptSseStream {
    type Item = crate::shared_parts::V3DirectSourceResult<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl fmt::Debug for V3SharedProviderAttemptSseStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3SharedProviderAttemptSseStream(<provider-attempt>)")
    }
}

const V3_COMMITTED_SSE_ATTEMPT_MAX_BYTES: usize = 64 * 1024 * 1024;
tokio::task_local! {
    static INGRESS_FLIGHT_RECORD: Arc<Mutex<Option<routecodex_v3_debug::FlightRecordCapture>>>;
}
const V3_COMMITTED_SSE_ATTEMPT_MAX_FRAMES: usize = 262_144;
const V3_COMMITTED_SSE_REQUEST_MAX_BYTES: usize = 64 * 1024 * 1024;
const V3_COMMITTED_SSE_PROCESS_MAX_BYTES: usize = 512 * 1024 * 1024;
const V3_COMMITTED_SSE_RESIDENCE_TIMEOUT: Duration = Duration::from_secs(600);
static V3_COMMITTED_SSE_PROCESS_RESIDENT_BYTES: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3CommittedSseTerminal {
    Completed,
    Dropped,
}

/// Runtime-side disposition for one already projected SSE frame.
///
/// The disposition is control state, not protocol payload.  Protocol codecs
/// classify it; the Runtime attempt collector consumes it to decide when the
/// provider attempt may be sealed and released to the Front.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3SseFrameDisposition {
    Continue,
    SemanticTerminal,
    LegalCloseout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V3SseAttemptFrame {
    pub(crate) bytes: Bytes,
    pub(crate) disposition: V3SseFrameDisposition,
}

impl V3SseAttemptFrame {
    pub(crate) fn new(bytes: impl Into<Bytes>, disposition: V3SseFrameDisposition) -> Self {
        Self {
            bytes: bytes.into(),
            disposition,
        }
    }
}

impl AsRef<[u8]> for V3SseAttemptFrame {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl std::ops::Deref for V3SseAttemptFrame {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.bytes
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct V3AttemptStoreLimits {
    pub(crate) attempt_max_bytes: usize,
    pub(crate) attempt_max_frames: usize,
    pub(crate) request_max_bytes: usize,
    pub(crate) process_max_bytes: usize,
    pub(crate) residence_timeout: Duration,
}

impl Default for V3AttemptStoreLimits {
    fn default() -> Self {
        Self {
            attempt_max_bytes: V3_COMMITTED_SSE_ATTEMPT_MAX_BYTES,
            attempt_max_frames: V3_COMMITTED_SSE_ATTEMPT_MAX_FRAMES,
            request_max_bytes: V3_COMMITTED_SSE_REQUEST_MAX_BYTES,
            process_max_bytes: V3_COMMITTED_SSE_PROCESS_MAX_BYTES,
            residence_timeout: V3_COMMITTED_SSE_RESIDENCE_TIMEOUT,
        }
    }
}

pub use routecodex_v3_error::V3AttemptStoreError;

#[derive(Clone)]
pub(crate) struct V3AttemptBudget {
    inner: Arc<V3AttemptBudgetInner>,
}

type RecoveryEpisodes =
    BTreeMap<(String, String, String, String), crate::attempt_recovery::Episode>;

/// Opaque request execution control carried across handoffs and refills.
/// The server moves this value without reading its attempt budget or failed
/// Provider identities from protocol payloads.
#[derive(Clone)]
pub struct V3RequestExecutionControl {
    failure: Arc<Mutex<Option<V3RequestFailure>>>,
    upstream_stream_rotation_failed: Arc<AtomicBool>,
    attempt_budget: V3AttemptBudget,
    pub(crate) direct_refill_history:
        Arc<Mutex<Vec<(usize, crate::refill_history::V3RefillHistory)>>>,
    business_recovery_trial: Arc<Mutex<Option<V3BusinessRecoveryTrialGuard>>>,
    compaction_generation: Arc<std::sync::OnceLock<u64>>,
    pub(crate) recovery_episodes: Arc<Mutex<RecoveryEpisodes>>,
    pub(crate) flight_record: Arc<Mutex<Option<routecodex_v3_debug::FlightRecordCapture>>>,
    pub(crate) wire_dispatch_ordinal: Arc<AtomicU32>,
    pub(crate) image_history: Option<crate::image_history::V3ImageHistoryView>,
    dispatched_failed_providers: Arc<Mutex<std::collections::BTreeSet<String>>>,
    undispatched_skipped_identities: Arc<Mutex<std::collections::BTreeSet<V3ActiveKeyIdentity>>>,
    reserved_in_flight: Arc<
        Mutex<
            Option<(
                String,
                routecodex_v3_provider_responses::in_flight_tracker::V3InFlightGuard,
            )>,
        >,
    >,
    fifo_ticket:
        Arc<Mutex<Option<routecodex_v3_provider_responses::in_flight_tracker::V3FifoWaiterTicket>>>,
    local_unbounded_wait_active: Arc<AtomicBool>,
    local_unbounded_wait_notify: Arc<tokio::sync::Notify>,
}

pub(crate) struct V3LocalUnboundedWaitGuard {
    active: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl Drop for V3LocalUnboundedWaitGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.notify.notify_waiters();
    }
}

enum V3RequestFailure {
    Dispatched(
        V3ActiveKeyIdentity,
        V3Error01SourceRaised,
        Option<V3ExternalHttpWitness>,
    ),
    Local(V3Error01SourceRaised),
}

struct V3BusinessRecoveryTrialGuard {
    store: V3ProviderHealthStore,
    permit: V3ProviderHealthProbePermit,
}

impl Drop for V3BusinessRecoveryTrialGuard {
    fn drop(&mut self) {
        let _ = self.store.cancel_provider_cooldown_probe(&self.permit);
    }
}

impl fmt::Debug for V3RequestExecutionControl {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3RequestExecutionControl(<opaque>)")
    }
}

impl V3RequestExecutionControl {
    /// Share ingress evidence across every protocol entry and planning branch.
    pub async fn scope_flight_record<F: std::future::Future>(&self, future: F) -> F::Output {
        INGRESS_FLIGHT_RECORD
            .scope(self.flight_record.clone(), future)
            .await
    }

    /// Server supplies the actual ingress allocation; Runtime never recreates raw input.
    pub fn attach_flight_record(&self, mut capture: routecodex_v3_debug::FlightRecordCapture) {
        if routecodex_v3_debug::FlightRecordCapture::take_debug_header(&mut capture.client_headers)
        {
            capture.trigger(routecodex_v3_debug::FlightRecordTrigger::ExplicitDebug);
        }
        *self.flight_record.lock().expect("flight record custody") = Some(capture);
    }

    /// The request completion owner takes at most one bundle for the existing writer.
    pub fn finish_flight_record(
        &self,
        outcome: routecodex_v3_debug::FlightRecordOutcome,
    ) -> Option<routecodex_v3_debug::FlightRecordBundle> {
        self.flight_record
            .lock()
            .expect("flight record custody")
            .take()?
            .finish(outcome)
    }

    pub(crate) fn begin_actual_send(&self) {
        self.failure.lock().expect("request failure custody").take();
        self.upstream_stream_rotation_failed
            .store(false, Ordering::Release);
        self.undispatched_skipped_identities
            .lock()
            .expect("undispatched skipped identities custody")
            .clear();
    }

    pub(crate) fn record_upstream_stream_rotation_failure(&self) {
        self.upstream_stream_rotation_failed
            .store(true, Ordering::Release);
    }

    pub(crate) fn take_upstream_stream_rotation_failure(&self) -> bool {
        self.upstream_stream_rotation_failed
            .swap(false, Ordering::AcqRel)
    }

    pub(crate) fn record_dispatched_provider_failure(&self, provider_id: &str) {
        let mut excluded = self
            .dispatched_failed_providers
            .lock()
            .expect("dispatched failed providers custody");
        let bound = routecodex_v3_config::ontology::bind_v3_relation(
            "RequestExecution",
            "excludes_provider",
            "Provider",
            "downward",
        )
        .expect("RequestExecution -excludes_provider-> Provider relation must exist");
        let post_count = if bound.needs_count() {
            excluded
                .len()
                .saturating_add(usize::from(!excluded.contains(provider_id)))
        } else {
            0
        };
        routecodex_v3_config::ontology::check_request_excluded_provider_count(post_count)
            .expect("RequestExecution -excludes_provider-> Provider cardinality 0..*");
        excluded.insert(provider_id.to_string());
    }

    pub(crate) fn dispatched_failed_providers(&self) -> std::collections::BTreeSet<String> {
        self.dispatched_failed_providers
            .lock()
            .expect("dispatched failed providers custody")
            .clone()
    }

    pub fn is_provider_excluded(&self, provider_id: &str) -> bool {
        self.dispatched_failed_providers
            .lock()
            .expect("dispatched failed providers custody")
            .contains(provider_id)
    }

    pub(crate) fn clear_dispatched_provider_failure(&self, provider_id: &str) {
        let mut excluded = self
            .dispatched_failed_providers
            .lock()
            .expect("dispatched failed providers custody");
        excluded.remove(provider_id);
    }

    pub(crate) fn store_fifo_ticket(
        &self,
        ticket: routecodex_v3_provider_responses::in_flight_tracker::V3FifoWaiterTicket,
    ) {
        let mut slot = self.fifo_ticket.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(ticket);
    }

    pub(crate) fn take_fifo_ticket(
        &self,
    ) -> Option<routecodex_v3_provider_responses::in_flight_tracker::V3FifoWaiterTicket> {
        let mut slot = self.fifo_ticket.lock().unwrap_or_else(|e| e.into_inner());
        slot.take()
    }

    pub(crate) fn enter_local_unbounded_wait(&self) -> V3LocalUnboundedWaitGuard {
        self.local_unbounded_wait_active
            .store(true, Ordering::Release);
        V3LocalUnboundedWaitGuard {
            active: Arc::clone(&self.local_unbounded_wait_active),
            notify: Arc::clone(&self.local_unbounded_wait_notify),
        }
    }

    pub(crate) fn is_local_unbounded_wait_active(&self) -> bool {
        self.local_unbounded_wait_active.load(Ordering::Acquire)
    }

    pub(crate) fn record_undispatched_identity_skip(&self, identity: V3ActiveKeyIdentity) {
        self.undispatched_skipped_identities
            .lock()
            .expect("undispatched skipped identities custody")
            .insert(identity);
    }

    pub(crate) fn undispatched_skipped_identities(
        &self,
    ) -> std::collections::BTreeSet<V3ActiveKeyIdentity> {
        self.undispatched_skipped_identities
            .lock()
            .expect("undispatched skipped identities custody")
            .clone()
    }

    pub(crate) fn record_failure(
        &self,
        selected: &V3Target10ConcreteProviderSelected,
        source: &V3Error01SourceRaised,
        witness: Option<&V3ExternalHttpWitness>,
        dispatched: bool,
    ) {
        if dispatched {
            self.record_dispatched_provider_failure(&selected.candidate.provider_id);
        }
        *self.failure.lock().expect("request failure custody") = Some(if dispatched {
            V3RequestFailure::Dispatched(
                selected.candidate.active_key_identity(),
                source.clone(),
                witness.cloned(),
            )
        } else {
            V3RequestFailure::Local(source.clone())
        });
    }

    pub(crate) fn take_failure_for_exhaustion(
        &self,
        local: Option<V3Error01SourceRaised>,
    ) -> (
        Option<V3ActiveKeyIdentity>,
        Option<V3Error01SourceRaised>,
        Option<V3ExternalHttpWitness>,
    ) {
        match (
            local,
            self.failure.lock().expect("request failure custody").take(),
        ) {
            (Some(source), _) | (None, Some(V3RequestFailure::Local(source))) => {
                (None, Some(source), None)
            }
            (None, Some(V3RequestFailure::Dispatched(identity, source, witness))) => {
                (Some(identity), Some(source), witness)
            }
            (None, None) => (None, None, None),
        }
    }
    pub fn from_manifest(
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
    ) -> Result<Self, V3AttemptStoreError> {
        Ok(Self {
            attempt_budget: V3AttemptBudget::from_manifest(manifest, server_id)?,
            direct_refill_history: Arc::default(),
            business_recovery_trial: Arc::new(Mutex::new(None)),
            failure: Arc::default(),
            upstream_stream_rotation_failed: Arc::default(),
            compaction_generation: Arc::default(),
            image_history: None,
            recovery_episodes: Arc::default(),
            flight_record: INGRESS_FLIGHT_RECORD
                .try_with(Arc::clone)
                .unwrap_or_default(),
            wire_dispatch_ordinal: Arc::default(),
            dispatched_failed_providers: Arc::default(),
            undispatched_skipped_identities: Arc::default(),
            reserved_in_flight: Arc::default(),
            fifo_ticket: Arc::default(),
            local_unbounded_wait_active: Arc::default(),
            local_unbounded_wait_notify: Arc::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn for_isolated_tests() -> Self {
        Self {
            attempt_budget: V3AttemptBudget::process_default(),
            direct_refill_history: Arc::default(),
            business_recovery_trial: Arc::new(Mutex::new(None)),
            failure: Arc::default(),
            upstream_stream_rotation_failed: Arc::default(),
            compaction_generation: Arc::default(),
            image_history: None,
            recovery_episodes: Arc::default(),
            flight_record: INGRESS_FLIGHT_RECORD
                .try_with(Arc::clone)
                .unwrap_or_default(),
            wire_dispatch_ordinal: Arc::default(),
            dispatched_failed_providers: Arc::default(),
            undispatched_skipped_identities: Arc::default(),
            reserved_in_flight: Arc::default(),
            fifo_ticket: Arc::default(),
            local_unbounded_wait_active: Arc::default(),
            local_unbounded_wait_notify: Arc::default(),
        }
    }

    pub(crate) fn reserve_in_flight(&self, provider_key: &str) {
        let guard =
            routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared(
            )
            .enter(provider_key);
        let mut slot = self
            .reserved_in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *slot = Some((provider_key.to_string(), guard));
    }

    pub(crate) fn take_reserved_in_flight(
        &self,
        expected_provider_key: &str,
    ) -> Option<routecodex_v3_provider_responses::in_flight_tracker::V3InFlightGuard> {
        let mut slot = self
            .reserved_in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (key, guard) = slot.take()?;
        if key == expected_provider_key {
            Some(guard)
        } else {
            None
        }
    }

    pub(crate) fn has_reserved_in_flight(&self, provider_key: &str) -> bool {
        self.reserved_in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|(key, _)| key == provider_key)
    }

    pub(crate) fn release_reserved_in_flight(&self) {
        let mut slot = self
            .reserved_in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take();
    }

    pub(crate) fn retain_compaction_generation(&self, observed: Option<u64>) -> Option<u64> {
        observed.map(|generation| *self.compaction_generation.get_or_init(|| generation))
    }

    pub(crate) fn acquire_business_recovery_trial(
        &self,
        store: &V3ProviderHealthStore,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<bool, V3AttemptStoreError> {
        let acquisition = store
            .acquire_provider_business_recovery_trial_for_interface(
                provider_id,
                interface_id,
                Some(auth_alias),
                Some(model_id),
                now_ms,
            )
            .map_err(|error| {
                V3AttemptStoreError::InvalidAttemptState(format!(
                    "business recovery acquisition failed: {error}"
                ))
            })?;
        match acquisition {
            V3ProviderBusinessRecoveryAcquisition::NotRequired => Ok(true),
            V3ProviderBusinessRecoveryAcquisition::Contended => Ok(false),
            V3ProviderBusinessRecoveryAcquisition::Acquired(permit) => {
                let guard = V3BusinessRecoveryTrialGuard {
                    store: store.clone(),
                    permit,
                };
                let mut trial = self.business_recovery_trial.lock().map_err(|_| {
                    V3AttemptStoreError::InvalidAttemptState(
                        "business recovery ownership is unavailable".into(),
                    )
                })?;
                let post_trials = usize::from(trial.is_some()).saturating_add(1);
                if routecodex_v3_config::ontology::check_cooldown_trial_permit_count(post_trials)
                    .is_err()
                {
                    return Err(V3AttemptStoreError::InvalidAttemptState(
                        "business recovery ownership was already installed for this request".into(),
                    ));
                }
                *trial = Some(guard);
                Ok(true)
            }
        }
    }

    pub(crate) fn settle_business_recovery_success(
        &self,
        scope: &routecodex_v3_error::V3ProviderFailureSessionScope,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
    ) -> Result<Option<bool>, V3AttemptStoreError> {
        let trial = self.take_matching_business_recovery_trial(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        )?;
        let Some(trial) = trial else {
            return Ok(None);
        };
        let recovered = trial
            .store
            .complete_provider_business_recovery_success_in_session(
                &trial.permit,
                Some(scope),
                now_ms,
            )
            .map_err(|error| V3AttemptStoreError::InvalidAttemptState(error.to_string()))?;
        // false means the permit no longer identifies the current episode.
        // Keep it distinct from None so the caller does not treat a stale
        // recovery attempt as an ordinary successful business attempt.
        Ok(Some(recovered))
    }

    #[cfg(test)]
    pub(crate) fn settle_business_recovery_failure(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
        has_alternative: bool,
    ) -> Result<bool, V3AttemptStoreError> {
        self.settle_business_recovery_failure_with_signature(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
            has_alternative,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn settle_business_recovery_failure_with_signature(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
        now_ms: u64,
        has_alternative: bool,
        error_signature: Option<&str>,
    ) -> Result<bool, V3AttemptStoreError> {
        let trial = self.take_matching_business_recovery_trial(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        )?;
        let Some(trial) = trial else {
            return Ok(false);
        };
        if has_alternative {
            trial
                .store
                .complete_provider_cooldown_probe_failure_with_permit_and_signature(
                    &trial.permit,
                    error_signature,
                    now_ms,
                )
                .map_err(|error| V3AttemptStoreError::InvalidAttemptState(error.to_string()))?;
        } else {
            // Terminal failures release custody without penalizing the identity.
            trial
                .store
                .cancel_provider_cooldown_probe(&trial.permit)
                .map_err(|error| V3AttemptStoreError::InvalidAttemptState(error.to_string()))?;
        }
        Ok(true)
    }

    pub(crate) fn cancel_business_recovery_trial(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
    ) -> Result<(), V3AttemptStoreError> {
        drop(self.take_matching_business_recovery_trial(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
        )?);
        Ok(())
    }

    fn take_matching_business_recovery_trial(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: &str,
        model_id: &str,
    ) -> Result<Option<V3BusinessRecoveryTrialGuard>, V3AttemptStoreError> {
        let mut trial = self.business_recovery_trial.lock().map_err(|_| {
            V3AttemptStoreError::InvalidAttemptState(
                "business recovery ownership is unavailable".into(),
            )
        })?;
        let matches = trial.as_ref().is_some_and(|trial| {
            trial.permit.provider_id() == provider_id
                && trial.permit.interface_id() == interface_id
                && trial.permit.auth_alias() == Some(auth_alias)
                && trial.permit.model_id() == Some(model_id)
        });
        Ok(if matches { trial.take() } else { None })
    }

    pub fn with_image_history(mut self, image_history: Option<crate::V3ImageHistoryView>) -> Self {
        self.image_history = image_history;
        self
    }

    pub(crate) fn attempt_budget(&self) -> V3AttemptBudget {
        self.attempt_budget.clone()
    }

    pub fn refill_used(&self) -> u32 {
        self.attempt_budget
            .inner
            .refill_used
            .load(Ordering::Acquire)
    }

    /// Consume one refill execution slot. Returns true only when a slot was
    /// available (used < max) and was incremented atomically.
    pub(crate) fn try_admit_refill(&self, max_consecutive_refills: u32) -> bool {
        if max_consecutive_refills == 0
            || routecodex_v3_config::ontology::check_request_refill_budget_count(1).is_err()
        {
            return false;
        }
        self.attempt_budget
            .inner
            .refill_used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < max_consecutive_refills).then_some(current + 1)
            })
            .is_ok()
    }

    /// Open one more execution of the same request.
    ///
    /// A bounded refill is a new execution of the Runtime mainline, so it owns
    /// its own diagnostic transport attempt count; the request-scoped refill
    /// budget, residence deadline and resident-byte accounting stay unchanged.
    pub(crate) fn begin_refill_execution(&self) {
        self.attempt_budget
            .inner
            .transport_attempts
            .store(0, Ordering::Release);
    }

    pub fn deadline_unix_ms(&self) -> Result<u64, V3AttemptStoreError> {
        let now = Instant::now();
        if now >= self.attempt_budget.inner.deadline {
            return Err(V3AttemptStoreError::ResidenceDeadlineExceeded(
                "request execution deadline has expired".to_string(),
            ));
        }
        let remaining = self.attempt_budget.inner.deadline.duration_since(now);
        let now_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|error| {
                V3AttemptStoreError::InvalidAttemptState(format!(
                    "system clock is before the Unix epoch: {error}"
                ))
            })?
            .as_millis();
        u64::try_from(now_unix_ms)
            .ok()
            .and_then(|now_unix_ms| {
                u64::try_from(remaining.as_millis())
                    .ok()
                    .and_then(|remaining_ms| now_unix_ms.checked_add(remaining_ms))
            })
            .ok_or_else(|| {
                V3AttemptStoreError::InvalidAttemptState(
                    "request execution deadline overflowed Unix milliseconds".to_string(),
                )
            })
    }

    #[cfg(test)]
    pub(crate) fn transport_attempts(&self) -> usize {
        self.attempt_budget.transport_attempts()
    }
}

struct V3AttemptBudgetInner {
    limits: V3AttemptStoreLimits,
    transport_attempts: AtomicUsize,
    refill_used: AtomicU32,
    request_resident_bytes: AtomicUsize,
    process_resident_bytes: V3ProcessResidentBytes,
    deadline: Instant,
}

enum V3ProcessResidentBytes {
    Shared(&'static AtomicUsize),
    #[cfg(test)]
    Isolated(Arc<AtomicUsize>),
}

impl V3ProcessResidentBytes {
    fn counter(&self) -> &AtomicUsize {
        match self {
            Self::Shared(counter) => counter,
            #[cfg(test)]
            Self::Isolated(counter) => counter,
        }
    }
}

impl V3AttemptBudget {
    pub(crate) fn from_manifest(
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
    ) -> Result<Self, V3AttemptStoreError> {
        let server = manifest.servers.get(server_id).ok_or_else(|| {
            V3AttemptStoreError::InvalidAttemptState(format!(
                "attempt-store policy references unknown server {server_id}"
            ))
        })?;
        let policy = server
            .execution
            .as_ref()
            .map(|execution| &execution.attempt_store)
            .ok_or_else(|| {
                V3AttemptStoreError::InvalidAttemptState(format!(
                    "hub_v1 server {server_id} is missing compiled attempt-store policy"
                ))
            })?;
        let limits = V3AttemptStoreLimits {
            attempt_max_bytes: policy.attempt_max_bytes,
            attempt_max_frames: policy.attempt_max_frames,
            request_max_bytes: policy.request_max_bytes,
            process_max_bytes: policy.process_max_bytes,
            residence_timeout: Duration::from_millis(policy.residence_timeout_ms),
        };
        Ok(Self::new(
            limits,
            V3ProcessResidentBytes::Shared(&V3_COMMITTED_SSE_PROCESS_RESIDENT_BYTES),
        ))
    }

    /// Synthetic protocol projections and tests only. Request execution must
    /// use `from_manifest` so runtime limits have one compiled config owner.
    pub(crate) fn process_default() -> Self {
        Self::new(
            V3AttemptStoreLimits::default(),
            V3ProcessResidentBytes::Shared(&V3_COMMITTED_SSE_PROCESS_RESIDENT_BYTES),
        )
    }

    fn new(limits: V3AttemptStoreLimits, process_resident_bytes: V3ProcessResidentBytes) -> Self {
        Self {
            inner: Arc::new(V3AttemptBudgetInner {
                limits,
                // Zero means no Target10 candidate plan has been installed.
                transport_attempts: AtomicUsize::new(0),
                refill_used: AtomicU32::new(0),
                request_resident_bytes: AtomicUsize::new(0),
                process_resident_bytes,
                deadline: Instant::now() + limits.residence_timeout,
            }),
        }
    }

    #[cfg(test)]
    fn new_isolated(
        limits: V3AttemptStoreLimits,
        process_resident_bytes: Arc<AtomicUsize>,
    ) -> Self {
        Self::new(
            limits,
            V3ProcessResidentBytes::Isolated(process_resident_bytes),
        )
    }

    pub(crate) fn residence_deadline(&self) -> Instant {
        self.inner.deadline
    }
    pub(crate) fn admit_transport_attempt(&self) -> Result<usize, V3AttemptStoreError> {
        let previous = self
            .inner
            .transport_attempts
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current.checked_add(1)
            })
            .map_err(|_| {
                V3AttemptStoreError::InvalidAttemptState(
                    "request provider transport attempt count overflowed".to_string(),
                )
            })?;
        Ok(previous + 1)
    }

    pub(crate) fn transport_attempts(&self) -> usize {
        self.inner.transport_attempts.load(Ordering::Acquire)
    }

    pub(crate) fn reserve_payload(&self) -> V3AttemptReservation {
        V3AttemptReservation {
            budget: self.clone(),
            bytes: 0,
        }
    }

    fn reserve(&self, bytes: usize) -> Result<(), V3AttemptStoreError> {
        reserve_bounded(
            self.inner.process_resident_bytes.counter(),
            bytes,
            self.inner.limits.process_max_bytes,
            "process-global provider SSE resident byte limit",
        )?;
        if let Err(error) = reserve_bounded(
            &self.inner.request_resident_bytes,
            bytes,
            self.inner.limits.request_max_bytes,
            "request provider SSE resident byte limit",
        ) {
            self.inner
                .process_resident_bytes
                .counter()
                .fetch_sub(bytes, Ordering::AcqRel);
            return Err(error);
        }
        Ok(())
    }

    fn release(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        self.inner
            .request_resident_bytes
            .fetch_sub(bytes, Ordering::AcqRel);
        self.inner
            .process_resident_bytes
            .counter()
            .fetch_sub(bytes, Ordering::AcqRel);
    }

    #[cfg(test)]
    fn request_resident_bytes(&self) -> usize {
        self.inner.request_resident_bytes.load(Ordering::Acquire)
    }
}

fn reserve_bounded(
    counter: &AtomicUsize,
    bytes: usize,
    limit: usize,
    label: &str,
) -> Result<(), V3AttemptStoreError> {
    counter
        .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            current.checked_add(bytes).filter(|next| *next <= limit)
        })
        .map(|_| ())
        .map_err(|_| {
            V3AttemptStoreError::LocalResourceExhausted(format!(
                "provider SSE attempt exceeded the {label} ({limit})"
            ))
        })
}

pub(crate) struct V3AttemptReservation {
    budget: V3AttemptBudget,
    bytes: usize,
}

impl V3AttemptReservation {
    pub(crate) fn reserve_frame(
        &mut self,
        frames_already_reserved: usize,
        bytes: usize,
    ) -> Result<(), V3AttemptStoreError> {
        let limits = self.budget.inner.limits;
        if frames_already_reserved >= limits.attempt_max_frames {
            return Err(V3AttemptStoreError::LocalResourceExhausted(format!(
                "provider SSE attempt exceeded its frame limit ({})",
                limits.attempt_max_frames
            )));
        }
        if bytes > limits.attempt_max_bytes.saturating_sub(self.bytes) {
            return Err(V3AttemptStoreError::LocalResourceExhausted(format!(
                "provider SSE attempt exceeded its byte limit ({})",
                limits.attempt_max_bytes
            )));
        }
        self.reserve(bytes)
    }

    fn reserve(&mut self, bytes: usize) -> Result<(), V3AttemptStoreError> {
        self.budget.reserve(bytes)?;
        self.bytes = self.bytes.checked_add(bytes).ok_or_else(|| {
            self.budget.release(bytes);
            V3AttemptStoreError::LocalResourceExhausted(
                "provider SSE attempt reservation byte count overflowed".to_string(),
            )
        })?;
        Ok(())
    }
}

impl Drop for V3AttemptReservation {
    fn drop(&mut self) {
        self.budget.release(self.bytes);
    }
}

/// Runtime-sealed replay of one completely validated provider attempt.
///
/// The inner stream and constructor are intentionally private. Server/Front
/// code may consume or observe the replay, but cannot manufacture an empty or
/// terminal-incomplete stream and call it committed.
pub struct V3CommittedClientSseStream {
    inner: Pin<Box<dyn Stream<Item = Bytes> + Send>>,
    next_frame_index: usize,
    terminal_frame_index: usize,
    /// Complete committed business result of the sealed attempt, shared with
    /// the replay iterator instead of copied. Chat Process governance reads it
    /// to decide bounded refill from the governed result; the client stream
    /// keeps replaying exactly the same frames.
    sealed_frames: Option<std::sync::Arc<Vec<Bytes>>>,
}

/// Runtime-issued proof that one provider attempt reached a protocol-valid
/// terminal and its complete client payload was sealed. The private field
/// prevents Server, Transport, diagnostics, and payload code from declaring
/// success from HTTP headers, a lazy stream, or an observation snapshot.
#[derive(Clone, Copy)]
pub struct V3AttemptSuccessReceipt {
    _runtime_sealed: (),
}

impl fmt::Debug for V3AttemptSuccessReceipt {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3AttemptSuccessReceipt(<runtime-sealed>)")
    }
}

impl V3AttemptSuccessReceipt {
    pub(crate) fn from_buffered_terminal_attempt() -> Self {
        Self {
            _runtime_sealed: (),
        }
    }

    pub(crate) fn from_sealed_sse_attempt(_sealed: &V3CommittedClientSseStream) -> Self {
        Self {
            _runtime_sealed: (),
        }
    }

    pub(crate) fn from_protocol_terminal_attempt() -> Self {
        Self {
            _runtime_sealed: (),
        }
    }
}

struct V3ReservedCommittedSseReplay {
    frames: std::sync::Arc<Vec<Bytes>>,
    next: usize,
    _reservation: V3AttemptReservation,
}

impl Stream for V3ReservedCommittedSseReplay {
    type Item = Bytes;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let item = self.frames.get(self.next).cloned();
        if item.is_some() {
            self.next += 1;
        }
        Poll::Ready(item)
    }
}

impl fmt::Debug for V3CommittedClientSseStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("V3CommittedClientSseStream(<sealed-replay>)")
    }
}

impl Stream for V3CommittedClientSseStream {
    type Item = Bytes;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.inner.as_mut().poll_next(cx) {
            Poll::Ready(Some(frame)) => {
                self.next_frame_index = self.next_frame_index.saturating_add(1);
                Poll::Ready(Some(frame))
            }
            terminal => terminal,
        }
    }
}

impl V3CommittedClientSseStream {
    pub fn observe(
        self,
        on_frame: impl Fn(&[u8]) + Send + Sync + 'static,
        on_terminal: impl FnOnce(V3CommittedSseTerminal) + Send + 'static,
    ) -> Self {
        let next_frame_index = self.next_frame_index;
        let terminal_frame_index = self.terminal_frame_index;
        let sealed_frames = self.sealed_frames.clone();
        Self {
            inner: Box::pin(V3ObservedCommittedSseStream {
                source: self,
                on_frame: Box::new(on_frame),
                on_terminal: Some(Box::new(on_terminal)),
                terminal_frame_consumed: false,
            }),
            next_frame_index,
            terminal_frame_index,
            sealed_frames,
        }
    }

    /// Every committed business frame of the sealed attempt, in order.
    ///
    pub(crate) fn sealed_frames(&self) -> std::sync::Arc<Vec<Bytes>> {
        self.sealed_frames
            .clone()
            .unwrap_or_else(|| std::sync::Arc::new(Vec::new()))
    }

    /// Assemble the frames of every refill round of one request into the single
    /// committed client stream. Multi-round delivery keeps its per-round frame
    /// rewriting in the caller; sealing itself stays here, with the attempt
    /// store, so no other module can mint committed proof for delivered bytes.
    pub(crate) fn assemble_refill_rounds(
        frames: &[Vec<u8>],
        budget: V3AttemptBudget,
    ) -> Result<Self, V3AttemptStoreError> {
        let mut builder = V3CommittedClientSseBuilder::with_budget(budget)?;
        for frame in frames {
            builder.push(frame.clone())?;
        }
        builder.mark_last_frame_as_terminal()?;
        builder.seal_after_validated_terminal()
    }
}

type V3CommittedSseTerminalCallback = Box<dyn FnOnce(V3CommittedSseTerminal) + Send>;
type V3CommittedSseFrameCallback = Box<dyn Fn(&[u8]) + Send + Sync>;

struct V3ObservedCommittedSseStream {
    source: V3CommittedClientSseStream,
    on_frame: V3CommittedSseFrameCallback,
    on_terminal: Option<V3CommittedSseTerminalCallback>,
    /// Whether the protocol terminal frame has been yielded to the client.
    /// Drop uses this to preserve Completed versus Dropped semantics.
    terminal_frame_consumed: bool,
}

impl V3ObservedCommittedSseStream {
    fn finish(&mut self, terminal: V3CommittedSseTerminal) {
        if let Some(on_terminal) = self.on_terminal.take() {
            on_terminal(terminal);
        }
    }
}

impl Stream for V3ObservedCommittedSseStream {
    type Item = Bytes;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match Pin::new(&mut self.source).poll_next(cx) {
            Poll::Ready(Some(frame)) => {
                (self.on_frame)(&frame);
                if self.source.next_frame_index > self.source.terminal_frame_index {
                    self.terminal_frame_consumed = true;
                }
                // Terminal callbacks run only after EOF or Drop. Running one
                // beside on_frame would let recorders overwrite artifacts
                // before the terminal frame is returned.
                Poll::Ready(Some(frame))
            }
            Poll::Ready(None) => {
                self.finish(V3CommittedSseTerminal::Completed);
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl Drop for V3ObservedCommittedSseStream {
    fn drop(&mut self) {
        let terminal = if self.terminal_frame_consumed {
            V3CommittedSseTerminal::Completed
        } else {
            V3CommittedSseTerminal::Dropped
        };
        self.finish(terminal);
    }
}

/// Attempt-local bounded buffer owned by Runtime/Broker. Successful clean EOF
/// of the protocol-validating projected stream is the only call site allowed
/// to seal it into `V3CommittedClientSseStream`.
pub(crate) struct V3CommittedClientSseBuilder {
    frames: Vec<Bytes>,
    byte_len: usize,
    terminal_frame_index: Option<usize>,
    limits: V3AttemptStoreLimits,
    reservation: V3AttemptReservation,
}

impl V3CommittedClientSseBuilder {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_budget(V3AttemptBudget::process_default())
            .expect("default attempt store budget must begin resident")
    }

    pub(crate) fn with_budget(budget: V3AttemptBudget) -> Result<Self, V3AttemptStoreError> {
        let limits = budget.inner.limits;
        Ok(Self {
            frames: Vec::new(),
            byte_len: 0,
            terminal_frame_index: None,
            limits,
            reservation: V3AttemptReservation { budget, bytes: 0 },
        })
    }

    pub(crate) fn push(&mut self, frame: impl Into<Bytes>) -> Result<(), V3AttemptStoreError> {
        let frame = frame.into();
        if frame.is_empty() {
            return Err(V3AttemptStoreError::InvalidAttemptState(
                "provider response event codec produced an empty frame".to_string(),
            ));
        }
        self.reservation
            .reserve_frame(self.frames.len(), frame.len())?;
        self.byte_len += frame.len();
        self.frames.push(frame);
        Ok(())
    }

    pub(crate) fn mark_last_frame_as_terminal(&mut self) -> Result<(), V3AttemptStoreError> {
        let terminal_frame_index = self.frames.len().checked_sub(1).ok_or_else(|| {
            V3AttemptStoreError::InvalidAttemptState(
                "committed SSE terminal cannot precede every frame".to_string(),
            )
        })?;
        if self.terminal_frame_index.is_none() {
            self.terminal_frame_index = Some(terminal_frame_index);
        }
        Ok(())
    }

    pub(crate) fn rewrite_frames_non_increasing(
        &mut self,
        mut rewrite: impl FnMut(Vec<u8>) -> Vec<u8>,
    ) -> Result<(), V3AttemptStoreError> {
        let old_bytes = self.byte_len;
        let mut new_bytes = 0usize;
        let mut rewritten = Vec::with_capacity(self.frames.len());
        for frame in std::mem::take(&mut self.frames) {
            let frame = Bytes::from(rewrite(frame.to_vec()));
            if frame.is_empty() {
                return Err(V3AttemptStoreError::InvalidAttemptState(
                    "committed SSE frame rewrite produced an empty frame".to_string(),
                ));
            }
            new_bytes = new_bytes.checked_add(frame.len()).ok_or_else(|| {
                V3AttemptStoreError::LocalResourceExhausted(
                    "provider SSE attempt byte count overflowed".to_string(),
                )
            })?;
            rewritten.push(frame);
        }
        if new_bytes > old_bytes {
            return Err(V3AttemptStoreError::InvalidAttemptState(
                "committed SSE frame rewrite must not increase byte count".to_string(),
            ));
        }
        self.reservation
            .budget
            .release(old_bytes.saturating_sub(new_bytes));
        self.reservation.bytes = new_bytes;
        self.byte_len = new_bytes;
        self.frames = rewritten;
        Ok(())
    }

    /// Whole-attempt response hooks run before sealing and remain inside the
    /// same reservation, frame limit and byte limit as the original attempt.
    pub(crate) fn rewrite_complete_attempt<E>(
        &mut self,
        rewrite: impl FnOnce(&[Bytes]) -> Result<Option<(Vec<Vec<u8>>, usize)>, E>,
    ) -> Result<(), E>
    where
        E: From<V3AttemptStoreError>,
    {
        let Some((frames, terminal)) = rewrite(&self.frames)? else {
            return Ok(());
        };
        self.adopt_rewritten_attempt(frames, terminal)
    }

    fn adopt_rewritten_attempt<E>(&mut self, frames: Vec<Vec<u8>>, terminal: usize) -> Result<(), E>
    where
        E: From<V3AttemptStoreError>,
    {
        let bytes = frames
            .iter()
            .try_fold(0usize, |n, f| n.checked_add(f.len()))
            .ok_or_else(|| {
                V3AttemptStoreError::LocalResourceExhausted(
                    "rewritten attempt byte count overflowed".into(),
                )
            })?;
        if frames.len() > self.limits.attempt_max_frames || bytes > self.limits.attempt_max_bytes {
            return Err(V3AttemptStoreError::LocalResourceExhausted(
                "rewritten attempt exceeds configured limits".into(),
            )
            .into());
        }
        if terminal >= frames.len() || frames.iter().any(Vec::is_empty) {
            return Err(V3AttemptStoreError::InvalidAttemptState(
                "rewritten attempt requires nonempty frames and a terminal".into(),
            )
            .into());
        }
        if bytes > self.byte_len {
            self.reservation
                .reserve(bytes - self.byte_len)
                .map_err(E::from)?;
        } else {
            self.reservation.budget.release(self.byte_len - bytes);
            self.reservation.bytes = bytes;
        }
        self.byte_len = bytes;
        self.frames = frames.into_iter().map(Bytes::from).collect();
        self.terminal_frame_index = Some(terminal);
        Ok(())
    }

    pub(crate) fn frames(&self) -> &[Bytes] {
        &self.frames
    }

    pub(crate) fn last_marked_terminal_frame_index(&self) -> Option<usize> {
        self.terminal_frame_index
    }

    pub(crate) fn seal_after_validated_terminal(
        self,
    ) -> Result<V3CommittedClientSseStream, V3AttemptStoreError> {
        if self.frames.is_empty() {
            return Err(V3AttemptStoreError::InvalidAttemptState(
                "provider response event codec produced an empty stream".to_string(),
            ));
        }
        let terminal_frame_index = self.terminal_frame_index.ok_or_else(|| {
            V3AttemptStoreError::InvalidAttemptState(
                "provider response event codec did not identify the committed terminal frame"
                    .to_string(),
            )
        })?;
        let sealed_frames = std::sync::Arc::new(self.frames);
        let replay_frames = std::sync::Arc::clone(&sealed_frames);
        Ok(V3CommittedClientSseStream {
            inner: Box::pin(V3ReservedCommittedSseReplay {
                frames: replay_frames,
                next: 0,
                _reservation: self.reservation,
            }),
            next_frame_index: 0,
            terminal_frame_index,
            sealed_frames: Some(sealed_frames),
        })
    }
}

#[cfg(test)]
mod tests;
