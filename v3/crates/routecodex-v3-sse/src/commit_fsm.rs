//! Pure zero-IO FSM operators for the SSE transport lifecycle and client SSE
//! response commit boundary.
//!
//! Enforces:
//! - Transport backpressure/close lifecycle (`Flowing <-> Paused -> Closed`)
//! - Client SSE commit boundary (`AwaitOutcome -> DrainingSse | FramingCommittedPayload -> Finished`)
//! - Irreversibility once business frames commit or the channel reaches `Finished`.

use crate::{SseTransportError, SseTransportLifecycleEvent, SseTransportLifecycleState};
use routecodex_v3_fsm::{decide_one, select, TableFsmEnabledOp};

const SSE_TRANSPORT_CLOSED_REASON: &str = "sse transport lifecycle is already closed";
const CLIENT_SSE_FINISHED_REASON: &str = "client SSE channel is already finished";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SseTransportTableState {
    Flowing,
    Paused,
    TransportClosed,
}

const SSE_TRANSPORT_STATE_ROWS: &[(SseTransportLifecycleState, SseTransportTableState)] = &[
    (
        SseTransportLifecycleState::Flowing,
        SseTransportTableState::Flowing,
    ),
    (
        SseTransportLifecycleState::Paused,
        SseTransportTableState::Paused,
    ),
    (
        SseTransportLifecycleState::Closed,
        SseTransportTableState::TransportClosed,
    ),
];

fn sse_transport_to_table_state(state: SseTransportLifecycleState) -> SseTransportTableState {
    select(SSE_TRANSPORT_STATE_ROWS, |row| row.0 == state)
        .map_or(SseTransportTableState::Flowing, |row| row.1)
}

fn sse_transport_from_table_state(
    state: SseTransportTableState,
) -> Option<SseTransportLifecycleState> {
    select(SSE_TRANSPORT_STATE_ROWS, |row| row.1 == state).map(|row| row.0)
}

#[derive(Debug, Clone, Copy)]
struct SseTransportTransition {
    from: SseTransportTableState,
    op: V3SseTransportOp,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    guard: &'static str,
    to: SseTransportTableState,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    emit: &'static str,
}

// @table:transitions object=SseTransportLifecycle module=sse initial=Flowing terminal=TransportClosed
const SSE_TRANSPORT_TRANSITIONS: &[SseTransportTransition] = &[
    SseTransportTransition {
        from: SseTransportTableState::Flowing,
        op: V3SseTransportOp::AcceptDownstreamWrite,
        guard: "always",
        to: SseTransportTableState::Flowing,
        emit: "sse.transport.accept_write",
    },
    SseTransportTransition {
        from: SseTransportTableState::Flowing,
        op: V3SseTransportOp::PauseUpstream,
        guard: "flowing",
        to: SseTransportTableState::Paused,
        emit: "sse.transport.paused",
    },
    SseTransportTransition {
        from: SseTransportTableState::Flowing,
        op: V3SseTransportOp::Close,
        guard: "always",
        to: SseTransportTableState::TransportClosed,
        emit: "sse.transport.closed",
    },
    SseTransportTransition {
        from: SseTransportTableState::Paused,
        op: V3SseTransportOp::AcceptDownstreamWrite,
        guard: "always",
        to: SseTransportTableState::Paused,
        emit: "sse.transport.accept_write",
    },
    SseTransportTransition {
        from: SseTransportTableState::Paused,
        op: V3SseTransportOp::ResumeUpstream,
        guard: "paused",
        to: SseTransportTableState::Flowing,
        emit: "sse.transport.resumed",
    },
    SseTransportTransition {
        from: SseTransportTableState::Paused,
        op: V3SseTransportOp::Close,
        guard: "always",
        to: SseTransportTableState::TransportClosed,
        emit: "sse.transport.closed",
    },
];

const SSE_TRANSPORT_OPS: &[V3SseTransportOp] = &[
    V3SseTransportOp::AcceptDownstreamWrite,
    V3SseTransportOp::PauseUpstream,
    V3SseTransportOp::ResumeUpstream,
    V3SseTransportOp::Close,
];

