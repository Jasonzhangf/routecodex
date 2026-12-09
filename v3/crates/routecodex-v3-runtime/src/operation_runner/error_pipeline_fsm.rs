//! Pure zero-IO FSM operator for the V3 Error Pipeline (`Err01 -> Err02 -> Err03 -> Err04 -> Err05 -> Err06`).
//!
//! Single source of truth for:
//! - Error stage lifecycle (`Idle -> SourceRaised -> Classified -> LocalActionResolved -> ExhaustionEvaluated -> DecisionEmitted -> TerminalProjected / Faulted`)
//! - Declarative slice profile (`V3ErrorPipelineSlice`: `Decision02To05`, `SingleStage`)
//! - Operation enablement (`enabled_error_pipeline_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_error_pipeline_transition`)
//! - Deterministic state folding (`apply_error_pipeline_transition`)
//! - Stateful thin driver (`V3ErrorPipelineDriver`) enforcing legal stage order.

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
    /// `SourceRaised -> Classified -> LocalActionResolved -> ExhaustionEvaluated -> DecisionEmitted`.
    Decision02To05,
    /// Standalone stage execution (`Err01`, `Err06`, or single-node slice).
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ErrorPipelineEnabledOp {
    pub op: V3ErrorPipelineOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3ErrorPipelineEnabledOp {
    pub fn allow(op: V3ErrorPipelineOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3ErrorPipelineOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ErrorPipelineOpContext {
    pub slice: V3ErrorPipelineSlice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ErrorPipelineTransitionPlan {
    Advance { next_state: V3ErrorPipelineState },
}

pub fn enabled_error_pipeline_operations(
    state: V3ErrorPipelineState,
    ctx: &V3ErrorPipelineOpContext,
) -> Vec<V3ErrorPipelineEnabledOp> {
    let all_ops = [
        V3ErrorPipelineOp::RaiseSource,
        V3ErrorPipelineOp::Classify,
        V3ErrorPipelineOp::ResolveLocalAction,
        V3ErrorPipelineOp::EvaluateExhaustion,
        V3ErrorPipelineOp::EmitDecision,
        V3ErrorPipelineOp::ProjectTerminal,
        V3ErrorPipelineOp::Fault,
    ];

    if state.is_terminal() {
        return all_ops
            .into_iter()
            .map(|op| V3ErrorPipelineEnabledOp::deny(op, "error pipeline already terminated"))
            .collect();
    }

    if matches!(ctx.slice, V3ErrorPipelineSlice::SingleStage) {
        return all_ops
            .into_iter()
            .map(V3ErrorPipelineEnabledOp::allow)
            .collect();
    }

    let allowed_next = match state {
        V3ErrorPipelineState::SourceRaised => Some(V3ErrorPipelineOp::Classify),
        V3ErrorPipelineState::Classified => Some(V3ErrorPipelineOp::ResolveLocalAction),
        V3ErrorPipelineState::LocalActionResolved => Some(V3ErrorPipelineOp::EvaluateExhaustion),
        V3ErrorPipelineState::ExhaustionEvaluated => Some(V3ErrorPipelineOp::EmitDecision),
        _ => None,
    };

    all_ops
        .into_iter()
        .map(|op| {
            if op == V3ErrorPipelineOp::Fault || Some(op) == allowed_next {
                V3ErrorPipelineEnabledOp::allow(op)
            } else {
                V3ErrorPipelineEnabledOp::deny(
                    op,
                    format!(
                        "operation {op:?} is not enabled in state {state:?} for slice {:?}",
                        ctx.slice
                    ),
                )
            }
        })
        .collect()
}

pub fn evaluate_error_pipeline_transition(
    state: V3ErrorPipelineState,
    op: V3ErrorPipelineOp,
    ctx: &V3ErrorPipelineOpContext,
) -> Result<V3ErrorPipelineTransitionPlan, String> {
    let ops = enabled_error_pipeline_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    let next_state = match op {
        V3ErrorPipelineOp::RaiseSource => V3ErrorPipelineState::SourceRaised,
        V3ErrorPipelineOp::Classify => V3ErrorPipelineState::Classified,
        V3ErrorPipelineOp::ResolveLocalAction => V3ErrorPipelineState::LocalActionResolved,
        V3ErrorPipelineOp::EvaluateExhaustion => V3ErrorPipelineState::ExhaustionEvaluated,
        V3ErrorPipelineOp::EmitDecision => V3ErrorPipelineState::DecisionEmitted,
        V3ErrorPipelineOp::ProjectTerminal => V3ErrorPipelineState::TerminalProjected,
        V3ErrorPipelineOp::Fault => V3ErrorPipelineState::Faulted,
    };
    Ok(V3ErrorPipelineTransitionPlan::Advance { next_state })
}

pub fn apply_error_pipeline_transition(
    _state: V3ErrorPipelineState,
    plan: &V3ErrorPipelineTransitionPlan,
) -> V3ErrorPipelineState {
    match *plan {
        V3ErrorPipelineTransitionPlan::Advance { next_state } => next_state,
    }
}

#[derive(Debug, Clone)]
pub struct V3ErrorPipelineDriver {
    slice: V3ErrorPipelineSlice,
    state: V3ErrorPipelineState,
}

impl V3ErrorPipelineDriver {
    pub fn new(slice: V3ErrorPipelineSlice) -> Self {
        Self {
            slice,
            state: slice.initial_state(),
        }
    }

    pub fn state(&self) -> V3ErrorPipelineState {
        self.state
    }

    pub fn advance(&mut self, op: V3ErrorPipelineOp) -> Result<V3ErrorPipelineState, String> {
        let plan = evaluate_error_pipeline_transition(
            self.state,
            op,
            &V3ErrorPipelineOpContext { slice: self.slice },
        )?;
        self.state = apply_error_pipeline_transition(self.state, &plan);
        Ok(self.state)
    }

    pub fn mark_faulted(&mut self) {
        if !self.state.is_terminal() {
            if let Ok(plan) = evaluate_error_pipeline_transition(
                self.state,
                V3ErrorPipelineOp::Fault,
                &V3ErrorPipelineOpContext { slice: self.slice },
            ) {
                self.state = apply_error_pipeline_transition(self.state, &plan);
            }
        }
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
