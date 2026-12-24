//! Thin atomic/notify IO shell driving the pure `routecodex.v3.server.front_closeout`
//! decision circuit (`crate::front_closeout_chip`).

use crate::front_closeout_chip::{
    v3_server_front_closeout_circuit, V3FrontCloseoutCycleOp, V3FrontCloseoutCyclePhase,
    V3FrontCloseoutHotInput, V3FrontCloseoutTransition, DEFAULT_FRONT_CLOSEOUT_COLD_POLICY,
};
use pipeline_runtime::ontology::CompositeChip;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, Notify};

#[derive(Debug)]
pub(crate) struct V3FrontTransportCloseoutState {
    phase: Mutex<V3FrontCloseoutCyclePhase>,
    closed: AtomicBool,
    peer_disconnected: AtomicBool,
    peer_disconnect_notify: Notify,
    transport_wrote: AtomicBool,
    transport_write_notify: Notify,
}

impl V3FrontTransportCloseoutState {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            phase: Mutex::new(V3FrontCloseoutCyclePhase::Idle),
            closed: AtomicBool::new(false),
            peer_disconnected: AtomicBool::new(false),
            peer_disconnect_notify: Notify::new(),
            transport_wrote: AtomicBool::new(false),
            transport_write_notify: Notify::new(),
        })
    }

    fn apply_op(&self, op: V3FrontCloseoutCycleOp) -> V3FrontCloseoutTransition {
        let mut phase = self.phase.lock().expect("front closeout phase lock");
        let hot = V3FrontCloseoutHotInput {
            phase: *phase,
            op,
            closed: self.closed.load(Ordering::Acquire),
            transport_wrote: self.transport_wrote.load(Ordering::Acquire),
        };
        let decision = v3_server_front_closeout_circuit()
            .run(&DEFAULT_FRONT_CLOSEOUT_COLD_POLICY, hot)
            .expect("front closeout static chain");
        *phase = decision.next_phase;
        if decision.mark_closed_atomic {
            self.closed.store(true, Ordering::Release);
        }
        decision
    }

    pub(crate) fn mark_request_started(&self) {
        let _ = self.apply_op(V3FrontCloseoutCycleOp::StartRequest);
        self.transport_wrote.store(false, Ordering::Release);
    }

    pub(crate) fn mark_response_started(&self) {
        let _ = self.apply_op(V3FrontCloseoutCycleOp::StartResponse);
    }

    pub(crate) fn close_for_exec_replacement(&self) -> bool {
        self.apply_op(V3FrontCloseoutCycleOp::CloseForExec).accepted
    }

    pub(crate) fn commit_deferred_restart_closeout(&self) -> bool {
        self.apply_op(V3FrontCloseoutCycleOp::CommitDeferredExecClose)
            .accepted
    }

    pub(crate) fn abort_without_response(&self) {
        let _ = self.apply_op(V3FrontCloseoutCycleOp::AbortWithoutResponse);
    }

    pub(crate) fn suppress_restart_closeout_frame(&self) -> bool {
        self.apply_op(V3FrontCloseoutCycleOp::SuppressRestartFrame)
            .accepted
    }

    pub(crate) fn close(&self) {
        let _ = self.apply_op(V3FrontCloseoutCycleOp::ForceClose);
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn transport_wrote(&self) -> bool {
        self.transport_wrote.load(Ordering::Acquire)
    }

    pub(crate) fn is_peer_disconnected(&self) -> bool {
        self.peer_disconnected.load(Ordering::Acquire)
    }

    pub(crate) fn mark_peer_disconnected(&self) {
        if !self.peer_disconnected.swap(true, Ordering::AcqRel) {
            self.peer_disconnect_notify.notify_waiters();
        }
    }

    pub(crate) async fn wait_peer_disconnected(&self) {
        let notified = self.peer_disconnect_notify.notified();
        if !self.peer_disconnected.load(Ordering::Acquire) {
            notified.await;
        }
    }

    pub(crate) fn mark_transport_wrote(&self) {
        if !self.transport_wrote.swap(true, Ordering::AcqRel) {
            self.transport_write_notify.notify_waiters();
        }
    }

    pub(crate) async fn wait_transport_wrote(&self) {
        let notified = self.transport_write_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if self.transport_wrote.load(Ordering::Acquire) {
            return;
        }
        notified.await;
    }

    pub(crate) fn signal_socket_close(&self, close_tx: &Mutex<Option<oneshot::Sender<()>>>) {
        let _ = close_tx
            .lock()
            .expect("front socket close lock")
            .take()
            .map(|tx| tx.send(()));
    }
}
