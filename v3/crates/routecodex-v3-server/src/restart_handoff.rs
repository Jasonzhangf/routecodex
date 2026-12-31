use crate::client_transport_observation::{
    V3ClientResponseObservation, V3ClientTransportObservation,
};
use crate::restart_closeout::V3FrontTransportCloseoutState;
use crate::session_admission::V3ServerRequestActivityPermit;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, Response};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use pipeline_runtime::ontology::CompositeChip;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tower_service::Service;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3FrontExecutionMode {
    Direct,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct V3FrontRequestLeaseKey {
    pub request_id: String,
    pub pipeline_id: String,
    pub server_id: String,
    pub port: u16,
    pub session_scope: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct V3FrontConnectionIdentity(pub u64);

#[derive(Debug, Clone)]
pub struct V3FrontDeadlineBudget {
    absolute_deadline: Instant,
    idle_deadline: Instant,
}

impl V3FrontDeadlineBudget {
    pub fn new(now: Instant, absolute: Duration, idle: Duration) -> Self {
        Self {
            absolute_deadline: now + absolute,
            idle_deadline: now + idle,
        }
    }

    pub fn remaining(&self, now: Instant) -> (Duration, Duration) {
        (
            self.absolute_deadline.saturating_duration_since(now),
            self.idle_deadline.saturating_duration_since(now),
        )
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        self.absolute_deadline <= now || self.idle_deadline <= now
    }

    pub fn restore_remaining(
        now: Instant,
        absolute_remaining: Duration,
        idle_remaining: Duration,
    ) -> Self {
        Self {
            absolute_deadline: now + absolute_remaining,
            idle_deadline: now + idle_remaining.min(absolute_remaining),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3FrontFrameDecision {
    New,
    Duplicate,
    OutOfOrder,
}

#[derive(Debug, Clone, Default)]
pub struct V3FrontFrameSequence {
    next_client_sequence: u64,
    next_provider_sequence: u64,
}

impl V3FrontFrameSequence {
    pub fn client_next(&self) -> u64 {
        self.next_client_sequence
    }

    pub fn provider_next(&self) -> u64 {
        self.next_provider_sequence
    }
}

fn observe_next(next: &mut u64, sequence: u64) -> V3FrontFrameDecision {
    use crate::restart_handoff_chip::{
        v3_server_handoff_sequence_circuit, V3SequenceDecision, V3SequenceFacts,
        DEFAULT_SEQUENCE_COLD_POLICY,
    };

    let output = v3_server_handoff_sequence_circuit()
        .run(
            &DEFAULT_SEQUENCE_COLD_POLICY,
            V3SequenceFacts {
                next: *next,
                sequence,
            },
        )
        .expect("Front frame sequence decision table must resolve");
    if output.advance {
        *next = next.saturating_add(1);
    }
    match output.decision {
        V3SequenceDecision::New => V3FrontFrameDecision::New,
        V3SequenceDecision::Duplicate => V3FrontFrameDecision::Duplicate,
        V3SequenceDecision::OutOfOrder => V3FrontFrameDecision::OutOfOrder,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3FrontLeaseState {
    Running,
    Frozen,
    Attached,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum V3FrontCloseoutState {
    Open,
    TerminalSent,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct V3RuntimeHandoffCheckpoint {
    key: V3FrontRequestLeaseKey,
    runtime_generation: u64,
    execution_mode: V3FrontExecutionMode,
    next_client_sequence: u64,
    next_provider_sequence: u64,
    semantic_commit: bool,
    closeout_state: V3FrontCloseoutState,
    absolute_remaining_ms: u64,
    idle_remaining_ms: u64,
    captured_at_epoch_ms: u64,
}

#[derive(Debug, Clone)]
pub struct V3FrontRequestLease {
    key: V3FrontRequestLeaseKey,
    execution_mode: V3FrontExecutionMode,
    runtime_generation: u64,
    state: V3FrontLeaseState,
    semantic_commit: bool,
    closeout_state: V3FrontCloseoutState,
    frame_sequence: V3FrontFrameSequence,
    deadline: V3FrontDeadlineBudget,
}

impl V3FrontRequestLease {
    pub fn state(&self) -> V3FrontLeaseState {
        self.state
    }

    pub fn checkpoint(&self, now: Instant) -> V3RuntimeHandoffCheckpoint {
        let (absolute, idle) = self.deadline.remaining(now);
        V3RuntimeHandoffCheckpoint {
            key: self.key.clone(),
            runtime_generation: self.runtime_generation,
            execution_mode: self.execution_mode,
            next_client_sequence: self.frame_sequence.client_next(),
            next_provider_sequence: self.frame_sequence.provider_next(),
            semantic_commit: self.semantic_commit,
            closeout_state: self.closeout_state,
            absolute_remaining_ms: absolute.as_millis().min(u64::MAX as u128) as u64,
            idle_remaining_ms: idle.as_millis().min(u64::MAX as u128) as u64,
            captured_at_epoch_ms: v3_front_epoch_ms(),
        }
    }

    fn reattach(
        checkpoint: &V3RuntimeHandoffCheckpoint,
        now: Instant,
        new_generation: u64,
    ) -> Self {
        let mut key = checkpoint.key.clone();
        key.generation = new_generation;
        Self {
            key,
            execution_mode: checkpoint.execution_mode,
            runtime_generation: new_generation,
            state: V3FrontLeaseState::Attached,
            semantic_commit: checkpoint.semantic_commit,
            closeout_state: checkpoint.closeout_state,
            frame_sequence: V3FrontFrameSequence {
                next_client_sequence: checkpoint.next_client_sequence,
                next_provider_sequence: checkpoint.next_provider_sequence,
            },
            deadline: V3FrontDeadlineBudget::restore_remaining(
                now,
                Duration::from_millis(checkpoint.absolute_remaining_ms),
                Duration::from_millis(checkpoint.idle_remaining_ms),
            ),
        }
    }
}

/// Stable Front/Transport Broker state.  Runtime Child code may only receive
/// a checkpoint produced by this broker; it never owns the client socket or
/// reconstructs a lease from payload/log data.
#[derive(Debug, Clone, Default)]
pub struct V3FrontTransportBroker {
    observation_sink: Option<routecodex_v3_debug::V3DebugRuntime>,
    generation: Arc<Mutex<u64>>,
    next_connection_id: Arc<Mutex<u64>>,
    checkpoints: Arc<Mutex<BTreeMap<V3FrontRequestLeaseKey, V3BrokerCheckpoint>>>,
    connection_leases: Arc<Mutex<BTreeMap<V3FrontConnectionIdentity, V3FrontRequestLease>>>,
    front_sockets: Arc<Mutex<BTreeMap<V3FrontConnectionIdentity, V3StableFrontSocket>>>,
    client_sockets: Arc<Mutex<BTreeMap<V3FrontRequestLeaseKey, V3StableFrontSocket>>>,
}

#[derive(Debug, Clone)]
struct V3BrokerCheckpoint {
    checkpoint: V3RuntimeHandoffCheckpoint,
    captured_at: Instant,
}

impl V3FrontTransportBroker {
    pub fn new(generation: u64) -> Self {
        Self {
            observation_sink: None,
            generation: Arc::new(Mutex::new(generation)),
            next_connection_id: Arc::new(Mutex::new(0)),
            checkpoints: Arc::new(Mutex::new(BTreeMap::new())),
            connection_leases: Arc::new(Mutex::new(BTreeMap::new())),
            front_sockets: Arc::new(Mutex::new(BTreeMap::new())),
            client_sockets: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    pub(crate) fn with_client_observation(
        mut self,
        sink: routecodex_v3_debug::V3DebugRuntime,
    ) -> Self {
        self.observation_sink = Some(sink);
        self
    }

    pub fn generation(&self) -> u64 {
        *self
            .generation
            .lock()
            .expect("front broker generation lock")
    }

    pub fn allocate_connection_identity(&self) -> V3FrontConnectionIdentity {
        let mut next = self
            .next_connection_id
            .lock()
            .expect("front broker connection identity lock");
        let identity = V3FrontConnectionIdentity(*next);
        *next = next.saturating_add(1);
        identity
    }

    pub fn register(&self, lease: &V3FrontRequestLease, now: Instant) {
        self.checkpoints
            .lock()
            .expect("front broker checkpoint lock")
            .insert(
                lease.key.clone(),
                V3BrokerCheckpoint {
                    checkpoint: lease.checkpoint(now),
                    captured_at: now,
                },
            );
    }

    pub fn refresh(&self, lease: &V3FrontRequestLease, now: Instant) {
        self.register(lease, now);
    }

    /// Register the accepted client socket before request admission. The
    /// connection identity is only a temporary transport handle; it is moved
    /// under the full request lease by `bind_connection_lease`.
    pub fn register_front_socket(
        &self,
        connection: V3FrontConnectionIdentity,
        socket: V3StableFrontSocket,
    ) -> Result<(), String> {
        let mut sockets = self
            .front_sockets
            .lock()
            .expect("front broker accepted socket lock");
        if sockets.insert(connection, socket).is_some() {
            return Err("front connection identity already has a socket".to_string());
        }
        Ok(())
    }

    pub fn front_socket(
        &self,
        connection: V3FrontConnectionIdentity,
    ) -> Option<V3StableFrontSocket> {
        self.front_sockets
            .lock()
            .expect("front broker accepted socket lock")
            .get(&connection)
            .cloned()
    }

    /// End only this accepted Front connection without writing HTTP headers.
    /// A bound request stores its socket under the lease key instead of the
    /// accepted connection identity.
    pub fn abort_current_connection_without_response(
        &self,
        connection: V3FrontConnectionIdentity,
    ) -> bool {
        let socket = self.front_socket(connection).or_else(|| {
            let key = self.connection_lease(connection)?;
            self.client_socket(&key)
        });
        if let Some(socket) = socket {
            socket.abort_without_response();
            true
        } else {
            false
        }
    }

    /// Claim the client-visible boundary for the streaming no-response terminal.
    ///
    /// Called before the terminal response is returned, so a concurrent restart
    /// replacement defers instead of closing the socket and dropping a response head
    /// that Hyper has not even enqueued yet. Returns `false` when a restart closeout
    /// already committed; its `503` stays the client-visible boundary then.
    pub fn claim_current_connection_transport_break(
        &self,
        connection: V3FrontConnectionIdentity,
    ) -> bool {
        let socket = self.front_socket(connection).or_else(|| {
            let key = self.connection_lease(connection)?;
            self.client_socket(&key)
        });
        match socket {
            Some(socket) => socket.suppress_restart_closeout_frame(),
            None => false,
        }
    }

    /// Settle the streaming no-response terminal that owns its own client boundary.
    ///
    /// Suppresses a restart closeout that has not committed, waits up to `head_wait` for
    /// this response head to reach the client, and then commits the restart closeout a
    /// concurrent exec replacement deferred. Committing it keeps the restart `503`
    /// observable when the head never reached the client, instead of leaving the client
    /// with zero response bytes. Returns whether the restart closeout stayed the
    /// client-visible boundary.
    pub async fn settle_current_connection_transport_break(
        &self,
        connection: V3FrontConnectionIdentity,
        head_wait: Duration,
    ) -> bool {
        let socket = self.front_socket(connection).or_else(|| {
            let key = self.connection_lease(connection)?;
            self.client_socket(&key)
        });
        match socket {
            Some(socket) => {
                socket.suppress_restart_closeout_frame();
                let _ = tokio::time::timeout(head_wait, socket.wait_transport_wrote()).await;
                socket.commit_deferred_restart_closeout()
            }
            None => false,
        }
    }

    fn release_connection(&self, connection: V3FrontConnectionIdentity) {
        self.front_sockets
            .lock()
            .expect("front broker accepted socket lock")
            .remove(&connection);
        if let Some(lease) = self
            .connection_leases
            .lock()
            .expect("front broker connection lease lock")
            .remove(&connection)
        {
            self.client_sockets
                .lock()
                .expect("front broker client socket lock")
                .remove(&lease.key);
            self.checkpoints
                .lock()
                .expect("front broker checkpoint lock")
                .remove(&lease.key);
        }
    }

    /// Bind the accepted Front connection to the complete request lease only
    /// after request admission has produced all typed scope components. The
    /// connection identity alone is never a recovery key.
    pub fn bind_connection_lease(
        &self,
        connection: V3FrontConnectionIdentity,
        lease: V3FrontRequestLease,
        now: Instant,
    ) -> Result<(), String> {
        let mut connections = self
            .connection_leases
            .lock()
            .expect("front broker connection lease lock");
        if connections.contains_key(&connection) {
            return Err(
                "front connection identity is already bound to a request lease".to_string(),
            );
        }
        self.register(&lease, now);
        connections.insert(connection, lease);
        if let Some(socket) = self
            .front_sockets
            .lock()
            .expect("front broker accepted socket lock")
            .remove(&connection)
        {
            self.client_sockets
                .lock()
                .expect("front broker client socket lock")
                .insert(
                    connections
                        .get(&connection)
                        .expect("front connection lease inserted")
                        .key
                        .clone(),
                    socket,
                );
        }
        Ok(())
    }

    pub fn connection_lease(
        &self,
        connection: V3FrontConnectionIdentity,
    ) -> Option<V3FrontRequestLeaseKey> {
        self.connection_leases
            .lock()
            .expect("front broker connection lease lock")
            .get(&connection)
            .map(|lease| lease.key.clone())
    }

    pub fn observe_provider_frame(
        &self,
        key: &V3FrontRequestLeaseKey,
        sequence: u64,
    ) -> Result<V3FrontFrameDecision, String> {
        let mut checkpoints = self
            .checkpoints
            .lock()
            .expect("front broker checkpoint lock");
        let Some(checkpoint) = checkpoints.get_mut(key) else {
            return Err("provider frame lease key is not registered".to_string());
        };
        let decision = observe_next(&mut checkpoint.checkpoint.next_provider_sequence, sequence);
        Ok(decision)
    }

    pub fn freeze(&self, now: Instant) -> Vec<V3RuntimeHandoffCheckpoint> {
        let mut checkpoints = self
            .checkpoints
            .lock()
            .expect("front broker checkpoint lock");
        let mut frozen = Vec::with_capacity(checkpoints.len());
        for entry in checkpoints.values_mut() {
            let elapsed = now.saturating_duration_since(entry.captured_at);
            entry.checkpoint.absolute_remaining_ms = entry
                .checkpoint
                .absolute_remaining_ms
                .saturating_sub(elapsed.as_millis().min(u64::MAX as u128) as u64);
            entry.checkpoint.idle_remaining_ms = entry
                .checkpoint
                .idle_remaining_ms
                .saturating_sub(elapsed.as_millis().min(u64::MAX as u128) as u64);
            entry.captured_at = now;
            frozen.push(entry.checkpoint.clone());
        }
        frozen
    }

    pub fn reattach(
        &self,
        checkpoint: &V3RuntimeHandoffCheckpoint,
        now: Instant,
    ) -> Result<V3FrontRequestLease, String> {
        let old_key = checkpoint.key.clone();
        let effective = {
            let checkpoints = self
                .checkpoints
                .lock()
                .expect("front broker checkpoint lock");
            let Some(entry) = checkpoints.get(&old_key) else {
                return Err(format!(
                    "handoff checkpoint {} was not issued by this front transport broker",
                    old_key.request_id
                ));
            };
            if entry.checkpoint != *checkpoint {
                return Err(format!(
                    "handoff checkpoint {} does not match broker-issued state",
                    old_key.request_id
                ));
            }
            let elapsed = now.saturating_duration_since(entry.captured_at);
            let elapsed_ms = elapsed.as_millis().min(u64::MAX as u128) as u64;
            let mut effective = entry.checkpoint.clone();
            effective.absolute_remaining_ms =
                effective.absolute_remaining_ms.saturating_sub(elapsed_ms);
            effective.idle_remaining_ms = effective.idle_remaining_ms.saturating_sub(elapsed_ms);
            effective
        };
        let mut generation = self
            .generation
            .lock()
            .expect("front broker generation lock");
        *generation = generation.saturating_add(1);
        let new_generation = *generation;
        drop(generation);
        let lease = V3FrontRequestLease::reattach(&effective, now, new_generation);
        let mut checkpoints = self
            .checkpoints
            .lock()
            .expect("front broker checkpoint lock");
        checkpoints.remove(&old_key);
        checkpoints.insert(
            lease.key.clone(),
            V3BrokerCheckpoint {
                checkpoint: lease.checkpoint(now),
                captured_at: now,
            },
        );
        drop(checkpoints);
        for bound_lease in self
            .connection_leases
            .lock()
            .expect("front broker connection lease lock")
            .values_mut()
        {
            if bound_lease.key == old_key {
                *bound_lease = lease.clone();
            }
        }
        let socket = self
            .client_sockets
            .lock()
            .expect("front broker client socket lock")
            .remove(&old_key);
        if let Some(socket) = socket {
            self.client_sockets
                .lock()
                .expect("front broker client socket lock")
                .insert(lease.key.clone(), socket);
        }
        Ok(lease)
    }

    pub fn remove(&self, key: &V3FrontRequestLeaseKey) -> Option<V3RuntimeHandoffCheckpoint> {
        self.checkpoints
            .lock()
            .expect("front broker checkpoint lock")
            .remove(key)
            .map(|entry| entry.checkpoint)
    }

    pub fn client_socket(&self, key: &V3FrontRequestLeaseKey) -> Option<V3StableFrontSocket> {
        self.client_sockets
            .lock()
            .expect("front broker client socket lock")
            .get(key)
            .cloned()
    }

    /// Close every accepted client transport before an exec replacement.
    ///
    /// The current lifecycle does not transfer accepted TCP descriptors or
    /// Hyper connection tasks to the replacement process. Leaving them open
    /// would make the new process restore a lease with no owner and leave the
    /// client waiting forever. This is an explicit transport closeout, not a
    /// provider/runtime failure and never enters a business payload.
    pub fn close_active_client_transports(&self) {
        let mut sockets = Vec::new();
        sockets.extend(
            self.front_sockets
                .lock()
                .expect("front broker accepted socket lock")
                .values()
                .cloned(),
        );
        sockets.extend(
            self.client_sockets
                .lock()
                .expect("front broker client socket lock")
                .values()
                .cloned(),
        );
        for socket in sockets {
            socket.close_for_exec_replacement();
        }
    }
}

pub(crate) fn v3_front_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

/// Write one response frame to the client socket and record the transport write.
///
/// The Front write worker and its close flush share this single write path so the
/// observation, closeout state, and error lane stay identical on both.
async fn write_front_response_frame(
    write_half: &mut OwnedWriteHalf,
    observation: &V3ClientTransportObservation,
    closeout_state: &V3FrontTransportCloseoutState,
    frame: &[u8],
    response_observation: &V3ClientResponseObservation,
) -> bool {
    if let Err(error) = write_half.write_all(frame).await {
        observation.emit(
            "write_failure",
            response_observation,
            None,
            Some(error.to_string()),
        );
        closeout_state.close();
        return false;
    }
    if let Err(error) = write_half.flush().await {
        observation.emit(
            "flush_failure",
            response_observation,
            None,
            Some(error.to_string()),
        );
        closeout_state.close();
        return false;
    }
    observation.wrote(response_observation, frame.len());
    closeout_state.mark_transport_wrote();
    true
}

/// Bound for writing the response frames that are already queued when a close
/// signal arrives. The bound keeps a client that stopped reading from holding a
/// restart replacement open.
const V3_FRONT_CLOSE_FLUSH: std::time::Duration = std::time::Duration::from_millis(500);

async fn write_front_command(
    write_half: &mut OwnedWriteHalf,
    observation: &V3ClientTransportObservation,
    closeout: &V3FrontTransportCloseoutState,
    command: V3FrontWriteCommand,
) -> bool {
    match command {
        V3FrontWriteCommand::Frame(frame, response) => {
            write_front_response_frame(write_half, observation, closeout, &frame, &response).await
        }
        V3FrontWriteCommand::Flush(permits, ack) => {
            let result = write_half.flush().await;
            let ok = result.is_ok();
            if let Err(error) = &result {
                observation.emit(
                    "flush_failure",
                    &observation.current(),
                    None,
                    Some(error.to_string()),
                );
                closeout.close();
            }
            // The worker owns completion even if Hyper/restart stops polling.
            drop(permits);
            let _ = ack.send(result);
            ok
        }
    }
}

/// Production Front socket owner for the HTTP adapter.
#[derive(Clone, Debug)]
pub struct V3StableFrontSocket {
    write_tx: mpsc::Sender<V3FrontWriteCommand>,
    pending_activity: Arc<Mutex<Vec<V3ServerRequestActivityPermit>>>,
    observation: Arc<V3ClientTransportObservation>,
    close_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    closeout_state: Arc<V3FrontTransportCloseoutState>,
}

#[derive(Debug)]
enum V3FrontWriteCommand {
    Frame(Vec<u8>, V3ClientResponseObservation),
    Flush(
        Vec<V3ServerRequestActivityPermit>,
        oneshot::Sender<std::io::Result<()>>,
    ),
}

impl V3StableFrontSocket {
    pub(crate) fn observe_request_trace(
        &self,
        trace: routecodex_v3_debug::V3DebugTraceScope,
        session: String,
    ) {
        self.observation.bind_trace(trace, session);
    }
    fn spawn(
        mut write_half: OwnedWriteHalf,
        observation: Arc<V3ClientTransportObservation>,
    ) -> Self {
        let (write_tx, mut write_rx) = mpsc::channel::<V3FrontWriteCommand>(32);
        let pending_activity = Arc::new(Mutex::new(Vec::new()));
        let worker_pending_activity = Arc::clone(&pending_activity);
        let (close_tx, mut close_rx) = oneshot::channel();
        let closeout_state = V3FrontTransportCloseoutState::new();
        let worker_closeout_state = Arc::clone(&closeout_state);
        let worker_observation = Arc::clone(&observation);
        tokio::spawn(async move {
            let mut close_requested = false;
            let mut flush_queued_before_close = false;
            loop {
                tokio::select! {
                    biased;
                    close = &mut close_rx, if !close_requested => {
                        if close.is_ok() {
                            flush_queued_before_close = true;
                            break;
                        }
                        close_requested = true;
                    },
                    frame = write_rx.recv() => {
                        let Some(command) = frame else { break };
                        if !write_front_command(
                            &mut write_half,
                            &worker_observation,
                            &worker_closeout_state,
                            command,
                        )
                        .await
                        {
                            break;
                        }
                    }
                }
            }
            if flush_queued_before_close {
                // The close branch is biased, so a close signal would otherwise drop
                // the response tail that reached the write queue but not the socket.
                // Flush those frames under a bound, then close.
                let _ = tokio::time::timeout(V3_FRONT_CLOSE_FLUSH, async {
                    while let Ok(command) = write_rx.try_recv() {
                        if !write_front_command(
                            &mut write_half,
                            &worker_observation,
                            &worker_closeout_state,
                            command,
                        )
                        .await
                        {
                            break;
                        }
                    }
                })
                .await;
            }
            worker_closeout_state.close();
            worker_pending_activity
                .lock()
                .expect("front activity lock")
                .clear();
            let _ = write_half.shutdown().await;
            worker_observation.emit("socket_closed", &worker_observation.current(), None, None);
        });
        Self {
            write_tx,
            pending_activity,
            observation,
            close_tx: Arc::new(Mutex::new(Some(close_tx))),
            closeout_state,
        }
    }

    pub(crate) fn hold_activity_until_flush(&self, permit: V3ServerRequestActivityPermit) {
        let mut pending = self.pending_activity.lock().expect("front activity lock");
        if !self.is_closed() {
            pending.push(permit);
        }
    }

    fn mark_request_started(&self) {
        self.closeout_state.mark_request_started();
    }

    fn close_for_exec_replacement(&self) {
        if self.closeout_state.close_for_exec_replacement() {
            self.signal_close();
        }
    }

    fn signal_close(&self) {
        self.closeout_state.signal_socket_close(&self.close_tx);
    }

    fn close(&self) {
        self.closeout_state.close();
        self.signal_close();
    }

    fn abort_without_response(&self) {
        self.closeout_state.abort_without_response();
        self.signal_close();
    }

    fn suppress_restart_closeout_frame(&self) -> bool {
        self.closeout_state.suppress_restart_closeout_frame()
    }

    /// Commit a restart closeout that was deferred because a streaming terminal had
    /// not written its response head yet. Signalling the closeout terminates the
    /// transport without emitting an error frame or fabricated successful terminal.
    fn commit_deferred_restart_closeout(&self) -> bool {
        if self.closeout_state.commit_deferred_restart_closeout() {
            self.signal_close();
            true
        } else {
            false
        }
    }

    async fn wait_transport_wrote(&self) {
        self.closeout_state.wait_transport_wrote().await;
    }

    fn is_closed(&self) -> bool {
        self.closeout_state.is_closed()
    }
}

struct V3FrontHttpIo {
    read_half: OwnedReadHalf,
    front_socket: V3StableFrontSocket,
    flush: Option<std::pin::Pin<Box<dyn Future<Output = std::io::Result<()>> + Send>>>,
    dirty: bool,
}

impl Drop for V3FrontHttpIo {
    fn drop(&mut self) {
        self.front_socket
            .pending_activity
            .lock()
            .expect("front activity lock")
            .clear();
    }
}

impl AsyncRead for V3FrontHttpIo {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.front_socket.is_closed() {
            return std::task::Poll::Ready(Ok(()));
        }
        let result = std::pin::Pin::new(&mut self.read_half).poll_read(cx, buf);
        if matches!(&result, std::task::Poll::Ready(Ok(())) if buf.filled().is_empty())
            || matches!(&result, std::task::Poll::Ready(Err(_)))
        {
            self.front_socket.closeout_state.mark_peer_disconnected();
        }
        result
    }
}

impl AsyncWrite for V3FrontHttpIo {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if self.front_socket.is_closed() {
            return std::task::Poll::Ready(Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "front socket closed for exec replacement",
            )));
        }
        self.front_socket.closeout_state.mark_response_started();
        let sender = self.front_socket.write_tx.clone();
        let result = match sender.try_reserve() {
            Ok(permit) => {
                let length = data.len();
                permit.send(V3FrontWriteCommand::Frame(
                    data.to_vec(),
                    self.front_socket.observation.current(),
                ));
                self.dirty = true;
                std::task::Poll::Ready(Ok(length))
            }
            Err(mpsc::error::TrySendError::Full(_)) => {
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            }
            Err(mpsc::error::TrySendError::Closed(_)) => std::task::Poll::Ready(Err(
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "front socket is closed"),
            )),
        };
        result
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        loop {
            if self.flush.is_none() {
                // Snapshot only permits whose Body EOF preceded this Hyper flush.
                // Hyper has now submitted its body data and HTTP framing tail.
                let permits = std::mem::take(
                    &mut *self
                        .front_socket
                        .pending_activity
                        .lock()
                        .expect("front activity lock"),
                );
                if !self.dirty && permits.is_empty() {
                    return std::task::Poll::Ready(Ok(()));
                }
                self.dirty = false;
                let sender = self.front_socket.write_tx.clone();
                self.flush = Some(Box::pin(async move {
                    let (ack_tx, ack_rx) = oneshot::channel();
                    sender
                        .send(V3FrontWriteCommand::Flush(permits, ack_tx))
                        .await
                        .map_err(|_| {
                            std::io::Error::new(
                                std::io::ErrorKind::BrokenPipe,
                                "front writer closed before flush",
                            )
                        })?;
                    ack_rx.await.map_err(|_| {
                        std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "front writer interrupted during flush",
                        )
                    })?
                }));
            }
            match self
                .flush
                .as_mut()
                .expect("pending front flush")
                .as_mut()
                .poll(cx)
            {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(result) => {
                    self.flush = None;
                    if let Err(error) = result {
                        return std::task::Poll::Ready(Err(error));
                    }
                    // Writes/EOF after an earlier flush snapshot need another flush.
                }
            }
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.poll_flush(cx)
    }
}

pub async fn serve_v3_front_http_connection<S>(
    stream: TcpStream,
    remote_addr: SocketAddr,
    connection_identity: V3FrontConnectionIdentity,
    front_transport_broker: V3FrontTransportBroker,
    service: S,
) -> Result<(), std::io::Error>
where
    S: Service<Request<Body>, Response = Response<Body>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Future<Output = Result<Response<Body>, Infallible>> + Send + 'static,
{
    let observation = V3ClientTransportObservation::new(
        front_transport_broker.observation_sink.clone(),
        connection_identity,
        stream.local_addr()?.port(),
    );
    let (read_half, write_half) = stream.into_split();
    let front_socket = V3StableFrontSocket::spawn(write_half, Arc::clone(&observation));
    front_transport_broker
        .register_front_socket(connection_identity, front_socket.clone())
        .map_err(std::io::Error::other)?;
    let request_front_socket = front_socket.clone();
    let hyper_service = hyper::service::service_fn(move |request: hyper::Request<Incoming>| {
        let mut service = service.clone();
        let front_socket = request_front_socket.clone();
        async move {
            front_socket.mark_request_started();
            front_socket
                .observation
                .admitted(request.uri().path().to_owned());
            let (parts, body) = request.into_parts();
            let mut request = Request::from_parts(parts, Body::new(body));
            request.extensions_mut().insert(ConnectInfo(remote_addr));
            request.extensions_mut().insert(connection_identity);
            request.extensions_mut().insert(front_socket.clone());
            let response = service.call(request).await?;
            front_socket
                .observation
                .prepared(response.status().as_u16(), front_socket.is_closed());
            Ok::<_, Infallible>(response)
        }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .automatic_error_responses(false)
        .serve_connection(
            TokioIo::new(V3FrontHttpIo {
                read_half,
                front_socket: front_socket.clone(),
                flush: None,
                dirty: false,
            }),
            hyper_service,
        )
        .with_upgrades();
    let result = tokio::select! {
        _ = front_socket.closeout_state.wait_peer_disconnected() => {
            front_socket.close();
            Ok(())
        },
        result = connection => {
            if front_socket.closeout_state.is_peer_disconnected() {
                front_socket.close();
            }
            result.map_err(std::io::Error::other)
        },
    };
    let end_error = closeout_end_error(&result, front_socket.closeout_state.is_peer_disconnected());
    observation.emit(
        "http_connection_end",
        &observation.current(),
        None,
        end_error,
    );
    front_transport_broker.release_connection(connection_identity);
    result
}

/// Maps connection closeout result to an optional error string, suppressing expected
/// hyper EOF noise when the peer has already disconnected cleanly.
fn closeout_end_error(result: &std::io::Result<()>, peer_disconnected: bool) -> Option<String> {
    result
        .as_ref()
        .err()
        .filter(|err| {
            !(peer_disconnected
                && err
                    .to_string()
                    .contains("connection closed before message completed"))
        })
        .map(ToString::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(request_id: &str) -> V3FrontRequestLease {
        let now = Instant::now();
        V3FrontRequestLease {
            key: V3FrontRequestLeaseKey {
                request_id: request_id.to_string(),
                pipeline_id: "pipeline".to_string(),
                server_id: "server".to_string(),
                port: 4444,
                session_scope: "scope".to_string(),
                generation: 7,
            },
            execution_mode: V3FrontExecutionMode::Direct,
            runtime_generation: 7,
            state: V3FrontLeaseState::Running,
            semantic_commit: false,
            closeout_state: V3FrontCloseoutState::Open,
            frame_sequence: V3FrontFrameSequence::default(),
            deadline: V3FrontDeadlineBudget::new(
                now,
                Duration::from_secs(60),
                Duration::from_secs(30),
            ),
        }
    }

    #[test]
    fn broker_reattach_accepts_only_broker_issued_checkpoint() {
        let broker = V3FrontTransportBroker::new(7);
        let now = Instant::now();
        broker.register(&lease("r1"), now);
        let checkpoint = broker
            .freeze(now)
            .into_iter()
            .next()
            .expect("frozen checkpoint");

        let mut forged_sequence = checkpoint.clone();
        forged_sequence.next_provider_sequence = 99;
        assert!(broker.reattach(&forged_sequence, now).is_err());

        let mut forged_key = checkpoint.clone();
        forged_key.key.request_id = "forged".to_string();
        assert!(broker.reattach(&forged_key, now).is_err());

        let mut json = serde_json::to_value(&checkpoint).expect("checkpoint serializes");
        json["next_client_sequence"] = serde_json::json!(99);
        let deserialized: V3RuntimeHandoffCheckpoint =
            serde_json::from_value(json).expect("shape deserializes");
        assert!(broker.reattach(&deserialized, now).is_err());

        let attached = broker
            .reattach(&checkpoint, now)
            .expect("broker-issued checkpoint reattaches");
        assert_eq!(attached.state, V3FrontLeaseState::Attached);
        assert_eq!(attached.key.generation, 8);
    }
}
