//! Pure zero-IO FSM operators for the SSE transport lifecycle and client SSE
//! response commit boundary.
//!
//! Enforces:
//! - Transport backpressure/close lifecycle (`Flowing <-> Paused -> Closed`)
//! - Client SSE commit boundary (`AwaitOutcome -> DrainingSse | FramingCommittedPayload -> Finished`)
//! - Irreversibility once business frames commit or the channel reaches `Finished`.

use crate::{SseTransportError, SseTransportLifecycleEvent, SseTransportLifecycleState};
use routecodex_v3_fsm::{TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3SseTransportOp {
    AcceptDownstreamWrite,
    PauseUpstream,
    ResumeUpstream,
    Close,
}

pub type V3SseEnabledOp<Op> = TableFsmEnabledOp<Op>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V3SseTransportTransitionPlan {
    KeepRunning {
        next_state: SseTransportLifecycleState,
    },
    PauseUpstream {
        next_state: SseTransportLifecycleState,
    },
    ResumeUpstream {
        next_state: SseTransportLifecycleState,
    },
    CloseAndRelease {
        result: Result<(), SseTransportError>,
    },
}

const SSE_TRANSPORT_FSM: TableFsmSpec<
    SseTransportLifecycleState,
    V3SseTransportOp,
    (),
    SseTransportLifecycleState,
> = TableFsmSpec {
    is_terminal: |s| s == SseTransportLifecycleState::Closed,
    terminal_reason: "sse transport lifecycle is already closed",
    rules: &[
        TableFsmOpRule {
            op: V3SseTransportOp::AcceptDownstreamWrite,
            guard: |_, _| Ok(()),
            plan: |s, _| s,
        },
        TableFsmOpRule {
            op: V3SseTransportOp::PauseUpstream,
            guard: |s, _| {
                if s == SseTransportLifecycleState::Flowing {
                    Ok(())
                } else {
                    Err("sse transport upstream is already paused".into())
                }
            },
            plan: |_, _| SseTransportLifecycleState::Paused,
        },
        TableFsmOpRule {
            op: V3SseTransportOp::ResumeUpstream,
            guard: |s, _| {
                if s == SseTransportLifecycleState::Paused {
                    Ok(())
                } else {
                    Err("sse transport upstream is not paused".into())
                }
            },
            plan: |_, _| SseTransportLifecycleState::Flowing,
        },
        TableFsmOpRule {
            op: V3SseTransportOp::Close,
            guard: |_, _| Ok(()),
            plan: |_, _| SseTransportLifecycleState::Closed,
        },
    ],
    apply: |_, &next| next,
};

pub fn enabled_sse_transport_operations(
    state: SseTransportLifecycleState,
) -> Vec<V3SseEnabledOp<V3SseTransportOp>> {
    SSE_TRANSPORT_FSM.enabled_operations(state, &())
}

#[derive(Clone, Copy)]
enum TransportEventKind {
    WriteBlocked,
    Drain,
    WriteAccepted,
    TerminalClose,
}

fn classify_transport_event_kind(event: &SseTransportLifecycleEvent) -> TransportEventKind {
    match event {
        SseTransportLifecycleEvent::DownstreamWriteBlocked => TransportEventKind::WriteBlocked,
        SseTransportLifecycleEvent::DownstreamDrain => TransportEventKind::Drain,
        SseTransportLifecycleEvent::DownstreamWriteAccepted => TransportEventKind::WriteAccepted,
        SseTransportLifecycleEvent::UpstreamEof
        | SseTransportLifecycleEvent::Abort
        | SseTransportLifecycleEvent::Timeout(_)
        | SseTransportLifecycleEvent::UpstreamReadFailed(_)
        | SseTransportLifecycleEvent::DownstreamWriteFailed(_) => TransportEventKind::TerminalClose,
    }
}

fn terminal_close_result(event: SseTransportLifecycleEvent) -> Result<(), SseTransportError> {
    match event {
        SseTransportLifecycleEvent::UpstreamEof => Ok(()),
        SseTransportLifecycleEvent::Abort => Err(SseTransportError::Aborted),
        SseTransportLifecycleEvent::Timeout(timeout) => Err(SseTransportError::Timeout { timeout }),
        SseTransportLifecycleEvent::UpstreamReadFailed(message) => {
            Err(SseTransportError::UpstreamRead { message })
        }
        SseTransportLifecycleEvent::DownstreamWriteFailed(message) => {
            Err(SseTransportError::DownstreamWrite { message })
        }
        _ => Ok(()),
    }
}

// @table:decisions object=SseTransportEvent module=sse
const SSE_TRANSPORT_EVENT_RULES: &[(
    TransportEventKind,
    Option<SseTransportLifecycleState>,
    V3SseTransportOp,
)] = &[
    (
        TransportEventKind::WriteBlocked,
        Some(SseTransportLifecycleState::Flowing),
        V3SseTransportOp::PauseUpstream,
    ),
    (
        TransportEventKind::WriteBlocked,
        Some(SseTransportLifecycleState::Paused),
        V3SseTransportOp::AcceptDownstreamWrite,
    ),
    (
        TransportEventKind::Drain,
        Some(SseTransportLifecycleState::Paused),
        V3SseTransportOp::ResumeUpstream,
    ),
    (
        TransportEventKind::Drain,
        Some(SseTransportLifecycleState::Flowing),
        V3SseTransportOp::AcceptDownstreamWrite,
    ),
    (
        TransportEventKind::WriteAccepted,
        None,
        V3SseTransportOp::AcceptDownstreamWrite,
    ),
    (
        TransportEventKind::TerminalClose,
        None,
        V3SseTransportOp::Close,
    ),
];

pub fn evaluate_sse_transport_event(
    state: SseTransportLifecycleState,
    event: SseTransportLifecycleEvent,
) -> Result<V3SseTransportTransitionPlan, String> {
    let kind = classify_transport_event_kind(&event);
    let (_, _, op) = routecodex_v3_fsm::decide_one(
        SSE_TRANSPORT_EVENT_RULES,
        |(rule_kind, req_state, _)| {
            *rule_kind as u8 == kind as u8 && req_state.is_none_or(|expected| expected == state)
        },
        |row| *row,
    )
    .map_err(|_| "sse transport lifecycle is already closed".to_string())?;
    let next_state = SSE_TRANSPORT_FSM.evaluate(state, op, &())?;
    Ok(match op {
        V3SseTransportOp::PauseUpstream => {
            V3SseTransportTransitionPlan::PauseUpstream { next_state }
        }
        V3SseTransportOp::ResumeUpstream => {
            V3SseTransportTransitionPlan::ResumeUpstream { next_state }
        }
        V3SseTransportOp::AcceptDownstreamWrite => {
            V3SseTransportTransitionPlan::KeepRunning { next_state }
        }
        V3SseTransportOp::Close => V3SseTransportTransitionPlan::CloseAndRelease {
            result: terminal_close_result(event),
        },
    })
}

pub fn apply_sse_transport_transition(
    _state: SseTransportLifecycleState,
    plan: &V3SseTransportTransitionPlan,
) -> SseTransportLifecycleState {
    match plan {
        V3SseTransportTransitionPlan::KeepRunning { next_state }
        | V3SseTransportTransitionPlan::PauseUpstream { next_state }
        | V3SseTransportTransitionPlan::ResumeUpstream { next_state } => *next_state,
        V3SseTransportTransitionPlan::CloseAndRelease { .. } => SseTransportLifecycleState::Closed,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ClientSseCommitPhase {
    AwaitOutcome { keepalive_sent: bool },
    DrainingSse,
    FramingCommittedPayload,
    Finished,
}

impl V3ClientSseCommitPhase {
    pub fn is_business_committed(self) -> bool {
        matches!(self, Self::DrainingSse | Self::FramingCommittedPayload)
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Finished)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ClientSseCommitOp {
    SendKeepalive,
    AcceptOutcome,
    EmitBusinessChunk,
    FinishClean,
    AbortTransport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct V3ClientSseOutcomeContext {
    pub has_protocol_error_sidecar: bool,
    pub is_http_success: bool,
    pub is_event_stream_content_type: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ClientSseCommitTransitionPlan {
    EmitKeepalive { next_phase: V3ClientSseCommitPhase },
    CommitDrainSse,
    CommitFrameNonSsePayload,
    EmitProtocolErrorAndFinish,
    CloseWithTransportError,
    EmitBusinessChunk { next_phase: V3ClientSseCommitPhase },
    FinishClean,
    AbortTransport,
}

const CLIENT_SSE_COMMIT_FSM: TableFsmSpec<
    V3ClientSseCommitPhase,
    V3ClientSseCommitOp,
    V3ClientSseOutcomeContext,
    V3ClientSseCommitTransitionPlan,
> = TableFsmSpec {
    is_terminal: V3ClientSseCommitPhase::is_finished,
    terminal_reason: "client SSE channel is already finished",
    rules: &[
        TableFsmOpRule {
            op: V3ClientSseCommitOp::SendKeepalive,
            guard: |p, _| match p {
                V3ClientSseCommitPhase::AwaitOutcome { .. } => Ok(()),
                _ => Err(
                    "transport keepalives are only permitted before business outcome commit".into(),
                ),
            },
            plan: |_, _| V3ClientSseCommitTransitionPlan::EmitKeepalive {
                next_phase: V3ClientSseCommitPhase::AwaitOutcome {
                    keepalive_sent: true,
                },
            },
        },
        TableFsmOpRule {
            op: V3ClientSseCommitOp::AcceptOutcome,
            guard: |p, _| match p {
                V3ClientSseCommitPhase::AwaitOutcome { .. } => Ok(()),
                _ => Err("runtime outcome was already committed to the client SSE channel".into()),
            },
            plan: |_, c| {
                if c.has_protocol_error_sidecar {
                    V3ClientSseCommitTransitionPlan::EmitProtocolErrorAndFinish
                } else if !c.is_http_success {
                    V3ClientSseCommitTransitionPlan::CloseWithTransportError
                } else if c.is_event_stream_content_type {
                    V3ClientSseCommitTransitionPlan::CommitDrainSse
                } else {
                    V3ClientSseCommitTransitionPlan::CommitFrameNonSsePayload
                }
            },
        },
        TableFsmOpRule {
            op: V3ClientSseCommitOp::EmitBusinessChunk,
            guard: |p, _| {
                if p.is_business_committed() {
                    Ok(())
                } else {
                    Err("business chunks require a committed runtime outcome".into())
                }
            },
            plan: |p, _| V3ClientSseCommitTransitionPlan::EmitBusinessChunk { next_phase: p },
        },
        TableFsmOpRule {
            op: V3ClientSseCommitOp::FinishClean,
            guard: |p, _| {
                if p.is_business_committed() {
                    Ok(())
                } else {
                    Err("clean finish requires a committed business outcome".into())
                }
            },
            plan: |_, _| V3ClientSseCommitTransitionPlan::FinishClean,
        },
        TableFsmOpRule {
            op: V3ClientSseCommitOp::AbortTransport,
            guard: |_, _| Ok(()),
            plan: |_, _| V3ClientSseCommitTransitionPlan::AbortTransport,
        },
    ],
    apply: |_, plan| match *plan {
        V3ClientSseCommitTransitionPlan::EmitKeepalive { next_phase }
        | V3ClientSseCommitTransitionPlan::EmitBusinessChunk { next_phase } => next_phase,
        V3ClientSseCommitTransitionPlan::CommitDrainSse => V3ClientSseCommitPhase::DrainingSse,
        V3ClientSseCommitTransitionPlan::CommitFrameNonSsePayload => {
            V3ClientSseCommitPhase::FramingCommittedPayload
        }
        V3ClientSseCommitTransitionPlan::EmitProtocolErrorAndFinish
        | V3ClientSseCommitTransitionPlan::CloseWithTransportError
        | V3ClientSseCommitTransitionPlan::FinishClean
        | V3ClientSseCommitTransitionPlan::AbortTransport => V3ClientSseCommitPhase::Finished,
    },
};

pub fn enabled_client_sse_commit_operations(
    phase: V3ClientSseCommitPhase,
) -> Vec<V3SseEnabledOp<V3ClientSseCommitOp>> {
    CLIENT_SSE_COMMIT_FSM.enabled_operations(phase, &V3ClientSseOutcomeContext::default())
}

pub fn evaluate_client_sse_commit_transition(
    phase: V3ClientSseCommitPhase,
    op: V3ClientSseCommitOp,
    ctx: &V3ClientSseOutcomeContext,
) -> Result<V3ClientSseCommitTransitionPlan, String> {
    CLIENT_SSE_COMMIT_FSM.evaluate(phase, op, ctx)
}

pub fn apply_client_sse_commit_transition(
    phase: V3ClientSseCommitPhase,
    plan: &V3ClientSseCommitTransitionPlan,
) -> V3ClientSseCommitPhase {
    CLIENT_SSE_COMMIT_FSM.apply(phase, plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_sse_commit_forbids_second_outcome_and_keepalive_after_commit() {
        let mut phase = V3ClientSseCommitPhase::AwaitOutcome {
            keepalive_sent: false,
        };
        assert!(evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::EmitBusinessChunk,
            &V3ClientSseOutcomeContext::default(),
        )
        .is_err());

        let ka = evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::SendKeepalive,
            &V3ClientSseOutcomeContext::default(),
        )
        .unwrap();
        phase = apply_client_sse_commit_transition(phase, &ka);
        assert_eq!(
            phase,
            V3ClientSseCommitPhase::AwaitOutcome {
                keepalive_sent: true
            }
        );

        let commit_ctx = V3ClientSseOutcomeContext {
            has_protocol_error_sidecar: false,
            is_http_success: true,
            is_event_stream_content_type: true,
        };
        let commit = evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::AcceptOutcome,
            &commit_ctx,
        )
        .unwrap();
        assert_eq!(commit, V3ClientSseCommitTransitionPlan::CommitDrainSse);
        phase = apply_client_sse_commit_transition(phase, &commit);
        assert!(phase.is_business_committed());

        // Once business committed, keepalives and second outcomes are denied.
        assert!(evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::SendKeepalive,
            &commit_ctx,
        )
        .is_err());
        assert!(evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::AcceptOutcome,
            &commit_ctx,
        )
        .is_err());

        let finish = evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::FinishClean,
            &commit_ctx,
        )
        .unwrap();
        phase = apply_client_sse_commit_transition(phase, &finish);
        assert!(phase.is_finished());
        assert!(evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::AbortTransport,
            &commit_ctx,
        )
        .is_err());
    }

    #[test]
    fn non_success_without_sidecar_closes_with_transport_error() {
        let phase = V3ClientSseCommitPhase::AwaitOutcome {
            keepalive_sent: true,
        };
        let non_success = V3ClientSseOutcomeContext {
            has_protocol_error_sidecar: false,
            is_http_success: false,
            is_event_stream_content_type: false,
        };
        let plan = evaluate_client_sse_commit_transition(
            phase,
            V3ClientSseCommitOp::AcceptOutcome,
            &non_success,
        )
        .unwrap();
        assert_eq!(
            plan,
            V3ClientSseCommitTransitionPlan::CloseWithTransportError
        );
        assert_eq!(
            apply_client_sse_commit_transition(phase, &plan),
            V3ClientSseCommitPhase::Finished
        );
    }

    #[test]
    fn sse_transport_lifecycle_pauses_resumes_and_refuses_post_close() {
        let mut state = SseTransportLifecycleState::Flowing;
        let pause =
            evaluate_sse_transport_event(state, SseTransportLifecycleEvent::DownstreamWriteBlocked)
                .unwrap();
        state = apply_sse_transport_transition(state, &pause);
        assert_eq!(state, SseTransportLifecycleState::Paused);

        let resume =
            evaluate_sse_transport_event(state, SseTransportLifecycleEvent::DownstreamDrain)
                .unwrap();
        state = apply_sse_transport_transition(state, &resume);
        assert_eq!(state, SseTransportLifecycleState::Flowing);

        let close =
            evaluate_sse_transport_event(state, SseTransportLifecycleEvent::UpstreamEof).unwrap();
        state = apply_sse_transport_transition(state, &close);
        assert_eq!(state, SseTransportLifecycleState::Closed);
        assert!(
            evaluate_sse_transport_event(state, SseTransportLifecycleEvent::DownstreamDrain)
                .is_err()
        );
    }
}
