use routecodex_v3_config::table_fsm::{TableFsmOpRule, TableFsmSpec};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, Notify};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum V3FrontCloseoutCyclePhase {
    #[default]
    Idle,
    RequestActive,
    ResponseActive,
    SuppressedOpen,
    DeferredExecClose,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3FrontCloseoutCycleOp {
    StartRequest,
    StartResponse,
    SuppressRestartFrame,
    CloseForExec,
    CommitDeferredExecClose,
    AbortWithoutResponse,
    ForceClose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct V3FrontCloseoutCycleCtx {
    closed: bool,
    transport_wrote: bool,
}

const FRONT_CLOSEOUT_CYCLE_FSM: TableFsmSpec<
    V3FrontCloseoutCyclePhase,
    V3FrontCloseoutCycleOp,
    V3FrontCloseoutCycleCtx,
    V3FrontCloseoutCyclePhase,
> = TableFsmSpec {
    is_terminal: |_| false,
    terminal_reason: "",
    rules: &[
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::StartRequest,
            guard: |_, _| Ok(()),
            plan: |_, _| V3FrontCloseoutCyclePhase::RequestActive,
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::StartResponse,
            guard: |_, _| Ok(()),
            plan: |p, _| match p {
                V3FrontCloseoutCyclePhase::SuppressedOpen
                | V3FrontCloseoutCyclePhase::DeferredExecClose
                | V3FrontCloseoutCyclePhase::Closed => p,
                _ => V3FrontCloseoutCyclePhase::ResponseActive,
            },
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::SuppressRestartFrame,
            guard: |_, c| {
                if c.closed {
                    Err("front closeout already closed".into())
                } else {
                    Ok(())
                }
            },
            plan: |_, _| V3FrontCloseoutCyclePhase::SuppressedOpen,
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::CloseForExec,
            guard: |_, _| Ok(()),
            plan: |p, c| {
                if matches!(
                    p,
                    V3FrontCloseoutCyclePhase::SuppressedOpen
                        | V3FrontCloseoutCyclePhase::DeferredExecClose
                ) && !c.transport_wrote
                {
                    V3FrontCloseoutCyclePhase::DeferredExecClose
                } else {
                    V3FrontCloseoutCyclePhase::Closed
                }
            },
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::CommitDeferredExecClose,
            guard: |p, c| {
                if p == V3FrontCloseoutCyclePhase::DeferredExecClose && !c.transport_wrote {
                    Ok(())
                } else {
                    Err("no uncommitted deferred exec closeout".into())
                }
            },
            plan: |_, _| V3FrontCloseoutCyclePhase::Closed,
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::AbortWithoutResponse,
            guard: |_, _| Ok(()),
            plan: |_, _| V3FrontCloseoutCyclePhase::Closed,
        },
        TableFsmOpRule {
            op: V3FrontCloseoutCycleOp::ForceClose,
            guard: |_, _| Ok(()),
            plan: |_, _| V3FrontCloseoutCyclePhase::Closed,
        },
    ],
    apply: |_, &next| next,
};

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

    fn step(&self, op: V3FrontCloseoutCycleOp) -> Result<V3FrontCloseoutCyclePhase, String> {
        let mut phase = self.phase.lock().expect("front closeout phase lock");
        let ctx = V3FrontCloseoutCycleCtx {
            closed: self.closed.load(Ordering::Acquire),
            transport_wrote: self.transport_wrote.load(Ordering::Acquire),
        };
        let next = FRONT_CLOSEOUT_CYCLE_FSM.evaluate(*phase, op, &ctx)?;
        *phase = FRONT_CLOSEOUT_CYCLE_FSM.apply(*phase, &next);
        if *phase == V3FrontCloseoutCyclePhase::Closed {
            self.closed.store(true, Ordering::Release);
        }
        Ok(*phase)
    }

    pub(crate) fn mark_request_started(&self) {
        let _ = self.step(V3FrontCloseoutCycleOp::StartRequest);
        self.transport_wrote.store(false, Ordering::Release);
    }

    pub(crate) fn mark_response_started(&self) {
        let _ = self.step(V3FrontCloseoutCycleOp::StartResponse);
    }

    pub(crate) fn close_for_exec_replacement(&self) -> bool {
        matches!(
            self.step(V3FrontCloseoutCycleOp::CloseForExec),
            Ok(V3FrontCloseoutCyclePhase::Closed)
        )
    }

    pub(crate) fn commit_deferred_restart_closeout(&self) -> bool {
        let mut phase = self.phase.lock().expect("front closeout phase lock");
        let ctx = V3FrontCloseoutCycleCtx {
            closed: self.closed.load(Ordering::Acquire),
            transport_wrote: self.transport_wrote.load(Ordering::Acquire),
        };
        match FRONT_CLOSEOUT_CYCLE_FSM.evaluate(
            *phase,
            V3FrontCloseoutCycleOp::CommitDeferredExecClose,
            &ctx,
        ) {
            Ok(next) => {
                *phase = FRONT_CLOSEOUT_CYCLE_FSM.apply(*phase, &next);
                self.closed.store(true, Ordering::Release);
                true
            }
            Err(_) => {
                if *phase == V3FrontCloseoutCyclePhase::DeferredExecClose {
                    *phase = V3FrontCloseoutCyclePhase::SuppressedOpen;
                }
                false
            }
        }
    }

    pub(crate) fn abort_without_response(&self) {
        let _ = self.step(V3FrontCloseoutCycleOp::AbortWithoutResponse);
    }

    pub(crate) fn suppress_restart_closeout_frame(&self) -> bool {
        self.step(V3FrontCloseoutCycleOp::SuppressRestartFrame)
            .is_ok()
    }

    pub(crate) fn close(&self) {
        let _ = self.step(V3FrontCloseoutCycleOp::ForceClose);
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
