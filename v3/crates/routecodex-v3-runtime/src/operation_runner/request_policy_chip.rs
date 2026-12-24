// @chip:circuit-pure
//! Pure zero-branch policy circuit (`v3.operation_runner.policy.request_execution`)
//! backed by `@table:decisions`, shared `L0` ordered-rule lookup
//! (`routecodex.v3.l0.match_ordered_rule`), and AppSDK combinational operators.

use super::lifecycle::{V3AttemptCleanupReason, V3RequestFinalizeReason};
use super::request_fsm::{
    request_error_step, RequestStateTag, V3RequestErrorStepDirective, V3RequestExecutionEnabledOp,
    V3RequestExecutionOp, V3RequestExecutionOpContext, V3RequestExecutionState,
    V3RequestExecutionTransitionPlan,
};
use super::table_fsm::l0_chips::{
    l0_match_ordered_rule, V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use super::table_fsm::{decide_one, TableFsmEnabledOp};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{arith, cmp, logic, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_error::V3Error05ExecutionAction;
use serde_json::Value;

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
pub(crate) enum RequestPlanTemplate {
    PlanExecution,
    BeginAttempt,
    BufferResponse,
    CommitClientResponse,
    RaiseAttemptError,
    ErrorStep,
    HandoffToRelay,
    Finalize,
}

pub(crate) type RequestExecutionTransitionRow = (
    V3RequestExecutionOp,
    &'static [RequestStateTag],
    Option<&'static str>,
    &'static str,
    RequestPlanTemplate,
);

// @table:decisions object=RequestExecutionTransition module=runtime
const REQUEST_EXECUTION_TRANSITION_TABLE: &[RequestExecutionTransitionRow] = &[
    (
        V3RequestExecutionOp::PlanExecution,
        &[RequestStateTag::Ingress, RequestStateTag::Planned],
        None,
        "cannot re-plan while an attempt is active",
        RequestPlanTemplate::PlanExecution,
    ),
    (
        V3RequestExecutionOp::BeginAttempt,
        &[RequestStateTag::Planned],
        Some("execution plan is required before starting an attempt"),
        "active attempt must be cleaned up before starting the next attempt",
        RequestPlanTemplate::BeginAttempt,
    ),
    (
        V3RequestExecutionOp::BufferResponse,
        &[RequestStateTag::Attempting],
        None,
        "response buffering requires an active dispatched attempt",
        RequestPlanTemplate::BufferResponse,
    ),
    (
        V3RequestExecutionOp::CommitClientResponse,
        &[RequestStateTag::Buffering],
        None,
        "client response commit requires a validated buffered attempt",
        RequestPlanTemplate::CommitClientResponse,
    ),
    (
        V3RequestExecutionOp::RaiseAttemptError,
        &[RequestStateTag::Attempting, RequestStateTag::Buffering],
        None,
        "attempt error requires an active attempt",
        RequestPlanTemplate::RaiseAttemptError,
    ),
    (
        V3RequestExecutionOp::ApplyErrorDecision,
        &[RequestStateTag::ErrorEvaluating],
        None,
        "error decision is only valid while evaluating an attempt error",
        RequestPlanTemplate::ErrorStep,
    ),
    (
        V3RequestExecutionOp::HandoffToRelay,
        NON_COMMITTING_TAGS,
        None,
        "cannot hand off to relay after client response commit has begun",
        RequestPlanTemplate::HandoffToRelay,
    ),
    (
        V3RequestExecutionOp::Finalize,
        NON_FINALIZED_TAGS,
        None,
        "request execution is already finalized",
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

pub(crate) struct RequestExecutionPolicyColdTable {
    transition_rules: &'static [RequestExecutionTransitionRow],
    cleanup_rules: &'static [FinalizeCleanupRow],
}

const DEFAULT_REQUEST_EXECUTION_COLD_TABLE: RequestExecutionPolicyColdTable =
    RequestExecutionPolicyColdTable {
        transition_rules: REQUEST_EXECUTION_TRANSITION_TABLE,
        cleanup_rules: FINALIZE_ATTEMPT_CLEANUP_TABLE,
    };

#[derive(Clone)]
pub(crate) struct RequestExecutionPolicyHotInput {
    state: V3RequestExecutionState,
    op: V3RequestExecutionOp,
    error_action: Option<V3Error05ExecutionAction>,
    qualified_http: bool,
    finalize_reason: Option<V3RequestFinalizeReason>,
    next_attempt_ordinal: Option<u32>,
}

impl V3L0OrderedRulePolicy<RequestExecutionPolicyHotInput, RequestExecutionTransitionRow>
    for RequestExecutionPolicyColdTable
{
    fn ordered_rules(&self) -> &'static [RequestExecutionTransitionRow] {
        self.transition_rules
    }

    fn rule_accepts(
        &self,
        rule: &RequestExecutionTransitionRow,
        hot: &RequestExecutionPolicyHotInput,
    ) -> bool {
        cmp::eq(rule.0, hot.op)
    }

    fn no_match_error(&self) -> &'static str {
        "missing request execution transition rule"
    }
}

type MatchedRequestExecutionRulePort =
    V3L0MatchedRulePort<RequestExecutionPolicyHotInput, RequestExecutionTransitionRow>;

pub(crate) struct RequestExecutionPolicyOutcome {
    directive: Option<V3RequestErrorStepDirective>,
    plan: V3RequestExecutionTransitionPlan,
}

const _: () = assert!(std::mem::size_of::<RequestExecutionPolicyHotInput>() <= 128);
const _: () = assert!(std::mem::size_of::<MatchedRequestExecutionRulePort>() <= 128);
const _: () = assert!(std::mem::size_of::<RequestExecutionPolicyOutcome>() <= 128);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestPlanProjectorKind {
    PlanExecution,
    BeginAttempt,
    BufferResponse,
    CommitClientResponse,
    RaiseAttemptError,
    ErrorStep,
    HandoffToRelay,
    Finalize,
}

fn project_plan_execution(
    _cold: &RequestExecutionPolicyColdTable,
    _hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::PlanExecution,
    })
}

