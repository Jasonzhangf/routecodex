//! Pure zero-IO FSM operators for the SSE transport lifecycle and client SSE
//! response commit boundary.
//!
//! Enforces:
//! - Transport backpressure/close lifecycle (`Flowing <-> Paused -> Closed`)
//! - Client SSE commit boundary (`AwaitOutcome -> DrainingSse | FramingCommittedPayload -> Finished`)
//! - Irreversibility once business frames commit or the channel reaches `Finished`.

use crate::{SseTransportError, SseTransportLifecycleEvent, SseTransportLifecycleState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3SseTransportOp {
    AcceptDownstreamWrite,
    PauseUpstream,
    ResumeUpstream,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3SseEnabledOp<Op> {
    pub op: Op,
    pub enabled: bool,
    pub reason: Option<String>,
}

impl<Op> V3SseEnabledOp<Op> {
    pub fn allow(op: Op) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: Op, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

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

pub fn enabled_sse_transport_operations(
    state: SseTransportLifecycleState,
) -> Vec<V3SseEnabledOp<V3SseTransportOp>> {
    if state == SseTransportLifecycleState::Closed {
        return vec![
            V3SseEnabledOp::deny(
                V3SseTransportOp::AcceptDownstreamWrite,
                "sse transport lifecycle is already closed",
            ),
            V3SseEnabledOp::deny(
                V3SseTransportOp::PauseUpstream,
                "sse transport lifecycle is already closed",
            ),
            V3SseEnabledOp::deny(
                V3SseTransportOp::ResumeUpstream,
                "sse transport lifecycle is already closed",
            ),
            V3SseEnabledOp::deny(
                V3SseTransportOp::Close,
                "sse transport lifecycle is already closed",
            ),
        ];
    }

    let accept_write = V3SseEnabledOp::allow(V3SseTransportOp::AcceptDownstreamWrite);
    let pause = if state == SseTransportLifecycleState::Flowing {
        V3SseEnabledOp::allow(V3SseTransportOp::PauseUpstream)
    } else {
        V3SseEnabledOp::deny(
            V3SseTransportOp::PauseUpstream,
            "sse transport upstream is already paused",
        )
    };
    let resume = if state == SseTransportLifecycleState::Paused {
        V3SseEnabledOp::allow(V3SseTransportOp::ResumeUpstream)
    } else {
        V3SseEnabledOp::deny(
            V3SseTransportOp::ResumeUpstream,
            "sse transport upstream is not paused",
        )
    };
    let close = V3SseEnabledOp::allow(V3SseTransportOp::Close);
    vec![accept_write, pause, resume, close]
}

pub fn evaluate_sse_transport_event(
    state: SseTransportLifecycleState,
    event: SseTransportLifecycleEvent,
) -> Result<V3SseTransportTransitionPlan, String> {
    if state == SseTransportLifecycleState::Closed {
        return Err("sse transport lifecycle is already closed".to_string());
    }
    Ok(match event {
        SseTransportLifecycleEvent::DownstreamWriteBlocked
            if state == SseTransportLifecycleState::Flowing =>
        {
            V3SseTransportTransitionPlan::PauseUpstream {
                next_state: SseTransportLifecycleState::Paused,
            }
        }
        SseTransportLifecycleEvent::DownstreamDrain
            if state == SseTransportLifecycleState::Paused =>
        {
            V3SseTransportTransitionPlan::ResumeUpstream {
                next_state: SseTransportLifecycleState::Flowing,
            }
        }
        SseTransportLifecycleEvent::DownstreamWriteAccepted
        | SseTransportLifecycleEvent::DownstreamWriteBlocked
        | SseTransportLifecycleEvent::DownstreamDrain => {
            V3SseTransportTransitionPlan::KeepRunning { next_state: state }
        }
        SseTransportLifecycleEvent::UpstreamEof => {
            V3SseTransportTransitionPlan::CloseAndRelease { result: Ok(()) }
        }
        SseTransportLifecycleEvent::Abort => V3SseTransportTransitionPlan::CloseAndRelease {
            result: Err(SseTransportError::Aborted),
        },
        SseTransportLifecycleEvent::Timeout(timeout) => {
            V3SseTransportTransitionPlan::CloseAndRelease {
                result: Err(SseTransportError::Timeout { timeout }),
            }
        }
        SseTransportLifecycleEvent::UpstreamReadFailed(message) => {
            V3SseTransportTransitionPlan::CloseAndRelease {
                result: Err(SseTransportError::UpstreamRead { message }),
            }
        }
        SseTransportLifecycleEvent::DownstreamWriteFailed(message) => {
            V3SseTransportTransitionPlan::CloseAndRelease {
                result: Err(SseTransportError::DownstreamWrite { message }),
            }
        }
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
    EmitKeepalive {
        next_phase: V3ClientSseCommitPhase,
    },
    CommitDrainSse,
    CommitFrameNonSsePayload,
    EmitProtocolErrorAndFinish,
    CloseWithTransportError,
    EmitBusinessChunk {
        next_phase: V3ClientSseCommitPhase,
    },
    FinishClean,
    AbortTransport,
}

pub fn enabled_client_sse_commit_operations(
    phase: V3ClientSseCommitPhase,
) -> Vec<V3SseEnabledOp<V3ClientSseCommitOp>> {
    if phase.is_finished() {
        return vec![
            V3SseEnabledOp::deny(
                V3ClientSseCommitOp::SendKeepalive,
                "client SSE channel is already finished",
            ),
            V3SseEnabledOp::deny(
                V3ClientSseCommitOp::AcceptOutcome,
                "client SSE channel is already finished",
            ),
            V3SseEnabledOp::deny(
                V3ClientSseCommitOp::EmitBusinessChunk,
                "client SSE channel is already finished",
            ),
            V3SseEnabledOp::deny(
                V3ClientSseCommitOp::FinishClean,
                "client SSE channel is already finished",
            ),
            V3SseEnabledOp::deny(
                V3ClientSseCommitOp::AbortTransport,
                "client SSE channel is already finished",
            ),
        ];
    }

    let send_keepalive = match phase {
        V3ClientSseCommitPhase::AwaitOutcome { .. } => {
            V3SseEnabledOp::allow(V3ClientSseCommitOp::SendKeepalive)
        }
        _ => V3SseEnabledOp::deny(
            V3ClientSseCommitOp::SendKeepalive,
            "transport keepalives are only permitted before business outcome commit",
        ),
    };

    let accept_outcome = match phase {
        V3ClientSseCommitPhase::AwaitOutcome { .. } => {
            V3SseEnabledOp::allow(V3ClientSseCommitOp::AcceptOutcome)
        }
        _ => V3SseEnabledOp::deny(
            V3ClientSseCommitOp::AcceptOutcome,
            "runtime outcome was already committed to the client SSE channel",
        ),
    };

    let emit_business_chunk = if phase.is_business_committed() {
        V3SseEnabledOp::allow(V3ClientSseCommitOp::EmitBusinessChunk)
    } else {
        V3SseEnabledOp::deny(
            V3ClientSseCommitOp::EmitBusinessChunk,
            "business chunks require a committed runtime outcome",
        )
    };

    let finish_clean = if phase.is_business_committed() {
        V3SseEnabledOp::allow(V3ClientSseCommitOp::FinishClean)
    } else {
        V3SseEnabledOp::deny(
            V3ClientSseCommitOp::FinishClean,
            "clean finish requires a committed business outcome",
        )
    };

    let abort_transport = V3SseEnabledOp::allow(V3ClientSseCommitOp::AbortTransport);

    vec![
        send_keepalive,
        accept_outcome,
        emit_business_chunk,
        finish_clean,
        abort_transport,
    ]
}

pub fn evaluate_client_sse_commit_transition(
    phase: V3ClientSseCommitPhase,
    op: V3ClientSseCommitOp,
    ctx: &V3ClientSseOutcomeContext,
) -> Result<V3ClientSseCommitTransitionPlan, String> {
    let ops = enabled_client_sse_commit_operations(phase);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3ClientSseCommitOp::SendKeepalive => V3ClientSseCommitTransitionPlan::EmitKeepalive {
            next_phase: V3ClientSseCommitPhase::AwaitOutcome {
                keepalive_sent: true,
            },
        },
        V3ClientSseCommitOp::AcceptOutcome => {
            if ctx.has_protocol_error_sidecar {
                V3ClientSseCommitTransitionPlan::EmitProtocolErrorAndFinish
            } else if !ctx.is_http_success {
                V3ClientSseCommitTransitionPlan::CloseWithTransportError
            } else if ctx.is_event_stream_content_type {
                V3ClientSseCommitTransitionPlan::CommitDrainSse
            } else {
                V3ClientSseCommitTransitionPlan::CommitFrameNonSsePayload
            }
        }
        V3ClientSseCommitOp::EmitBusinessChunk => {
            V3ClientSseCommitTransitionPlan::EmitBusinessChunk { next_phase: phase }
        }
        V3ClientSseCommitOp::FinishClean => V3ClientSseCommitTransitionPlan::FinishClean,
        V3ClientSseCommitOp::AbortTransport => V3ClientSseCommitTransitionPlan::AbortTransport,
    })
}

pub fn apply_client_sse_commit_transition(
    _phase: V3ClientSseCommitPhase,
    plan: &V3ClientSseCommitTransitionPlan,
) -> V3ClientSseCommitPhase {
    match *plan {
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
    }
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
        let pause = evaluate_sse_transport_event(
            state,
            SseTransportLifecycleEvent::DownstreamWriteBlocked,
        )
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
