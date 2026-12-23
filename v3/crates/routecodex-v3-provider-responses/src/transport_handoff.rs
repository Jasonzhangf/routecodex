use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The concrete external operation that is about to poll its network future.
/// This is control-plane state only and is never serialized into a provider
/// request or a client response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProviderTransportSendGuardStage {
    HttpRequest,
    WebSocketHandshake,
    WebSocketBusinessFrame,
}

/// A typed, request-scoped rejection from the Runtime-owned send guard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProviderTransportSendGuardError {
    pub reason: String,
}

impl std::fmt::Display for V3ProviderTransportSendGuardError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.reason)
    }
}

impl std::error::Error for V3ProviderTransportSendGuardError {}

/// Runtime supplies this callback after capturing the listener-local Target
/// generation. Provider transport invokes it only at the actual external I/O
/// boundaries; the transport does not know or retain Target state.
#[derive(Clone)]
pub struct V3ProviderTransportSendGuard {
    check: Arc<
        dyn Fn(V3ProviderTransportSendGuardStage) -> Result<(), V3ProviderTransportSendGuardError>
            + Send
            + Sync,
    >,
}

impl std::fmt::Debug for V3ProviderTransportSendGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3ProviderTransportSendGuard")
            .finish_non_exhaustive()
    }
}

impl V3ProviderTransportSendGuard {
    pub fn new<F>(check: F) -> Self
    where
        F: Fn(V3ProviderTransportSendGuardStage) -> Result<(), V3ProviderTransportSendGuardError>
            + Send
            + Sync
            + 'static,
    {
        Self {
            check: Arc::new(check),
        }
    }

    pub(crate) fn check(
        &self,
        stage: V3ProviderTransportSendGuardStage,
    ) -> Result<(), V3ProviderTransportSendGuardError> {
        (self.check)(stage)
    }
}

