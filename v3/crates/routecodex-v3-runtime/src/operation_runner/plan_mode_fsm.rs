//! Pure zero-IO policy operator for Request Execution Mode Planning,
//! driven by `table_fsm::TableFsmSpec`, `@table:decisions`, and a native
//! `pipeline_runtime::ontology::bind_chips` chain.

use super::table_fsm::{
    eval_deny_guards, ordered, DenyGuard, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec,
};
use super::OperationRunnerError;
use crate::hub_v1::V3HubProviderWireProtocol;
use crate::nodes::V3Execution11ProtocolDecisionMode;
use pipeline_runtime::ontology::{bind_chips, Chip, CompiledChain, Effect};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ops::ControlFlow::{self, Break, Continue};
use std::sync::OnceLock;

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
    ctx.native_compact && !ctx.direct_allowed
}

fn deny_direct_responses_process_chat(ctx: &V3ExecutionModePlanContext) -> bool {
    !ctx.native_compact && ctx.responses_process_requires_relay
}

fn deny_direct_cross_protocol(ctx: &V3ExecutionModePlanContext) -> bool {
    !ctx.native_compact && ctx.entry_protocol != ctx.selected_provider_protocol
}

fn deny_direct_policy_disallowed(ctx: &V3ExecutionModePlanContext) -> bool {
    !ctx.direct_allowed
}

fn deny_relay_native_compact(ctx: &V3ExecutionModePlanContext) -> bool {
    ctx.native_compact
}

fn deny_relay_policy_disallowed(ctx: &V3ExecutionModePlanContext) -> bool {
    !ctx.relay_allowed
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
    !matches!(state, V3ExecutionModePlanState::Unplanned)
}

fn guard_select_direct(
    _state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, SELECT_DIRECT_DENY_GUARDS)
}

fn plan_select_direct(
    _state: V3ExecutionModePlanState,
    _ctx: &V3ExecutionModePlanContext,
) -> V3ExecutionModeTransitionPlan {
    V3ExecutionModeTransitionPlan::CommitDirect
}

fn guard_select_relay(
    _state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Result<(), String> {
    eval_deny_guards(ctx, SELECT_RELAY_DENY_GUARDS)
}

fn plan_select_relay(
    _state: V3ExecutionModePlanState,
    _ctx: &V3ExecutionModePlanContext,
) -> V3ExecutionModeTransitionPlan {
    V3ExecutionModeTransitionPlan::CommitRelay
}

fn fold_execution_mode_plan(
    _state: V3ExecutionModePlanState,
    plan: &V3ExecutionModeTransitionPlan,
) -> V3ExecutionModePlanState {
    match *plan {
        V3ExecutionModeTransitionPlan::CommitDirect => V3ExecutionModePlanState::PlannedDirect,
        V3ExecutionModeTransitionPlan::CommitRelay => V3ExecutionModePlanState::PlannedRelay,
    }
}

const PLAN_MODE_FSM: TableFsmSpec<
    V3ExecutionModePlanState,
    V3ExecutionModePlanOp,
    V3ExecutionModePlanContext,
    V3ExecutionModeTransitionPlan,
> = TableFsmSpec {
    is_terminal: is_execution_mode_terminal,
    terminal_reason: "execution mode is already planned",
    rules: &[
        TableFsmOpRule {
            op: V3ExecutionModePlanOp::SelectDirect,
            guard: guard_select_direct,
            plan: plan_select_direct,
        },
        TableFsmOpRule {
            op: V3ExecutionModePlanOp::SelectRelay,
            guard: guard_select_relay,
            plan: plan_select_relay,
        },
    ],
    apply: fold_execution_mode_plan,
};

struct ExecutionModeResolutionRule {
    matches: fn(&V3ExecutionModePlanContext) -> bool,
    candidates: &'static [(V3ExecutionModePlanOp, V3Execution11ProtocolDecisionMode)],
    rejection_code: &'static str,
    rejection_message: fn(&V3ExecutionModePlanContext) -> String,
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
    ctx.entry_protocol == ctx.selected_provider_protocol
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
        matches: match_native_compact,
        candidates: DIRECT_ONLY_CANDIDATES,
        rejection_code: "native_compact_direct_not_allowed",
        rejection_message: msg_native_compact_rejected,
    },
    ExecutionModeResolutionRule {
        matches: match_responses_process_chat,
        candidates: RELAY_ONLY_CANDIDATES,
        rejection_code: "responses_process_chat_relay_not_allowed",
        rejection_message: msg_responses_process_chat_rejected,
    },
    ExecutionModeResolutionRule {
        matches: match_same_protocol,
        candidates: SAME_PROTOCOL_CANDIDATES,
        rejection_code: "protocol_same_execution_mode_not_allowed",
        rejection_message: msg_same_protocol_rejected,
    },
    ExecutionModeResolutionRule {
        matches: match_cross_protocol,
        candidates: RELAY_ONLY_CANDIDATES,
        rejection_code: "protocol_mismatch_relay_not_allowed",
        rejection_message: msg_cross_protocol_rejected,
    },
];

