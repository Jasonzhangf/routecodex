// @chip:circuit-pure
//! Pure zero-branch error-chain circuits (`error_err02..05` and `error_err06`).
//!
//! Every step is declared through `StaticChain::bind_chips`; terminal/arc
//! validation is delegated to the shared L0 `routecodex.v3.l0.validate_arc_output`
//! chip and the typed `routecodex_v3_error` builders.

#[cfg(feature = "test-hooks")]
use super::precompiled::record_error_completion;
use super::precompiled::{validate_prepared_node_input, validate_prepared_node_output};
use super::{OperationRunnerError, V3OperationGraph};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::table_fsm;
use routecodex_v3_error::{
    build_v3_error_06_client_projected_from_v3_error_05, V3Error01SourceRaised,
    V3Error02Classified, V3Error03TargetLocalAction, V3Error04TargetExhaustionDecision,
    V3Error05ExecutionDecision, V3Error05TerminalDecision, V3Error06ClientProjected,
    V3ErrorActionScope,
};
use serde_json::Value;

pub(super) struct V3PrecompiledErrorDecisionContext {
    pub source_projection: Value,
    pub scope: V3ErrorActionScope,
    pub route_pool_remaining_after_exclusion: usize,
    pub default_pool_available: bool,
    pub classify: fn(V3Error01SourceRaised) -> Result<V3Error02Classified, String>,
    pub local_action:
        fn(V3Error02Classified, V3ErrorActionScope, usize) -> V3Error03TargetLocalAction,
    pub exhaustion:
        fn(V3Error03TargetLocalAction, usize, bool) -> V3Error04TargetExhaustionDecision,
    pub decide: fn(V3Error04TargetExhaustionDecision) -> V3Error05ExecutionDecision,
}

fn chip_precompiled_err02_classify(
    ctx: &V3PrecompiledErrorDecisionContext,
    source: V3Error01SourceRaised,
) -> Result<V3Error02Classified, String> {
    validate_prepared_node_input(
        V3OperationGraph::Error,
        "error_err02_classified",
        &ctx.source_projection,
    )?;
    let classified = (ctx.classify)(source)?;
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err02_classified");
    Ok(classified)
}

