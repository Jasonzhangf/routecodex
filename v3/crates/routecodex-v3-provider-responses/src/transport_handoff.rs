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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderTransportAttemptState {
    Connecting,
    Streaming,
    Detached,
    Terminal,
    Failed,
}

fn require_transport_edge(
    current: V3ProviderTransportAttemptState,
    target: V3ProviderTransportAttemptState,
    allowed_from: &[V3ProviderTransportAttemptState],
) -> Result<(), String> {
    if allowed_from.contains(&current) {
        Ok(())
    } else {
        Err(format!(
            "provider transport attempt cannot transition from {current:?} to {target:?}"
        ))
    }
}

const TRANSPORT_ATTEMPT_FSM: routecodex_v3_config::table_fsm::TableFsmSpec<
    V3ProviderTransportAttemptState,
    V3ProviderTransportAttemptState,
    (),
    V3ProviderTransportAttemptState,
> = routecodex_v3_config::table_fsm::TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        routecodex_v3_config::table_fsm::TableFsmOpRule {
            op: V3ProviderTransportAttemptState::Connecting,
            guard: |c, _| {
                require_transport_edge(c, V3ProviderTransportAttemptState::Connecting, &[])
            },
            plan: |_, _| V3ProviderTransportAttemptState::Connecting,
        },
        routecodex_v3_config::table_fsm::TableFsmOpRule {
            op: V3ProviderTransportAttemptState::Streaming,
            guard: |c, _| {
                require_transport_edge(
                    c,
                    V3ProviderTransportAttemptState::Streaming,
                    &[
                        V3ProviderTransportAttemptState::Connecting,
                        V3ProviderTransportAttemptState::Detached,
                    ],
                )
            },
            plan: |_, _| V3ProviderTransportAttemptState::Streaming,
        },
        routecodex_v3_config::table_fsm::TableFsmOpRule {
            op: V3ProviderTransportAttemptState::Detached,
            guard: |c, _| {
                require_transport_edge(
                    c,
                    V3ProviderTransportAttemptState::Detached,
                    &[
                        V3ProviderTransportAttemptState::Connecting,
                        V3ProviderTransportAttemptState::Streaming,
                    ],
                )
            },
            plan: |_, _| V3ProviderTransportAttemptState::Detached,
        },
        routecodex_v3_config::table_fsm::TableFsmOpRule {
            op: V3ProviderTransportAttemptState::Terminal,
            guard: |c, _| {
                require_transport_edge(
                    c,
                    V3ProviderTransportAttemptState::Terminal,
                    &[
                        V3ProviderTransportAttemptState::Connecting,
                        V3ProviderTransportAttemptState::Streaming,
                        V3ProviderTransportAttemptState::Detached,
                    ],
                )
            },
            plan: |_, _| V3ProviderTransportAttemptState::Terminal,
        },
        routecodex_v3_config::table_fsm::TableFsmOpRule {
            op: V3ProviderTransportAttemptState::Failed,
            guard: |c, _| {
                require_transport_edge(
                    c,
                    V3ProviderTransportAttemptState::Failed,
                    &[
                        V3ProviderTransportAttemptState::Connecting,
                        V3ProviderTransportAttemptState::Streaming,
                        V3ProviderTransportAttemptState::Detached,
                    ],
                )
            },
            plan: |_, _| V3ProviderTransportAttemptState::Failed,
        },
    ],
    apply: |_, &next| next,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3ProviderTransportSendPhase {
    NotSent,
    SendStarted,
}

const TRANSPORT_SEND_PHASE_FSM: routecodex_v3_config::table_fsm::TableFsmSpec<
    V3ProviderTransportSendPhase,
    V3ProviderTransportSendPhase,
    (),
    V3ProviderTransportSendPhase,
