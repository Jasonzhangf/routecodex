//! Pure zero-IO FSM operator and Single Finalize Funnel driver for V3 request
//! execution across Direct Responses, Direct generic codecs, and Relay lanes.
//!
//! Enforces:
//! - Explicit request/attempt lifecycle states (`V3RequestExecutionState`)
//! - Single-source operation enablement (`enabled_request_execution_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_request_execution_transition`)
//! - Deterministic pure state folding (`apply_request_execution_transition`)
//! - Single Finalize Funnel (`V3RequestExecutionDriver`) backed by
//!   `V3MetadataCenterControl`, including `Drop`-safe cancellation cleanup.

use super::lifecycle::{
    V3AttemptCleanupReason, V3AttemptCleanupReceipt, V3MetadataCenterControl,
    V3RequestFinalizeReason, V3RequestFinalizeReceipt, V3RequestOrigin, V3RequestOriginKind,
};
use super::OperationRunnerError;
use routecodex_v3_error::{
    V3Error01SourceRaised, V3Error05ExecutionAction, V3ErrorSourceKind,
    V3ProviderTerminalDisposition,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RequestExecutionOp {
    PlanExecution,
    BeginAttempt,
    BufferResponse,
    CommitClientResponse,
    RaiseAttemptError,
    ApplyErrorDecision,
    HandoffToRelay,
    Finalize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3RequestExecutionEnabledOp {
    pub op: V3RequestExecutionOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3RequestExecutionEnabledOp {
    pub fn allow(op: V3RequestExecutionOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3RequestExecutionOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestExecutionState {
    Ingress,
    Planned,
    Attempting { attempt_ordinal: u32 },
    Buffering { attempt_ordinal: u32 },
    ErrorEvaluating { attempt_ordinal: u32 },
    Committing { attempt_ordinal: u32 },
    Finalized { reason: V3RequestFinalizeReason },
}

impl V3RequestExecutionState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ingress => "ingress",
            Self::Planned => "planned",
            Self::Attempting { .. } => "attempting",
            Self::Buffering { .. } => "buffering",
            Self::ErrorEvaluating { .. } => "error_evaluating",
            Self::Committing { .. } => "committing",
            Self::Finalized { .. } => "finalized",
        }
    }

    pub fn active_attempt_ordinal(self) -> Option<u32> {
        match self {
            Self::Attempting { attempt_ordinal }
            | Self::Buffering { attempt_ordinal }
            | Self::ErrorEvaluating { attempt_ordinal }
            | Self::Committing { attempt_ordinal } => Some(attempt_ordinal),
            Self::Ingress | Self::Planned | Self::Finalized { .. } => None,
        }
    }

    pub fn is_finalized(self) -> bool {
        matches!(self, Self::Finalized { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct V3RequestExecutionOpContext {
    pub error_action: Option<V3Error05ExecutionAction>,
    pub finalize_reason: Option<V3RequestFinalizeReason>,
    pub next_attempt_ordinal: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestExecutionTransitionPlan {
    PlanExecution,
    BeginAttempt {
        attempt_ordinal: u32,
    },
    BufferResponse {
        attempt_ordinal: u32,
    },
    CommitClientResponse {
        attempt_ordinal: u32,
    },
    RaiseAttemptError {
        attempt_ordinal: u32,
    },
    RetryOrReselect {
        cleanup_reason: V3AttemptCleanupReason,
        next_state: V3RequestExecutionState,
    },
    TerminalErrorFinalize {
        cleanup_reason: V3AttemptCleanupReason,
        finalize_reason: V3RequestFinalizeReason,
    },
    HandoffToRelay {
        cleanup_attempt: Option<V3AttemptCleanupReason>,
        finalize_reason: V3RequestFinalizeReason,
    },
    Finalize {
        cleanup_attempt: Option<V3AttemptCleanupReason>,
        finalize_reason: V3RequestFinalizeReason,
    },
}

/// Unified loop step directive produced by `evaluate_request_error_step` and
/// consumed by Direct Responses, Direct generic codecs, and Relay loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestErrorStepDirective {
    ContinueNextAttempt {
        preserve_retry_selection: bool,
        cleanup_reason: V3AttemptCleanupReason,
    },
    TerminalProjectProvider {
        cleanup_reason: V3AttemptCleanupReason,
        finalize_reason: V3RequestFinalizeReason,
    },
    TerminalClientDisconnect {
        cleanup_reason: V3AttemptCleanupReason,
        finalize_reason: V3RequestFinalizeReason,
    },
    TerminalRejectNonProvider {
        cleanup_reason: V3AttemptCleanupReason,
        finalize_reason: V3RequestFinalizeReason,
    },
}

pub fn evaluate_request_error_step(
    state: V3RequestExecutionState,
    action: &V3Error05ExecutionAction,
    has_external_http_witness: bool,
) -> Result<(V3RequestErrorStepDirective, V3RequestExecutionTransitionPlan), String> {
    let terminal_reason = match action {
        V3Error05ExecutionAction::ClientDisconnected => Some(V3RequestFinalizeReason::Disconnect),
        V3Error05ExecutionAction::ProjectTerminal => Some(if has_external_http_witness {
            V3RequestFinalizeReason::QualifiedFinalHttpProjection
        } else {
            V3RequestFinalizeReason::UnqualifiedTerminal
        }),
        V3Error05ExecutionAction::RejectNonProviderError => {
            Some(V3RequestFinalizeReason::UnqualifiedTerminal)
        }
        V3Error05ExecutionAction::ReevaluateTarget
        | V3Error05ExecutionAction::Reselect
        | V3Error05ExecutionAction::WaitThenRetrySame { .. } => None,
    };
    let ctx = V3RequestExecutionOpContext {
        error_action: Some(action.clone()),
        finalize_reason: terminal_reason,
        next_attempt_ordinal: None,
    };
    let plan = evaluate_request_execution_transition(
        state,
        V3RequestExecutionOp::ApplyErrorDecision,
        &ctx,
    )?;
    let directive = match (action, plan) {
        (
            V3Error05ExecutionAction::ReevaluateTarget,
            V3RequestExecutionTransitionPlan::RetryOrReselect { cleanup_reason, .. },
        ) => V3RequestErrorStepDirective::ContinueNextAttempt {
            preserve_retry_selection: false,
            cleanup_reason,
        },
        (
            V3Error05ExecutionAction::Reselect | V3Error05ExecutionAction::WaitThenRetrySame { .. },
            V3RequestExecutionTransitionPlan::RetryOrReselect { cleanup_reason, .. },
        ) => V3RequestErrorStepDirective::ContinueNextAttempt {
            preserve_retry_selection: true,
            cleanup_reason,
        },
        (
            V3Error05ExecutionAction::ProjectTerminal,
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            },
        ) => V3RequestErrorStepDirective::TerminalProjectProvider {
            cleanup_reason,
            finalize_reason,
        },
        (
            V3Error05ExecutionAction::ClientDisconnected,
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            },
        ) => V3RequestErrorStepDirective::TerminalClientDisconnect {
            cleanup_reason,
            finalize_reason,
        },
        (
            V3Error05ExecutionAction::RejectNonProviderError,
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            },
        ) => V3RequestErrorStepDirective::TerminalRejectNonProvider {
            cleanup_reason,
            finalize_reason,
        },
        _ => return Err("inconsistent error-step plan for Error05 action".to_string()),
    };
    Ok((directive, plan))
}

pub fn enabled_request_execution_operations(
    state: V3RequestExecutionState,
    ctx: &V3RequestExecutionOpContext,
) -> Vec<V3RequestExecutionEnabledOp> {
    if state.is_finalized() {
        return vec![
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::PlanExecution,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::BeginAttempt,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::BufferResponse,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::CommitClientResponse,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::RaiseAttemptError,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::ApplyErrorDecision,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::HandoffToRelay,
                "request execution is already finalized",
            ),
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::Finalize,
                "request execution is already finalized",
            ),
        ];
    }

    let plan_execution = match state {
        V3RequestExecutionState::Ingress | V3RequestExecutionState::Planned => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::PlanExecution)
        }
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::PlanExecution,
            "cannot re-plan while an attempt is active",
        ),
    };

    let begin_attempt = match state {
        V3RequestExecutionState::Planned => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::BeginAttempt)
        }
        V3RequestExecutionState::Ingress => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::BeginAttempt,
            "execution plan is required before starting an attempt",
        ),
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::BeginAttempt,
            "active attempt must be cleaned up before starting the next attempt",
        ),
    };

    let buffer_response = match state {
        V3RequestExecutionState::Attempting { .. } => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::BufferResponse)
        }
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::BufferResponse,
            "response buffering requires an active dispatched attempt",
        ),
    };

    let commit_client_response = match state {
        V3RequestExecutionState::Buffering { .. } => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::CommitClientResponse)
        }
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::CommitClientResponse,
            "client response commit requires a validated buffered attempt",
        ),
    };

    let raise_attempt_error = match state {
        V3RequestExecutionState::Attempting { .. } | V3RequestExecutionState::Buffering { .. } => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::RaiseAttemptError)
        }
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::RaiseAttemptError,
            "attempt error requires an active attempt",
        ),
    };

    let apply_error_decision = match (state, &ctx.error_action) {
        (V3RequestExecutionState::ErrorEvaluating { .. }, Some(_)) => {
            V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::ApplyErrorDecision)
        }
        (V3RequestExecutionState::ErrorEvaluating { .. }, None) => {
            V3RequestExecutionEnabledOp::deny(
                V3RequestExecutionOp::ApplyErrorDecision,
                "error decision requires a typed V3Error05ExecutionAction",
            )
        }
        _ => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::ApplyErrorDecision,
            "error decision is only valid while evaluating an attempt error",
        ),
    };

    let handoff_to_relay = match state {
        V3RequestExecutionState::Committing { .. } => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::HandoffToRelay,
            "cannot hand off to relay after client response commit has begun",
        ),
        _ => V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::HandoffToRelay),
    };

    let finalize = match ctx.finalize_reason {
        Some(_) => V3RequestExecutionEnabledOp::allow(V3RequestExecutionOp::Finalize),
        None => V3RequestExecutionEnabledOp::deny(
            V3RequestExecutionOp::Finalize,
            "finalize requires an explicit V3RequestFinalizeReason",
        ),
    };

    vec![
        plan_execution,
        begin_attempt,
        buffer_response,
        commit_client_response,
        raise_attempt_error,
        apply_error_decision,
        handoff_to_relay,
        finalize,
    ]
}