fn chip_precompiled_err03_local_action(
    ctx: &V3PrecompiledErrorDecisionContext,
    classified: V3Error02Classified,
) -> Result<V3Error03TargetLocalAction, String> {
    let local = (ctx.local_action)(
        classified,
        ctx.scope.clone(),
        ctx.route_pool_remaining_after_exclusion,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err03_target_local_action");
    Ok(local)
}

fn chip_precompiled_err04_exhaustion(
    ctx: &V3PrecompiledErrorDecisionContext,
    local: V3Error03TargetLocalAction,
) -> Result<V3Error04TargetExhaustionDecision, String> {
    let exhaustion = (ctx.exhaustion)(
        local,
        ctx.route_pool_remaining_after_exclusion,
        ctx.default_pool_available,
    );
    #[cfg(feature = "test-hooks")]
    record_error_completion("error_err04_target_exhaustion");
    Ok(exhaustion)
}

impl
    table_fsm::l0_chips::V3L0JsonProjectionPolicy<
        V3Error04TargetExhaustionDecision,
        V3Error05ExecutionDecision,
    > for V3PrecompiledErrorDecisionContext
{
    fn project_payload(
        &self,
        exhaustion: V3Error04TargetExhaustionDecision,
    ) -> Result<V3Error05ExecutionDecision, String> {
        Ok((self.decide)(exhaustion))
    }

    fn serialization_error(&self, error: serde_json::Error) -> String {
        error.to_string()
    }
}

impl table_fsm::l0_chips::V3L0ArcOutputGatePolicy<(Value, V3Error05ExecutionDecision)>
    for V3PrecompiledErrorDecisionContext
{
    fn validate_arc_output(
        &self,
        payload: &(Value, V3Error05ExecutionDecision),
    ) -> Result<(), String> {
        validate_prepared_node_output(
            V3OperationGraph::Error,
            "error_err05_execution_decision",
            &payload.0,
        )?;
        #[cfg(feature = "test-hooks")]
        record_error_completion("error_err05_execution_decision");
        Ok(())
    }
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub(super) fn precompiled_error_02_to_05_circuit() -> impl CompositeChip<V3PrecompiledErrorDecisionContext, V3Error01SourceRaised, (Value, V3Error05ExecutionDecision)> {
    use table_fsm::l0_chips::{l0_project_json_payload, l0_validate_arc_output};
    StaticChain::bind_chips(
        "v3.operation_runner.error.error_err02_to_error_err05",
        "error-source",
        "error-execution-decision",
        [
            Chip::new(
                "error_err02_classified",
                "error-source",
                "error-classified",
                Effect::Read,
                chip_precompiled_err02_classify,
            ),
            Chip::new(
                "error_err03_target_local_action",
                "error-classified",
                "error-target-local-action",
                Effect::Pure,
                chip_precompiled_err03_local_action,
            ),
            Chip::new(
                "error_err04_target_exhaustion",
                "error-target-local-action",
                "error-target-exhaustion",
                Effect::Read,
                chip_precompiled_err04_exhaustion,
            ),
            Chip::new(
                "routecodex.v3.l0.project_json_payload",
                "error-target-exhaustion",
                "error-execution-decision-candidate",
                Effect::Read,
                l0_project_json_payload,
            ),
            Chip::new(
                "routecodex.v3.l0.validate_arc_output",
                "error-execution-decision-candidate",
                "error-execution-decision",
                Effect::Read,
                l0_validate_arc_output,
            ),
        ],
    )
}

pub(super) fn run_precompiled_error_02_to_05(
    ctx: &V3PrecompiledErrorDecisionContext,
    source: V3Error01SourceRaised,
) -> Result<(Value, V3Error05ExecutionDecision), OperationRunnerError> {
    precompiled_error_02_to_05_circuit()
        .run(ctx, source)
        .map_err(OperationRunnerError::new)
}

pub(super) struct V3PrecompiledErrorTerminalContext {
    pub decision_projection: Value,
}

impl
    table_fsm::l0_chips::V3L0JsonProjectionPolicy<
        V3Error05TerminalDecision,
        V3Error06ClientProjected,
    > for V3PrecompiledErrorTerminalContext
{
    fn project_payload(
        &self,
        terminal: V3Error05TerminalDecision,
    ) -> Result<V3Error06ClientProjected, String> {
        validate_prepared_node_input(
            V3OperationGraph::Error,
            "error_err06_client_projected",
            &self.decision_projection,
        )?;
        Ok(build_v3_error_06_client_projected_from_v3_error_05(
            terminal,
        ))
    }

    fn serialization_error(&self, error: serde_json::Error) -> String {
        format!("Error06 projection serialization failed: {error}")
    }
}

impl table_fsm::l0_chips::V3L0ArcOutputGatePolicy<(Value, V3Error06ClientProjected)>
    for V3PrecompiledErrorTerminalContext
{
    fn validate_arc_output(
        &self,
        payload: &(Value, V3Error06ClientProjected),
    ) -> Result<(), String> {
        validate_prepared_node_output(
            V3OperationGraph::Error,
            "error_err06_client_projected",
            &payload.0,
        )?;
        #[cfg(feature = "test-hooks")]
        record_error_completion("error_err06_client_projected");
        Ok(())
    }
}

#[compile_chips(typed)]
#[rustfmt::skip]
pub(super) fn precompiled_error_06_terminal_circuit() -> impl CompositeChip<V3PrecompiledErrorTerminalContext, V3Error05TerminalDecision, (Value, V3Error06ClientProjected)> {
    use table_fsm::l0_chips::{l0_project_json_payload, l0_validate_arc_output};
    StaticChain::bind_chips(
        "v3.operation_runner.error.error_err06_client_projected",
        "error-execution-decision",
        "internal-error-outcome",
        [
            Chip::new(
                "routecodex.v3.l0.project_json_payload",
                "error-execution-decision",
                "internal-error-outcome-candidate",
                Effect::Read,
                l0_project_json_payload,
            ),
            Chip::new(
                "routecodex.v3.l0.validate_arc_output",
                "internal-error-outcome-candidate",
                "internal-error-outcome",
                Effect::Read,
                l0_validate_arc_output,
            ),
        ],
    )
}

pub(super) fn run_precompiled_error_06_terminal(
    decision_projection: Value,
    terminal: V3Error05TerminalDecision,
) -> Result<(Value, V3Error06ClientProjected), OperationRunnerError> {
    let ctx = V3PrecompiledErrorTerminalContext {
        decision_projection,
    };
    precompiled_error_06_terminal_circuit()
        .run(&ctx, terminal)
        .map_err(OperationRunnerError::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_runner::operators::{
        run_v3_err01_source_raised_operator, V3Err01SourceInput,
    };
    use routecodex_v3_error::{
        build_v3_error_03_target_local_action_from_v3_error_02,
        build_v3_error_04_target_exhaustion_decision_with_provider_availability,
        build_v3_error_05_execution_decision_from_v3_error_04,
        try_build_v3_error_02_classified_from_v3_error_01, V3Error05ExecutionAction,
        V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink,
    };

    fn classify(source: V3Error01SourceRaised) -> Result<V3Error02Classified, String> {
        try_build_v3_error_02_classified_from_v3_error_01(source, None).map_err(str::to_owned)
    }

    fn local_action(
        classified: V3Error02Classified,
        scope: V3ErrorActionScope,
        remaining: usize,
    ) -> V3Error03TargetLocalAction {
        build_v3_error_03_target_local_action_from_v3_error_02(classified, scope, remaining)
    }

    fn exhaustion(
        local: V3Error03TargetLocalAction,
        remaining: usize,
        default_available: bool,
    ) -> V3Error04TargetExhaustionDecision {
        build_v3_error_04_target_exhaustion_decision_with_provider_availability(
            local,
            remaining,
            default_available,
        )
    }

    fn decide(exhaustion: V3Error04TargetExhaustionDecision) -> V3Error05ExecutionDecision {
        build_v3_error_05_execution_decision_from_v3_error_04(exhaustion)
    }

    fn provider_source() -> (Value, V3Error01SourceRaised) {
        run_v3_err01_source_raised_operator(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_transport_failure",
            "provider transport failed",
            V3Err01SourceInput::External(V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: None,
                code: Some("provider_transport_failure".to_string()),
                provider_id: Some("provider-a".to_string()),
                upstream_request_id: None,
                message: Some("provider transport failed".to_string()),
            }),
        )
        .expect("Err01 fixture must execute through the canonical SDK node")
    }

    fn context(
        source_projection: Value,
        route_pool_remaining_after_exclusion: usize,
    ) -> V3PrecompiledErrorDecisionContext {
        V3PrecompiledErrorDecisionContext {
            source_projection,
            scope: V3ErrorActionScope::ProviderKeyModel {
                provider_id: "provider-a".to_string(),
                auth_alias: "key-a".to_string(),
                model_id: "model-a".to_string(),
            },
            route_pool_remaining_after_exclusion,
            default_pool_available: false,
            classify,
            local_action,
            exhaustion,
            decide,
        }
    }

    #[test]
    fn error_02_to_05_chain_projects_execution_decision() {
        let (projection_value, source) = provider_source();
        let (projection, decision) =
            run_precompiled_error_02_to_05(&context(projection_value, 1), source)
                .expect("error chain must run");
        assert_eq!(projection, serde_json::to_value(&decision).unwrap());
        assert_eq!(decision.action, V3Error05ExecutionAction::Reselect);
    }

    #[test]
    fn error_06_chain_projects_terminal_and_rejects_null_input() {
        let (projection_value, source) = provider_source();
        let (decision_projection, decision) =
            run_precompiled_error_02_to_05(&context(projection_value, 0), source)
                .expect("terminal decision slice succeeds");
        let terminal = decision
            .clone()
            .try_into_terminal()
            .expect("terminal proof");
        let bad_err = run_precompiled_error_06_terminal(Value::Null, terminal.clone())
            .expect_err("null ARC must be rejected");
        assert_eq!(
            bad_err.message,
            "graph input ARC `error-execution-decision` violates schema"
        );
        let (projection, projected) =
            run_precompiled_error_06_terminal(decision_projection, terminal)
                .expect("valid ARC must project");
        assert_eq!(projection, serde_json::to_value(&projected).unwrap());
        assert_eq!(projected.status, 502);
    }
}