> = routecodex_v3_config::table_fsm::TableFsmSpec {
    is_terminal: |p| p == V3ProviderTransportSendPhase::SendStarted,
    terminal_reason: "provider transport attempt send already started",
    rules: &[routecodex_v3_config::table_fsm::TableFsmOpRule {
        op: V3ProviderTransportSendPhase::SendStarted,
        guard: |p, _| {
            if p == V3ProviderTransportSendPhase::NotSent {
                Ok(())
            } else {
                Err("provider transport attempt send already started".into())
            }
        },
        plan: |_, _| V3ProviderTransportSendPhase::SendStarted,
    }],
    apply: |_, &next| next,
};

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
    attempts: Arc<Mutex<BTreeMap<V3ProviderTransportAttemptKey, V3ProviderTransportAttempt>>>,
    next_attempt_ids: Arc<Mutex<BTreeMap<(String, String), u64>>>,
}

impl V3ProviderTransportAttemptBroker {
    pub fn begin_next(
        &self,
        request_id: impl Into<String>,
        provider_id: impl Into<String>,
        kind: V3ProviderTransportKind,
        scope: V3ProviderTransportHandoffScope,
    ) -> Result<V3ProviderTransportAttemptKey, String> {
        let request_id = request_id.into();
        let provider_id = provider_id.into();
        let attempt_id = {
            let mut next_ids = self
                .next_attempt_ids
                .lock()
                .expect("provider transport attempt id lock");
            let key = (request_id.clone(), provider_id.clone());
            let attempt_id = next_ids.get(&key).copied().unwrap_or(0);
            next_ids.insert(key, attempt_id.saturating_add(1));
            attempt_id
        };
        let key = V3ProviderTransportAttemptKey {
            request_id,
            provider_id,
            attempt_id,
        };
        self.begin(key.clone(), kind, scope)?;
        Ok(key)
    }