fn project_begin_attempt(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let attempt_ordinal = arith::max_u32(mux::mux_opt(hot.next_attempt_ordinal, 1), 1);
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::BeginAttempt { attempt_ordinal },
    })
}

fn project_buffer_response(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let attempt_ordinal = mux::mux_opt(hot.state.active_attempt_ordinal(), 1);
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::BufferResponse { attempt_ordinal },
    })
}

fn project_commit_client_response(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let attempt_ordinal = mux::mux_opt(hot.state.active_attempt_ordinal(), 1);
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::CommitClientResponse { attempt_ordinal },
    })
}

fn project_raise_attempt_error(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let attempt_ordinal = mux::mux_opt(hot.state.active_attempt_ordinal(), 1);
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::RaiseAttemptError { attempt_ordinal },
    })
}

fn project_error_step(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let (directive, plan) = request_error_step(
        hot.error_action.as_ref(),
        hot.qualified_http,
        hot.finalize_reason,
    )
    .map_err(str::to_owned)?;
    Ok(RequestExecutionPolicyOutcome {
        directive: Some(directive),
        plan,
    })
}

fn project_handoff_to_relay(
    _cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let cleanup_attempt = hot
        .state
        .active_attempt_ordinal()
        .map(|_| V3AttemptCleanupReason::RetryLaunch);
    let finalize_reason = mux::mux_opt(
        hot.finalize_reason,
        V3RequestFinalizeReason::UnqualifiedTerminal,
    );
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::HandoffToRelay {
            cleanup_attempt,
            finalize_reason,
        },
    })
}

fn project_finalize(
    cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
) -> Result<RequestExecutionPolicyOutcome, String> {
    let finalize_reason = mux::require_some(
        hot.finalize_reason,
        "finalize requires an explicit V3RequestFinalizeReason",
    )
    .map_err(str::to_owned)?;
    let cleanup_reason = decide_one(
        cold.cleanup_rules,
        |(reason, _)| cmp::eq(*reason, finalize_reason),
        |(_, cleanup)| *cleanup,
    )
    .map_err(|_| "missing finalize cleanup rule".to_string())?;
    let cleanup_attempt = hot.state.active_attempt_ordinal().map(|_| cleanup_reason);
    Ok(RequestExecutionPolicyOutcome {
        directive: None,
        plan: V3RequestExecutionTransitionPlan::Finalize {
            cleanup_attempt,
            finalize_reason,
        },
    })
}

// @table:decisions object=RequestPlanProjection module=runtime
const REQUEST_PLAN_PROJECTOR_TABLE: &[(RequestPlanTemplate, RequestPlanProjectorKind)] = &[
    (
        RequestPlanTemplate::PlanExecution,
        RequestPlanProjectorKind::PlanExecution,
    ),
    (
        RequestPlanTemplate::BeginAttempt,
        RequestPlanProjectorKind::BeginAttempt,
    ),
    (
        RequestPlanTemplate::BufferResponse,
        RequestPlanProjectorKind::BufferResponse,
    ),
    (
        RequestPlanTemplate::CommitClientResponse,
        RequestPlanProjectorKind::CommitClientResponse,
    ),
    (
        RequestPlanTemplate::RaiseAttemptError,
        RequestPlanProjectorKind::RaiseAttemptError,
    ),
    (
        RequestPlanTemplate::ErrorStep,
        RequestPlanProjectorKind::ErrorStep,
    ),
    (
        RequestPlanTemplate::HandoffToRelay,
        RequestPlanProjectorKind::HandoffToRelay,
    ),
    (
        RequestPlanTemplate::Finalize,
        RequestPlanProjectorKind::Finalize,
    ),
];

