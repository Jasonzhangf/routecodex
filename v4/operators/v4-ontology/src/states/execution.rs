// @chip:circuit-pure
//! `WsSession`, `RequestExecution`, and `ProviderAttempt` state machines.

use crate::sealed::ObjectStateSpec;
use pipeline_runtime::operators::fsm::TransitionRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsSessionState {
    Connecting,
    Open,
    TurnInFlight,
    Closing,
    Closed,
}

impl ObjectStateSpec for WsSessionState {
    const INITIAL: Self = Self::Connecting;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsSessionEvent {
    HandshakeOk,
    BeginTurn,
    EndTurn,
    BeginClose,
    CloseComplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsSessionAction {
    MarkOpen,
    StartTurn,
    CompleteTurn,
    StartClose,
    FinalizeClose,
}

// @table:transitions id=v4.transitions.ws_session object=WsSession initial=Connecting terminal=Closed
pub const WS_SESSION_TRANSITIONS: &[TransitionRow<WsSessionState, WsSessionEvent, WsSessionAction>] = &[
    TransitionRow { from: WsSessionState::Connecting, on: WsSessionEvent::HandshakeOk, to: WsSessionState::Open, action: WsSessionAction::MarkOpen },
    TransitionRow { from: WsSessionState::Connecting, on: WsSessionEvent::CloseComplete, to: WsSessionState::Closed, action: WsSessionAction::FinalizeClose },
    TransitionRow { from: WsSessionState::Open, on: WsSessionEvent::BeginTurn, to: WsSessionState::TurnInFlight, action: WsSessionAction::StartTurn },
    TransitionRow { from: WsSessionState::Open, on: WsSessionEvent::BeginClose, to: WsSessionState::Closing, action: WsSessionAction::StartClose },
    TransitionRow { from: WsSessionState::TurnInFlight, on: WsSessionEvent::EndTurn, to: WsSessionState::Open, action: WsSessionAction::CompleteTurn },
    TransitionRow { from: WsSessionState::TurnInFlight, on: WsSessionEvent::BeginClose, to: WsSessionState::Closing, action: WsSessionAction::StartClose },
    TransitionRow { from: WsSessionState::Closing, on: WsSessionEvent::CloseComplete, to: WsSessionState::Closed, action: WsSessionAction::FinalizeClose },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestExecutionState {
    Received,
    Normalized,
    Routed,
    Attempting,
    Recovering,
    Committed,
    Completed,
    TerminalFailed,
    Cancelled,
}

impl ObjectStateSpec for RequestExecutionState {
    const INITIAL: Self = Self::Received;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestExecutionEvent {
    Normalize,
    Route,
    Dispatch,
    Recover,
    RetryRoute,
    Commit,
    Finish,
    FailTerminal,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestExecutionAction {
    AckNormalize,
    AckRoute,
    AckAttempt,
    AckRecover,
    AckReroute,
    AckCommit,
    AckComplete,
    AckFail,
    AckCancel,
}

// @table:transitions id=v4.transitions.request_execution object=RequestExecution initial=Received terminal=Completed,TerminalFailed,Cancelled
pub const REQUEST_EXECUTION_TRANSITIONS: &[TransitionRow<RequestExecutionState, RequestExecutionEvent, RequestExecutionAction>] = &[
    TransitionRow { from: RequestExecutionState::Received, on: RequestExecutionEvent::Normalize, to: RequestExecutionState::Normalized, action: RequestExecutionAction::AckNormalize },
    TransitionRow { from: RequestExecutionState::Received, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
    TransitionRow { from: RequestExecutionState::Normalized, on: RequestExecutionEvent::Route, to: RequestExecutionState::Routed, action: RequestExecutionAction::AckRoute },
    TransitionRow { from: RequestExecutionState::Normalized, on: RequestExecutionEvent::FailTerminal, to: RequestExecutionState::TerminalFailed, action: RequestExecutionAction::AckFail },
    TransitionRow { from: RequestExecutionState::Normalized, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
    TransitionRow { from: RequestExecutionState::Routed, on: RequestExecutionEvent::Dispatch, to: RequestExecutionState::Attempting, action: RequestExecutionAction::AckAttempt },
    TransitionRow { from: RequestExecutionState::Routed, on: RequestExecutionEvent::FailTerminal, to: RequestExecutionState::TerminalFailed, action: RequestExecutionAction::AckFail },
    TransitionRow { from: RequestExecutionState::Routed, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
    TransitionRow { from: RequestExecutionState::Attempting, on: RequestExecutionEvent::Recover, to: RequestExecutionState::Recovering, action: RequestExecutionAction::AckRecover },
    TransitionRow { from: RequestExecutionState::Attempting, on: RequestExecutionEvent::Commit, to: RequestExecutionState::Committed, action: RequestExecutionAction::AckCommit },
    TransitionRow { from: RequestExecutionState::Attempting, on: RequestExecutionEvent::FailTerminal, to: RequestExecutionState::TerminalFailed, action: RequestExecutionAction::AckFail },
    TransitionRow { from: RequestExecutionState::Attempting, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
    TransitionRow { from: RequestExecutionState::Recovering, on: RequestExecutionEvent::RetryRoute, to: RequestExecutionState::Routed, action: RequestExecutionAction::AckReroute },
    TransitionRow { from: RequestExecutionState::Recovering, on: RequestExecutionEvent::FailTerminal, to: RequestExecutionState::TerminalFailed, action: RequestExecutionAction::AckFail },
    TransitionRow { from: RequestExecutionState::Recovering, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
    TransitionRow { from: RequestExecutionState::Committed, on: RequestExecutionEvent::Finish, to: RequestExecutionState::Completed, action: RequestExecutionAction::AckComplete },
    TransitionRow { from: RequestExecutionState::Committed, on: RequestExecutionEvent::FailTerminal, to: RequestExecutionState::TerminalFailed, action: RequestExecutionAction::AckFail },
    TransitionRow { from: RequestExecutionState::Committed, on: RequestExecutionEvent::Cancel, to: RequestExecutionState::Cancelled, action: RequestExecutionAction::AckCancel },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAttemptState {
    Authorized,
    WireBuilt,
    InFlight,
    BufferedSuccess,
    UpstreamHttpError,
    TransportError,
    Cancelled,
    Released,
}

impl ObjectStateSpec for ProviderAttemptState {
    const INITIAL: Self = Self::Authorized;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAttemptEvent {
    BuildWire,
    Send,
    ReceiveSuccess,
    ReceiveHttpError,
    ReceiveTransportError,
    Cancel,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderAttemptAction {
    MarkWireBuilt,
    MarkInFlight,
    MarkSuccess,
    MarkHttpError,
    MarkTransportError,
    MarkCancelled,
    ReleaseSlot,
}

// @table:transitions id=v4.transitions.provider_attempt object=ProviderAttempt initial=Authorized terminal=Released
pub const PROVIDER_ATTEMPT_TRANSITIONS: &[TransitionRow<ProviderAttemptState, ProviderAttemptEvent, ProviderAttemptAction>] = &[
    TransitionRow { from: ProviderAttemptState::Authorized, on: ProviderAttemptEvent::BuildWire, to: ProviderAttemptState::WireBuilt, action: ProviderAttemptAction::MarkWireBuilt },
    TransitionRow { from: ProviderAttemptState::Authorized, on: ProviderAttemptEvent::Cancel, to: ProviderAttemptState::Cancelled, action: ProviderAttemptAction::MarkCancelled },
    TransitionRow { from: ProviderAttemptState::WireBuilt, on: ProviderAttemptEvent::Send, to: ProviderAttemptState::InFlight, action: ProviderAttemptAction::MarkInFlight },
    TransitionRow { from: ProviderAttemptState::WireBuilt, on: ProviderAttemptEvent::Cancel, to: ProviderAttemptState::Cancelled, action: ProviderAttemptAction::MarkCancelled },
    TransitionRow { from: ProviderAttemptState::InFlight, on: ProviderAttemptEvent::ReceiveSuccess, to: ProviderAttemptState::BufferedSuccess, action: ProviderAttemptAction::MarkSuccess },
    TransitionRow { from: ProviderAttemptState::InFlight, on: ProviderAttemptEvent::ReceiveHttpError, to: ProviderAttemptState::UpstreamHttpError, action: ProviderAttemptAction::MarkHttpError },
    TransitionRow { from: ProviderAttemptState::InFlight, on: ProviderAttemptEvent::ReceiveTransportError, to: ProviderAttemptState::TransportError, action: ProviderAttemptAction::MarkTransportError },
    TransitionRow { from: ProviderAttemptState::InFlight, on: ProviderAttemptEvent::Cancel, to: ProviderAttemptState::Cancelled, action: ProviderAttemptAction::MarkCancelled },
    TransitionRow { from: ProviderAttemptState::BufferedSuccess, on: ProviderAttemptEvent::Release, to: ProviderAttemptState::Released, action: ProviderAttemptAction::ReleaseSlot },
    TransitionRow { from: ProviderAttemptState::UpstreamHttpError, on: ProviderAttemptEvent::Release, to: ProviderAttemptState::Released, action: ProviderAttemptAction::ReleaseSlot },
    TransitionRow { from: ProviderAttemptState::TransportError, on: ProviderAttemptEvent::Release, to: ProviderAttemptState::Released, action: ProviderAttemptAction::ReleaseSlot },
    TransitionRow { from: ProviderAttemptState::Cancelled, on: ProviderAttemptEvent::Release, to: ProviderAttemptState::Released, action: ProviderAttemptAction::ReleaseSlot },
];