pub fn evaluate_request_execution_transition(
    state: V3RequestExecutionState,
    op: V3RequestExecutionOp,
    ctx: &V3RequestExecutionOpContext,
) -> Result<V3RequestExecutionTransitionPlan, String> {
    let ops = enabled_request_execution_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }

    Ok(match op {
        V3RequestExecutionOp::PlanExecution => V3RequestExecutionTransitionPlan::PlanExecution,
        V3RequestExecutionOp::BeginAttempt => V3RequestExecutionTransitionPlan::BeginAttempt {
            attempt_ordinal: ctx.next_attempt_ordinal.unwrap_or(1).max(1),
        },
        V3RequestExecutionOp::BufferResponse => {
            let attempt_ordinal = state.active_attempt_ordinal().unwrap_or(1);
            V3RequestExecutionTransitionPlan::BufferResponse { attempt_ordinal }
        }
        V3RequestExecutionOp::CommitClientResponse => {
            let attempt_ordinal = state.active_attempt_ordinal().unwrap_or(1);
            V3RequestExecutionTransitionPlan::CommitClientResponse { attempt_ordinal }
        }
        V3RequestExecutionOp::RaiseAttemptError => {
            let attempt_ordinal = state.active_attempt_ordinal().unwrap_or(1);
            V3RequestExecutionTransitionPlan::RaiseAttemptError { attempt_ordinal }
        }
        V3RequestExecutionOp::ApplyErrorDecision => {
            let action = ctx
                .error_action
                .as_ref()
                .ok_or_else(|| "missing V3Error05ExecutionAction".to_string())?;
            match action {
                V3Error05ExecutionAction::Reselect
                | V3Error05ExecutionAction::WaitThenRetrySame { .. }
                | V3Error05ExecutionAction::ReevaluateTarget => {
                    V3RequestExecutionTransitionPlan::RetryOrReselect {
                        cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
                        next_state: V3RequestExecutionState::Planned,
                    }
                }
                V3Error05ExecutionAction::ClientDisconnected => {
                    V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                        cleanup_reason: V3AttemptCleanupReason::Disconnect,
                        finalize_reason: V3RequestFinalizeReason::Disconnect,
                    }
                }
                V3Error05ExecutionAction::ProjectTerminal
                | V3Error05ExecutionAction::RejectNonProviderError => {
                    V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                        cleanup_reason: V3AttemptCleanupReason::TerminalClientError,
                        finalize_reason: ctx
                            .finalize_reason
                            .unwrap_or(V3RequestFinalizeReason::UnqualifiedTerminal),
                    }
                }
            }
        }
        V3RequestExecutionOp::HandoffToRelay => {
            let cleanup_attempt = state
                .active_attempt_ordinal()
                .map(|_| V3AttemptCleanupReason::RetryLaunch);
            V3RequestExecutionTransitionPlan::HandoffToRelay {
                cleanup_attempt,
                finalize_reason: ctx
                    .finalize_reason
                    .unwrap_or(V3RequestFinalizeReason::UnqualifiedTerminal),
            }
        }
        V3RequestExecutionOp::Finalize => {
            let finalize_reason = ctx
                .finalize_reason
                .ok_or_else(|| "missing V3RequestFinalizeReason".to_string())?;
            let cleanup_attempt = state
                .active_attempt_ordinal()
                .map(|_| attempt_cleanup_reason_for_finalize(finalize_reason));
            V3RequestExecutionTransitionPlan::Finalize {
                cleanup_attempt,
                finalize_reason,
            }
        }
    })
}