fn project_request_plan(
    cold: &RequestExecutionPolicyColdTable,
    hot: &RequestExecutionPolicyHotInput,
    kind: RequestPlanProjectorKind,
) -> Result<RequestExecutionPolicyOutcome, String> {
    mux::mux2_lazy(
        cmp::eq(kind, RequestPlanProjectorKind::PlanExecution),
        (),
        |_| project_plan_execution(cold, hot),
        |_| {
            mux::mux2_lazy(
                cmp::eq(kind, RequestPlanProjectorKind::BeginAttempt),
                (),
                |_| project_begin_attempt(cold, hot),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, RequestPlanProjectorKind::BufferResponse),
                        (),
                        |_| project_buffer_response(cold, hot),
                        |_| {
                            mux::mux2_lazy(
                                cmp::eq(kind, RequestPlanProjectorKind::CommitClientResponse),
                                (),
                                |_| project_commit_client_response(cold, hot),
                                |_| {
                                    mux::mux2_lazy(
                                        cmp::eq(kind, RequestPlanProjectorKind::RaiseAttemptError),
                                        (),
                                        |_| project_raise_attempt_error(cold, hot),
                                        |_| {
                                            mux::mux2_lazy(
                                                cmp::eq(kind, RequestPlanProjectorKind::ErrorStep),
                                                (),
                                                |_| project_error_step(cold, hot),
                                                |_| {
                                                    mux::mux2_lazy(
                                                        cmp::eq(
                                                            kind,
                                                            RequestPlanProjectorKind::HandoffToRelay,
                                                        ),
                                                        (),
                                                        |_| project_handoff_to_relay(cold, hot),
                                                        |_| project_finalize(cold, hot),
                                                    )
                                                },
                                            )
                                        },
                                    )
                                },
                            )
                        },
                    )
                },
            )
        },
    )
}

fn chip_project_request_execution_plan(
    cold: &RequestExecutionPolicyColdTable,
    V3L0MatchedRulePort { hot, rule }: MatchedRequestExecutionRulePort,
) -> Result<RequestExecutionPolicyOutcome, String> {
    mux::require(
        logic::not(hot.state.is_finalized()),
        "request execution is already finalized",
    )
    .map_err(str::to_owned)?;
    let &(_, allowed, ingress_deny, default_deny, template) = rule;
    let tag = hot.state.state_tag();
    let deny_reason = mux::mux2(
        cmp::eq(tag, RequestStateTag::Ingress),
        mux::mux_opt(ingress_deny, default_deny),
        default_deny,
    );
    mux::require(allowed.contains(&tag), deny_reason).map_err(str::to_owned)?;
    let projector = decide_one(
        REQUEST_PLAN_PROJECTOR_TABLE,
        |(candidate, _)| cmp::eq(*candidate, template),
        |(_, kind)| *kind,
    )
    .map_err(|_| "missing request plan projector".to_string())?;
    project_request_plan(cold, &hot, projector)
}

#[compile_chips(typed)]
#[rustfmt::skip]
fn request_execution_policy_circuit() -> impl CompositeChip<RequestExecutionPolicyColdTable, RequestExecutionPolicyHotInput, RequestExecutionPolicyOutcome> {
    StaticChain::bind_chips(
        "v3.operation_runner.policy.request_execution",
        "request-execution-context",
        "request-execution-plan",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "request-execution-context",
                "matched-request-execution-rule",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "project_request_execution_plan",
                "matched-request-execution-rule",
                "request-execution-plan",
                Effect::Pure,
                chip_project_request_execution_plan,
            ),
        ],
    )
}

pub(crate) fn request_execution_policy_chain_descriptor() -> Value {
    describe_chip_inspection(&request_execution_policy_circuit().inspect())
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
    let hot = RequestExecutionPolicyHotInput {
        state,
        op: V3RequestExecutionOp::ApplyErrorDecision,
        error_action: Some(action.clone()),
        qualified_http: has_external_http_witness,
        finalize_reason: None,
        next_attempt_ordinal: None,
    };
    let out = request_execution_policy_circuit().run(&DEFAULT_REQUEST_EXECUTION_COLD_TABLE, hot)?;
    let directive = mux::require_some(out.directive, "missing request error directive")
        .map_err(str::to_owned)?;
    Ok((directive, out.plan))
}

pub fn evaluate_request_execution_transition(
    state: V3RequestExecutionState,
    op: V3RequestExecutionOp,
    ctx: &V3RequestExecutionOpContext,
) -> Result<V3RequestExecutionTransitionPlan, String> {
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

pub fn enabled_request_execution_operations(
    state: V3RequestExecutionState,
    ctx: &V3RequestExecutionOpContext,
) -> Vec<V3RequestExecutionEnabledOp> {
    REQUEST_EXECUTION_OPS
        .iter()
        .map(|&op| {
            mux::mux_result_lazy(
                evaluate_request_execution_transition(state, op, ctx),
                |_| TableFsmEnabledOp {
                    op,
                    enabled: true,
                    reason: None,
                },
                |reason| TableFsmEnabledOp {
                    op,
                    enabled: false,
                    reason: Some(reason),
                },
            )
        })
        .collect()
}

pub fn attempt_cleanup_reason_for_finalize(
    reason: V3RequestFinalizeReason,
) -> V3AttemptCleanupReason {
    decide_one(
        FINALIZE_ATTEMPT_CLEANUP_TABLE,
        |(candidate, _)| cmp::eq(*candidate, reason),
        |(_, cleanup)| *cleanup,
    )
    .expect("closed finalize cleanup table covers all V3RequestFinalizeReason variants")
}
