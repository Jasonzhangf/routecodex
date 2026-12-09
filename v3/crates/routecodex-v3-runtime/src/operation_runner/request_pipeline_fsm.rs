//! Pure zero-IO FSM operator for the V3 Request Pipeline across Direct and Relay.
//!
//! Single source of truth for:
//! - Request stage lifecycle (`Captured -> Normalized -> TargetResolved -> Planned -> Governed -> Projected -> CompatAdjusted -> WireEncoded -> TransportConstructed / Failed`)
//! - Declarative slice profile (`V3RequestPipelineSlice`: `Ingress`, `Planning`, `Outbound`, `SingleStage`)
//! - Operation enablement (`enabled_request_pipeline_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_request_pipeline_transition`)
//! - Deterministic state folding (`apply_request_pipeline_transition`)
//! - Stateful thin driver (`V3RequestPipelineDriver`) enforcing legal stage order.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RequestPipelineState {
    Captured,
    Normalized,
    TargetResolved,
    Planned,
    Governed,
    Projected,
    CompatAdjusted,
    WireEncoded,
    TransportConstructed,
    Failed,
}

impl V3RequestPipelineState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::TransportConstructed | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RequestPipelineOp {
    Normalize,
    ResolveTarget,
    PlanExecution,
    GovernChatRequest,
    ProjectOutbound,
    AdjustCompat,
    EncodeWire,
    ConstructTransport,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3RequestPipelineSlice {
    /// `Captured -> Normalized -> TargetResolved`.
    Ingress,
    /// `TargetResolved -> Planned -> Governed`.
    Planning,
    /// `Governed -> Projected -> CompatAdjusted -> WireEncoded -> TransportConstructed`.
    Outbound,
    /// Single-stage invocation (`Normalize`, `Resolve`, `Plan`, `Govern`, etc.).
    SingleStage,
}

impl V3RequestPipelineSlice {
    pub fn initial_state(self) -> V3RequestPipelineState {
        match self {
            Self::Ingress | Self::SingleStage => V3RequestPipelineState::Captured,
            Self::Planning => V3RequestPipelineState::TargetResolved,
            Self::Outbound => V3RequestPipelineState::Governed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3RequestPipelineEnabledOp {
    pub op: V3RequestPipelineOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3RequestPipelineEnabledOp {
    pub fn allow(op: V3RequestPipelineOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3RequestPipelineOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RequestPipelineOpContext {
    pub slice: V3RequestPipelineSlice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestPipelineTransitionPlan {
    Advance { next_state: V3RequestPipelineState },
}

pub fn enabled_request_pipeline_operations(
    state: V3RequestPipelineState,
    ctx: &V3RequestPipelineOpContext,
) -> Vec<V3RequestPipelineEnabledOp> {
    let all_ops = [
        V3RequestPipelineOp::Normalize,
        V3RequestPipelineOp::ResolveTarget,
        V3RequestPipelineOp::PlanExecution,
        V3RequestPipelineOp::GovernChatRequest,
        V3RequestPipelineOp::ProjectOutbound,
        V3RequestPipelineOp::AdjustCompat,
        V3RequestPipelineOp::EncodeWire,
        V3RequestPipelineOp::ConstructTransport,
        V3RequestPipelineOp::Fail,
    ];

    if state.is_terminal() {
        return all_ops
            .into_iter()
            .map(|op| V3RequestPipelineEnabledOp::deny(op, "request pipeline already terminated"))
            .collect();
    }

    if matches!(ctx.slice, V3RequestPipelineSlice::SingleStage) {
        return all_ops
            .into_iter()
            .map(V3RequestPipelineEnabledOp::allow)
            .collect();
    }

    let allowed_next = match (ctx.slice, state) {
        (V3RequestPipelineSlice::Ingress, V3RequestPipelineState::Captured) => {
            Some(V3RequestPipelineOp::Normalize)
        }
        (V3RequestPipelineSlice::Ingress, V3RequestPipelineState::Normalized) => {
            Some(V3RequestPipelineOp::ResolveTarget)
        }
        (V3RequestPipelineSlice::Planning, V3RequestPipelineState::TargetResolved) => {
            Some(V3RequestPipelineOp::PlanExecution)
        }
        (V3RequestPipelineSlice::Planning, V3RequestPipelineState::Planned) => {
            Some(V3RequestPipelineOp::GovernChatRequest)
        }
        (V3RequestPipelineSlice::Outbound, V3RequestPipelineState::Governed) => {
            Some(V3RequestPipelineOp::ProjectOutbound)
        }
        (V3RequestPipelineSlice::Outbound, V3RequestPipelineState::Projected) => {
            Some(V3RequestPipelineOp::AdjustCompat)
        }
        (V3RequestPipelineSlice::Outbound, V3RequestPipelineState::CompatAdjusted) => {
            Some(V3RequestPipelineOp::EncodeWire)
        }
        (V3RequestPipelineSlice::Outbound, V3RequestPipelineState::WireEncoded) => {
            Some(V3RequestPipelineOp::ConstructTransport)
        }
        _ => None,
    };

    all_ops
        .into_iter()
        .map(|op| {
            if op == V3RequestPipelineOp::Fail || Some(op) == allowed_next {
                V3RequestPipelineEnabledOp::allow(op)
            } else {
                V3RequestPipelineEnabledOp::deny(
                    op,
                    format!("operation {op:?} is not enabled in state {state:?} for slice {:?}", ctx.slice),
                )
            }
        })
        .collect()
}

pub fn evaluate_request_pipeline_transition(
    state: V3RequestPipelineState,
    op: V3RequestPipelineOp,
    ctx: &V3RequestPipelineOpContext,
) -> Result<V3RequestPipelineTransitionPlan, String> {
    let ops = enabled_request_pipeline_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    let next_state = match op {
        V3RequestPipelineOp::Normalize => V3RequestPipelineState::Normalized,
        V3RequestPipelineOp::ResolveTarget => V3RequestPipelineState::TargetResolved,
        V3RequestPipelineOp::PlanExecution => V3RequestPipelineState::Planned,
        V3RequestPipelineOp::GovernChatRequest => V3RequestPipelineState::Governed,
        V3RequestPipelineOp::ProjectOutbound => V3RequestPipelineState::Projected,
        V3RequestPipelineOp::AdjustCompat => V3RequestPipelineState::CompatAdjusted,
        V3RequestPipelineOp::EncodeWire => V3RequestPipelineState::WireEncoded,
        V3RequestPipelineOp::ConstructTransport => V3RequestPipelineState::TransportConstructed,
        V3RequestPipelineOp::Fail => V3RequestPipelineState::Failed,
    };
    Ok(V3RequestPipelineTransitionPlan::Advance { next_state })
}

pub fn apply_request_pipeline_transition(
    _state: V3RequestPipelineState,
    plan: &V3RequestPipelineTransitionPlan,
) -> V3RequestPipelineState {
    match *plan {
        V3RequestPipelineTransitionPlan::Advance { next_state } => next_state,
    }
}

#[derive(Debug, Clone)]
pub struct V3RequestPipelineDriver {
    slice: V3RequestPipelineSlice,
    state: V3RequestPipelineState,
}

impl V3RequestPipelineDriver {
    pub fn new(slice: V3RequestPipelineSlice) -> Self {
        Self {
            slice,
            state: slice.initial_state(),
        }
    }

    pub fn slice(&self) -> V3RequestPipelineSlice {
        self.slice
    }

    pub fn state(&self) -> V3RequestPipelineState {
        self.state
    }

    pub fn advance(&mut self, op: V3RequestPipelineOp) -> Result<V3RequestPipelineState, String> {
        let plan = evaluate_request_pipeline_transition(
            self.state,
            op,
            &V3RequestPipelineOpContext { slice: self.slice },
        )?;
        self.state = apply_request_pipeline_transition(self.state, &plan);
        Ok(self.state)
    }

    pub fn mark_failed(&mut self) {
        if !self.state.is_terminal() {
            if let Ok(plan) = evaluate_request_pipeline_transition(
                self.state,
                V3RequestPipelineOp::Fail,
                &V3RequestPipelineOpContext { slice: self.slice },
            ) {
                self.state = apply_request_pipeline_transition(self.state, &plan);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ingress_planning_and_outbound_slices_enforce_exact_stage_order() {
        let mut ingress = V3RequestPipelineDriver::new(V3RequestPipelineSlice::Ingress);
        assert!(ingress.advance(V3RequestPipelineOp::ResolveTarget).is_err());
        assert_eq!(
            ingress.advance(V3RequestPipelineOp::Normalize).unwrap(),
            V3RequestPipelineState::Normalized
        );
        assert_eq!(
            ingress.advance(V3RequestPipelineOp::ResolveTarget).unwrap(),
            V3RequestPipelineState::TargetResolved
        );
        assert!(ingress.advance(V3RequestPipelineOp::PlanExecution).is_err());

        let mut planning = V3RequestPipelineDriver::new(V3RequestPipelineSlice::Planning);
        assert!(planning.advance(V3RequestPipelineOp::GovernChatRequest).is_err());
        assert_eq!(
            planning.advance(V3RequestPipelineOp::PlanExecution).unwrap(),
            V3RequestPipelineState::Planned
        );
        assert_eq!(
            planning.advance(V3RequestPipelineOp::GovernChatRequest).unwrap(),
            V3RequestPipelineState::Governed
        );

        let mut outbound = V3RequestPipelineDriver::new(V3RequestPipelineSlice::Outbound);
        assert!(outbound.advance(V3RequestPipelineOp::EncodeWire).is_err());
        assert_eq!(
            outbound.advance(V3RequestPipelineOp::ProjectOutbound).unwrap(),
            V3RequestPipelineState::Projected
        );
        assert_eq!(
            outbound.advance(V3RequestPipelineOp::AdjustCompat).unwrap(),
            V3RequestPipelineState::CompatAdjusted
        );
        assert_eq!(
            outbound.advance(V3RequestPipelineOp::EncodeWire).unwrap(),
            V3RequestPipelineState::WireEncoded
        );
        assert_eq!(
            outbound.advance(V3RequestPipelineOp::ConstructTransport).unwrap(),
            V3RequestPipelineState::TransportConstructed
        );
        assert!(outbound.advance(V3RequestPipelineOp::ConstructTransport).is_err());
    }
}
