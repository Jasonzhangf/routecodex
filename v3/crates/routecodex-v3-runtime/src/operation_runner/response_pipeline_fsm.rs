//! Pure zero-IO FSM operator for the V3 Response Pipeline across Direct and Relay,
//! driven by `table_fsm::TableFsmSpec`.

use super::table_fsm::{TableFsmDriver, TableFsmEnabledOp, TableFsmOpRule, TableFsmSpec};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ResponsePipelineState {
    RawReceived,
    CompatAdjusted,
    Normalized,
    Governed,
    Projected,
    Framed,
    Failed,
}

impl V3ResponsePipelineState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Framed | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ResponsePipelineOp {
    AdjustCompat,
    Normalize,
    Govern,
    Project,
    Frame,
    Fail,
}

impl V3ResponsePipelineOp {
    pub fn trace_stage_name(self) -> Option<&'static str> {
        match self {
            Self::AdjustCompat => Some("ProviderRespCompat02ProviderCompat"),
            Self::Normalize => Some("V3HubRespInbound02Normalized"),
            Self::Govern => Some("V3HubRespChatProcess03Governed"),
            Self::Project => Some("V3HubRespOutbound05ClientSemantic"),
            Self::Frame => Some("V3ServerRespOutbound06ClientFrame"),
            Self::Fail => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum V3ResponsePipelineRoute {
    FullJson,
    FullDeferredFrame,
    NormalizedJson,
    NormalizedDeferredFrame,
    DirectSingleStage,
}

impl V3ResponsePipelineRoute {
    pub fn initial_state(self) -> V3ResponsePipelineState {
        match self {
            Self::FullJson | Self::FullDeferredFrame | Self::DirectSingleStage => {
                V3ResponsePipelineState::RawReceived
            }
            Self::NormalizedJson | Self::NormalizedDeferredFrame => {
                V3ResponsePipelineState::Normalized
            }
        }
    }

    pub fn includes_compat_and_normalize(self) -> bool {
        matches!(self, Self::FullJson | Self::FullDeferredFrame)
    }

    pub fn defers_frame_to_commit(self) -> bool {
        matches!(
            self,
            Self::FullDeferredFrame | Self::NormalizedDeferredFrame
        )
    }
}

pub type V3ResponsePipelineEnabledOp = TableFsmEnabledOp<V3ResponsePipelineOp>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ResponsePipelineOpContext {
    pub route: V3ResponsePipelineRoute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsePipelineTransitionPlan {
    Advance { next_state: V3ResponsePipelineState },
}

const RESPONSE_PIPELINE_FSM: TableFsmSpec<
    V3ResponsePipelineState,
    V3ResponsePipelineOp,
    V3ResponsePipelineOpContext,
    V3ResponsePipelineTransitionPlan,
> = TableFsmSpec {
    is_terminal: V3ResponsePipelineState::is_terminal,
    terminal_reason: "response pipeline already terminated",
    rules: &[
        TableFsmOpRule {
            op: V3ResponsePipelineOp::AdjustCompat,
            guard: |s, c| {
                if matches!(c.route, V3ResponsePipelineRoute::DirectSingleStage)
                    || (s == V3ResponsePipelineState::RawReceived
                        && c.route.includes_compat_and_normalize())
                {
                    Ok(())
                } else {
                    Err("compat adjustment requires RawReceived state on a raw route".into())
                }
            },
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::CompatAdjusted,
            },
        },
        TableFsmOpRule {
            op: V3ResponsePipelineOp::Normalize,
            guard: |s, c| {
                if matches!(c.route, V3ResponsePipelineRoute::DirectSingleStage) {
                    Err("direct single-stage route does not run relay normalization".into())
                } else if s == V3ResponsePipelineState::CompatAdjusted
                    && c.route.includes_compat_and_normalize()
                {
                    Ok(())
                } else {
                    Err("normalization requires CompatAdjusted state on a raw route".into())
                }
            },
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::Normalized,
            },
        },
        TableFsmOpRule {
            op: V3ResponsePipelineOp::Govern,
            guard: |s, c| {
                if matches!(c.route, V3ResponsePipelineRoute::DirectSingleStage)
                    || s == V3ResponsePipelineState::Normalized
                {
                    Ok(())
                } else {
                    Err("chat governance requires Normalized state".into())
                }
            },
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::Governed,
            },
        },
        TableFsmOpRule {
            op: V3ResponsePipelineOp::Project,
            guard: |s, c| {
                if matches!(c.route, V3ResponsePipelineRoute::DirectSingleStage)
                    || s == V3ResponsePipelineState::Governed
                {
                    Ok(())
                } else {
                    Err("client semantic projection requires Governed state".into())
                }
            },
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::Projected,
            },
        },
        TableFsmOpRule {
            op: V3ResponsePipelineOp::Frame,
            guard: |s, c| {
                if matches!(c.route, V3ResponsePipelineRoute::DirectSingleStage)
                    || (s == V3ResponsePipelineState::Projected
                        && !c.route.defers_frame_to_commit())
                {
                    Ok(())
                } else {
                    Err(
                        "client framing requires Projected state on an immediate-frame route"
                            .into(),
                    )
                }
            },
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::Framed,
            },
        },
        TableFsmOpRule {
            op: V3ResponsePipelineOp::Fail,
            guard: |_, _| Ok(()),
            plan: |_, _| V3ResponsePipelineTransitionPlan::Advance {
                next_state: V3ResponsePipelineState::Failed,
            },
        },
    ],
    apply: |_, plan| match *plan {
        V3ResponsePipelineTransitionPlan::Advance { next_state } => next_state,
    },
};

