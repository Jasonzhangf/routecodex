//! Pure zero-IO FSM operator for the V3 Error Pipeline (`Err01 -> Err06`),
//! driven by `table_fsm::TableFsmSpec`.

use super::table_fsm::{TableFsmDriver, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ErrorPipelineState {
    Idle,
    SourceRaised,
    Classified,
    LocalActionResolved,
    ExhaustionEvaluated,
    DecisionEmitted,
    TerminalProjected,
    Faulted,
}

impl V3ErrorPipelineState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::TerminalProjected | Self::Faulted)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ErrorPipelineOp {
    RaiseSource,
    Classify,
    ResolveLocalAction,
    EvaluateExhaustion,
    EmitDecision,
    ProjectTerminal,
    Fault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ErrorPipelineSlice {
    Decision02To05,
    SingleStage,
}

impl V3ErrorPipelineSlice {
    pub fn initial_state(self) -> V3ErrorPipelineState {
        match self {
            Self::Decision02To05 => V3ErrorPipelineState::SourceRaised,
            Self::SingleStage => V3ErrorPipelineState::Idle,
        }
    }
}

pub type V3ErrorPipelineEnabledOp = TableFsmEnabledOp<V3ErrorPipelineOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ErrorPipelineOpContext {
    pub slice: V3ErrorPipelineSlice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ErrorPipelineTransitionPlan {
    Advance { next_state: V3ErrorPipelineState },
}

fn require_error_step(
    state: V3ErrorPipelineState,
    ctx: &V3ErrorPipelineOpContext,
    expected_state: Option<V3ErrorPipelineState>,
    op: V3ErrorPipelineOp,
) -> Result<(), String> {
    if matches!(ctx.slice, V3ErrorPipelineSlice::SingleStage) || expected_state == Some(state) {
        Ok(())
    } else {
        Err(format!(
            "operation {op:?} is not enabled in state {state:?} for slice {:?}",
            ctx.slice
        ))
    }
}

const ERROR_PIPELINE_FSM: TableFsmSpec<
    V3ErrorPipelineState,
    V3ErrorPipelineOp,
    V3ErrorPipelineOpContext,
    V3ErrorPipelineTransitionPlan,
> = TableFsmSpec {
    is_terminal: V3ErrorPipelineState::is_terminal,
    terminal_reason: "error pipeline already terminated",
    rules: &[
        TableFsmOpRule {
            op: V3ErrorPipelineOp::RaiseSource,
            guard: |s, c| require_error_step(s, c, None, V3ErrorPipelineOp::RaiseSource),
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::SourceRaised,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::Classify,
            guard: |s, c| {
                require_error_step(
                    s,
                    c,
                    Some(V3ErrorPipelineState::SourceRaised),
                    V3ErrorPipelineOp::Classify,
                )
            },
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::Classified,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::ResolveLocalAction,
            guard: |s, c| {
                require_error_step(
                    s,
                    c,
                    Some(V3ErrorPipelineState::Classified),
                    V3ErrorPipelineOp::ResolveLocalAction,
                )
            },
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::LocalActionResolved,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::EvaluateExhaustion,
            guard: |s, c| {
                require_error_step(
                    s,
                    c,
                    Some(V3ErrorPipelineState::LocalActionResolved),
                    V3ErrorPipelineOp::EvaluateExhaustion,
                )
            },
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::ExhaustionEvaluated,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::EmitDecision,
            guard: |s, c| {
                require_error_step(
                    s,
                    c,
                    Some(V3ErrorPipelineState::ExhaustionEvaluated),
                    V3ErrorPipelineOp::EmitDecision,
                )
            },
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::DecisionEmitted,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::ProjectTerminal,
            guard: |s, c| require_error_step(s, c, None, V3ErrorPipelineOp::ProjectTerminal),
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::TerminalProjected,
            },
        },
        TableFsmOpRule {
            op: V3ErrorPipelineOp::Fault,
            guard: |_, _| Ok(()),
            plan: |_, _| V3ErrorPipelineTransitionPlan::Advance {
                next_state: V3ErrorPipelineState::Faulted,
            },
        },
    ],
    apply: |_, plan| match *plan {
        V3ErrorPipelineTransitionPlan::Advance { next_state } => next_state,
    },
};

pub fn enabled_error_pipeline_operations(
    state: V3ErrorPipelineState,
    ctx: &V3ErrorPipelineOpContext,
) -> Vec<V3ErrorPipelineEnabledOp> {
    ERROR_PIPELINE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_error_pipeline_transition(
    state: V3ErrorPipelineState,
    op: V3ErrorPipelineOp,
    ctx: &V3ErrorPipelineOpContext,
) -> Result<V3ErrorPipelineTransitionPlan, String> {
    ERROR_PIPELINE_FSM.evaluate(state, op, ctx)
}

pub fn apply_error_pipeline_transition(
    state: V3ErrorPipelineState,
    plan: &V3ErrorPipelineTransitionPlan,
) -> V3ErrorPipelineState {
    ERROR_PIPELINE_FSM.apply(state, plan)
}

#[derive(Debug, Clone)]
pub struct V3ErrorPipelineDriver(
    TableFsmDriver<
        V3ErrorPipelineState,
        V3ErrorPipelineOp,
        V3ErrorPipelineOpContext,
        V3ErrorPipelineTransitionPlan,
    >,
);

impl V3ErrorPipelineDriver {
    pub fn new(slice: V3ErrorPipelineSlice) -> Self {
        Self(TableFsmDriver::new(
            &ERROR_PIPELINE_FSM,
            slice.initial_state(),
            V3ErrorPipelineOpContext { slice },
            None,
        ))
    }

    pub fn state(&self) -> V3ErrorPipelineState {
        self.0.state()
    }

    pub fn advance(&mut self, op: V3ErrorPipelineOp) -> Result<V3ErrorPipelineState, String> {
        self.0.advance(op)
    }

    pub fn mark_faulted(&mut self) {
        self.0.mark_terminal(V3ErrorPipelineOp::Fault);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_02_to_05_slice_enforces_exact_stage_order() {
        let mut driver = V3ErrorPipelineDriver::new(V3ErrorPipelineSlice::Decision02To05);
        assert!(driver.advance(V3ErrorPipelineOp::EmitDecision).is_err());
        assert_eq!(
            driver.advance(V3ErrorPipelineOp::Classify).unwrap(),
            V3ErrorPipelineState::Classified
        );
        assert_eq!(
            driver
                .advance(V3ErrorPipelineOp::ResolveLocalAction)
                .unwrap(),
            V3ErrorPipelineState::LocalActionResolved
        );
        assert_eq!(
            driver
                .advance(V3ErrorPipelineOp::EvaluateExhaustion)
                .unwrap(),
            V3ErrorPipelineState::ExhaustionEvaluated
        );
        assert_eq!(
            driver.advance(V3ErrorPipelineOp::EmitDecision).unwrap(),
            V3ErrorPipelineState::DecisionEmitted
        );
        assert!(driver.advance(V3ErrorPipelineOp::EmitDecision).is_err());
    }
}