pub fn apply_request_execution_transition(
    _state: V3RequestExecutionState,
    plan: &V3RequestExecutionTransitionPlan,
) -> V3RequestExecutionState {
    match *plan {
        V3RequestExecutionTransitionPlan::PlanExecution => V3RequestExecutionState::Planned,
        V3RequestExecutionTransitionPlan::BeginAttempt { attempt_ordinal } => {
            V3RequestExecutionState::Attempting { attempt_ordinal }
        }
        V3RequestExecutionTransitionPlan::BufferResponse { attempt_ordinal } => {
            V3RequestExecutionState::Buffering { attempt_ordinal }
        }
        V3RequestExecutionTransitionPlan::CommitClientResponse { attempt_ordinal } => {
            V3RequestExecutionState::Committing { attempt_ordinal }
        }
        V3RequestExecutionTransitionPlan::RaiseAttemptError { attempt_ordinal } => {
            V3RequestExecutionState::ErrorEvaluating { attempt_ordinal }
        }
        V3RequestExecutionTransitionPlan::RetryOrReselect { next_state, .. } => next_state,
        V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
            finalize_reason, ..
        }
        | V3RequestExecutionTransitionPlan::HandoffToRelay {
            finalize_reason, ..
        }
        | V3RequestExecutionTransitionPlan::Finalize {
            finalize_reason, ..
        } => V3RequestExecutionState::Finalized {
            reason: finalize_reason,
        },
    }
}