fn sse_transport_deny_reason(state: SseTransportLifecycleState, op: V3SseTransportOp) -> String {
    if state == SseTransportLifecycleState::Closed {
        return SSE_TRANSPORT_CLOSED_REASON.to_string();
    }
    match op {
        V3SseTransportOp::PauseUpstream => "sse transport upstream is already paused".to_string(),
        V3SseTransportOp::ResumeUpstream => "sse transport upstream is not paused".to_string(),
        _ => "sse transport operation is not allowed in the current state".to_string(),
    }
}

fn evaluate_sse_transport_op(
    state: SseTransportLifecycleState,
    op: V3SseTransportOp,
) -> Result<SseTransportLifecycleState, String> {
    let table_state = sse_transport_to_table_state(state);
    let row = decide_one(
        SSE_TRANSPORT_TRANSITIONS,
        |row| row.from == table_state && row.op == op,
        |row| *row,
    )
    .map_err(|_| sse_transport_deny_reason(state, op))?;
    sse_transport_from_table_state(row.to)
        .ok_or_else(|| "sse transport transition table has no target state".to_string())
}

pub fn enabled_sse_transport_operations(
    state: SseTransportLifecycleState,
) -> Vec<V3SseEnabledOp<V3SseTransportOp>> {
    let table_state = sse_transport_to_table_state(state);
    SSE_TRANSPORT_OPS
        .iter()
        .map(|&op| {
            let allowed = select(SSE_TRANSPORT_TRANSITIONS, |row| {
                row.from == table_state && row.op == op
            })
            .is_some();
            if allowed {
                V3SseEnabledOp::allow(op)
            } else {
                V3SseEnabledOp::deny(op, sse_transport_deny_reason(state, op))
            }
        })
        .collect()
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
    .map_err(|_| SSE_TRANSPORT_CLOSED_REASON.to_string())?;
    let next_state = evaluate_sse_transport_op(state, op)?;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientCommitTableState {
    AwaitOutcome,
    AwaitOutcomeKeepalive,
    DrainingSse,
    FramingCommittedPayload,
    ClientFinished,
}

const CLIENT_COMMIT_STATE_ROWS: &[(V3ClientSseCommitPhase, ClientCommitTableState)] = &[
    (
        V3ClientSseCommitPhase::AwaitOutcome {
            keepalive_sent: false,
        },
        ClientCommitTableState::AwaitOutcome,
    ),
    (
        V3ClientSseCommitPhase::AwaitOutcome {
            keepalive_sent: true,
        },
        ClientCommitTableState::AwaitOutcomeKeepalive,
    ),
    (
        V3ClientSseCommitPhase::DrainingSse,
        ClientCommitTableState::DrainingSse,
    ),
    (
        V3ClientSseCommitPhase::FramingCommittedPayload,
        ClientCommitTableState::FramingCommittedPayload,
    ),
    (
        V3ClientSseCommitPhase::Finished,
        ClientCommitTableState::ClientFinished,
    ),
];

fn client_commit_to_table_state(phase: V3ClientSseCommitPhase) -> ClientCommitTableState {
    select(CLIENT_COMMIT_STATE_ROWS, |row| row.0 == phase)
        .map_or(ClientCommitTableState::AwaitOutcome, |row| row.1)
}

fn client_commit_from_table_state(state: ClientCommitTableState) -> Option<V3ClientSseCommitPhase> {
    select(CLIENT_COMMIT_STATE_ROWS, |row| row.1 == state).map(|row| row.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientCommitGuard {
    Always,
    ProtocolError,
    TransportError,
    SseSuccess,
    FramedSuccess,
}

#[derive(Debug, Clone, Copy)]
struct ClientCommitTransition {
    from: ClientCommitTableState,
    op: V3ClientSseCommitOp,
    guard: ClientCommitGuard,
    to: ClientCommitTableState,
    emit: &'static str,
}

fn client_commit_guard_allows(guard: ClientCommitGuard, ctx: &V3ClientSseOutcomeContext) -> bool {
    match guard {
        ClientCommitGuard::Always => true,
        ClientCommitGuard::ProtocolError => ctx.has_protocol_error_sidecar,
        ClientCommitGuard::TransportError => {
            !ctx.has_protocol_error_sidecar && !ctx.is_http_success
        }
        ClientCommitGuard::SseSuccess => {
            !ctx.has_protocol_error_sidecar
                && ctx.is_http_success
                && ctx.is_event_stream_content_type
        }
        ClientCommitGuard::FramedSuccess => {
            !ctx.has_protocol_error_sidecar
                && ctx.is_http_success
                && !ctx.is_event_stream_content_type
        }
    }
}

// @table:transitions object=ClientSseCommitState module=sse initial=AwaitOutcome terminal=ClientFinished
const CLIENT_SSE_COMMIT_TRANSITIONS: &[ClientCommitTransition] = &[
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::SendKeepalive,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::AwaitOutcomeKeepalive,
        emit: "client.emit_keepalive",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::ProtocolError,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.protocol_error_finish",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::TransportError,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.transport_error_finish",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::SseSuccess,
        to: ClientCommitTableState::DrainingSse,
        emit: "client.commit_drain_sse",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::FramedSuccess,
        to: ClientCommitTableState::FramingCommittedPayload,
        emit: "client.commit_frame_non_sse",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcome,
        op: V3ClientSseCommitOp::AbortTransport,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.abort_transport",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::SendKeepalive,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::AwaitOutcomeKeepalive,
        emit: "client.emit_keepalive",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::ProtocolError,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.protocol_error_finish",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::TransportError,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.transport_error_finish",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::SseSuccess,
        to: ClientCommitTableState::DrainingSse,
        emit: "client.commit_drain_sse",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::AcceptOutcome,
        guard: ClientCommitGuard::FramedSuccess,
        to: ClientCommitTableState::FramingCommittedPayload,
        emit: "client.commit_frame_non_sse",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::AwaitOutcomeKeepalive,
        op: V3ClientSseCommitOp::AbortTransport,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.abort_transport",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::DrainingSse,
        op: V3ClientSseCommitOp::EmitBusinessChunk,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::DrainingSse,
        emit: "client.business_chunk",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::DrainingSse,
        op: V3ClientSseCommitOp::FinishClean,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.finish_clean",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::DrainingSse,
        op: V3ClientSseCommitOp::AbortTransport,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.abort_transport",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::FramingCommittedPayload,
        op: V3ClientSseCommitOp::EmitBusinessChunk,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::FramingCommittedPayload,
        emit: "client.business_chunk",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::FramingCommittedPayload,
        op: V3ClientSseCommitOp::FinishClean,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.finish_clean",
    },
    ClientCommitTransition {
        from: ClientCommitTableState::FramingCommittedPayload,
        op: V3ClientSseCommitOp::AbortTransport,
        guard: ClientCommitGuard::Always,
        to: ClientCommitTableState::ClientFinished,
        emit: "client.abort_transport",
    },
];

const CLIENT_SSE_COMMIT_OPS: &[V3ClientSseCommitOp] = &[
    V3ClientSseCommitOp::SendKeepalive,
    V3ClientSseCommitOp::AcceptOutcome,
    V3ClientSseCommitOp::EmitBusinessChunk,
    V3ClientSseCommitOp::FinishClean,
    V3ClientSseCommitOp::AbortTransport,
];

fn client_commit_deny_reason(phase: V3ClientSseCommitPhase, op: V3ClientSseCommitOp) -> String {
    if phase.is_finished() {
        return CLIENT_SSE_FINISHED_REASON.to_string();
    }
    match op {
        V3ClientSseCommitOp::SendKeepalive => {
            "transport keepalives are only permitted before business outcome commit".to_string()
        }
        V3ClientSseCommitOp::AcceptOutcome => {
            "runtime outcome was already committed to the client SSE channel".to_string()
        }
        V3ClientSseCommitOp::EmitBusinessChunk => {
            "business chunks require a committed runtime outcome".to_string()
        }
        V3ClientSseCommitOp::FinishClean => {
            "clean finish requires a committed business outcome".to_string()
        }
        V3ClientSseCommitOp::AbortTransport => CLIENT_SSE_FINISHED_REASON.to_string(),
    }
}

fn client_commit_row(
    phase: V3ClientSseCommitPhase,
    op: V3ClientSseCommitOp,
    ctx: &V3ClientSseOutcomeContext,
) -> Result<ClientCommitTransition, String> {
    let table_state = client_commit_to_table_state(phase);
    decide_one(
        CLIENT_SSE_COMMIT_TRANSITIONS,
        |row| row.from == table_state && row.op == op && client_commit_guard_allows(row.guard, ctx),
        |row| *row,
    )
    .map_err(|_| client_commit_deny_reason(phase, op))
}

pub fn enabled_client_sse_commit_operations(
    phase: V3ClientSseCommitPhase,
) -> Vec<V3SseEnabledOp<V3ClientSseCommitOp>> {
    let ctx = V3ClientSseOutcomeContext::default();
    let table_state = client_commit_to_table_state(phase);
    CLIENT_SSE_COMMIT_OPS
        .iter()
        .map(|&op| {
            let allowed = select(CLIENT_SSE_COMMIT_TRANSITIONS, |row| {
                row.from == table_state
                    && row.op == op
                    && client_commit_guard_allows(row.guard, &ctx)
            })
            .is_some();
            if allowed {
                V3SseEnabledOp::allow(op)
            } else {
                V3SseEnabledOp::deny(op, client_commit_deny_reason(phase, op))
            }
        })
        .collect()
}

pub fn evaluate_client_sse_commit_transition(
    phase: V3ClientSseCommitPhase,
    op: V3ClientSseCommitOp,
    ctx: &V3ClientSseOutcomeContext,
) -> Result<V3ClientSseCommitTransitionPlan, String> {
    let row = client_commit_row(phase, op, ctx)?;
    let next_phase = client_commit_from_table_state(row.to)
        .ok_or_else(|| "client SSE commit transition table has no target phase".to_string())?;
    Ok(match row.emit {
        "client.emit_keepalive" => V3ClientSseCommitTransitionPlan::EmitKeepalive { next_phase },
        "client.commit_drain_sse" => V3ClientSseCommitTransitionPlan::CommitDrainSse,
        "client.commit_frame_non_sse" => V3ClientSseCommitTransitionPlan::CommitFrameNonSsePayload,
        "client.protocol_error_finish" => {
            V3ClientSseCommitTransitionPlan::EmitProtocolErrorAndFinish
        }
        "client.transport_error_finish" => V3ClientSseCommitTransitionPlan::CloseWithTransportError,
        "client.business_chunk" => {
            V3ClientSseCommitTransitionPlan::EmitBusinessChunk { next_phase }
        }
        "client.finish_clean" => V3ClientSseCommitTransitionPlan::FinishClean,
        "client.abort_transport" => V3ClientSseCommitTransitionPlan::AbortTransport,
        _ => return Err("client SSE commit transition row has unsupported plan".to_string()),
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

    #[test]
    fn declared_transition_tables_drive_enabled_operations() {
        assert_eq!(SSE_TRANSPORT_TRANSITIONS.len(), 6);
        assert_eq!(CLIENT_SSE_COMMIT_TRANSITIONS.len(), 18);
        let flowing = enabled_sse_transport_operations(SseTransportLifecycleState::Flowing);
        assert!(flowing
            .iter()
            .find(|op| op.op == V3SseTransportOp::PauseUpstream)
            .is_some_and(|op| op.enabled));
        assert!(flowing
            .iter()
            .find(|op| op.op == V3SseTransportOp::ResumeUpstream)
            .is_some_and(|op| !op.enabled));
        let await_outcome =
            enabled_client_sse_commit_operations(V3ClientSseCommitPhase::AwaitOutcome {
                keepalive_sent: false,
            });
        assert!(await_outcome
            .iter()
            .find(|op| op.op == V3ClientSseCommitOp::AcceptOutcome)
            .is_some_and(|op| op.enabled));
        assert!(await_outcome
            .iter()
            .find(|op| op.op == V3ClientSseCommitOp::FinishClean)
            .is_some_and(|op| !op.enabled));
        let finished = enabled_client_sse_commit_operations(V3ClientSseCommitPhase::Finished);
        assert!(finished.iter().all(|op| !op.enabled));
    }
}