pub fn enabled_response_pipeline_operations(
    state: V3ResponsePipelineState,
    ctx: &V3ResponsePipelineOpContext,
) -> Vec<V3ResponsePipelineEnabledOp> {
    RESPONSE_PIPELINE_FSM.enabled_operations(state, ctx)
}

pub fn evaluate_response_pipeline_transition(
    state: V3ResponsePipelineState,
    op: V3ResponsePipelineOp,
    ctx: &V3ResponsePipelineOpContext,
) -> Result<V3ResponsePipelineTransitionPlan, String> {
    RESPONSE_PIPELINE_FSM.evaluate(state, op, ctx)
}

pub fn apply_response_pipeline_transition(
    state: V3ResponsePipelineState,
    plan: &V3ResponsePipelineTransitionPlan,
) -> V3ResponsePipelineState {
    RESPONSE_PIPELINE_FSM.apply(state, plan)
}

#[derive(Debug, Clone)]
pub struct V3ResponsePipelineDriver(
    TableFsmDriver<
        V3ResponsePipelineState,
        V3ResponsePipelineOp,
        V3ResponsePipelineOpContext,
        V3ResponsePipelineTransitionPlan,
    >,
);

impl V3ResponsePipelineDriver {
    pub fn new(route: V3ResponsePipelineRoute) -> Self {
        Self(TableFsmDriver::new(
            &RESPONSE_PIPELINE_FSM,
            route.initial_state(),
            V3ResponsePipelineOpContext { route },
            Some(V3ResponsePipelineOp::trace_stage_name),
        ))
    }

    pub fn route(&self) -> V3ResponsePipelineRoute {
        self.0.ctx().route
    }

    pub fn state(&self) -> V3ResponsePipelineState {
        self.0.state()
    }

    pub fn trace(&self) -> &[&'static str] {
        self.0.trace()
    }

    pub fn advance(&mut self, op: V3ResponsePipelineOp) -> Result<V3ResponsePipelineState, String> {
        self.0.advance(op)
    }

    pub fn mark_failed(&mut self) {
        self.0.mark_terminal(V3ResponsePipelineOp::Fail);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_json_route_enforces_exact_stage_order() {
        let mut driver = V3ResponsePipelineDriver::new(V3ResponsePipelineRoute::FullJson);
        assert!(driver.advance(V3ResponsePipelineOp::Govern).is_err());
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::AdjustCompat).unwrap(),
            V3ResponsePipelineState::CompatAdjusted
        );
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Normalize).unwrap(),
            V3ResponsePipelineState::Normalized
        );
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Govern).unwrap(),
            V3ResponsePipelineState::Governed
        );
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Project).unwrap(),
            V3ResponsePipelineState::Projected
        );
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Frame).unwrap(),
            V3ResponsePipelineState::Framed
        );
        assert!(driver.advance(V3ResponsePipelineOp::Frame).is_err());
        assert_eq!(
            driver.trace(),
            &[
                "ProviderRespCompat02ProviderCompat",
                "V3HubRespInbound02Normalized",
                "V3HubRespChatProcess03Governed",
                "V3HubRespOutbound05ClientSemantic",
                "V3ServerRespOutbound06ClientFrame",
            ]
        );
    }

    #[test]
    fn normalized_deferred_frame_route_starts_at_normalized_and_blocks_inline_frame() {
        let mut driver =
            V3ResponsePipelineDriver::new(V3ResponsePipelineRoute::NormalizedDeferredFrame);
        assert!(driver.advance(V3ResponsePipelineOp::AdjustCompat).is_err());
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Govern).unwrap(),
            V3ResponsePipelineState::Governed
        );
        assert_eq!(
            driver.advance(V3ResponsePipelineOp::Project).unwrap(),
            V3ResponsePipelineState::Projected
        );
        assert!(driver.advance(V3ResponsePipelineOp::Frame).is_err());
    }
}
