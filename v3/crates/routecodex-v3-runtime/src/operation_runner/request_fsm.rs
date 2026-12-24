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
use super::table_fsm::TableFsmEnabledOp;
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

pub type V3RequestExecutionEnabledOp = TableFsmEnabledOp<V3RequestExecutionOp>;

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

type RequestErrorStep = Result<
    (
        V3RequestErrorStepDirective,
        V3RequestExecutionTransitionPlan,
    ),
    &'static str,
>;

fn request_error_step(
    action: Option<&V3Error05ExecutionAction>,
    qualified_http: bool,
    explicit_reason: Option<V3RequestFinalizeReason>,
) -> RequestErrorStep {
    use V3AttemptCleanupReason::{self as Cleanup, TerminalClientError};
    use V3Error05ExecutionAction as Action;
    use V3RequestErrorStepDirective as Directive;
    use V3RequestExecutionState::Planned;
    use V3RequestExecutionTransitionPlan as Plan;
    use V3RequestFinalizeReason::{self as Reason, QualifiedFinalHttpProjection};
    let action = action.ok_or("error decision requires a typed V3Error05ExecutionAction")?;
    let retry = |preserve_retry_selection, next_state| {
        let cleanup_reason = Cleanup::RetryLaunch;
        (
            Directive::ContinueNextAttempt {
                preserve_retry_selection,
                cleanup_reason,
            },
            Plan::RetryOrReselect {
                cleanup_reason,
                next_state,
            },
        )
    };
    let terminal =
        |directive: fn(Cleanup, Reason) -> Directive, cleanup_reason, finalize_reason| {
            (
                directive(cleanup_reason, finalize_reason),
                Plan::TerminalErrorFinalize {
                    cleanup_reason,
                    finalize_reason,
                },
            )
        };
    let project = |cleanup_reason, finalize_reason| Directive::TerminalProjectProvider {
        cleanup_reason,
        finalize_reason,
    };
    let reject = |cleanup_reason, finalize_reason| Directive::TerminalRejectNonProvider {
        cleanup_reason,
        finalize_reason,
    };
    let disconnect = |cleanup_reason, finalize_reason| Directive::TerminalClientDisconnect {
        cleanup_reason,
        finalize_reason,
    };
    // The low-level transition API accepts an already resolved reason.
    let explicit_or_unqualified = explicit_reason.unwrap_or(Reason::UnqualifiedTerminal);
    let disconnect_cleanup = Cleanup::Disconnect;
    let disconnect_reason = Reason::Disconnect;
    // @table:decisions object=RequestErrorStep module=runtime
    let rows = [
        (Action::Reselect, None, retry(true, Planned)),
        (
            Action::ClientDisconnected,
            None,
            terminal(disconnect, disconnect_cleanup, disconnect_reason),
        ),
        (
            Action::ProjectTerminal,
            Some(true),
            terminal(project, TerminalClientError, QualifiedFinalHttpProjection),
        ),
        (
            Action::ProjectTerminal,
            Some(false),
            terminal(project, TerminalClientError, explicit_or_unqualified),
        ),
        (
            Action::RejectNonProviderError,
            None,
            terminal(reject, TerminalClientError, explicit_or_unqualified),
        ),
    ];
    super::table_fsm::decide_one(
        &rows,
        |row| &row.0 == action && row.1.is_none_or(|required| required == qualified_http),
        |row| row.2,
    )
    .map_err(|e| match e {
        super::table_fsm::DecisionError::NoMatch => "missing request error decision",
        super::table_fsm::DecisionError::Ambiguous => "ambiguous request error decision",
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestStateTag {
    Ingress,
    Planned,
    Attempting,
    Buffering,
    ErrorEvaluating,
    Committing,
    Finalized,
}

impl V3RequestExecutionState {
    const fn state_tag(self) -> RequestStateTag {
        match self {
            Self::Ingress => RequestStateTag::Ingress,
            Self::Planned => RequestStateTag::Planned,
            Self::Attempting { .. } => RequestStateTag::Attempting,
            Self::Buffering { .. } => RequestStateTag::Buffering,
            Self::ErrorEvaluating { .. } => RequestStateTag::ErrorEvaluating,
            Self::Committing { .. } => RequestStateTag::Committing,
            Self::Finalized { .. } => RequestStateTag::Finalized,
        }
    }
}

const NON_COMMITTING_TAGS: &[RequestStateTag] = &[
    RequestStateTag::Ingress,
    RequestStateTag::Planned,
    RequestStateTag::Attempting,
    RequestStateTag::Buffering,
    RequestStateTag::ErrorEvaluating,
];

const NON_FINALIZED_TAGS: &[RequestStateTag] = &[
    RequestStateTag::Ingress,
    RequestStateTag::Planned,
    RequestStateTag::Attempting,
    RequestStateTag::Buffering,
    RequestStateTag::ErrorEvaluating,
    RequestStateTag::Committing,
];

const REQUEST_EXECUTION_OPS: &[V3RequestExecutionOp] = &[
    V3RequestExecutionOp::PlanExecution,
    V3RequestExecutionOp::BeginAttempt,
    V3RequestExecutionOp::BufferResponse,
    V3RequestExecutionOp::CommitClientResponse,
    V3RequestExecutionOp::RaiseAttemptError,
    V3RequestExecutionOp::ApplyErrorDecision,
    V3RequestExecutionOp::HandoffToRelay,
    V3RequestExecutionOp::Finalize,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestContextRequirement {
    None,
    ErrorStep,
    ExplicitFinalizeReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestPlanTemplate {
    PlanExecution,
    BeginAttempt,
    BufferResponse,
    CommitClientResponse,
    RaiseAttemptError,
    ErrorStep,
    HandoffToRelay,
    Finalize,
}

type RequestExecutionTransitionRow = (
    V3RequestExecutionOp,
    &'static [RequestStateTag],
    Option<&'static str>,
    &'static str,
    RequestContextRequirement,
    RequestPlanTemplate,
);

// @table:decisions object=RequestExecutionTransition module=runtime
const REQUEST_EXECUTION_TRANSITION_TABLE: &[RequestExecutionTransitionRow] = &[
    (
        V3RequestExecutionOp::PlanExecution,
        &[RequestStateTag::Ingress, RequestStateTag::Planned],
        None,
        "cannot re-plan while an attempt is active",
        RequestContextRequirement::None,
        RequestPlanTemplate::PlanExecution,
    ),
    (
        V3RequestExecutionOp::BeginAttempt,
        &[RequestStateTag::Planned],
        Some("execution plan is required before starting an attempt"),
        "active attempt must be cleaned up before starting the next attempt",
        RequestContextRequirement::None,
        RequestPlanTemplate::BeginAttempt,
    ),
    (
        V3RequestExecutionOp::BufferResponse,
        &[RequestStateTag::Attempting],
        None,
        "response buffering requires an active dispatched attempt",
        RequestContextRequirement::None,
        RequestPlanTemplate::BufferResponse,
    ),
    (
        V3RequestExecutionOp::CommitClientResponse,
        &[RequestStateTag::Buffering],
        None,
        "client response commit requires a validated buffered attempt",
        RequestContextRequirement::None,
        RequestPlanTemplate::CommitClientResponse,
    ),
    (
        V3RequestExecutionOp::RaiseAttemptError,
        &[RequestStateTag::Attempting, RequestStateTag::Buffering],
        None,
        "attempt error requires an active attempt",
        RequestContextRequirement::None,
        RequestPlanTemplate::RaiseAttemptError,
    ),
    (
        V3RequestExecutionOp::ApplyErrorDecision,
        &[RequestStateTag::ErrorEvaluating],
        None,
        "error decision is only valid while evaluating an attempt error",
        RequestContextRequirement::ErrorStep,
        RequestPlanTemplate::ErrorStep,
    ),
    (
        V3RequestExecutionOp::HandoffToRelay,
        NON_COMMITTING_TAGS,
        None,
        "cannot hand off to relay after client response commit has begun",
        RequestContextRequirement::None,
        RequestPlanTemplate::HandoffToRelay,
    ),
    (
        V3RequestExecutionOp::Finalize,
        NON_FINALIZED_TAGS,
        None,
        "request execution is already finalized",
        RequestContextRequirement::ExplicitFinalizeReason,
        RequestPlanTemplate::Finalize,
    ),
];

// @table:decisions object=FinalizeAttemptCleanup module=runtime
const FINALIZE_ATTEMPT_CLEANUP_TABLE: &[(V3RequestFinalizeReason, V3AttemptCleanupReason)] = &[
    (
        V3RequestFinalizeReason::ClientCommit,
        V3AttemptCleanupReason::ClientCommit,
    ),
    (
        V3RequestFinalizeReason::QualifiedFinalHttpProjection,
        V3AttemptCleanupReason::TerminalClientError,
    ),
    (
        V3RequestFinalizeReason::UnqualifiedTerminal,
        V3AttemptCleanupReason::TerminalClientError,
    ),
    (
        V3RequestFinalizeReason::Cancel,
        V3AttemptCleanupReason::Cancel,
    ),
    (
        V3RequestFinalizeReason::Disconnect,
        V3AttemptCleanupReason::Disconnect,
    ),
];

type FinalizeCleanupRow = (V3RequestFinalizeReason, V3AttemptCleanupReason);
type RequestErrorStepFn = fn(
    Option<&V3Error05ExecutionAction>,
    bool,
    Option<V3RequestFinalizeReason>,
) -> RequestErrorStep;

struct RequestExecutionPolicyColdTable {
    transition_rules: &'static [RequestExecutionTransitionRow],
    error_step_fn: RequestErrorStepFn,
    cleanup_rules: &'static [FinalizeCleanupRow],
}

const DEFAULT_REQUEST_EXECUTION_COLD_TABLE: RequestExecutionPolicyColdTable =
    RequestExecutionPolicyColdTable {
        transition_rules: REQUEST_EXECUTION_TRANSITION_TABLE,
        error_step_fn: request_error_step,
        cleanup_rules: FINALIZE_ATTEMPT_CLEANUP_TABLE,
    };

#[derive(Clone)]
struct RequestExecutionPolicyHotInput {
    state: V3RequestExecutionState,
    op: V3RequestExecutionOp,
    error_action: Option<V3Error05ExecutionAction>,
    qualified_http: bool,
    finalize_reason: Option<V3RequestFinalizeReason>,
    next_attempt_ordinal: Option<u32>,
}

struct MatchedRequestExecutionRulePort {
    hot: RequestExecutionPolicyHotInput,
    template: RequestPlanTemplate,
    resolved_error_step: Option<(
        V3RequestErrorStepDirective,
        V3RequestExecutionTransitionPlan,
    )>,
}

struct RequestExecutionPolicyOutcome {
    directive: Option<V3RequestErrorStepDirective>,
    plan: V3RequestExecutionTransitionPlan,
}

const _: () = assert!(std::mem::size_of::<RequestExecutionPolicyHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<MatchedRequestExecutionRulePort>() <= 128);
const _: () = assert!(std::mem::size_of::<RequestExecutionPolicyOutcome>() <= 128);

fn chip_match_request_execution_rule(
    cold: &RequestExecutionPolicyColdTable,
    hot: RequestExecutionPolicyHotInput,
) -> Result<MatchedRequestExecutionRulePort, String> {
    if hot.state.is_finalized() {
        return Err("request execution is already finalized".to_string());
    }
    let &(_, allowed, ingress_deny, default_deny, req, template) =
        super::table_fsm::decide_one(cold.transition_rules, |row| row.0 == hot.op, |row| row)
            .map_err(|_| "missing request execution transition rule".to_string())?;
    let tag = hot.state.state_tag();
    if !allowed.contains(&tag) {
        let reason = match (tag, ingress_deny) {
            (RequestStateTag::Ingress, Some(reason)) => reason,
            _ => default_deny,
        };
        return Err(reason.to_string());
    }
    let resolved_error_step = match req {
        RequestContextRequirement::None => None,
        RequestContextRequirement::ErrorStep => Some(
            (cold.error_step_fn)(
                hot.error_action.as_ref(),
                hot.qualified_http,
                hot.finalize_reason,
            )
            .map_err(str::to_owned)?,
        ),
        RequestContextRequirement::ExplicitFinalizeReason => {
            if hot.finalize_reason.is_none() {
                return Err("finalize requires an explicit V3RequestFinalizeReason".to_string());
            }
            None
        }
    };
    Ok(MatchedRequestExecutionRulePort {
        hot,
        template,
        resolved_error_step,
    })
}

fn chip_project_request_execution_plan(
    cold: &RequestExecutionPolicyColdTable,
    MatchedRequestExecutionRulePort {
        hot,
        template,
        resolved_error_step,
    }: MatchedRequestExecutionRulePort,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let active = hot.state.active_attempt_ordinal();
    let (directive, plan) = match template {
        RequestPlanTemplate::PlanExecution => {
            (None, V3RequestExecutionTransitionPlan::PlanExecution)
        }
        RequestPlanTemplate::BeginAttempt => (
            None,
            V3RequestExecutionTransitionPlan::BeginAttempt {
                attempt_ordinal: hot.next_attempt_ordinal.unwrap_or(1).max(1),
            },
        ),
        RequestPlanTemplate::BufferResponse => (
            None,
            V3RequestExecutionTransitionPlan::BufferResponse {
                attempt_ordinal: active.unwrap_or(1),
            },
        ),
        RequestPlanTemplate::CommitClientResponse => (
            None,
            V3RequestExecutionTransitionPlan::CommitClientResponse {
                attempt_ordinal: active.unwrap_or(1),
            },
        ),
        RequestPlanTemplate::RaiseAttemptError => (
            None,
            V3RequestExecutionTransitionPlan::RaiseAttemptError {
                attempt_ordinal: active.unwrap_or(1),
            },
        ),
        RequestPlanTemplate::ErrorStep => {
            let (d, p) = resolved_error_step
                .ok_or_else(|| "missing guarded request error step".to_string())?;
            (Some(d), p)
        }
        RequestPlanTemplate::HandoffToRelay => (
            None,
            V3RequestExecutionTransitionPlan::HandoffToRelay {
                cleanup_attempt: active.map(|_| V3AttemptCleanupReason::RetryLaunch),
                finalize_reason: hot
                    .finalize_reason
                    .unwrap_or(V3RequestFinalizeReason::UnqualifiedTerminal),
            },
        ),
        RequestPlanTemplate::Finalize => {
            let finalize_reason = hot.finalize_reason.ok_or_else(|| {
                "finalize requires an explicit V3RequestFinalizeReason".to_string()
            })?;
            let cleanup_reason = super::table_fsm::decide_one(
                cold.cleanup_rules,
                |(r, _)| *r == finalize_reason,
                |(_, c)| *c,
            )
            .map_err(|_| "missing finalize cleanup rule".to_string())?;
            (
                None,
                V3RequestExecutionTransitionPlan::Finalize {
                    cleanup_attempt: active.map(|_| cleanup_reason),
                    finalize_reason,
                },
            )
        }
    };
    Ok(RequestExecutionPolicyOutcome { directive, plan })
}

#[appsdk_chip_compiler::compile_chips(typed)]
fn request_execution_policy_circuit() -> impl pipeline_runtime::ontology::CompositeChip<
    RequestExecutionPolicyColdTable,
    RequestExecutionPolicyHotInput,
    RequestExecutionPolicyOutcome,
> {
    pipeline_runtime::ontology::StaticChain::bind_chips(
        "v3.operation_runner.policy.request_execution",
        "request-execution-context",
        "request-execution-plan",
        [
            pipeline_runtime::ontology::Chip::new(
                "match_request_execution_rule",
                "request-execution-context",
                "matched-request-execution-rule",
                pipeline_runtime::ontology::Effect::Pure,
                chip_match_request_execution_rule,
            ),
            pipeline_runtime::ontology::Chip::new(
                "project_request_execution_plan",
                "matched-request-execution-rule",
                "request-execution-plan",
                pipeline_runtime::ontology::Effect::Pure,
                chip_project_request_execution_plan,
            ),
        ],
    )
}

pub(crate) fn request_execution_policy_chain_descriptor() -> serde_json::Value {
    use pipeline_runtime::ontology::CompositeChip;
    routecodex_v3_config::ontology::describe_chip_inspection(
        &request_execution_policy_circuit().inspect(),
    )
}

pub fn evaluate_request_error_step(
    state: V3RequestExecutionState,
    action: &V3Error05ExecutionAction,
    has_external_http_witness: bool,
) -> Result<
    (
        V3RequestErrorStepDirective,
        V3RequestExecutionTransitionPlan,
    ),
    String,
> {
    use pipeline_runtime::ontology::CompositeChip;
    let hot = RequestExecutionPolicyHotInput {
        state,
        op: V3RequestExecutionOp::ApplyErrorDecision,
        error_action: Some(action.clone()),
        qualified_http: has_external_http_witness,
        finalize_reason: None,
        next_attempt_ordinal: None,
    };
    let out = request_execution_policy_circuit().run(&DEFAULT_REQUEST_EXECUTION_COLD_TABLE, hot)?;
    let directive = out
        .directive
        .ok_or_else(|| "missing request error directive".to_string())?;
    Ok((directive, out.plan))
}

pub fn enabled_request_execution_operations(
    state: V3RequestExecutionState,
    ctx: &V3RequestExecutionOpContext,
) -> Vec<V3RequestExecutionEnabledOp> {
    REQUEST_EXECUTION_OPS
        .iter()
        .map(
            |&op| match evaluate_request_execution_transition(state, op, ctx) {
                Ok(_) => TableFsmEnabledOp {
                    op,
                    enabled: true,
                    reason: None,
                },
                Err(reason) => TableFsmEnabledOp {
                    op,
                    enabled: false,
                    reason: Some(reason),
                },
            },
        )
        .collect()
}

pub fn evaluate_request_execution_transition(
    state: V3RequestExecutionState,
    op: V3RequestExecutionOp,
    ctx: &V3RequestExecutionOpContext,
) -> Result<V3RequestExecutionTransitionPlan, String> {
    use pipeline_runtime::ontology::CompositeChip;
    let hot = RequestExecutionPolicyHotInput {
        state,
        op,
        error_action: ctx.error_action.clone(),
        qualified_http: false,
        finalize_reason: ctx.finalize_reason,
        next_attempt_ordinal: ctx.next_attempt_ordinal,
    };
    request_execution_policy_circuit()
        .run(&DEFAULT_REQUEST_EXECUTION_COLD_TABLE, hot)
        .map(|out| out.plan)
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
    super::table_fsm::decide_one(
        FINALIZE_ATTEMPT_CLEANUP_TABLE,
        |(r, _)| *r == reason,
        |(_, c)| *c,
    )
    .expect("closed finalize cleanup table covers all V3RequestFinalizeReason variants")
}

/// Pure classification of the Single Finalize Funnel reason from a completed
/// runtime outcome.
pub fn derive_request_finalize_reason(
    has_client_payload: bool,
    has_relay_handoff: bool,
    terminal_disposition: Option<&V3ProviderTerminalDisposition>,
    diagnostic_source: Option<&V3Error01SourceRaised>,
) -> V3RequestFinalizeReason {
    use V3RequestFinalizeReason as Reason;
    let disconnect = diagnostic_source
        .is_some_and(|source| source.source_kind == V3ErrorSourceKind::ClientDisconnect);
    let qualified = matches!(
        terminal_disposition,
        Some(V3ProviderTerminalDisposition::ProjectExternalHttp(_))
    );
    // @table:decisions object=RequestFinalizeReason module=runtime
    let precedence = [
        (has_client_payload, Reason::ClientCommit),
        (has_relay_handoff, Reason::UnqualifiedTerminal),
        (disconnect, Reason::Disconnect),
        (qualified, Reason::QualifiedFinalHttpProjection),
        (true, Reason::UnqualifiedTerminal),
    ];
    super::table_fsm::ordered(&precedence, |row| row.0)
        .expect("complete request finalization priority")
        .1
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
            V3RequestOriginKind::ClientEntry => {
                V3MetadataCenterControl::begin_client_entry(origin)?
            }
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
        self.execute_error_plan(plan)?;
        Ok(plan)
    }

    fn execute_error_plan(
        &mut self,
        plan: V3RequestExecutionTransitionPlan,
    ) -> Result<(), OperationRunnerError> {
        let (cleanup_reason, finalize_reason) = match plan {
            V3RequestExecutionTransitionPlan::RetryOrReselect { cleanup_reason, .. } => {
                (cleanup_reason, None)
            }
            V3RequestExecutionTransitionPlan::TerminalErrorFinalize {
                cleanup_reason,
                finalize_reason,
            } => (cleanup_reason, Some(finalize_reason)),
            _ => return Err(OperationRunnerError::new("unexpected request error plan")),
        };
        self.control.settle_attempt_error()?;
        self.attempt_cleanups
            .push(self.control.cleanup_attempt(cleanup_reason)?);
        if let Some(reason) = finalize_reason {
            self.finalize_receipt = Some(self.control.finalize(reason)?);
        }
        self.state = apply_request_execution_transition(self.state, &plan);
        Ok(())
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
            let reset = V3RequestExecutionTransitionPlan::RetryOrReselect {
                cleanup_reason: V3AttemptCleanupReason::RetryLaunch,
                next_state: V3RequestExecutionState::Planned,
            };
            self.state = apply_request_execution_transition(self.state, &reset);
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
        self.execute_error_plan(plan)?;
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
        let plan =
            evaluate_request_execution_transition(self.state, V3RequestExecutionOp::Finalize, &ctx)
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
    fn terminal_error_actions_bind_the_directive_cleanup_and_final_state() {
        use V3AttemptCleanupReason as Cleanup;
        use V3Error05ExecutionAction as Action;
        use V3RequestErrorStepDirective as Directive;
        use V3RequestFinalizeReason as Reason;
        for (action, qualified, expected) in [
            (
                Action::ProjectTerminal,
                false,
                Directive::TerminalProjectProvider {
                    cleanup_reason: Cleanup::TerminalClientError,
                    finalize_reason: Reason::UnqualifiedTerminal,
                },
            ),
            (
                Action::RejectNonProviderError,
                true,
                Directive::TerminalRejectNonProvider {
                    cleanup_reason: Cleanup::TerminalClientError,
                    finalize_reason: Reason::UnqualifiedTerminal,
                },
            ),
            (
                Action::ClientDisconnected,
                true,
                Directive::TerminalClientDisconnect {
                    cleanup_reason: Cleanup::Disconnect,
                    finalize_reason: Reason::Disconnect,
                },
            ),
        ] {
            let mut driver =
                V3RequestExecutionDriver::start("req", "inv", V3RequestOriginKind::ClientEntry)
                    .unwrap();
            let directive = driver.resolve_attempt_error(&action, qualified).unwrap();
            assert_eq!(directive, expected);
            let reason = match expected {
                Directive::TerminalClientDisconnect {
                    finalize_reason, ..
                }
                | Directive::TerminalProjectProvider {
                    finalize_reason, ..
                }
                | Directive::TerminalRejectNonProvider {
                    finalize_reason, ..
                } => finalize_reason,
                Directive::ContinueNextAttempt { .. } => unreachable!(),
            };
            assert_eq!(driver.finalize_receipt().unwrap().reason, reason);
            assert_eq!(
                driver.state(),
                V3RequestExecutionState::Finalized { reason }
            );
            assert_eq!(driver.attempt_cleanups().len(), 1);
            assert_eq!(
                driver.attempt_cleanups()[0].reason,
                attempt_cleanup_reason_for_finalize(reason)
            );
            assert!(driver.resolve_attempt_error(&action, qualified).is_err());
            assert_eq!(driver.attempt_cleanups().len(), 1);
        }
    }

    #[test]
    fn direct_terminal_receipt_propagates_cleanup_failure_and_finalizes_success_once() {
        use crate::kernel_protocol_api::{direct_runtime_helpers_stream, finalize_direct_runtime_output};
        let output = || {
            let source = routecodex_v3_error::build_v3_error_01_source_raised(
                V3ErrorSourceKind::InvalidRequest,
                "V3Server03HttpRequestRaw",
                "invalid",
                "invalid",
            );
            direct_runtime_helpers_stream::error_output(
                source,
                vec![],
                &crate::hooks_api::register_responses_direct_hooks(),
            )
        };
        let mut driver =
            V3RequestExecutionDriver::start("req", "inv", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.enter_attempt_cycle("attempt").unwrap();
        driver
            .control
            .cleanup_attempt(V3AttemptCleanupReason::Cancel)
            .unwrap();
        let fault = finalize_direct_runtime_output(&mut driver, output());
        assert!(fault
            .diagnostic_source
            .as_ref()
            .unwrap()
            .message
            .contains("attempt cleanup requires an active attempt"));
        assert_eq!(fault.diagnostic_cause.unwrap().code, "invalid");
        assert_eq!(
            fault.terminal_disposition,
            Some(V3ProviderTerminalDisposition::NoResponse)
        );

        let mut driver =
            V3RequestExecutionDriver::start("req2", "inv2", V3RequestOriginKind::ClientEntry)
                .unwrap();
        driver.enter_attempt_cycle("attempt").unwrap();
        driver.mark_buffering().unwrap();
        driver.mark_committing().unwrap();
        let mut success = output();
        success.error_chain = None;
        success.diagnostic_source = None;
        success.client_payload.status = 200;
        success.client_payload.body =
            crate::nodes::V3ClientBody::Json(serde_json::json!({"ok":true}));
        let success = finalize_direct_runtime_output(&mut driver, success);
        let success = finalize_direct_runtime_output(&mut driver, success);
        assert_eq!(success.client_payload.status, 200);
        assert_eq!(
            driver.finalize_receipt().unwrap().reason,
            V3RequestFinalizeReason::ClientCommit
        );
        assert_eq!(driver.attempt_cleanups().len(), 1);
    }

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
    fn resolve_attempt_error_unifies_reselect_and_terminal_directives() {
        let mut driver =
            V3RequestExecutionDriver::start("req-4", "inv-4", V3RequestOriginKind::ClientEntry)
                .unwrap();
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
        assert_eq!(driver.attempt_cleanups().len(), 2);

        let descriptor = request_execution_policy_chain_descriptor();
        assert_eq!(
            descriptor["id"],
            "v3.operation_runner.policy.request_execution"
        );
        assert_eq!(descriptor["chips"].as_array().unwrap().len(), 2);
        assert_eq!(descriptor["execution"].as_array().unwrap().len(), 2);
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