pub(crate) fn start_provider_send(
    request_id: &str,
    provider_id: &str,
    stage: V3ProviderTransportSendGuardStage,
    attempt_control: Option<&V3ProviderTransportAttemptControl>,
    guard: Option<&V3ProviderTransportSendGuard>,
) -> Result<(), crate::V3ProviderError> {
    if let Some(guard) = guard {
        guard
            .check(stage)
            .map_err(|error| crate::V3ProviderError::NotSent {
                request_id: request_id.to_string(),
                provider_id: provider_id.to_string(),
                reason: error.reason,
            })?;
    }
    if let Some(attempt_control) = attempt_control {
        attempt_control.mark_send_started();
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderTransportKind {
    Http,
    WebSocketV2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum V3ProviderTransportAttemptState {
    Connecting,
    Streaming,
    Detached,
    Terminal,
    Failed,
}

#[derive(Debug, Clone, Copy)]
struct ProviderTransportTransition {
    from: V3ProviderTransportAttemptState,
    op: V3ProviderTransportAttemptState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: V3ProviderTransportAttemptState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=ProviderTransportAttempt module=provider-responses initial=Connecting terminal=Terminal,Failed
const TRANSPORT_ATTEMPT_TRANSITIONS: &[ProviderTransportTransition] = &[
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Connecting,
        op: V3ProviderTransportAttemptState::Streaming,
        guard: "always",
        to: V3ProviderTransportAttemptState::Streaming,
        emit: "provider.transport.streaming",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Connecting,
        op: V3ProviderTransportAttemptState::Detached,
        guard: "always",
        to: V3ProviderTransportAttemptState::Detached,
        emit: "provider.transport.detached",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Connecting,
        op: V3ProviderTransportAttemptState::Terminal,
        guard: "always",
        to: V3ProviderTransportAttemptState::Terminal,
        emit: "provider.transport.terminal",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Connecting,
        op: V3ProviderTransportAttemptState::Failed,
        guard: "always",
        to: V3ProviderTransportAttemptState::Failed,
        emit: "provider.transport.failed",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Streaming,
        op: V3ProviderTransportAttemptState::Detached,
        guard: "always",
        to: V3ProviderTransportAttemptState::Detached,
        emit: "provider.transport.detached",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Streaming,
        op: V3ProviderTransportAttemptState::Terminal,
        guard: "always",
        to: V3ProviderTransportAttemptState::Terminal,
        emit: "provider.transport.terminal",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Streaming,
        op: V3ProviderTransportAttemptState::Failed,
        guard: "always",
        to: V3ProviderTransportAttemptState::Failed,
        emit: "provider.transport.failed",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Detached,
        op: V3ProviderTransportAttemptState::Streaming,
        guard: "always",
        to: V3ProviderTransportAttemptState::Streaming,
        emit: "provider.transport.streaming",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Detached,
        op: V3ProviderTransportAttemptState::Terminal,
        guard: "always",
        to: V3ProviderTransportAttemptState::Terminal,
        emit: "provider.transport.terminal",
    },
    ProviderTransportTransition {
        from: V3ProviderTransportAttemptState::Detached,
        op: V3ProviderTransportAttemptState::Failed,
        guard: "always",
        to: V3ProviderTransportAttemptState::Failed,
        emit: "provider.transport.failed",
    },
];

fn evaluate_provider_transport_transition(
    current: V3ProviderTransportAttemptState,
    target: V3ProviderTransportAttemptState,
) -> Result<V3ProviderTransportAttemptState, String> {
    let row = routecodex_v3_config::table_fsm::decide_one(
        TRANSPORT_ATTEMPT_TRANSITIONS,
        |row| row.from == current && row.op == target,
        |row| *row,
    )
    .map_err(|_| {
        format!("provider transport attempt cannot transition from {current:?} to {target:?}")
    })?;
    Ok(row.to)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderTransportSendPhase {
    NotSent,
    SendStarted,
}

#[derive(Debug, Clone, Copy)]
struct ProviderSendPhaseTransition {
    from: V3ProviderTransportSendPhase,
    op: V3ProviderTransportSendPhase,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: V3ProviderTransportSendPhase,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=ProviderTransportSendPhase module=provider-responses initial=NotSent terminal=SendStarted
const TRANSPORT_SEND_PHASE_TRANSITIONS: &[ProviderSendPhaseTransition] =
    &[ProviderSendPhaseTransition {
        from: V3ProviderTransportSendPhase::NotSent,
        op: V3ProviderTransportSendPhase::SendStarted,
        guard: "not_sent",
        to: V3ProviderTransportSendPhase::SendStarted,
        emit: "provider.send.started",
    }];

fn evaluate_provider_send_phase_transition(
    phase: V3ProviderTransportSendPhase,
    op: V3ProviderTransportSendPhase,
) -> Result<V3ProviderTransportSendPhase, String> {
    let row = routecodex_v3_config::table_fsm::decide_one(
        TRANSPORT_SEND_PHASE_TRANSITIONS,
        |row| row.from == phase && row.op == op,
        |row| *row,
    )
    .map_err(|_| "provider transport attempt send already started".to_string())?;
    Ok(row.to)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3ProviderTransportAttemptKey {
    pub request_id: String,
    pub provider_id: String,
    pub attempt_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderTransportSendFact {
    pub key: V3ProviderTransportAttemptKey,
    pub phase: V3ProviderTransportSendPhase,
}

/// Request-scoped control identity for provider transport handoff. This is
/// never serialized into a provider request or client response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderTransportHandoffScope {
    pub pipeline_id: String,
    pub server_id: String,
    pub port: u16,
    pub session_scope: String,
    pub runtime_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3ProviderTransportCheckpoint {
    pub key: V3ProviderTransportAttemptKey,
    pub scope: V3ProviderTransportHandoffScope,
    pub kind: V3ProviderTransportKind,
    pub state: V3ProviderTransportAttemptState,
    pub next_provider_sequence: u64,
    pub runtime_generation: u64,
}

#[derive(Debug, Clone)]
struct V3ProviderTransportAttempt {
    checkpoint: V3ProviderTransportCheckpoint,
    // Kept beside the checkpoint, not inside it: an outer timeout must retain
    // this fact without changing the restart checkpoint serialization.
    send_phase: V3ProviderTransportSendPhase,
    // True once a send has claimed this attempt identity. A control clone may
    // still read the fact, but only one send may own the attempt.
    send_claimed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct V3ProviderTransportAttemptBroker {
    registry: Arc<Mutex<AttemptRegistry>>,
}

#[derive(Debug, Default)]
struct AttemptRegistry {
    attempts: BTreeMap<V3ProviderTransportAttemptKey, V3ProviderTransportAttempt>,
    // Broker-issued identities must not alias retired handles when a request id recurs.
    next_id: u64,
    latest: BTreeMap<(String, String), u64>,
    // Restart rollback needs a completed sibling witness, never a live send handle.
    completed: BTreeMap<
        (String, u16, String, V3ProviderTransportAttemptState),
        V3ProviderTransportCheckpoint,
    >,
}

impl AttemptRegistry {
    fn finished(state: V3ProviderTransportAttemptState) -> bool {
        matches!(
            state,
            V3ProviderTransportAttemptState::Terminal | V3ProviderTransportAttemptState::Failed
        )
    }

    fn is_latest(&self, key: &V3ProviderTransportAttemptKey) -> bool {
        self.latest
            .get(&(key.request_id.clone(), key.provider_id.clone()))
            == Some(&key.attempt_id)
    }

    fn retain_completion(&mut self, checkpoint: V3ProviderTransportCheckpoint) {
        let identity = (
            checkpoint.scope.server_id.clone(),
            checkpoint.scope.port,
            checkpoint.key.provider_id.clone(),
            checkpoint.state,
        );
        self.completed.insert(identity, checkpoint);
    }

    fn take(
        &mut self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportCheckpoint> {
        let removed = self.attempts.remove(key)?;
        // Retiring the latest handle never promotes an older reader.
        if self.is_latest(key) {
            self.latest
                .remove(&(key.request_id.clone(), key.provider_id.clone()));
        }
        Some(removed.checkpoint)
    }
}

impl V3ProviderTransportAttemptBroker {
    fn registry(&self) -> std::sync::MutexGuard<'_, AttemptRegistry> {
        self.registry
            .lock()
            .expect("provider transport attempt lock")
    }

    pub fn begin_next(
        &self,
        request_id: impl Into<String>,
        provider_id: impl Into<String>,
        kind: V3ProviderTransportKind,
        scope: V3ProviderTransportHandoffScope,
    ) -> Result<V3ProviderTransportAttemptKey, String> {
        let request_id = request_id.into();
        let provider_id = provider_id.into();
        let mut registry = self.registry();
        let pair = (request_id.clone(), provider_id.clone());
        let attempt_id = registry.next_id;
        if attempt_id == u64::MAX {
            return Err("provider transport attempt id exhausted".into());
        }
        let key = V3ProviderTransportAttemptKey {
            request_id,
            provider_id,
            attempt_id,
        };
        Self::register(&mut registry, key.clone(), kind, scope)?;
        registry.latest.insert(pair, attempt_id);
        Ok(key)
    }

    pub fn begin(
        &self,
        key: V3ProviderTransportAttemptKey,
        kind: V3ProviderTransportKind,
        scope: V3ProviderTransportHandoffScope,
    ) -> Result<(), String> {
        Self::register(&mut self.registry(), key, kind, scope)
    }

    fn register(
        registry: &mut AttemptRegistry,
        key: V3ProviderTransportAttemptKey,
        kind: V3ProviderTransportKind,
        scope: V3ProviderTransportHandoffScope,
    ) -> Result<(), String> {
        if registry.attempts.contains_key(&key) {
            return Err("provider transport attempt key is already active".to_string());
        }
        registry.next_id = registry.next_id.max(key.attempt_id.saturating_add(1));
        let runtime_generation = scope.runtime_generation;
        registry.attempts.insert(
            key.clone(),
            V3ProviderTransportAttempt {
                checkpoint: V3ProviderTransportCheckpoint {
                    key,
                    scope,
                    kind,
                    state: V3ProviderTransportAttemptState::Connecting,
                    next_provider_sequence: 0,
                    runtime_generation,
                },
                send_phase: V3ProviderTransportSendPhase::NotSent,
                send_claimed: false,
            },
        );
        Ok(())
    }

    /// Atomically claim the attempt for exactly one send. Returns true only
    /// for the caller that wins; a second claim for the same identity returns
    /// false and no upstream bytes are sent under that identity.
    pub(crate) fn claim_for_send(&self, key: &V3ProviderTransportAttemptKey) -> bool {
        let mut registry = self.registry();
        if !registry.is_latest(key) {
            return false;
        }
        let Some(attempt) = registry.attempts.get_mut(key) else {
            return false;
        };
        if attempt.send_claimed {
            return false;
        }
        attempt.send_claimed = true;
        true
    }

    pub fn state(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportAttemptState> {
        self.registry()
            .attempts
            .get(key)
            .map(|attempt| attempt.checkpoint.state)
    }

    pub fn send_fact(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportSendFact> {
        self.registry()
            .attempts
            .get(key)
            .map(|attempt| V3ProviderTransportSendFact {
                key: attempt.checkpoint.key.clone(),
                phase: attempt.send_phase,
            })
    }

    pub(crate) fn mark_send_started(&self, key: &V3ProviderTransportAttemptKey) {
        let mut registry = self.registry();
        if let Some(attempt) = registry.attempts.get_mut(key) {
            if let Ok(next) = evaluate_provider_send_phase_transition(
                attempt.send_phase,
                V3ProviderTransportSendPhase::SendStarted,
            ) {
                attempt.send_phase = next;
            }
        }
    }

    pub fn transition(
        &self,
        key: &V3ProviderTransportAttemptKey,
        state: V3ProviderTransportAttemptState,
    ) -> Result<(), String> {
        let mut registry = self.registry();
        let attempt = registry
            .attempts
            .get_mut(key)
            .ok_or_else(|| "provider transport attempt key is not registered".to_string())?;
        let current = attempt.checkpoint.state;
        let next = evaluate_provider_transport_transition(current, state)?;
        attempt.checkpoint.state = next;
        // Completion order is defined here, independently of the last reader's lifetime.
        if AttemptRegistry::finished(attempt.checkpoint.state) {
            let checkpoint = attempt.checkpoint.clone();
            registry.retain_completion(checkpoint);
        }
        Ok(())
    }

    pub fn observe_provider_frame(
        &self,
        key: &V3ProviderTransportAttemptKey,
        sequence: u64,
    ) -> Result<bool, String> {
        let mut registry = self.registry();
        let attempt = registry
            .attempts
            .get_mut(key)
            .ok_or_else(|| "provider transport attempt key is not registered".to_string())?;
        if sequence != attempt.checkpoint.next_provider_sequence {
            return Ok(false);
        }
        attempt.checkpoint.next_provider_sequence =
            attempt.checkpoint.next_provider_sequence.saturating_add(1);
        Ok(true)
    }

    pub fn checkpoint(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportCheckpoint> {
        self.registry()
            .attempts
            .get(key)
            .map(|attempt| attempt.checkpoint.clone())
    }

    pub fn checkpoints(&self) -> Vec<V3ProviderTransportCheckpoint> {
        self.registry()
            .attempts
            .values()
            .map(|attempt| attempt.checkpoint.clone())
            .collect()
    }

    pub fn restart_checkpoints(&self) -> Vec<V3ProviderTransportCheckpoint> {
        let registry = self.registry();
        registry
            .attempts
            .values()
            .map(|a| &a.checkpoint)
            .filter(|checkpoint| !AttemptRegistry::finished(checkpoint.state))
            .chain(registry.completed.values())
            .cloned()
            .collect()
    }

    pub fn restore_detached(
        &self,
        checkpoints: &[V3ProviderTransportCheckpoint],
    ) -> Result<usize, String> {
        let mut registry = self.registry();
        for checkpoint in checkpoints {
            if checkpoint.key.request_id.trim().is_empty()
                || checkpoint.key.provider_id.trim().is_empty()
                || checkpoint.scope.pipeline_id.trim().is_empty()
                || checkpoint.scope.server_id.trim().is_empty()
                || checkpoint.scope.session_scope.trim().is_empty()
                || checkpoint.scope.port == 0
                || checkpoint.scope.runtime_generation == 0
            {
                return Err("provider transport checkpoint has incomplete scope".to_string());
            }
            if registry.attempts.contains_key(&checkpoint.key) {
                return Err("provider transport checkpoint key is already active".to_string());
            }
            registry.next_id = registry
                .next_id
                .max(checkpoint.key.attempt_id.saturating_add(1));
            if AttemptRegistry::finished(checkpoint.state) {
                registry.retain_completion(checkpoint.clone());
                continue;
            }
            let mut restored = checkpoint.clone();
            if matches!(
                restored.state,
                V3ProviderTransportAttemptState::Connecting
                    | V3ProviderTransportAttemptState::Streaming
            ) {
                restored.state = V3ProviderTransportAttemptState::Detached;
            }
            registry.attempts.insert(
                restored.key.clone(),
                V3ProviderTransportAttempt {
                    checkpoint: restored,
                    // The old checkpoint cannot prove NotSent. Keep the
                    // conservative uncertainty across restart.
                    send_phase: V3ProviderTransportSendPhase::SendStarted,
                    send_claimed: false,
                },
            );
        }
        Ok(checkpoints.len())
    }

    pub fn remove(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportCheckpoint> {
        self.registry().take(key)
    }
}

/// Cloneable read handle for one provider-owned attempt. Runtime may retain a
/// clone outside its timeout future and read the transport fact after a drop.
/// It cannot mutate transport state through the public surface.
#[derive(Debug, Clone)]
pub struct V3ProviderTransportAttemptControl(Arc<AttemptLease>);

#[derive(Debug)]
struct AttemptLease {
    broker: V3ProviderTransportAttemptBroker,
    key: V3ProviderTransportAttemptKey,
}

impl Drop for AttemptLease {
    fn drop(&mut self) {
        self.broker.remove(&self.key);
    }
}

impl V3ProviderTransportAttemptControl {
    pub(crate) fn new(
        broker: V3ProviderTransportAttemptBroker,
        key: V3ProviderTransportAttemptKey,
    ) -> Self {
        Self(Arc::new(AttemptLease { broker, key }))
    }

    pub fn send_fact(&self) -> Option<V3ProviderTransportSendFact> {
        self.0.broker.send_fact(self.key())
    }

    pub(crate) fn key(&self) -> &V3ProviderTransportAttemptKey {
        &self.0.key
    }

    /// A control is usable only with its owning broker, the same request and
    /// transport kind, and as the newest attempt issued for that request.
    /// This prevents an old same-request control from marking a later attempt.
    pub(crate) fn is_bound_to(
        &self,
        broker: &V3ProviderTransportAttemptBroker,
        request_id: &str,
        provider_id: &str,
        kind: V3ProviderTransportKind,
    ) -> bool {
        if !Arc::ptr_eq(&self.0.broker.registry, &broker.registry)
            || self.key().request_id != request_id
            || self.key().provider_id != provider_id
        {
            return false;
        }
        broker
            .registry()
            .attempts
            .get(self.key())
            .is_some_and(|attempt| attempt.checkpoint.kind == kind)
    }

    pub(crate) fn mark_send_started(&self) {
        self.0.broker.mark_send_started(self.key());
    }

    /// Atomically claim the attempt for this send. A clone of the same control
    /// that is passed to another send_observed call is rejected at the broker
    /// before any upstream send is attempted.
    pub(crate) fn claim_for_send(&self) -> bool {
        self.0.broker.claim_for_send(self.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> V3ProviderTransportAttemptKey {
        V3ProviderTransportAttemptKey {
            request_id: "req-1".into(),
            provider_id: "provider-1".into(),
            attempt_id: 1,
        }
    }

    fn scope(generation: u64) -> V3ProviderTransportHandoffScope {
        V3ProviderTransportHandoffScope {
            pipeline_id: "pipeline-1".into(),
            server_id: "server-1".into(),
            port: 7777,
            session_scope: "session-1".into(),
            runtime_generation: generation,
        }
    }

    #[test]
    fn provider_transport_attempt_tracks_state_and_sequence() {
        let broker = V3ProviderTransportAttemptBroker::default();
        let key = key();
        broker
            .begin(key.clone(), V3ProviderTransportKind::Http, scope(7))
            .unwrap();
        assert_eq!(
            broker.state(&key),
            Some(V3ProviderTransportAttemptState::Connecting)
        );
        broker
            .transition(&key, V3ProviderTransportAttemptState::Streaming)
            .unwrap();
        assert!(broker.observe_provider_frame(&key, 0).unwrap());
        assert!(!broker.observe_provider_frame(&key, 0).unwrap());
        assert_eq!(broker.checkpoint(&key).unwrap().next_provider_sequence, 1);
    }

    #[test]
    fn provider_transport_attempt_rejects_duplicate_key() {
        let broker = V3ProviderTransportAttemptBroker::default();
        let key = key();
        broker
            .begin(key.clone(), V3ProviderTransportKind::WebSocketV2, scope(3))
            .unwrap();
        assert!(broker
            .begin(key, V3ProviderTransportKind::WebSocketV2, scope(4))
            .is_err());
    }

    #[test]
    fn provider_transport_attempt_terminal_is_exactly_once() {
        let broker = V3ProviderTransportAttemptBroker::default();
        let key = key();
        broker
            .begin(key.clone(), V3ProviderTransportKind::Http, scope(3))
            .unwrap();
        broker
            .transition(&key, V3ProviderTransportAttemptState::Terminal)
            .unwrap();
        assert!(broker
            .transition(&key, V3ProviderTransportAttemptState::Failed)
            .is_err());
        assert!(broker
            .transition(&key, V3ProviderTransportAttemptState::Terminal)
            .is_err());
        assert_eq!(
            broker.state(&key),
            Some(V3ProviderTransportAttemptState::Terminal)
        );
    }

    #[test]
    fn last_transport_reader_retires_only_its_own_attempt() {
        let broker = V3ProviderTransportAttemptBroker::default();
        let begin = || {
            let key = broker
                .begin_next("req", "provider", V3ProviderTransportKind::Http, scope(1))
                .unwrap();
            V3ProviderTransportAttemptControl::new(broker.clone(), key)
        };
        let old = begin();
        let latest = begin();
        let reader = latest.clone();
        drop(latest);
        assert!(reader.send_fact().is_some());
        drop(reader);
        assert_eq!(broker.checkpoints().len(), 1);
        assert!(!old.claim_for_send());
        let next = begin();
        assert_eq!(next.key().attempt_id, 2);
        drop(old);
        assert!(next.claim_for_send());
        drop(next);
        assert!(broker.checkpoints().is_empty());
        assert!(broker.registry().latest.is_empty());
    }

    #[test]
    fn restart_uses_completion_order_even_when_readers_outlive_newer_attempts() {
        let broker = V3ProviderTransportAttemptBroker::default();
        let finish = |id: &str, generation| {
            let key = broker
                .begin_next(id, "p", V3ProviderTransportKind::Http, scope(generation))
                .unwrap();
            let control = V3ProviderTransportAttemptControl::new(broker.clone(), key.clone());
            broker
                .transition(&key, V3ProviderTransportAttemptState::Streaming)
                .unwrap();
            for frame in 0..generation {
                assert!(broker.observe_provider_frame(&key, frame).unwrap());
            }
            broker
                .transition(&key, V3ProviderTransportAttemptState::Terminal)
                .unwrap();
            control
        };
        let old = finish("old", 1);
        let newer = finish("newer", 2);
        let expected = broker.checkpoint(newer.key()).unwrap();
        drop(newer);
        assert!(old.send_fact().is_some());
        drop(old);
        assert_eq!(broker.restart_checkpoints(), vec![expected]);
        let latest = finish("latest", 3);
        let expected = broker.checkpoint(latest.key()).unwrap();
        let restored = V3ProviderTransportAttemptBroker::default();
        restored
            .restore_detached(&broker.restart_checkpoints())
            .unwrap();
        assert_eq!(restored.restart_checkpoints(), vec![expected.clone()]);
        assert!(restored.checkpoints().is_empty());
        assert!(latest.send_fact().is_some());
        drop(latest);
        assert!(broker.checkpoints().is_empty());
        assert_eq!(broker.restart_checkpoints(), vec![expected]);
    }

    #[test]
    fn restart_keeps_latest_terminal_per_listener_provider_and_outcome_without_live_handles() {
        use V3ProviderTransportAttemptState::{Failed, Terminal};
        let broker = V3ProviderTransportAttemptBroker::default();
        let mut completed = Vec::new();
        for (id, port, provider, state) in [
            ("old", 7777, "p", Terminal),
            ("new", 7777, "p", Terminal),
            ("failed", 7777, "p", Failed),
            ("other", 7777, "q", Terminal),
            ("listener", 4444, "p", Terminal),
        ] {
            let mut binding = scope(1);
            binding.port = port;
            let key = broker
                .begin_next(id, provider, V3ProviderTransportKind::Http, binding)
                .unwrap();
            let control = V3ProviderTransportAttemptControl::new(broker.clone(), key.clone());
            broker.transition(&key, state).unwrap();
            completed.push(broker.checkpoint(&key).unwrap());
            drop(control);
            assert!(broker.send_fact(&key).is_none());
        }
        let restored = V3ProviderTransportAttemptBroker::default();
        restored.restore_detached(&completed).unwrap();
        for view in [broker, restored] {
            assert!(view.checkpoints().is_empty());
            assert!(view.registry().latest.is_empty());
            let witnesses = view.restart_checkpoints();
            assert_eq!(witnesses.len(), 4);
            assert!(completed[1..].iter().all(|c| witnesses.contains(c)));
        }
    }

    #[test]
    fn provider_transport_checkpoint_restores_active_attempt_as_detached() {
        let source = V3ProviderTransportAttemptBroker::default();
        let key = key();
        source
            .begin(key.clone(), V3ProviderTransportKind::Http, scope(7))
            .unwrap();
        source
            .transition(&key, V3ProviderTransportAttemptState::Streaming)
            .unwrap();
        source.observe_provider_frame(&key, 0).unwrap();
        let checkpoint = source.checkpoint(&key).unwrap();

        let restored = V3ProviderTransportAttemptBroker::default();
        assert_eq!(restored.restore_detached(&[checkpoint]), Ok(1));
        let restored_checkpoint = restored.checkpoint(&key).unwrap();
        assert_eq!(
            restored_checkpoint.state,
            V3ProviderTransportAttemptState::Detached
        );
        assert_eq!(restored_checkpoint.next_provider_sequence, 1);
        assert_eq!(restored_checkpoint.scope.runtime_generation, 7);
        let restored_fact = restored.send_fact(&key).unwrap();
        assert_eq!(restored_fact.key, key);
        assert_eq!(
            restored_fact.phase,
            V3ProviderTransportSendPhase::SendStarted
        );
    }
}
