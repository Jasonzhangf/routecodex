//! Pure `StaticChain` (`ControlFlow::Break(O)`) closeout decision circuit
//! (`routecodex.v3.server.front_closeout`) paired with thin atomic/notify IO shell.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, Effect, StaticChain};
use std::ops::ControlFlow::{self, Break, Continue};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{oneshot, Notify};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum V3FrontCloseoutCyclePhase {
    #[default]
    Idle,
    RequestActive,
    ResponseActive,
    SuppressedOpen,
    DeferredExecClose,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3FrontCloseoutCycleOp {
    StartRequest,
    StartResponse,
    SuppressRestartFrame,
    CloseForExec,
    CommitDeferredExecClose,
    AbortWithoutResponse,
    ForceClose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct V3FrontCloseoutCycleCtx {
    pub closed: bool,
    pub transport_wrote: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3FrontCloseoutChainState {
    Ingress {
        phase: V3FrontCloseoutCyclePhase,
        op: V3FrontCloseoutCycleOp,
    },
    ExecDeferralCheck {
        phase: V3FrontCloseoutCyclePhase,
        op: V3FrontCloseoutCycleOp,
    },
    PhaseSettle {
        phase: V3FrontCloseoutCyclePhase,
        op: V3FrontCloseoutCycleOp,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3FrontCloseoutDecision {
    Transition {
        next_phase: V3FrontCloseoutCyclePhase,
        mark_closed_atomic: bool,
        accepted: bool,
    },
}

type V3ServerFrontCloseoutChain =
    StaticChain<V3FrontCloseoutCycleCtx, V3FrontCloseoutChainState, V3FrontCloseoutDecision, 3>;

fn chip_front_guard_closed_or_rollback(
    ctx: &V3FrontCloseoutCycleCtx,
    state: V3FrontCloseoutChainState,
) -> Result<ControlFlow<V3FrontCloseoutDecision, V3FrontCloseoutChainState>, String> {
    let V3FrontCloseoutChainState::Ingress { phase, op } = state else {
        return Err("V3_FRONT_CLOSEOUT_INVALID_INGRESS".into());
    };
    if op == V3FrontCloseoutCycleOp::SuppressRestartFrame && ctx.closed {
        return Ok(Break(V3FrontCloseoutDecision::Transition {
            next_phase: phase,
            mark_closed_atomic: false,
            accepted: false,
        }));
    }
    if op == V3FrontCloseoutCycleOp::CommitDeferredExecClose
        && (phase != V3FrontCloseoutCyclePhase::DeferredExecClose || ctx.transport_wrote)
    {
        let rolled_back = if phase == V3FrontCloseoutCyclePhase::DeferredExecClose {
            V3FrontCloseoutCyclePhase::SuppressedOpen
        } else {
            phase
        };
        return Ok(Break(V3FrontCloseoutDecision::Transition {
            next_phase: rolled_back,
            mark_closed_atomic: false,
            accepted: false,
        }));
    }
    Ok(Continue(V3FrontCloseoutChainState::ExecDeferralCheck {
        phase,
        op,
    }))
}

fn chip_front_evaluate_exec_deferral(
    ctx: &V3FrontCloseoutCycleCtx,
    state: V3FrontCloseoutChainState,
) -> Result<ControlFlow<V3FrontCloseoutDecision, V3FrontCloseoutChainState>, String> {
    let V3FrontCloseoutChainState::ExecDeferralCheck { phase, op } = state else {
        return Err("V3_FRONT_CLOSEOUT_INVALID_DEFERRAL_STEP".into());
    };
    match op {
        V3FrontCloseoutCycleOp::CloseForExec => {
            if matches!(
                phase,
                V3FrontCloseoutCyclePhase::SuppressedOpen
                    | V3FrontCloseoutCyclePhase::DeferredExecClose
            ) && !ctx.transport_wrote
            {
                Ok(Break(V3FrontCloseoutDecision::Transition {
                    next_phase: V3FrontCloseoutCyclePhase::DeferredExecClose,
                    mark_closed_atomic: false,
                    accepted: false,
                }))
            } else {
                Ok(Break(V3FrontCloseoutDecision::Transition {
                    next_phase: V3FrontCloseoutCyclePhase::Closed,
                    mark_closed_atomic: true,
                    accepted: true,
                }))
            }
        }
        V3FrontCloseoutCycleOp::CommitDeferredExecClose => {
            Ok(Break(V3FrontCloseoutDecision::Transition {
                next_phase: V3FrontCloseoutCyclePhase::Closed,
                mark_closed_atomic: true,
                accepted: true,
            }))
        }
        _ => Ok(Continue(V3FrontCloseoutChainState::PhaseSettle {
            phase,
            op,
        })),
    }
}

fn chip_front_settle_phase(
    _ctx: &V3FrontCloseoutCycleCtx,
    state: V3FrontCloseoutChainState,
) -> Result<ControlFlow<V3FrontCloseoutDecision, V3FrontCloseoutChainState>, String> {
    let V3FrontCloseoutChainState::PhaseSettle { phase, op } = state else {
        return Err("V3_FRONT_CLOSEOUT_INVALID_SETTLE_STEP".into());
    };
    let next_phase = match op {
        V3FrontCloseoutCycleOp::StartRequest => V3FrontCloseoutCyclePhase::RequestActive,
        V3FrontCloseoutCycleOp::StartResponse => match phase {
            V3FrontCloseoutCyclePhase::SuppressedOpen
            | V3FrontCloseoutCyclePhase::DeferredExecClose
            | V3FrontCloseoutCyclePhase::Closed => phase,
            _ => V3FrontCloseoutCyclePhase::ResponseActive,
        },
        V3FrontCloseoutCycleOp::SuppressRestartFrame => V3FrontCloseoutCyclePhase::SuppressedOpen,
        V3FrontCloseoutCycleOp::AbortWithoutResponse | V3FrontCloseoutCycleOp::ForceClose => {
            V3FrontCloseoutCyclePhase::Closed
        }
        V3FrontCloseoutCycleOp::CloseForExec | V3FrontCloseoutCycleOp::CommitDeferredExecClose => {
            unreachable!("handled in step 2")
        }
    };
    Ok(Break(V3FrontCloseoutDecision::Transition {
        next_phase,
        mark_closed_atomic: next_phase == V3FrontCloseoutCyclePhase::Closed,
        accepted: true,
    }))
}

#[compile_chips]
pub(crate) fn v3_server_front_closeout_chain() -> V3ServerFrontCloseoutChain {
    StaticChain::bind_chips(
        "routecodex.v3.server.front_closeout",
        "front-closeout-op",
        "front-closeout-decision",
        [
            Chip::new(
                "guard_closed_or_rollback",
                "front-closeout-op",
                "front-closeout-guarded",
                Effect::Pure,
                chip_front_guard_closed_or_rollback,
            ),
            Chip::new(
                "evaluate_exec_deferral",
                "front-closeout-guarded",
                "front-closeout-active-op",
                Effect::Pure,
                chip_front_evaluate_exec_deferral,
            ),
            Chip::new(
                "settle_closeout_phase",
                "front-closeout-active-op",
                "front-closeout-decision",
                Effect::Pure,
                chip_front_settle_phase,
            ),
        ],
    )
}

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

    fn apply_op(&self, op: V3FrontCloseoutCycleOp) -> V3FrontCloseoutDecision {
        let mut phase = self.phase.lock().expect("front closeout phase lock");
        let ctx = V3FrontCloseoutCycleCtx {
            closed: self.closed.load(Ordering::Acquire),
            transport_wrote: self.transport_wrote.load(Ordering::Acquire),
        };
        let decision = v3_server_front_closeout_chain()
            .run(
                &ctx,
                V3FrontCloseoutChainState::Ingress { phase: *phase, op },
            )
            .expect("front closeout static chain");
        let V3FrontCloseoutDecision::Transition {
            next_phase,
            mark_closed_atomic,
            ..
        } = decision;
        *phase = next_phase;
        if mark_closed_atomic {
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
        let V3FrontCloseoutDecision::Transition { accepted, .. } =
            self.apply_op(V3FrontCloseoutCycleOp::CloseForExec);
        accepted
    }

    pub(crate) fn commit_deferred_restart_closeout(&self) -> bool {
        let V3FrontCloseoutDecision::Transition { accepted, .. } =
            self.apply_op(V3FrontCloseoutCycleOp::CommitDeferredExecClose);
        accepted
    }

    pub(crate) fn abort_without_response(&self) {
        let _ = self.apply_op(V3FrontCloseoutCycleOp::AbortWithoutResponse);
    }

    pub(crate) fn suppress_restart_closeout_frame(&self) -> bool {
        let V3FrontCloseoutDecision::Transition { accepted, .. } =
            self.apply_op(V3FrontCloseoutCycleOp::SuppressRestartFrame);
        accepted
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
