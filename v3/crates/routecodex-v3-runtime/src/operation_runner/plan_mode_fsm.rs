//! Pure zero-IO FSM operator for Request Execution Mode Planning
//! (`SameProtocolDirect` vs `HubRelay`, including `NativeResponsesCompact`
//! and `responses_process=chat`).
//!
//! Single source of truth for:
//! - Planning state (`V3ExecutionModePlanState`)
//! - Allowed mode operations (`enabled_execution_mode_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_execution_mode_transition`)
//! - Deterministic state folding (`apply_execution_mode_transition`)
//! - Single-call deterministic mode resolution (`resolve_execution_mode_plan`).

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ExecutionModeEnabledOp {
    pub op: V3ExecutionModePlanOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3ExecutionModeEnabledOp {
    pub fn allow(op: V3ExecutionModePlanOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3ExecutionModePlanOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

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

pub fn enabled_execution_mode_operations(
    state: V3ExecutionModePlanState,
    ctx: &V3ExecutionModePlanContext,
) -> Vec<V3ExecutionModeEnabledOp> {
    if !matches!(state, V3ExecutionModePlanState::Unplanned) {
        return vec![
            V3ExecutionModeEnabledOp::deny(
                V3ExecutionModePlanOp::SelectDirect,
                "execution mode is already planned",
            ),
            V3ExecutionModeEnabledOp::deny(
                V3ExecutionModePlanOp::SelectRelay,
                "execution mode is already planned",
            ),
        ];
    }

    let select_direct = if ctx.native_compact {
        if ctx.direct_allowed {
            V3ExecutionModeEnabledOp::allow(V3ExecutionModePlanOp::SelectDirect)
        } else {
            V3ExecutionModeEnabledOp::deny(
                V3ExecutionModePlanOp::SelectDirect,
                "native Responses compact requires the Direct execution mode",
            )
        }
    } else if ctx.responses_process_requires_relay {
        V3ExecutionModeEnabledOp::deny(
            V3ExecutionModePlanOp::SelectDirect,
            "responses provider process=chat requires relay mode",
        )
    } else if ctx.entry_protocol != ctx.selected_provider_protocol {
        V3ExecutionModeEnabledOp::deny(
            V3ExecutionModePlanOp::SelectDirect,
            "cross-protocol target cannot run in direct mode",
        )
    } else if !ctx.direct_allowed {
        V3ExecutionModeEnabledOp::deny(
            V3ExecutionModePlanOp::SelectDirect,
            "direct execution mode is not allowed by policy",
        )
    } else {
        V3ExecutionModeEnabledOp::allow(V3ExecutionModePlanOp::SelectDirect)
    };

    let select_relay = if ctx.native_compact {
        V3ExecutionModeEnabledOp::deny(
            V3ExecutionModePlanOp::SelectRelay,
            "native Responses compact does not support relay mode",
        )
    } else if !ctx.relay_allowed {
        V3ExecutionModeEnabledOp::deny(
            V3ExecutionModePlanOp::SelectRelay,
            "relay execution mode is not allowed by policy",
        )
    } else {
        V3ExecutionModeEnabledOp::allow(V3ExecutionModePlanOp::SelectRelay)
    };

    vec![select_direct, select_relay]
}

pub fn evaluate_execution_mode_transition(
    state: V3ExecutionModePlanState,
    op: V3ExecutionModePlanOp,
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3ExecutionModeTransitionPlan, String> {
    let ops = enabled_execution_mode_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    Ok(match op {
        V3ExecutionModePlanOp::SelectDirect => V3ExecutionModeTransitionPlan::CommitDirect,
        V3ExecutionModePlanOp::SelectRelay => V3ExecutionModeTransitionPlan::CommitRelay,
    })
}

pub fn apply_execution_mode_transition(
    _state: V3ExecutionModePlanState,
    plan: &V3ExecutionModeTransitionPlan,
) -> V3ExecutionModePlanState {
    match *plan {
        V3ExecutionModeTransitionPlan::CommitDirect => V3ExecutionModePlanState::PlannedDirect,
        V3ExecutionModeTransitionPlan::CommitRelay => V3ExecutionModePlanState::PlannedRelay,
    }
}

/// Deterministic mode selection using `enabled_execution_mode_operations` as the
/// single source of truth, preserving exact contract error codes.
pub fn resolve_execution_mode_plan(
    ctx: &V3ExecutionModePlanContext,
) -> Result<V3Execution11ProtocolDecisionMode, V3ExecutionModeRejection> {
    if ctx.native_compact {
        return evaluate_execution_mode_transition(
            V3ExecutionModePlanState::Unplanned,
            V3ExecutionModePlanOp::SelectDirect,
            ctx,
        )
        .map(|_| V3Execution11ProtocolDecisionMode::SameProtocolDirect)
        .map_err(|_| V3ExecutionModeRejection {
            code: "native_compact_direct_not_allowed",
            message: "native Responses compact requires the Direct execution mode".to_string(),
        });
    }

    if ctx.responses_process_requires_relay {
        return evaluate_execution_mode_transition(
            V3ExecutionModePlanState::Unplanned,
            V3ExecutionModePlanOp::SelectRelay,
            ctx,
        )
        .map(|_| V3Execution11ProtocolDecisionMode::HubRelay)
        .map_err(|_| V3ExecutionModeRejection {
            code: "responses_process_chat_relay_not_allowed",
            message: "responses provider process=chat requires relay mode but relay is not allowed"
                .to_string(),
        });
    }

    if ctx.entry_protocol == ctx.selected_provider_protocol {
        if evaluate_execution_mode_transition(
            V3ExecutionModePlanState::Unplanned,
            V3ExecutionModePlanOp::SelectDirect,
            ctx,
        )
        .is_ok()
        {
            return Ok(V3Execution11ProtocolDecisionMode::SameProtocolDirect);
        }
        if evaluate_execution_mode_transition(
            V3ExecutionModePlanState::Unplanned,
            V3ExecutionModePlanOp::SelectRelay,
            ctx,
        )
        .is_ok()
        {
            return Ok(V3Execution11ProtocolDecisionMode::HubRelay);
        }
        return Err(V3ExecutionModeRejection {
            code: "protocol_same_execution_mode_not_allowed",
            message:
                "same protocol selected target requires direct or relay mode but neither is allowed"
                    .to_string(),
        });
    }

    evaluate_execution_mode_transition(
        V3ExecutionModePlanState::Unplanned,
        V3ExecutionModePlanOp::SelectRelay,
        ctx,
    )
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
