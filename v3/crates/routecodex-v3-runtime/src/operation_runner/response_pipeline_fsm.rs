//! Pure zero-IO FSM operator for the V3 Response Pipeline across Direct and Relay.
//!
//! Single source of truth for:
//! - Response stage lifecycle (`RawReceived -> CompatAdjusted -> Normalized -> Governed -> Projected -> Framed / Failed`)
//! - Declarative route profile (`V3ResponsePipelineRoute`) replacing ad-hoc `is_raw` / `frame_at_commit` booleans
//! - Operation enablement (`enabled_response_pipeline_operations`)
//! - Zero-side-effect transition evaluation (`evaluate_response_pipeline_transition`)
//! - Deterministic state folding (`apply_response_pipeline_transition`)
//! - Stateful thin driver (`V3ResponsePipelineDriver`) enforcing legal stage order.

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
    /// Raw provider payload through Compat -> Normalize -> Govern -> Project -> Frame.
    FullJson,
    /// Raw provider payload through Compat -> Normalize -> Govern -> Project; Frame deferred to SSE commit.
    FullDeferredFrame,
    /// Pre-normalized payload through Govern -> Project -> Frame.
    NormalizedJson,
    /// Pre-normalized payload through Govern -> Project; Frame deferred to SSE commit.
    NormalizedDeferredFrame,
    /// Direct single-stage hook invocation (Compat / Govern / Project / Frame).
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
        matches!(self, Self::FullDeferredFrame | Self::NormalizedDeferredFrame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct V3ResponsePipelineEnabledOp {
    pub op: V3ResponsePipelineOp,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl V3ResponsePipelineEnabledOp {
    pub fn allow(op: V3ResponsePipelineOp) -> Self {
        Self {
            op,
            enabled: true,
            reason: None,
        }
    }

    pub fn deny(op: V3ResponsePipelineOp, reason: impl Into<String>) -> Self {
        Self {
            op,
            enabled: false,
            reason: Some(reason.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ResponsePipelineOpContext {
    pub route: V3ResponsePipelineRoute,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ResponsePipelineTransitionPlan {
    Advance { next_state: V3ResponsePipelineState },
}

pub fn enabled_response_pipeline_operations(
    state: V3ResponsePipelineState,
    ctx: &V3ResponsePipelineOpContext,
) -> Vec<V3ResponsePipelineEnabledOp> {
    if state.is_terminal() {
        return vec![
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::AdjustCompat,
                "response pipeline already terminated",
            ),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Normalize,
                "response pipeline already terminated",
            ),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Govern,
                "response pipeline already terminated",
            ),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Project,
                "response pipeline already terminated",
            ),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Frame,
                "response pipeline already terminated",
            ),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Fail,
                "response pipeline already terminated",
            ),
        ];
    }

    if matches!(ctx.route, V3ResponsePipelineRoute::DirectSingleStage) {
        return vec![
            V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::AdjustCompat),
            V3ResponsePipelineEnabledOp::deny(
                V3ResponsePipelineOp::Normalize,
                "direct single-stage route does not run relay normalization",
            ),
            V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Govern),
            V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Project),
            V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Frame),
            V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Fail),
        ];
    }

    let compat = if matches!(state, V3ResponsePipelineState::RawReceived)
        && ctx.route.includes_compat_and_normalize()
    {
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::AdjustCompat)
    } else {
        V3ResponsePipelineEnabledOp::deny(
            V3ResponsePipelineOp::AdjustCompat,
            "compat adjustment requires RawReceived state on a raw route",
        )
    };

    let normalize = if matches!(state, V3ResponsePipelineState::CompatAdjusted)
        && ctx.route.includes_compat_and_normalize()
    {
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Normalize)
    } else {
        V3ResponsePipelineEnabledOp::deny(
            V3ResponsePipelineOp::Normalize,
            "normalization requires CompatAdjusted state on a raw route",
        )
    };

    let govern = if matches!(state, V3ResponsePipelineState::Normalized) {
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Govern)
    } else {
        V3ResponsePipelineEnabledOp::deny(
            V3ResponsePipelineOp::Govern,
            "chat governance requires Normalized state",
        )
    };

    let project = if matches!(state, V3ResponsePipelineState::Governed) {
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Project)
    } else {
        V3ResponsePipelineEnabledOp::deny(
            V3ResponsePipelineOp::Project,
            "client semantic projection requires Governed state",
        )
    };

    let frame = if matches!(state, V3ResponsePipelineState::Projected)
        && !ctx.route.defers_frame_to_commit()
    {
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Frame)
    } else {
        V3ResponsePipelineEnabledOp::deny(
            V3ResponsePipelineOp::Frame,
            "client framing requires Projected state on an immediate-frame route",
        )
    };

    vec![
        compat,
        normalize,
        govern,
        project,
        frame,
        V3ResponsePipelineEnabledOp::allow(V3ResponsePipelineOp::Fail),
    ]
}