pub fn attempt_cleanup_reason_for_finalize(
    reason: V3RequestFinalizeReason,
) -> V3AttemptCleanupReason {
    match reason {
        V3RequestFinalizeReason::ClientCommit => V3AttemptCleanupReason::ClientCommit,
        V3RequestFinalizeReason::QualifiedFinalHttpProjection
        | V3RequestFinalizeReason::UnqualifiedTerminal => {
            V3AttemptCleanupReason::TerminalClientError
        }
        V3RequestFinalizeReason::Cancel => V3AttemptCleanupReason::Cancel,
        V3RequestFinalizeReason::Disconnect => V3AttemptCleanupReason::Disconnect,
    }
}

/// Pure classification of the Single Finalize Funnel reason from a completed
/// runtime outcome.
pub fn derive_request_finalize_reason(
    has_client_payload: bool,
    has_relay_handoff: bool,
    terminal_disposition: Option<&V3ProviderTerminalDisposition>,
    diagnostic_source: Option<&V3Error01SourceRaised>,
) -> V3RequestFinalizeReason {
    if has_client_payload {
        return V3RequestFinalizeReason::ClientCommit;
    }
    if has_relay_handoff {
        return V3RequestFinalizeReason::UnqualifiedTerminal;
    }
    if diagnostic_source
        .is_some_and(|source| source.source_kind == V3ErrorSourceKind::ClientDisconnect)
    {
        return V3RequestFinalizeReason::Disconnect;
    }
    match terminal_disposition {
        Some(
            V3ProviderTerminalDisposition::ProjectExternalHttp(_)
            | V3ProviderTerminalDisposition::ExternalHttp(_),
        ) => V3RequestFinalizeReason::QualifiedFinalHttpProjection,
        Some(V3ProviderTerminalDisposition::NoResponse) | None => {
            V3RequestFinalizeReason::UnqualifiedTerminal
        }
    }
}

