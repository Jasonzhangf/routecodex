// @chip:circuit-pure
//! Pure zero-IO policy operator for Request Execution Mode Planning,
//! driven by declared `@table:transitions`, `@table:decisions`, shared `L0`
//! ordered-rule chip `routecodex.v3.l0.match_ordered_rule`, and zero-branch
//! AppSDK combinational operators (`cmp`, `logic`, `mux`).

use super::table_fsm::l0_chips::{
    l0_match_ordered_rule, V3L0MatchedRulePort, V3L0OrderedRulePolicy,
};
use super::table_fsm::{
    decide_one, eval_deny_guards, ordered, select, DenyGuard, TableFsmEnabledOp,
};
use crate::protocol_contract::V3HubProviderWireProtocol;
use crate::nodes::V3Execution11ProtocolDecisionMode;
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic, mux};
use routecodex_v3_config::ontology::describe_chip_inspection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ExecutionModePlanState {
    #[default]
    Unplanned,
    PlannedDirect,
    PlannedRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ExecutionModePlanOp {
    SelectDirect,
    SelectRelay,
}

pub type V3ExecutionModeEnabledOp = TableFsmEnabledOp<V3ExecutionModePlanOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ExecutionModePlanContext {
    pub entry_protocol: V3HubProviderWireProtocol,
    pub selected_provider_protocol: V3HubProviderWireProtocol,
    pub direct_allowed: bool,
    pub relay_allowed: bool,
    pub responses_process_requires_relay: bool,
    pub native_compact: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ExecutionModeTransitionPlan {
    CommitDirect,
    CommitRelay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ExecutionModeRejection {
    pub code: &'static str,
    pub message: String,
}

type ExecutionModeDenyGuard = DenyGuard<V3ExecutionModePlanContext>;

fn deny_direct_compact_disallowed(ctx: &V3ExecutionModePlanContext) -> bool {
    logic::and(ctx.native_compact, logic::not(ctx.direct_allowed))
}

fn deny_direct_responses_process_chat(ctx: &V3ExecutionModePlanContext) -> bool {
    logic::and(
        logic::not(ctx.native_compact),
        ctx.responses_process_requires_relay,
    )
}

fn deny_direct_cross_protocol(ctx: &V3ExecutionModePlanContext) -> bool {
    logic::and(
        logic::not(ctx.native_compact),
        cmp::ne(ctx.entry_protocol, ctx.selected_provider_protocol),
    )
}

fn deny_direct_policy_disallowed(ctx: &V3ExecutionModePlanContext) -> bool {
    logic::not(ctx.direct_allowed)
}

fn deny_relay_native_compact(ctx: &V3ExecutionModePlanContext) -> bool {
    ctx.native_compact
}

fn deny_relay_policy_disallowed(ctx: &V3ExecutionModePlanContext) -> bool {
    logic::not(ctx.relay_allowed)
}

const SELECT_DIRECT_DENY_GUARDS: &[ExecutionModeDenyGuard] = &[
    (
        deny_direct_compact_disallowed,
        "native Responses compact requires the Direct execution mode",
    ),
    (
        deny_direct_responses_process_chat,
        "responses provider process=chat requires relay mode",
    ),
    (
        deny_direct_cross_protocol,
        "cross-protocol target cannot run in direct mode",
    ),
    (
        deny_direct_policy_disallowed,
        "direct execution mode is not allowed by policy",
    ),
];

const SELECT_RELAY_DENY_GUARDS: &[ExecutionModeDenyGuard] = &[
    (
        deny_relay_native_compact,
        "native Responses compact does not support relay mode",
    ),
    (
        deny_relay_policy_disallowed,
        "relay execution mode is not allowed by policy",
    ),
];

fn is_execution_mode_terminal(state: V3ExecutionModePlanState) -> bool {
    cmp::ne(state, V3ExecutionModePlanState::Unplanned)
}

fn guard_select_direct(
    _state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, SELECT_DIRECT_DENY_GUARDS)
}

fn plan_select_direct() -> V3ExecutionModeTransitionPlan {
    V3ExecutionModeTransitionPlan::CommitDirect
}

fn guard_select_relay(
    _state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, SELECT_RELAY_DENY_GUARDS)
}

fn plan_select_relay() -> V3ExecutionModeTransitionPlan {
    V3ExecutionModeTransitionPlan::CommitRelay
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionModeGuardKind {
    SelectDirect,
    SelectRelay,
}

fn resolve_execution_mode_guard(
    kind: ExecutionModeGuardKind,
    state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Result<(), String> {
    mux::mux2_lazy(
        cmp::eq(kind, ExecutionModeGuardKind::SelectDirect),
        (),
        |_| guard_select_direct(state, ctx),
        |_| guard_select_relay(state, ctx),
    )
}

#[derive(Debug, Clone, Copy)]
struct ExecutionModeTransition {
    from: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    guard: ExecutionModeGuardKind,
    #[allow(dead_code)] // declarative transition metadata for table extraction
    to: V3ExecutionModePlanState,
    emit: &'static str,
}

// @table:transitions object=ExecutionModePlan module=runtime initial=Unplanned terminal=PlannedDirect,PlannedRelay
const EXECUTION_MODE_TRANSITIONS: &[ExecutionModeTransition] = &[
    ExecutionModeTransition {
        from: V3ExecutionModePlanState::Unplanned,
        op: V3ExecutionModePlanOp::SelectDirect,
        guard: ExecutionModeGuardKind::SelectDirect,
        to: V3ExecutionModePlanState::PlannedDirect,
        emit: "execution_mode.commit_direct",
    },
    ExecutionModeTransition {
        from: V3ExecutionModePlanState::Unplanned,
        op: V3ExecutionModePlanOp::SelectRelay,
        guard: ExecutionModeGuardKind::SelectRelay,
        to: V3ExecutionModePlanState::PlannedRelay,
        emit: "execution_mode.commit_relay",
    },
];

const EXECUTION_MODE_OPS: &[V3ExecutionModePlanOp] = &[
    V3ExecutionModePlanOp::SelectDirect,
    V3ExecutionModePlanOp::SelectRelay,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionModePlanKind {
    CommitDirect,
    CommitRelay,
}

fn project_execution_mode_plan(kind: ExecutionModePlanKind) -> V3ExecutionModeTransitionPlan {
    mux::mux2(
        cmp::eq(kind, ExecutionModePlanKind::CommitDirect),
        plan_select_direct(),
        plan_select_relay(),
    )
}

type ExecutionModePlanRow = (&'static str, ExecutionModePlanKind);

const EXECUTION_MODE_PLAN_ROWS: &[ExecutionModePlanRow] = &[
    (
        "execution_mode.commit_direct",
        ExecutionModePlanKind::CommitDirect,
    ),
    (
        "execution_mode.commit_relay",
        ExecutionModePlanKind::CommitRelay,
    ),
];

const EXECUTION_MODE_PLAN_STATE_ROWS: &[(
    V3ExecutionModeTransitionPlan,
    V3ExecutionModePlanState,
)] = &[
    (
        V3ExecutionModeTransitionPlan::CommitDirect,
        V3ExecutionModePlanState::PlannedDirect,
    ),
    (
        V3ExecutionModeTransitionPlan::CommitRelay,
        V3ExecutionModePlanState::PlannedRelay,
    ),
];

fn execution_mode_deny_reason(
    state: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    ctx: &V3ExecutionModePlanContext,
) -> String {
    let guard_error = select(EXECUTION_MODE_TRANSITIONS, |row| {
        row.from == state && row.op == op
    })
    .and_then(|row| resolve_execution_mode_guard(row.guard, state, ctx).err());
    guard_error.unwrap_or_else(|| {
        mux::mux2(
            is_execution_mode_terminal(state),
            "execution mode is already planned",
            "execution mode transition is not allowed in the current state",
        )
        .to_string()
    })
}

fn execution_mode_transition_allowed(
    transitions: &[ExecutionModeTransition],
    state: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    ctx: &V3ExecutionModePlanContext,
) -> bool {
    decide_one(
        transitions,
        |row| {
            row.from == state
                && row.op == op
                && resolve_execution_mode_guard(row.guard, state, ctx).is_ok()
        },
        |row| *row,
    )
    .is_ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionModeMatchKind {
    NativeCompact,
    ResponsesProcessChat,
    SameProtocol,
    CrossProtocol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecutionModeRejectionMessageKind {
    NativeCompact,
    ResponsesProcessChat,
    SameProtocol,
    CrossProtocol,
}

pub(crate) struct ExecutionModeResolutionRule {
    matches: ExecutionModeMatchKind,
    candidates: &'static [(V3ExecutionModePlanOp, V3Execution11ProtocolDecisionMode)],
    rejection_code: &'static str,
    rejection_message: ExecutionModeRejectionMessageKind,
}

const DIRECT_ONLY_CANDIDATES: &[(V3ExecutionModePlanOp, V3Execution11ProtocolDecisionMode)] = &[(
    V3ExecutionModePlanOp::SelectDirect,
    V3Execution11ProtocolDecisionMode::SameProtocolDirect,
)];

const RELAY_ONLY_CANDIDATES: &[(V3ExecutionModePlanOp, V3Execution11ProtocolDecisionMode)] = &[(
    V3ExecutionModePlanOp::SelectRelay,
    V3Execution11ProtocolDecisionMode::HubRelay,
)];

const SAME_PROTOCOL_CANDIDATES: &[(V3ExecutionModePlanOp, V3Execution11ProtocolDecisionMode)] = &[
    (
        V3ExecutionModePlanOp::SelectDirect,
        V3Execution11ProtocolDecisionMode::SameProtocolDirect,
    ),
    (
        V3ExecutionModePlanOp::SelectRelay,
        V3Execution11ProtocolDecisionMode::HubRelay,
    ),
];

fn match_native_compact(ctx: &V3ExecutionModePlanContext) -> bool {
    ctx.native_compact
}

fn match_responses_process_chat(ctx: &V3ExecutionModePlanContext) -> bool {
    ctx.responses_process_requires_relay
}

fn match_same_protocol(ctx: &V3ExecutionModePlanContext) -> bool {
    cmp::eq(ctx.entry_protocol, ctx.selected_provider_protocol)
}

fn match_cross_protocol(_ctx: &V3ExecutionModePlanContext) -> bool {
    true
}

fn msg_native_compact_rejected(_ctx: &V3ExecutionModePlanContext) -> String {
    "native Responses compact requires the Direct execution mode".to_string()
}

fn msg_responses_process_chat_rejected(_ctx: &V3ExecutionModePlanContext) -> String {
    "responses provider process=chat requires relay mode but relay is not allowed".to_string()
}

fn msg_same_protocol_rejected(_ctx: &V3ExecutionModePlanContext) -> String {
    "same protocol selected target requires direct or relay mode but neither is allowed".to_string()
}

fn msg_cross_protocol_rejected(ctx: &V3ExecutionModePlanContext) -> String {
    format!(
        "entry protocol {:?} selected provider protocol {:?} requires relay but relay is not allowed",
        ctx.entry_protocol, ctx.selected_provider_protocol
    )
}

// @table:decisions object=ExecutionModeResolution module=runtime
const EXECUTION_MODE_RESOLUTION_RULES: &[ExecutionModeResolutionRule] = &[
    ExecutionModeResolutionRule {
        matches: ExecutionModeMatchKind::NativeCompact,
        candidates: DIRECT_ONLY_CANDIDATES,
        rejection_code: "native_compact_direct_not_allowed",
        rejection_message: ExecutionModeRejectionMessageKind::NativeCompact,
    },
    ExecutionModeResolutionRule {
        matches: ExecutionModeMatchKind::ResponsesProcessChat,
        candidates: RELAY_ONLY_CANDIDATES,
        rejection_code: "responses_process_chat_relay_not_allowed",
        rejection_message: ExecutionModeRejectionMessageKind::ResponsesProcessChat,
    },
    ExecutionModeResolutionRule {
        matches: ExecutionModeMatchKind::SameProtocol,
        candidates: SAME_PROTOCOL_CANDIDATES,
        rejection_code: "protocol_same_execution_mode_not_allowed",
        rejection_message: ExecutionModeRejectionMessageKind::SameProtocol,
    },
    ExecutionModeResolutionRule {
        matches: ExecutionModeMatchKind::CrossProtocol,
        candidates: RELAY_ONLY_CANDIDATES,
        rejection_code: "protocol_mismatch_relay_not_allowed",
        rejection_message: ExecutionModeRejectionMessageKind::CrossProtocol,
    },
];

fn resolve_execution_mode_match(
    kind: ExecutionModeMatchKind,
    ctx: &V3ExecutionModePlanContext,
) -> bool {
    mux::mux2(
        cmp::eq(kind, ExecutionModeMatchKind::NativeCompact),
        match_native_compact(ctx),
        mux::mux2(
            cmp::eq(kind, ExecutionModeMatchKind::ResponsesProcessChat),
            match_responses_process_chat(ctx),
            mux::mux2(
                cmp::eq(kind, ExecutionModeMatchKind::SameProtocol),
                match_same_protocol(ctx),
                match_cross_protocol(ctx),
            ),
        ),
    )
}

fn resolve_execution_mode_rejection_message(
    kind: ExecutionModeRejectionMessageKind,
    ctx: &V3ExecutionModePlanContext,
) -> String {
    mux::mux2_lazy(
        cmp::eq(kind, ExecutionModeRejectionMessageKind::NativeCompact),
        (),
        |_| msg_native_compact_rejected(ctx),
        |_| {
            mux::mux2_lazy(
                cmp::eq(
                    kind,
                    ExecutionModeRejectionMessageKind::ResponsesProcessChat,
                ),
                (),
                |_| msg_responses_process_chat_rejected(ctx),
                |_| {
                    mux::mux2_lazy(
                        cmp::eq(kind, ExecutionModeRejectionMessageKind::SameProtocol),
                        (),
                        |_| msg_same_protocol_rejected(ctx),
                        |_| msg_cross_protocol_rejected(ctx),
                    )
                },
            )
        },
    )
}

pub(crate) struct ExecutionModePolicyColdTable {
    resolution_rules: &'static [ExecutionModeResolutionRule],
    transitions: &'static [ExecutionModeTransition],
}

const DEFAULT_EXECUTION_MODE_COLD_TABLE: ExecutionModePolicyColdTable =
    ExecutionModePolicyColdTable {
        resolution_rules: EXECUTION_MODE_RESOLUTION_RULES,
        transitions: EXECUTION_MODE_TRANSITIONS,
    };

impl V3L0OrderedRulePolicy<V3ExecutionModePlanContext, ExecutionModeResolutionRule>
    for ExecutionModePolicyColdTable
{
    fn ordered_rules(&self) -> &'static [ExecutionModeResolutionRule] {
        self.resolution_rules
    }

    fn rule_accepts(
        &self,
        rule: &ExecutionModeResolutionRule,
        hot: &V3ExecutionModePlanContext,
    ) -> bool {
        resolve_execution_mode_match(rule.matches, hot)
    }

    fn no_match_error(&self) -> &'static str {
        "EXECUTION_MODE_POLICY_NO_MATCHING_RULE"
    }
}

type MatchedExecutionModeRulePort =
    V3L0MatchedRulePort<V3ExecutionModePlanContext, ExecutionModeResolutionRule>;
type ExecutionModeOutcome = Result<V3Execution11ProtocolDecisionMode, V3ExecutionModeRejection>;

const _: () = assert!(std::mem::size_of::<V3ExecutionModePlanContext>() <= 128);
const _: () = assert!(std::mem::size_of::<MatchedExecutionModeRulePort>() <= 128);

fn chip_commit_execution_mode_decision(
    cold: &ExecutionModePolicyColdTable,
    V3L0MatchedRulePort { hot: ctx, rule }: MatchedExecutionModeRulePort,
) -> Result<ExecutionModeOutcome, String> {
    Ok(ordered(rule.candidates, |(op, _)| {
        execution_mode_transition_allowed(
            cold.transitions,
            V3ExecutionModePlanState::Unplanned,
            *op,
            &ctx,
        )
    })
    .map(|(_, mode)| *mode)
    .ok_or_else(|| V3ExecutionModeRejection {
        code: rule.rejection_code,
        message: resolve_execution_mode_rejection_message(rule.rejection_message, &ctx),
    }))
}

#[compile_chips(typed)]
fn execution_mode_policy_circuit(
) -> impl CompositeChip<ExecutionModePolicyColdTable, V3ExecutionModePlanContext, ExecutionModeOutcome>
{
    StaticChain::bind_chips(
        "v3.operation_runner.policy.execution_mode",
        "execution-mode-context",
        "execution-mode-decision",
        [
            Chip::new(
                "routecodex.v3.l0.match_ordered_rule",
                "execution-mode-context",
                "matched-execution-mode-rule",
                Effect::Pure,
                l0_match_ordered_rule,
            ),
            Chip::new(
                "commit_execution_mode_decision",
                "matched-execution-mode-rule",
                "execution-mode-decision",
                Effect::Pure,
                chip_commit_execution_mode_decision,
            ),
        ],
    )
}

pub(crate) fn execution_mode_policy_chain_descriptor() -> Value {
    describe_chip_inspection(&execution_mode_policy_circuit().inspect())
}

pub fn enabled_execution_mode_operations(
    state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Vec<V3ExecutionModeEnabledOp> {
    EXECUTION_MODE_OPS
        .iter()
        .map(|&op| {
            let allowed =
                execution_mode_transition_allowed(EXECUTION_MODE_TRANSITIONS, state, op, ctx);
            V3ExecutionModeEnabledOp {
                op,
                enabled: allowed,
                reason: (!allowed).then(|| execution_mode_deny_reason(state, op, ctx)),
            }
        })
        .collect()
}

pub fn evaluate_execution_mode_transition(
    state: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3ExecutionModeTransitionPlan, String> {
    let row = decide_one(
        EXECUTION_MODE_TRANSITIONS,
        |row| {
            row.from == state
                && row.op == op
                && resolve_execution_mode_guard(row.guard, state, ctx).is_ok()
        },
        |row| *row,
    )
    .map_err(|_| execution_mode_deny_reason(state, op, ctx))?;
    select(EXECUTION_MODE_PLAN_ROWS, |candidate| {
        candidate.0 == row.emit
    })
    .map(|candidate| project_execution_mode_plan(candidate.1))
    .ok_or_else(|| "execution mode transition has no plan projection".to_string())
}

pub fn apply_execution_mode_transition(
    _state: V3ExecutionModePlanState,
    plan: &V3ExecutionModeTransitionPlan,
) -> V3ExecutionModePlanState {
    select(EXECUTION_MODE_PLAN_STATE_ROWS, |row| row.0 == *plan)
        .map_or(V3ExecutionModePlanState::PlannedRelay, |row| row.1)
}

pub fn resolve_execution_mode_plan(
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3Execution11ProtocolDecisionMode, V3ExecutionModeRejection> {
    execution_mode_policy_circuit()
        .run(&DEFAULT_EXECUTION_MODE_COLD_TABLE, *ctx)
        .map_err(|message| V3ExecutionModeRejection {
            code: "execution_mode_policy_runtime_failed",
            message,
        })?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_protocol_prefers_direct_and_falls_back_to_relay_when_direct_disabled() {
        let direct_ctx = V3ExecutionModePlanContext {
            entry_protocol: V3HubProviderWireProtocol::Responses,
            selected_provider_protocol: V3HubProviderWireProtocol::Responses,
            direct_allowed: true,
            relay_allowed: true,
            responses_process_requires_relay: false,
            native_compact: false,
        };
        assert_eq!(
            resolve_execution_mode_plan(&direct_ctx).unwrap(),
            V3Execution11ProtocolDecisionMode::SameProtocolDirect
        );
        let relay_only_ctx = V3ExecutionModePlanContext {
            direct_allowed: false,
            ..direct_ctx
        };
        assert_eq!(
            resolve_execution_mode_plan(&relay_only_ctx).unwrap(),
            V3Execution11ProtocolDecisionMode::HubRelay
        );
        let descriptor = execution_mode_policy_chain_descriptor();
        assert_eq!(descriptor["execution"].as_array().unwrap().len(), 2);
        assert_eq!(
            descriptor["id"],
            "v3.operation_runner.policy.execution_mode"
        );
        assert_eq!(descriptor["chips"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn responses_process_chat_and_native_compact_preserve_exact_error_codes() {
        let chat_ctx = V3ExecutionModePlanContext {
            entry_protocol: V3HubProviderWireProtocol::Responses,
            selected_provider_protocol: V3HubProviderWireProtocol::Responses,
            direct_allowed: true,
            relay_allowed: false,
            responses_process_requires_relay: true,
            native_compact: false,
        };
        assert_eq!(
            resolve_execution_mode_plan(&chat_ctx).unwrap_err().code,
            "responses_process_chat_relay_not_allowed"
        );
        let compact_ctx = V3ExecutionModePlanContext {
            entry_protocol: V3HubProviderWireProtocol::Responses,
            selected_provider_protocol: V3HubProviderWireProtocol::Responses,
            direct_allowed: false,
            relay_allowed: true,
            responses_process_requires_relay: false,
            native_compact: true,
        };
        assert_eq!(
            resolve_execution_mode_plan(&compact_ctx).unwrap_err().code,
            "native_compact_direct_not_allowed"
        );
    }

    #[test]
    fn execution_mode_transition_table_drives_transition_and_enabled_operations() {
        let ctx = V3ExecutionModePlanContext {
            entry_protocol: V3HubProviderWireProtocol::Responses,
            selected_provider_protocol: V3HubProviderWireProtocol::Responses,
            direct_allowed: true,
            relay_allowed: false,
            responses_process_requires_relay: false,
            native_compact: false,
        };
        let plan = evaluate_execution_mode_transition(
            V3ExecutionModePlanState::Unplanned,
            V3ExecutionModePlanOp::SelectDirect,
            &ctx,
        )
        .unwrap();
        assert_eq!(plan, V3ExecutionModeTransitionPlan::CommitDirect);
        assert_eq!(
            apply_execution_mode_transition(V3ExecutionModePlanState::Unplanned, &plan),
            V3ExecutionModePlanState::PlannedDirect
        );
        assert_eq!(
            evaluate_execution_mode_transition(
                V3ExecutionModePlanState::PlannedDirect,
                V3ExecutionModePlanOp::SelectRelay,
                &ctx,
            )
            .unwrap_err(),
            "execution mode is already planned"
        );
        assert_eq!(
            evaluate_execution_mode_transition(
                V3ExecutionModePlanState::Unplanned,
                V3ExecutionModePlanOp::SelectRelay,
                &ctx,
            )
            .unwrap_err(),
            "relay execution mode is not allowed by policy"
        );
        let planned_ops =
            enabled_execution_mode_operations(V3ExecutionModePlanState::PlannedDirect, &ctx);
        assert!(planned_ops.iter().all(|op| !op.enabled));
        assert!(planned_ops
            .iter()
            .all(|op| op.reason.as_deref() == Some("execution mode is already planned")));
    }
}
