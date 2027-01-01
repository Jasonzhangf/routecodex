// @chip:circuit-pure
//! `ResponseDelivery` and `ErrorSettlement` state machines.

use crate::sealed::ObjectStateSpec;
use pipeline_runtime::operators::fsm::TransitionRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseDeliveryState {
    RawBuffered,
    CompatAdjusted,
    Normalized,
    ToolHarvested,
    Deliverable,
    RefillRequested,
    Empty502,
    ProcessError599,
    Streaming,
    FrameCommitted,
    StreamAborted,
}

impl ObjectStateSpec for ResponseDeliveryState {
    const INITIAL: Self = Self::RawBuffered;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseDeliveryEvent {
    ApplyCompat,
    Normalize,
    HarvestTools,
    MarkDeliverable,
    RequestRefill,
    EmitEmpty502,
    EmitProcessError599,
    StartStream,
    EmitChunk,
    CommitFrame,
    AbortStream,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseDeliveryAction {
    CompatDone,
    NormalizeDone,
    HarvestDone,
    ReadyToDeliver,
    TriggerRefill,
    SetEmpty502,
    SetProcessError599,
    BeginStreaming,
    ForwardChunk,
    FinishStream,
    AbortDelivery,
}

// @table:transitions id=v4.transitions.response_delivery object=ResponseDelivery initial=RawBuffered terminal=RefillRequested,Empty502,ProcessError599,FrameCommitted,StreamAborted
pub const RESPONSE_DELIVERY_TRANSITIONS: &[TransitionRow<
    ResponseDeliveryState,
    ResponseDeliveryEvent,
    ResponseDeliveryAction,
>] = &[
    TransitionRow {
        from: ResponseDeliveryState::RawBuffered,
        on: ResponseDeliveryEvent::ApplyCompat,
        to: ResponseDeliveryState::CompatAdjusted,
        action: ResponseDeliveryAction::CompatDone,
    },
    TransitionRow {
        from: ResponseDeliveryState::CompatAdjusted,
        on: ResponseDeliveryEvent::Normalize,
        to: ResponseDeliveryState::Normalized,
        action: ResponseDeliveryAction::NormalizeDone,
    },
    TransitionRow {
        from: ResponseDeliveryState::Normalized,
        on: ResponseDeliveryEvent::HarvestTools,
        to: ResponseDeliveryState::ToolHarvested,
        action: ResponseDeliveryAction::HarvestDone,
    },
    TransitionRow {
        from: ResponseDeliveryState::ToolHarvested,
        on: ResponseDeliveryEvent::MarkDeliverable,
        to: ResponseDeliveryState::Deliverable,
        action: ResponseDeliveryAction::ReadyToDeliver,
    },
    TransitionRow {
        from: ResponseDeliveryState::ToolHarvested,
        on: ResponseDeliveryEvent::RequestRefill,
        to: ResponseDeliveryState::RefillRequested,
        action: ResponseDeliveryAction::TriggerRefill,
    },
    TransitionRow {
        from: ResponseDeliveryState::ToolHarvested,
        on: ResponseDeliveryEvent::EmitEmpty502,
        to: ResponseDeliveryState::Empty502,
        action: ResponseDeliveryAction::SetEmpty502,
    },
    TransitionRow {
        from: ResponseDeliveryState::ToolHarvested,
        on: ResponseDeliveryEvent::EmitProcessError599,
        to: ResponseDeliveryState::ProcessError599,
        action: ResponseDeliveryAction::SetProcessError599,
    },
    TransitionRow {
        from: ResponseDeliveryState::Deliverable,
        on: ResponseDeliveryEvent::StartStream,
        to: ResponseDeliveryState::Streaming,
        action: ResponseDeliveryAction::BeginStreaming,
    },
    TransitionRow {
        from: ResponseDeliveryState::Deliverable,
        on: ResponseDeliveryEvent::CommitFrame,
        to: ResponseDeliveryState::FrameCommitted,
        action: ResponseDeliveryAction::FinishStream,
    },
    TransitionRow {
        from: ResponseDeliveryState::Streaming,
        on: ResponseDeliveryEvent::EmitChunk,
        to: ResponseDeliveryState::Streaming,
        action: ResponseDeliveryAction::ForwardChunk,
    },
    TransitionRow {
        from: ResponseDeliveryState::Streaming,
        on: ResponseDeliveryEvent::CommitFrame,
        to: ResponseDeliveryState::FrameCommitted,
        action: ResponseDeliveryAction::FinishStream,
    },
    TransitionRow {
        from: ResponseDeliveryState::Streaming,
        on: ResponseDeliveryEvent::AbortStream,
        to: ResponseDeliveryState::StreamAborted,
        action: ResponseDeliveryAction::AbortDelivery,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorSettlementState {
    Err01SourceRaised,
    Err02Classified,
    Err03TargetLocalAction,
    Err04TargetExhaustion,
    Err05ExecutionDecision,
    RecoverNextAttempt,
    Err06TerminalProjected,
}

impl ObjectStateSpec for ErrorSettlementState {
    const INITIAL: Self = Self::Err01SourceRaised;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorSettlementEvent {
    Classify,
    EvaluateTargetLocal,
    CheckExhaustion,
    DecideExecution,
    SelectRecover,
    ProjectTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorSettlementAction {
    Classified,
    TargetLocalDecided,
    ExhaustionChecked,
    ExecutionDecided,
    RecoverDispatched,
    TerminalProjected,
}

// @table:transitions id=v4.transitions.error_settlement object=ErrorSettlement initial=Err01SourceRaised terminal=RecoverNextAttempt,Err06TerminalProjected
pub const ERROR_SETTLEMENT_TRANSITIONS: &[TransitionRow<
    ErrorSettlementState,
    ErrorSettlementEvent,
    ErrorSettlementAction,
>] = &[
    TransitionRow {
        from: ErrorSettlementState::Err01SourceRaised,
        on: ErrorSettlementEvent::Classify,
        to: ErrorSettlementState::Err02Classified,
        action: ErrorSettlementAction::Classified,
    },
    TransitionRow {
        from: ErrorSettlementState::Err02Classified,
        on: ErrorSettlementEvent::EvaluateTargetLocal,
        to: ErrorSettlementState::Err03TargetLocalAction,
        action: ErrorSettlementAction::TargetLocalDecided,
    },
    TransitionRow {
        from: ErrorSettlementState::Err03TargetLocalAction,
        on: ErrorSettlementEvent::CheckExhaustion,
        to: ErrorSettlementState::Err04TargetExhaustion,
        action: ErrorSettlementAction::ExhaustionChecked,
    },
    TransitionRow {
        from: ErrorSettlementState::Err04TargetExhaustion,
        on: ErrorSettlementEvent::DecideExecution,
        to: ErrorSettlementState::Err05ExecutionDecision,
        action: ErrorSettlementAction::ExecutionDecided,
    },
    TransitionRow {
        from: ErrorSettlementState::Err05ExecutionDecision,
        on: ErrorSettlementEvent::SelectRecover,
        to: ErrorSettlementState::RecoverNextAttempt,
        action: ErrorSettlementAction::RecoverDispatched,
    },
    TransitionRow {
        from: ErrorSettlementState::Err05ExecutionDecision,
        on: ErrorSettlementEvent::ProjectTerminal,
        to: ErrorSettlementState::Err06TerminalProjected,
        action: ErrorSettlementAction::TerminalProjected,
    },
];