/// Thin runtime skeleton driver that binds `V3RequestExecutionState` to
/// `V3MetadataCenterControl` and guarantees a Single Finalize Funnel (including
/// deterministic `Drop` cleanup on async task cancellation).
#[derive(Debug)]
pub struct V3RequestExecutionDriver {
    state: V3RequestExecutionState,
    control: V3MetadataCenterControl,
    next_attempt_ordinal: u32,
    attempt_cleanups: Vec<V3AttemptCleanupReceipt>,
    finalize_receipt: Option<V3RequestFinalizeReceipt>,
}

impl V3RequestExecutionDriver {
    pub fn start(
        request_id: impl Into<String>,
        invocation_id: impl Into<String>,
        origin_kind: V3RequestOriginKind,
    ) -> Result<Self, OperationRunnerError> {
        let request_id = request_id.into();
        let invocation_id = invocation_id.into();
        let request_id = if request_id.is_empty() {
            "v3-request".to_string()
        } else {
            request_id
        };
        let invocation_id = if invocation_id.is_empty() {
            "v3-invocation".to_string()
        } else {
            invocation_id
        };
        let origin = V3RequestOrigin::new(request_id, invocation_id, origin_kind)?;
        let control = match origin_kind {
            V3RequestOriginKind::ClientEntry => V3MetadataCenterControl::begin_client_entry(origin)?,
            V3RequestOriginKind::Retry | V3RequestOriginKind::InternalFollowup => {
                V3MetadataCenterControl::reenter(
                    origin,
                    [
                        super::lifecycle::V3RequestScopedResource::RequestInverseContext,
                        super::lifecycle::V3RequestScopedResource::ExplicitHistoryPairing,
                        super::lifecycle::V3RequestScopedResource::ExecutionMode,
                    ],
                )?
            }
        };
        Ok(Self {
            state: V3RequestExecutionState::Ingress,
            control,
            next_attempt_ordinal: 1,
            attempt_cleanups: Vec::new(),
            finalize_receipt: None,
        })
    }

    pub fn state(&self) -> V3RequestExecutionState {
        self.state
    }

    pub fn attempt_cleanups(&self) -> &[V3AttemptCleanupReceipt] {
        &self.attempt_cleanups
    }

