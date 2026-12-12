//! Pure zero-IO FSM operator for Request Execution Mode Planning,
//! driven by `table_fsm::TableFsmSpec`.

use super::table_fsm::{eval_deny_guards, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use crate::hub_v1::V3HubProviderWireProtocol;
use crate::nodes::V3Execution11ProtocolDecisionMode;
use serde::{Deserialize, Serialize};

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

const SELECT_DIRECT_DENY_GUARDS: &[(fn(&V3ExecutionModePlanContext) -> bool, &'static str)] = &[
    (
        |c| c.native_compact && !c.direct_allowed,
        "native Responses compact requires the Direct execution mode",
    ),
    (
        |c| !c.native_compact && c.responses_process_requires_relay,
        "responses provider process=chat requires relay mode",
    ),
    (
        |c| !c.native_compact && c.entry_protocol != c.selected_provider_protocol,
        "cross-protocol target cannot run in direct mode",
    ),
    (
        |c| !c.direct_allowed,
        "direct execution mode is not allowed by policy",
    ),
];

const SELECT_RELAY_DENY_GUARDS: &[(fn(&V3ExecutionModePlanContext) -> bool, &'static str)] = &[
    (
        |c| c.native_compact,
        "native Responses compact does not support relay mode",
    ),
    (
        |c| !c.relay_allowed,
        "relay execution mode is not allowed by policy",
    ),
];

const PLAN_MODE_FSM: TableFsmSpec<
    V3ExecutionModePlanState,
    V3ExecutionModePlanOp,
    V3ExecutionModePlanContext,
    V3ExecutionModeTransitionPlan,
> = TableFsmSpec {
    is_terminal: |s| !matches!(s, V3ExecutionModePlanState::Unplanned),
    terminal_reason: "execution mode is already planned",
    rules: &[
        TableFsmOpRule {
            op: V3ExecutionModePlanOp::SelectDirect,
            guard: |_, c| eval_deny_guards(c, SELECT_DIRECT_DENY_GUARDS),
            plan: |_, _| V3ExecutionModeTransitionPlan::CommitDirect,
        },
        TableFsmOpRule {
            op: V3ExecutionModePlanOp::SelectRelay,
            guard: |_, c| eval_deny_guards(c, SELECT_RELAY_DENY_GUARDS),
            plan: |_, _| V3ExecutionModeTransitionPlan::CommitRelay,
        },
    ],
    apply: |_, plan| match *plan {
        V3ExecutionModeTransitionPlan::CommitDirect => V3ExecutionModePlanState::PlannedDirect,
        V3ExecutionModeTransitionPlan::CommitRelay => V3ExecutionModePlanState::PlannedRelay,
    },
};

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
    let try_op =
        |op| evaluate_execution_mode_transition(V3ExecutionModePlanState::Unplanned, op, ctx);
    if ctx.native_compact {
        return try_op(V3ExecutionModePlanOp::SelectDirect)
            .map(|_| V3Execution11ProtocolDecisionMode::SameProtocolDirect)
            .map_err(|_| V3ExecutionModeRejection {
                code: "native_compact_direct_not_allowed",
                message: "native Responses compact requires the Direct execution mode".to_string(),
            });
    }
    if ctx.responses_process_requires_relay {
        return try_op(V3ExecutionModePlanOp::SelectRelay)
            .map(|_| V3Execution11ProtocolDecisionMode::HubRelay)
            .map_err(|_| V3ExecutionModeRejection {
                code: "responses_process_chat_relay_not_allowed",
                message:
                    "responses provider process=chat requires relay mode but relay is not allowed"
                        .to_string(),
            });
    }
    if ctx.entry_protocol == ctx.selected_provider_protocol {
        if try_op(V3ExecutionModePlanOp::SelectDirect).is_ok() {
            return Ok(V3Execution11ProtocolDecisionMode::SameProtocolDirect);
        }
        if try_op(V3ExecutionModePlanOp::SelectRelay).is_ok() {
            return Ok(V3Execution11ProtocolDecisionMode::HubRelay);
        }
        return Err(V3ExecutionModeRejection {
            code: "protocol_same_execution_mode_not_allowed",
            message:
                "same protocol selected target requires direct or relay mode but neither is allowed"
                    .to_string(),
        });
    }
    try_op(V3ExecutionModePlanOp::SelectRelay)
        .map(|_| V3Execution11ProtocolDecisionMode::HubRelay)
        .map_err(|_| V3ExecutionModeRejection {
            code: "protocol_mismatch_relay_not_allowed",
            message: format!(
                "entry protocol {:?} selected provider protocol {:?} requires relay but relay is not allowed",
                ctx.entry_protocol, ctx.selected_provider_protocol
            ),
        })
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