enum ExecutionModePolicyChipState {
    Request,
    RuleSelected(&'static ExecutionModeResolutionRule),
}

type ExecutionModeOutcome = Result<V3Execution11ProtocolDecisionMode, V3ExecutionModeRejection>;
type ExecutionModePolicyChain = CompiledChain<
    V3ExecutionModePlanContext,
    ExecutionModePolicyChipState,
    ExecutionModeOutcome,
    2,
>;

fn chip_match_execution_mode_rule(
    ctx: &V3ExecutionModePlanContext,
    state: ExecutionModePolicyChipState,
) -> Result<ControlFlow<ExecutionModeOutcome, ExecutionModePolicyChipState>, String> {
    let ExecutionModePolicyChipState::Request = state else {
        return Err("EXECUTION_MODE_POLICY_INVALID_STEP_ORDER".into());
    };
    let rule = ordered(EXECUTION_MODE_RESOLUTION_RULES, |row| (row.matches)(ctx))
        .ok_or_else(|| "EXECUTION_MODE_POLICY_NO_MATCHING_RULE".to_string())?;
    Ok(Continue(ExecutionModePolicyChipState::RuleSelected(rule)))
}

fn chip_commit_execution_mode_decision(
    ctx: &V3ExecutionModePlanContext,
    state: ExecutionModePolicyChipState,
) -> Result<ControlFlow<ExecutionModeOutcome, ExecutionModePolicyChipState>, String> {
    let ExecutionModePolicyChipState::RuleSelected(rule) = state else {
        return Err("EXECUTION_MODE_POLICY_INVALID_STEP_ORDER".into());
    };
    if let Some((_, mode)) = ordered(rule.candidates, |(op, _)| {
        evaluate_execution_mode_transition(V3ExecutionModePlanState::Unplanned, *op, ctx).is_ok()
    }) {
        return Ok(Break(Ok(*mode)));
    }
    Ok(Break(Err(V3ExecutionModeRejection {
        code: rule.rejection_code,
        message: (rule.rejection_message)(ctx),
    })))
}

fn v3_execution_mode_policy_chain() -> Result<&'static ExecutionModePolicyChain, String> {
    static CHAIN: OnceLock<Result<ExecutionModePolicyChain, String>> = OnceLock::new();
    CHAIN
        .get_or_init(|| {
            bind_chips(
                "v3.operation_runner.policy.execution_mode",
                "execution-mode-context",
                "execution-mode-decision",
                [
                    Chip::new(
                        "match_execution_mode_rule",
                        "execution-mode-context",
                        "matched-execution-mode-rule",
                        Effect::Pure,
                        chip_match_execution_mode_rule,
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
            .map_err(|error| error.to_string())
        })
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn execution_mode_policy_chain_descriptor() -> Result<Value, OperationRunnerError> {
    let chain = v3_execution_mode_policy_chain().map_err(OperationRunnerError::new)?;
    let graph = chain.graph();
    let waves = pipeline_runtime::graph_topology(graph)
        .map(|plan| plan.waves)
        .unwrap_or_default();
    Ok(json!({
        "id": graph.id,
        "version": graph.version,
        "waves": waves,
        "chips": graph.nodes.iter().map(|node| json!({
            "id": node.id,
            "inputs": node.inputs,
            "output": node.output.id,
            "effect": format!("{:?}", chain.effect(&node.id).unwrap_or(Effect::Pure)),
        })).collect::<Vec<_>>(),
    }))
}

pub fn enabled_execution_mode_operations(
    state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Vec<V3ExecutionModeEnabledOp> {
    PLAN_MODE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_execution_mode_transition(
    state: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3ExecutionModeTransitionPlan, String> {
    PLAN_MODE_FSM.evaluate(state, op, ctx)
}

pub fn apply_execution_mode_transition(
    state: V3ExecutionModePlanState,
    plan: &V3ExecutionModeTransitionPlan,
) -> V3ExecutionModePlanState {
    PLAN_MODE_FSM.apply(state, plan)
}

pub fn resolve_execution_mode_plan(
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3Execution11ProtocolDecisionMode, V3ExecutionModeRejection> {
    let chain = v3_execution_mode_policy_chain().map_err(|message| V3ExecutionModeRejection {
        code: "execution_mode_policy_compile_failed",
        message,
    })?;
    chain
        .run(ctx, ExecutionModePolicyChipState::Request)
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
        let descriptor = execution_mode_policy_chain_descriptor().unwrap();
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
}