    pub fn begin(
        &self,
        key: V3ProviderTransportAttemptKey,
        kind: V3ProviderTransportKind,
        scope: V3ProviderTransportHandoffScope,
    ) -> Result<(), String> {
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        if attempts.contains_key(&key) {
            return Err("provider transport attempt key is already active".to_string());
        }
        let runtime_generation = scope.runtime_generation;
        attempts.insert(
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
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        let Some(attempt) = attempts.get_mut(key) else {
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
        self.attempts
            .lock()
            .expect("provider transport attempt lock")
            .get(key)
            .map(|attempt| attempt.checkpoint.state)
    }

    pub fn send_fact(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportSendFact> {
        self.attempts
            .lock()
            .expect("provider transport attempt lock")
            .get(key)
            .map(|attempt| V3ProviderTransportSendFact {
                key: attempt.checkpoint.key.clone(),
                phase: attempt.send_phase,
            })
    }

    pub(crate) fn mark_send_started(&self, key: &V3ProviderTransportAttemptKey) {
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        if let Some(attempt) = attempts.get_mut(key) {
            if let Ok(next) = TRANSPORT_SEND_PHASE_FSM.evaluate(
                attempt.send_phase,
                V3ProviderTransportSendPhase::SendStarted,
                &(),
            ) {
                attempt.send_phase = TRANSPORT_SEND_PHASE_FSM.apply(attempt.send_phase, &next);
            }
        }
    }

    pub(crate) fn is_latest_attempt(&self, key: &V3ProviderTransportAttemptKey) -> bool {
        let next_ids = self
            .next_attempt_ids
            .lock()
            .expect("provider transport attempt id lock");
        next_ids
            .get(&(key.request_id.clone(), key.provider_id.clone()))
            .copied()
            == Some(key.attempt_id.saturating_add(1))
    }

    pub fn transition(
        &self,
        key: &V3ProviderTransportAttemptKey,
        state: V3ProviderTransportAttemptState,
    ) -> Result<(), String> {
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        let attempt = attempts
            .get_mut(key)
            .ok_or_else(|| "provider transport attempt key is not registered".to_string())?;
        let current = attempt.checkpoint.state;
        let next = TRANSPORT_ATTEMPT_FSM.evaluate(current, state, &())?;
        attempt.checkpoint.state = TRANSPORT_ATTEMPT_FSM.apply(current, &next);
        Ok(())
    }

    pub fn observe_provider_frame(
        &self,
        key: &V3ProviderTransportAttemptKey,
        sequence: u64,
    ) -> Result<bool, String> {
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        let attempt = attempts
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
        self.attempts
            .lock()
            .expect("provider transport attempt lock")
            .get(key)
            .map(|attempt| attempt.checkpoint.clone())
    }

    pub fn checkpoints(&self) -> Vec<V3ProviderTransportCheckpoint> {
        self.attempts
            .lock()
            .expect("provider transport attempt lock")
            .values()
            .map(|attempt| attempt.checkpoint.clone())
            .collect()
    }

    pub fn restore_detached(
        &self,
        checkpoints: &[V3ProviderTransportCheckpoint],
    ) -> Result<usize, String> {
        let mut attempts = self
            .attempts
            .lock()
            .expect("provider transport attempt lock");
        let mut restored_next_ids = BTreeMap::<(String, String), u64>::new();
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
            if attempts.contains_key(&checkpoint.key) {
                return Err("provider transport checkpoint key is already active".to_string());
            }
            let mut restored = checkpoint.clone();
            if matches!(
                restored.state,
                V3ProviderTransportAttemptState::Connecting
                    | V3ProviderTransportAttemptState::Streaming
            ) {
                restored.state = V3ProviderTransportAttemptState::Detached;
            }
            let next_id = restored_next_ids
                .entry((
                    restored.key.request_id.clone(),
                    restored.key.provider_id.clone(),
                ))
                .or_insert(0);
            *next_id = (*next_id).max(restored.key.attempt_id.saturating_add(1));
            attempts.insert(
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
        drop(attempts);
        let mut next_ids = self
            .next_attempt_ids
            .lock()
            .expect("provider transport attempt id lock");
        for (key, next_id) in restored_next_ids {
            let current = next_ids.entry(key).or_insert(0);
            *current = (*current).max(next_id);
        }
        Ok(checkpoints.len())
    }

    pub fn remove(
        &self,
        key: &V3ProviderTransportAttemptKey,
    ) -> Option<V3ProviderTransportCheckpoint> {
        self.attempts
            .lock()
            .expect("provider transport attempt lock")
            .remove(key)
            .map(|attempt| attempt.checkpoint)
    }
}

/// Cloneable read handle for one provider-owned attempt. Runtime may retain a
/// clone outside its timeout future and read the transport fact after a drop.
/// It cannot mutate transport state through the public surface.
#[derive(Debug, Clone)]
pub struct V3ProviderTransportAttemptControl {
    broker: V3ProviderTransportAttemptBroker,
    key: V3ProviderTransportAttemptKey,
}

impl V3ProviderTransportAttemptControl {
    pub(crate) fn new(
        broker: V3ProviderTransportAttemptBroker,
        key: V3ProviderTransportAttemptKey,
    ) -> Self {
        Self { broker, key }
    }

    pub fn send_fact(&self) -> Option<V3ProviderTransportSendFact> {
        self.broker.send_fact(&self.key)
    }

    pub(crate) fn key(&self) -> &V3ProviderTransportAttemptKey {
        &self.key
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
        if !Arc::ptr_eq(&self.broker.attempts, &broker.attempts)
            || self.key.request_id != request_id
            || self.key.provider_id != provider_id
        {
            return false;
        }
        let kind_matches = self
            .broker
            .attempts
            .lock()
            .expect("provider transport attempt lock")
            .get(&self.key)
            .is_some_and(|attempt| attempt.checkpoint.kind == kind);
        kind_matches && self.broker.is_latest_attempt(&self.key)
    }

    pub(crate) fn mark_send_started(&self) {
        self.broker.mark_send_started(&self.key);
    }

    /// Atomically claim the attempt for this send. A clone of the same control
    /// that is passed to another send_observed call is rejected at the broker
    /// before any upstream send is attempted.
    pub(crate) fn claim_for_send(&self) -> bool {
        self.broker.claim_for_send(&self.key)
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