    pub fn finalize_receipt(&self) -> Option<&V3RequestFinalizeReceipt> {
        self.finalize_receipt.as_ref()
    }

    pub fn mark_planned(&mut self) -> Result<(), OperationRunnerError> {
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::PlanExecution,
            &V3RequestExecutionOpContext::default(),
        )
        .map_err(OperationRunnerError::new)?;
        self.control.set_execution_mode();
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(())
    }

    pub fn begin_attempt(
        &mut self,
        attempt_id: impl Into<String>,
    ) -> Result<u32, OperationRunnerError> {
        let ctx = V3RequestExecutionOpContext {
            next_attempt_ordinal: Some(self.next_attempt_ordinal),
            ..V3RequestExecutionOpContext::default()
        };
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::BeginAttempt,
            &ctx,
        )
        .map_err(OperationRunnerError::new)?;
        let V3RequestExecutionTransitionPlan::BeginAttempt { attempt_ordinal } = plan else {
            return Err(OperationRunnerError::new("unexpected begin-attempt plan"));
        };
        self.control.begin_attempt(attempt_id)?;
        self.next_attempt_ordinal = attempt_ordinal.saturating_add(1);
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(attempt_ordinal)
    }

    pub fn mark_buffering(&mut self) -> Result<(), OperationRunnerError> {
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::BufferResponse,
            &V3RequestExecutionOpContext::default(),
        )
        .map_err(OperationRunnerError::new)?;
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(())
    }

    pub fn mark_committing(&mut self) -> Result<(), OperationRunnerError> {
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::CommitClientResponse,
            &V3RequestExecutionOpContext::default(),
        )
        .map_err(OperationRunnerError::new)?;
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(())
    }

    pub fn raise_attempt_error(&mut self) -> Result<(), OperationRunnerError> {
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::RaiseAttemptError,
            &V3RequestExecutionOpContext::default(),
        )
        .map_err(OperationRunnerError::new)?;
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(())
    }

    pub fn apply_error_decision(
        &mut self,
        action: V3Error05ExecutionAction,
        terminal_finalize_reason: Option<V3RequestFinalizeReason>,
    ) -> Result<V3RequestExecutionTransitionPlan, OperationRunnerError> {
        let ctx = V3RequestExecutionOpContext {
            error_action: Some(action),
            finalize_reason: terminal_finalize_reason,
            next_attempt_ordinal: None,
        };
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::ApplyErrorDecision,
            &ctx,
        )
        .map_err(OperationRunnerError::new)?;
        match plan {
            V3RequestExecutionTransitionPlan::RetryOrReselect { cleanup_reason, .. } => {
                let receipt = self.control.cleanup_attempt(cleanup_reason)?;
                self.attempt_cleanups.push(receipt);
                self.state = apply_request_execution_transition(self.state, &plan);
            }
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            } => {
                let cleanup = self.control.cleanup_attempt(cleanup_reason)?;
                self.attempt_cleanups.push(cleanup);
                let finalized = self.control.finalize(finalize_reason)?;
                self.finalize_receipt = Some(finalized);
                self.state = apply_request_execution_transition(self.state, &plan);
            }
            _ => {}
        }
        Ok(plan)
    }

    pub fn enter_attempt_cycle(
        &mut self,
        attempt_id: impl Into<String>,
    ) -> Result<u32, OperationRunnerError> {
        if matches!(self.state, V3RequestExecutionState::Ingress) {
            self.mark_planned()?;
        }
        if self.state.active_attempt_ordinal().is_some() {
            let receipt = self
                .control
                .cleanup_attempt(V3AttemptCleanupReason::RetryLaunch)?;
            self.attempt_cleanups.push(receipt);
            self.state = V3RequestExecutionState::Planned;
        }
        self.begin_attempt(attempt_id)
    }

    pub fn resolve_attempt_error(
        &mut self,
        action: &V3Error05ExecutionAction,
        has_external_http_witness: bool,
    ) -> Result<V3RequestErrorStepDirective, OperationRunnerError> {
        if matches!(
            self.state,
            V3RequestExecutionState::Ingress | V3RequestExecutionState::Planned
        ) {
            let attempt_id = format!("attempt-{}", self.next_attempt_ordinal);
            self.enter_attempt_cycle(attempt_id)?;
        }
        if matches!(
            self.state,
            V3RequestExecutionState::Attempting { .. } | V3RequestExecutionState::Buffering { .. }
        ) {
            self.raise_attempt_error()?;
        }
        let (directive, plan) =
            evaluate_request_error_step(self.state, action, has_external_http_witness)
                .map_err(OperationRunnerError::new)?;
        match plan {
            V3RequestExecutionTransitionPlan::RetryOrReselect { cleanup_reason, .. } => {
                let receipt = self.control.cleanup_attempt(cleanup_reason)?;
                self.attempt_cleanups.push(receipt);
                self.state = apply_request_execution_transition(self.state, &plan);
            }
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            } => {
                let cleanup = self.control.cleanup_attempt(cleanup_reason)?;
                self.attempt_cleanups.push(cleanup);
                let finalized = self.control.finalize(finalize_reason)?;
                self.finalize_receipt = Some(finalized);
                self.state = apply_request_execution_transition(self.state, &plan);
            }
            _ => {}
        }
        Ok(directive)
    }

    /// Single Finalize Funnel: releases any active attempt resources first and
    /// then finalizes request-scoped resources once.
    pub fn finalize(
        &mut self,
        reason: V3RequestFinalizeReason,
    ) -> Result<V3RequestFinalizeReceipt, OperationRunnerError> {
        if let Some(existing) = &self.finalize_receipt {
            return Ok(existing.clone());
        }
        let ctx = V3RequestExecutionOpContext {
            finalize_reason: Some(reason),
            ..V3RequestExecutionOpContext::default()
        };
        let plan = evaluate_request_execution_transition(
            self.state,
            V3RequestExecutionOp::Finalize,
            &ctx,
        )
        .map_err(OperationRunnerError::new)?;
        if let V3RequestExecutionTransitionPlan::Finalize {
            cleanup_attempt: Some(cleanup_reason),
            ..
        } = plan
        {
            let cleanup = self.control.cleanup_attempt(cleanup_reason)?;
            self.attempt_cleanups.push(cleanup);
        }
        let receipt = self.control.finalize(reason)?;
        self.finalize_receipt = Some(receipt.clone());
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(receipt)
    }
}