pub fn evaluate_response_pipeline_transition(
    state: V3ResponsePipelineState,
    op: V3ResponsePipelineOp,
    ctx: &V3ResponsePipelineOpContext,
) -> Result<V3ResponsePipelineTransitionPlan, String> {
    let ops = enabled_response_pipeline_operations(state, ctx);
    if let Some(entry) = ops.into_iter().find(|entry| entry.op == op) {
        if !entry.enabled {
            return Err(entry
                .reason
                .unwrap_or_else(|| format!("operation {op:?} disabled")));
        }
    }
    let next_state = match op {
        V3ResponsePipelineOp::AdjustCompat => V3ResponsePipelineState::CompatAdjusted,
        V3ResponsePipelineOp::Normalize => V3ResponsePipelineState::Normalized,
        V3ResponsePipelineOp::Govern => V3ResponsePipelineState::Governed,
        V3ResponsePipelineOp::Project => V3ResponsePipelineState::Projected,
        V3ResponsePipelineOp::Frame => V3ResponsePipelineState::Framed,
        V3ResponsePipelineOp::Fail => V3ResponsePipelineState::Failed,
    };
    Ok(V3ResponsePipelineTransitionPlan::Advance { next_state })
}

pub fn apply_response_pipeline_transition(
    _state: V3ResponsePipelineState,
    plan: &V3ResponsePipelineTransitionPlan,
) -> V3ResponsePipelineState {
    match *plan {
        V3ResponsePipelineTransitionPlan::Advance { next_state } => next_state,
    }
}

#[derive(Debug, Clone)]
pub struct V3ResponsePipelineDriver {
    route: V3ResponsePipelineRoute,
    state: V3ResponsePipelineState,
    trace: Vec<&'static str>,
}

impl V3ResponsePipelineDriver {
    pub fn new(route: V3ResponsePipelineRoute) -> Self {
        Self {
            route,
            state: route.initial_state(),
            trace: Vec::with_capacity(5),
        }
    }

    pub fn route(&self) -> V3ResponsePipelineRoute {
        self.route
    }

    pub fn state(&self) -> V3ResponsePipelineState {
        self.state
    }

    pub fn trace(&self) -> &[&'static str] {
        &self.trace
    }

    pub fn advance(&mut self, op: V3ResponsePipelineOp) -> Result<V3ResponsePipelineState, String> {
        let plan = evaluate_response_pipeline_transition(
            self.state,
            op,
            &V3ResponsePipelineOpContext { route: self.route },
        )?;
        self.state = apply_response_pipeline_transition(self.state, &plan);
        if let Some(stage) = op.trace_stage_name() {
            self.trace.push(stage);
        }
        Ok(self.state)
    }

    pub fn mark_failed(&mut self) {
        if !self.state.is_terminal() {
            if let Ok(plan) = evaluate_response_pipeline_transition(
                self.state,
                V3ResponsePipelineOp::Fail,
                &V3ResponsePipelineOpContext { route: self.route },
            ) {
                self.state = apply_response_pipeline_transition(self.state, &plan);
            }
        }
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
