// @chip:circuit-pure
//! `ServerSupervisor` and `HandoffLease` cyclic lifecycle state machines.

use crate::sealed::ObjectStateSpec;
use pipeline_runtime::operators::fsm::{EnabledOpRow, TransitionRow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSupervisorState {
    Stopped,
    Starting,
    Serving,
    Restarting,
    Draining,
    Failed,
}

impl ObjectStateSpec for ServerSupervisorState {
    const INITIAL: Self = Self::Stopped;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSupervisorEvent {
    Start,
    Ready,
    RequestRestart,
    BeginDrain,
    DrainComplete,
    Stop,
    FatalError,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSupervisorAction {
    SpawnChild,
    ServeTraffic,
    SwapChild,
    DrainInFlight,
    StopChild,
    RecordFailure,
    ClearFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSupervisorOp {
    AcceptTraffic,
    TriggerRestart,
    Drain,
    Stop,
    Reset,
}

// @table:transitions id=v4.transitions.server_supervisor object=ServerSupervisor initial=Stopped terminal=Stopped,Failed
pub const SERVER_SUPERVISOR_TRANSITIONS: &[TransitionRow<
    ServerSupervisorState,
    ServerSupervisorEvent,
    ServerSupervisorAction,
>] = &[
    TransitionRow {
        from: ServerSupervisorState::Stopped,
        on: ServerSupervisorEvent::Start,
        to: ServerSupervisorState::Starting,
        action: ServerSupervisorAction::SpawnChild,
    },
    TransitionRow {
        from: ServerSupervisorState::Starting,
        on: ServerSupervisorEvent::Ready,
        to: ServerSupervisorState::Serving,
        action: ServerSupervisorAction::ServeTraffic,
    },
    TransitionRow {
        from: ServerSupervisorState::Starting,
        on: ServerSupervisorEvent::FatalError,
        to: ServerSupervisorState::Failed,
        action: ServerSupervisorAction::RecordFailure,
    },
    TransitionRow {
        from: ServerSupervisorState::Serving,
        on: ServerSupervisorEvent::RequestRestart,
        to: ServerSupervisorState::Restarting,
        action: ServerSupervisorAction::SwapChild,
    },
    TransitionRow {
        from: ServerSupervisorState::Serving,
        on: ServerSupervisorEvent::BeginDrain,
        to: ServerSupervisorState::Draining,
        action: ServerSupervisorAction::DrainInFlight,
    },
    TransitionRow {
        from: ServerSupervisorState::Serving,
        on: ServerSupervisorEvent::Stop,
        to: ServerSupervisorState::Stopped,
        action: ServerSupervisorAction::StopChild,
    },
    TransitionRow {
        from: ServerSupervisorState::Serving,
        on: ServerSupervisorEvent::FatalError,
        to: ServerSupervisorState::Failed,
        action: ServerSupervisorAction::RecordFailure,
    },
    TransitionRow {
        from: ServerSupervisorState::Restarting,
        on: ServerSupervisorEvent::BeginDrain,
        to: ServerSupervisorState::Draining,
        action: ServerSupervisorAction::DrainInFlight,
    },
    TransitionRow {
        from: ServerSupervisorState::Restarting,
        on: ServerSupervisorEvent::Ready,
        to: ServerSupervisorState::Serving,
        action: ServerSupervisorAction::ServeTraffic,
    },
    TransitionRow {
        from: ServerSupervisorState::Restarting,
        on: ServerSupervisorEvent::FatalError,
        to: ServerSupervisorState::Failed,
        action: ServerSupervisorAction::RecordFailure,
    },
    TransitionRow {
        from: ServerSupervisorState::Draining,
        on: ServerSupervisorEvent::DrainComplete,
        to: ServerSupervisorState::Serving,
        action: ServerSupervisorAction::ServeTraffic,
    },
    TransitionRow {
        from: ServerSupervisorState::Draining,
        on: ServerSupervisorEvent::Stop,
        to: ServerSupervisorState::Stopped,
        action: ServerSupervisorAction::StopChild,
    },
    TransitionRow {
        from: ServerSupervisorState::Draining,
        on: ServerSupervisorEvent::FatalError,
        to: ServerSupervisorState::Failed,
        action: ServerSupervisorAction::RecordFailure,
    },
    TransitionRow {
        from: ServerSupervisorState::Failed,
        on: ServerSupervisorEvent::Reset,
        to: ServerSupervisorState::Stopped,
        action: ServerSupervisorAction::ClearFailure,
    },
];

/// Enabled-op projection table for `ServerSupervisor` (evaluated via `fsm::enabled_ops`).
pub const SERVER_SUPERVISOR_ENABLED_OPS: &[EnabledOpRow<
    ServerSupervisorState,
    ServerSupervisorOp,
>] = &[
    EnabledOpRow {
        op: ServerSupervisorOp::AcceptTraffic,
        allowed_states: &[ServerSupervisorState::Serving],
        disabled_reason: "SUPERVISOR_NOT_SERVING",
    },
    EnabledOpRow {
        op: ServerSupervisorOp::TriggerRestart,
        allowed_states: &[ServerSupervisorState::Serving],
        disabled_reason: "SUPERVISOR_RESTART_UNAVAILABLE",
    },
    EnabledOpRow {
        op: ServerSupervisorOp::Drain,
        allowed_states: &[
            ServerSupervisorState::Serving,
            ServerSupervisorState::Restarting,
        ],
        disabled_reason: "SUPERVISOR_DRAIN_UNAVAILABLE",
    },
    EnabledOpRow {
        op: ServerSupervisorOp::Stop,
        allowed_states: &[
            ServerSupervisorState::Serving,
            ServerSupervisorState::Draining,
        ],
        disabled_reason: "SUPERVISOR_STOP_UNAVAILABLE",
    },
    EnabledOpRow {
        op: ServerSupervisorOp::Reset,
        allowed_states: &[ServerSupervisorState::Failed],
        disabled_reason: "SUPERVISOR_NOT_FAILED",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffLeaseState {
    Active,
    Checkpointed,
    Detached,
    Reattached,
    Closed,
    Expired,
}

impl ObjectStateSpec for HandoffLeaseState {
    const INITIAL: Self = Self::Active;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffLeaseEvent {
    Checkpoint,
    Detach,
    Reattach,
    Resume,
    Close,
    Expire,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffLeaseAction {
    PersistSnapshot,
    ReleaseOwner,
    BindOwner,
    RestoreActive,
    CloseLease,
    ExpireLease,
}

// @table:transitions id=v4.transitions.handoff_lease object=HandoffLease initial=Active terminal=Closed,Expired
pub const HANDOFF_LEASE_TRANSITIONS: &[TransitionRow<
    HandoffLeaseState,
    HandoffLeaseEvent,
    HandoffLeaseAction,
>] = &[
    TransitionRow {
        from: HandoffLeaseState::Active,
        on: HandoffLeaseEvent::Checkpoint,
        to: HandoffLeaseState::Checkpointed,
        action: HandoffLeaseAction::PersistSnapshot,
    },
    TransitionRow {
        from: HandoffLeaseState::Active,
        on: HandoffLeaseEvent::Close,
        to: HandoffLeaseState::Closed,
        action: HandoffLeaseAction::CloseLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Active,
        on: HandoffLeaseEvent::Expire,
        to: HandoffLeaseState::Expired,
        action: HandoffLeaseAction::ExpireLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Checkpointed,
        on: HandoffLeaseEvent::Detach,
        to: HandoffLeaseState::Detached,
        action: HandoffLeaseAction::ReleaseOwner,
    },
    TransitionRow {
        from: HandoffLeaseState::Checkpointed,
        on: HandoffLeaseEvent::Close,
        to: HandoffLeaseState::Closed,
        action: HandoffLeaseAction::CloseLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Checkpointed,
        on: HandoffLeaseEvent::Expire,
        to: HandoffLeaseState::Expired,
        action: HandoffLeaseAction::ExpireLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Detached,
        on: HandoffLeaseEvent::Reattach,
        to: HandoffLeaseState::Reattached,
        action: HandoffLeaseAction::BindOwner,
    },
    TransitionRow {
        from: HandoffLeaseState::Detached,
        on: HandoffLeaseEvent::Expire,
        to: HandoffLeaseState::Expired,
        action: HandoffLeaseAction::ExpireLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Reattached,
        on: HandoffLeaseEvent::Resume,
        to: HandoffLeaseState::Active,
        action: HandoffLeaseAction::RestoreActive,
    },
    TransitionRow {
        from: HandoffLeaseState::Reattached,
        on: HandoffLeaseEvent::Close,
        to: HandoffLeaseState::Closed,
        action: HandoffLeaseAction::CloseLease,
    },
    TransitionRow {
        from: HandoffLeaseState::Reattached,
        on: HandoffLeaseEvent::Expire,
        to: HandoffLeaseState::Expired,
        action: HandoffLeaseAction::ExpireLease,
    },
];