impl Drop for V3RequestExecutionDriver {
    fn drop(&mut self) {
        if !self.state.is_finalized() {
            let _ = self.finalize(V3RequestFinalizeReason::Cancel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cannot_commit_without_buffering_or_begin_attempt_before_plan() {
        let ctx = V3RequestExecutionOpContext::default();
        assert!(evaluate_request_execution_transition(
            V3RequestExecutionState::Ingress,
            V3RequestExecutionOp::BeginAttempt,
            &ctx,
        )
        .is_err());
        assert!(evaluate_request_execution_transition(
            V3RequestExecutionState::Attempting { attempt_ordinal: 1 },
            V3RequestExecutionOp::CommitClientResponse,
            &ctx,
        )
        .is_err());
    }

    #[test]
    fn retry_reselect_cleans_up_attempt_before_second_attempt_and_finalizes_once() {
        let mut driver =
            V3RequestExecutionDriver::start("req-1", "inv-1", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.mark_planned().unwrap();
        assert_eq!(driver.begin_attempt("attempt-1").unwrap(), 1);
        driver.raise_attempt_error().unwrap();
        let plan = driver
            .apply_error_decision(V3Error05ExecutionAction::Reselect, None)
            .unwrap();
        assert_eq!(
            plan,
            V3RequestExecutionTransitionPlan::RetryOrReselect {
                cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
                next_state: V3RequestExecutionState::Planned,
            }
        );
        assert_eq!(driver.attempt_cleanups().len(), 1);
        assert_eq!(driver.state(), V3RequestExecutionState::Planned);

        assert_eq!(driver.begin_attempt("attempt-2").unwrap(), 2);
        driver.mark_buffering().unwrap();
        driver.mark_committing().unwrap();
        let receipt = driver
            .finalize(V3RequestFinalizeReason::ClientCommit)
            .unwrap();
        assert_eq!(receipt.reason, V3RequestFinalizeReason::ClientCommit);
        assert_eq!(driver.attempt_cleanups().len(), 2);
        assert!(driver.state().is_finalized());

        // Finalized state refuses all further transitions.
        assert!(evaluate_request_execution_transition(
            driver.state(),
            V3RequestExecutionOp::BeginAttempt,
            &V3RequestExecutionOpContext::default(),
        )
        .is_err());
    }

    #[test]
    fn early_finalize_from_active_attempt_cleans_up_attempt_and_request_resources() {
        let mut driver =
            V3RequestExecutionDriver::start("req-2", "inv-2", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.mark_planned().unwrap();
        driver.begin_attempt("attempt-1").unwrap();
        let receipt = driver
            .finalize(V3RequestFinalizeReason::Disconnect)
            .unwrap();
        assert_eq!(receipt.reason, V3RequestFinalizeReason::Disconnect);
        assert_eq!(driver.attempt_cleanups().len(), 1);
        assert_eq!(
            driver.attempt_cleanups()[0].reason,
            V3AttemptCleanupReason::Disconnect
        );
    }

    #[test]
    fn drop_finalizes_unsettled_driver_without_panic() {
        let mut driver =
            V3RequestExecutionDriver::start("req-3", "inv-3", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.mark_planned().unwrap();
        driver.begin_attempt("attempt-1").unwrap();
        drop(driver);
    }

    #[test]
    fn resolve_attempt_error_unifies_reevaluate_reselect_and_terminal_directives() {
        let mut driver =
            V3RequestExecutionDriver::start("req-4", "inv-4", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.enter_attempt_cycle("attempt-1").unwrap();
        let d1 = driver
            .resolve_attempt_error(&V3Error05ExecutionAction::ReevaluateTarget, false)
            .unwrap();
        assert_eq!(
            d1,
            V3RequestErrorStepDirective::ContinueNextAttempt {
                preserve_retry_selection: false,
                cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
            }
        );
        assert_eq!(driver.state(), V3RequestExecutionState::Planned);

        driver.enter_attempt_cycle("attempt-2").unwrap();
        let d2 = driver
            .resolve_attempt_error(&V3Error05ExecutionAction::Reselect, false)
            .unwrap();
        assert_eq!(
            d2,
            V3RequestErrorStepDirective::ContinueNextAttempt {
                preserve_retry_selection: true,
                cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
            }
        );

        driver.enter_attempt_cycle("attempt-3").unwrap();
        let d3 = driver
            .resolve_attempt_error(&V3Error05ExecutionAction::ProjectTerminal, true)
            .unwrap();
        assert_eq!(
            d3,
            V3RequestErrorStepDirective::TerminalProjectProvider {
                cleanup_reason: V3AttemptCleanupReason::TerminalClientError,
                finalize_reason: V3RequestFinalizeReason::QualifiedFinalHttpProjection,
            }
        );
        assert!(driver.state().is_finalized());
        assert_eq!(driver.attempt_cleanups().len(), 3);
    }
}

pub fn resolve_request_error_step(
    driver: Option<&mut V3RequestExecutionDriver>,
    action: &V3Error05ExecutionAction,
    has_external_http_witness: bool,
) -> Result<V3RequestErrorStepDirective, OperationRunnerError> {
    if let Some(driver) = driver {
        driver.resolve_attempt_error(action, has_external_http_witness)
    } else {
        evaluate_request_error_step(
            V3RequestExecutionState::ErrorEvaluating { attempt_ordinal: 1 },
            action,
            has_external_http_witness,
        )
        .map(|(directive, _)| directive)
        .map_err(OperationRunnerError::new)
    }
}
