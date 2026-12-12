//! Pure zero-IO FSM operator for the V3 Request Pipeline across Direct and Relay,
//! driven by `table_fsm::TableFsmSpec`.

use super::table_fsm::{TableFsmDriver, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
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
    Ingress,
    Planning,
    Outbound,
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

pub type V3RequestPipelineEnabledOp = TableFsmEnabledOp<V3RequestPipelineOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RequestPipelineOpContext {
    pub slice: V3RequestPipelineSlice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3RequestPipelineTransitionPlan {
    Advance { next_state: V3RequestPipelineState },
}

fn require_slice_state(
    state: V3RequestPipelineState,
    ctx: &V3RequestPipelineOpContext,
    expected_slice: V3RequestPipelineSlice,
    expected_state: V3RequestPipelineState,
    op: V3RequestPipelineOp,
) -> Result<(), String> {
    if matches!(ctx.slice, V3RequestPipelineSlice::SingleStage)
        || (ctx.slice == expected_slice && state == expected_state)
    {
        Ok(())
    } else {
        Err(format!(
            "operation {op:?} is not enabled in state {state:?} for slice {:?}",
            ctx.slice
        ))
    }
}

const REQUEST_PIPELINE_FSM: TableFsmSpec<
    V3RequestPipelineState,
    V3RequestPipelineOp,
    V3RequestPipelineOpContext,
    V3RequestPipelineTransitionPlan,
> = TableFsmSpec {
    is_terminal: V3RequestPipelineState::is_terminal,
    terminal_reason: "request pipeline already terminated",
    rules: &[
        TableFsmOpRule {
            op: V3RequestPipelineOp::Normalize,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Ingress,
                    V3RequestPipelineState::Captured,
                    V3RequestPipelineOp::Normalize,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::Normalized,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::ResolveTarget,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Ingress,
                    V3RequestPipelineState::Normalized,
                    V3RequestPipelineOp::ResolveTarget,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::TargetResolved,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::PlanExecution,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Planning,
                    V3RequestPipelineState::TargetResolved,
                    V3RequestPipelineOp::PlanExecution,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::Planned,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::GovernChatRequest,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Planning,
                    V3RequestPipelineState::Planned,
                    V3RequestPipelineOp::GovernChatRequest,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::Governed,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::ProjectOutbound,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Outbound,
                    V3RequestPipelineState::Governed,
                    V3RequestPipelineOp::ProjectOutbound,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::Projected,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::AdjustCompat,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Outbound,
                    V3RequestPipelineState::Projected,
                    V3RequestPipelineOp::AdjustCompat,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::CompatAdjusted,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::EncodeWire,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Outbound,
                    V3RequestPipelineState::CompatAdjusted,
                    V3RequestPipelineOp::EncodeWire,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::WireEncoded,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::ConstructTransport,
            guard: |s, c| {
                require_slice_state(
                    s,
                    c,
                    V3RequestPipelineSlice::Outbound,
                    V3RequestPipelineState::WireEncoded,
                    V3RequestPipelineOp::ConstructTransport,
                )
            },
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::TransportConstructed,
            },
        },
        TableFsmOpRule {
            op: V3RequestPipelineOp::Fail,
            guard: |_, _| Ok(()),
            plan: |_, _| V3RequestPipelineTransitionPlan::Advance {
                next_state: V3RequestPipelineState::Failed,
            },
        },
    ],
    apply: |_, plan| match *plan {
        V3RequestPipelineTransitionPlan::Advance { next_state } => next_state,
    },
};

pub fn enabled_request_pipeline_operations(
    state: V3RequestPipelineState,
    ctx: &V3RequestPipelineOpContext,
) -> Vec<V3RequestPipelineEnabledOp> {
    REQUEST_PIPELINE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_request_pipeline_transition(
    state: V3RequestPipelineState,
    op: V3RequestPipelineOp,
    ctx: &V3RequestPipelineOpContext,
) -> Result<V3RequestPipelineTransitionPlan, String> {
    REQUEST_PIPELINE_FSM.evaluate(state, op, ctx)
}

pub fn apply_request_pipeline_transition(
    state: V3RequestPipelineState,
    plan: &V3RequestPipelineTransitionPlan,
) -> V3RequestPipelineState {
    REQUEST_PIPELINE_FSM.apply(state, plan)
}

#[derive(Debug, Clone)]
pub struct V3RequestPipelineDriver(
    TableFsmDriver<
        V3RequestPipelineState,
        V3RequestPipelineOp,
        V3RequestPipelineOpContext,
        V3RequestPipelineTransitionPlan,
    >,
);

impl V3RequestPipelineDriver {
    pub fn new(slice: V3RequestPipelineSlice) -> Self {
        Self(TableFsmDriver::new(
            &REQUEST_PIPELINE_FSM,
            slice.initial_state(),
            V3RequestPipelineOpContext { slice },
            None,
        ))
    }

    pub fn slice(&self) -> V3RequestPipelineSlice {
        self.0.ctx().slice
    }

    pub fn state(&self) -> V3RequestPipelineState {
        self.0.state()
    }

    pub fn advance(&mut self, op: V3RequestPipelineOp) -> Result<V3RequestPipelineState, String> {
        self.0.advance(op)
    }

    pub fn mark_failed(&mut self) {
        self.0.mark_terminal(V3RequestPipelineOp::Fail);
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
        assert!(planning
            .advance(V3RequestPipelineOp::GovernChatRequest)
            .is_err());
        assert_eq!(
            planning
                .advance(V3RequestPipelineOp::PlanExecution)
                .unwrap(),
            V3RequestPipelineState::Planned
        );
        assert_eq!(
            planning
                .advance(V3RequestPipelineOp::GovernChatRequest)
                .unwrap(),
            V3RequestPipelineState::Governed
        );

        let mut outbound = V3RequestPipelineDriver::new(V3RequestPipelineSlice::Outbound);
        assert!(outbound.advance(V3RequestPipelineOp::EncodeWire).is_err());
        assert_eq!(
            outbound
                .advance(V3RequestPipelineOp::ProjectOutbound)
                .unwrap(),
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
            outbound
                .advance(V3RequestPipelineOp::ConstructTransport)
                .unwrap(),
            V3RequestPipelineState::TransportConstructed
        );
        assert!(outbound
            .advance(V3RequestPipelineOp::ConstructTransport)
            .is_err());
    }
}
