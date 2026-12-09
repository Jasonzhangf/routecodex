use super::define_graph_callback_operator;
use super::operators::execute_v3_operation_runner_error_err06_client_projected;
use super::precompiled::{
    run_precompiled_error_02_to_05, run_typed_precompiled_node, NodeCallback,
};
use super::{OperationRunnerError, V3OperationGraph};
use pipeline_runtime::Operator;
use routecodex_v3_error::{
    build_v3_error_02_classified_from_v3_error_01,
    build_v3_error_03_target_local_action_from_v3_error_02,
    build_v3_error_04_target_exhaustion_decision_with_target_recovery,
    build_v3_error_05_execution_decision_from_v3_error_04, V3Error01SourceRaised,
    V3Error05ExecutionDecision, V3Error05RecoveryAdmissionWitness, V3Error06ClientProjected,
    V3ErrorActionScope,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

define_graph_callback_operator!(
    RaiseSourceOperator,
    "routecodex.v3.error.err01_source_raised"
);
define_graph_callback_operator!(
    ClassifySourceOperator,
    "routecodex.v3.error.err02_classified"
);
define_graph_callback_operator!(
    TargetLocalActionOperator,
    "routecodex.v3.error.err03_target_local_action"
);
define_graph_callback_operator!(
    TargetExhaustionOperator,
    "routecodex.v3.error.err04_target_exhaustion"
);
define_graph_callback_operator!(
    ExecutionDecisionOperator,
    "routecodex.v3.error.err05_execution_decision"
);
define_graph_callback_operator!(
    TerminalOutcomeOperator,
    "routecodex.v3.error.err06_client_projected"
);

#[derive(Clone, Copy)]
pub(super) enum ErrorStage {
    Source,
    Classify,
    LocalAction,
    Exhaustion,
    Decision,
    Terminal,
}

impl ErrorStage {
    fn pipeline_op(self) -> super::V3ErrorPipelineOp {
        match self {
            Self::Source => super::V3ErrorPipelineOp::RaiseSource,
            Self::Classify => super::V3ErrorPipelineOp::Classify,
            Self::LocalAction => super::V3ErrorPipelineOp::ResolveLocalAction,
            Self::Exhaustion => super::V3ErrorPipelineOp::EvaluateExhaustion,
            Self::Decision => super::V3ErrorPipelineOp::EmitDecision,
            Self::Terminal => super::V3ErrorPipelineOp::ProjectTerminal,
        }
    }

    pub(super) fn run<T: Send + 'static>(
        self,
        input: Value,
        operation: impl FnOnce(Value) -> Result<(Value, T), OperationRunnerError> + Send + 'static,
    ) -> Result<(Value, T), OperationRunnerError> {
        let mut driver =
            super::V3ErrorPipelineDriver::new(super::V3ErrorPipelineSlice::SingleStage);
        driver
            .advance(self.pipeline_op())
            .map_err(OperationRunnerError::new)?;
        let result = run_typed_precompiled_node(
            V3OperationGraph::Error,
            input,
            None,
            None,
            operation,
            |callback| self.bind(callback),
            OperationRunnerError::new,
        );
        if result.is_err() {
            driver.mark_faulted();
        }
        result
    }

    fn bind(self, callback: NodeCallback) -> (&'static str, Box<dyn Operator>) {
        match self {
            Self::Source => (
                "error_err01_source_raised",
                Box::new(RaiseSourceOperator::new(callback)),
            ),
            Self::Classify => (
                "error_err02_classified",
                Box::new(ClassifySourceOperator::new(callback)),
            ),
            Self::LocalAction => (
                "error_err03_target_local_action",
                Box::new(TargetLocalActionOperator::new(callback)),
            ),
            Self::Exhaustion => (
                "error_err04_target_exhaustion",
                Box::new(TargetExhaustionOperator::new(callback)),
            ),
            Self::Decision => (
                "error_err05_execution_decision",
                Box::new(ExecutionDecisionOperator::new(callback)),
            ),
            Self::Terminal => (
                "error_err06_client_projected",
                Box::new(TerminalOutcomeOperator::new(callback)),
            ),
        }
    }
}

type ErrorStageOutput<T> = Arc<Mutex<Option<T>>>;

fn bind_decision_stage<T: serde::Serialize + Send + 'static>(
    stage: ErrorStage,
    fsm: &Arc<Mutex<super::V3ErrorPipelineDriver>>,
    failure: &ErrorStageOutput<OperationRunnerError>,
    operation: impl FnOnce() -> Result<T, OperationRunnerError> + Send + 'static,
) -> (Box<dyn Operator>, ErrorStageOutput<T>) {
    let fsm = Arc::clone(fsm);
    let failure = Arc::clone(failure);
    let output = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&output);
    let op = stage.pipeline_op();
    let (_, operator) = stage.bind(Box::new(move |_diagnostic_input| match operation() {
        Ok(typed) => {
            fsm.lock()
                .map_err(|error| error.to_string())?
                .advance(op)?;
            let projection = serde_json::to_value(&typed).map_err(|error| error.to_string())?;
            *slot.lock().map_err(|error| error.to_string())? = Some(typed);
            Ok(projection)
        }
        Err(error) => {
            if let Ok(mut guard) = fsm.lock() {
                guard.mark_faulted();
            }
            *failure.lock().map_err(|error| error.to_string())? = Some(error);
            Err("typed error stage failed".to_owned())
        }
    }));
    (operator, output)
}

fn take_decision_output<T>(slot: ErrorStageOutput<T>) -> Result<T, OperationRunnerError> {
    slot.lock()
        .map_err(|error| OperationRunnerError::new(error.to_string()))?
        .take()
        .ok_or_else(|| OperationRunnerError::new("Error graph omitted its typed stage output"))
}

pub(crate) fn run_v3_error_02_to_05_decision_operators(
    source_projection: Value,
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    recovery: Option<V3Error05RecoveryAdmissionWitness>,
) -> Result<(Value, V3Error05ExecutionDecision), OperationRunnerError> {
    run_v3_error_02_to_05_decision_operators_with_target_recovery(
        source_projection,
        source,
        scope,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        same_provider_retry_available,
        recovery,
        false,
    )
}

pub(crate) fn run_v3_error_02_to_05_decision_operators_with_target_recovery(
    source_projection: Value,
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
    same_provider_retry_available: bool,
    recovery: Option<V3Error05RecoveryAdmissionWitness>,
    target_recovery_pending: bool,
) -> Result<(Value, V3Error05ExecutionDecision), OperationRunnerError> {
    if source.source_kind == routecodex_v3_error::V3ErrorSourceKind::ProviderFailure
        && source.internal_error.is_some()
    {
        return Err(OperationRunnerError::new(
            "ProviderFailure cannot carry a RouteCodex internal error code",
        ));
    }

    let failure = Arc::new(Mutex::new(None));
    let fsm = Arc::new(Mutex::new(super::V3ErrorPipelineDriver::new(
        super::V3ErrorPipelineSlice::Decision02To05,
    )));
    let (classify, classified) =
        bind_decision_stage(ErrorStage::Classify, &fsm, &failure, move || {
            Ok(build_v3_error_02_classified_from_v3_error_01(source))
        });
    let (local_action, local) =
        bind_decision_stage(ErrorStage::LocalAction, &fsm, &failure, move || {
            Ok(build_v3_error_03_target_local_action_from_v3_error_02(
                take_decision_output(classified)?,
                scope,
                route_pool_remaining_after_exclusion,
            ))
        });
    let (exhaustion, exhausted) =
        bind_decision_stage(ErrorStage::Exhaustion, &fsm, &failure, move || {
            Ok(
                build_v3_error_04_target_exhaustion_decision_with_target_recovery(
                    take_decision_output(local)?,
                    route_pool_remaining_after_exclusion,
                    default_pool_available,
                    same_provider_retry_available,
                    target_recovery_pending,
                ),
            )
        });
    let (decide, decision) =
        bind_decision_stage(ErrorStage::Decision, &fsm, &failure, move || {
            Ok(build_v3_error_05_execution_decision_from_v3_error_04(
                take_decision_output(exhausted)?,
                recovery,
            ))
        });
    let result = run_precompiled_error_02_to_05(
        source_projection,
        vec![classify, local_action, exhaustion, decide],
    );
    if let Some(error) = failure
        .lock()
        .map_err(|error| OperationRunnerError::new(error.to_string()))?
        .take()
    {
        if let Ok(mut guard) = fsm.lock() {
            guard.mark_faulted();
        }
        return Err(error);
    }
    let projection = match result {
        Ok(projection) => projection,
        Err(error) => {
            if let Ok(mut guard) = fsm.lock() {
                guard.mark_faulted();
            }
            return Err(error);
        }
    };
    Ok((projection, take_decision_output(decision)?))
}

pub(crate) fn run_v3_error_06_terminal_projection_operator(
    decision_projection: Value,
    decision: V3Error05ExecutionDecision,
) -> Result<Option<(Value, V3Error06ClientProjected)>, OperationRunnerError> {
    let Ok(terminal) = decision.try_into_terminal() else {
        return Ok(None);
    };
    execute_v3_operation_runner_error_err06_client_projected(decision_projection, terminal)
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation_runner::operators::{
        run_v3_err01_source_raised_operator, V3Err01SourceInput,
    };
    use routecodex_v3_error::{
        V3Error05ExecutionAction, V3ErrorActionScope, V3ErrorSourceKind, V3ExternalErrorKind,
        V3ExternalErrorLink, V3ProviderFailureSessionScope,
    };
    use serde_json::json;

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

    fn provider_scope() -> V3ErrorActionScope {
        V3ErrorActionScope::ProviderKeyModel {
            provider_id: "provider-a".to_string(),
            auth_alias: "key-a".to_string(),
            model_id: "model-a".to_string(),
        }
    }

    #[test]
    fn composition_preserves_recovery_witness_and_availability_flags() {
        let (source_projection, source) = provider_source();
        let failure_scope =
            V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a").unwrap();
        let witness = V3Error05RecoveryAdmissionWitness::new(
            failure_scope,
            "provider-a:key-a:model-a",
            "provider_transport_failure",
            19,
        )
        .unwrap();

        let (projection, decision) = run_v3_error_02_to_05_decision_operators(
            source_projection,
            source,
            provider_scope(),
            1,
            false,
            false,
            Some(witness.clone()),
        )
        .expect("Error02 through Error05 must compose through canonical SDK nodes");

        assert_eq!(projection, serde_json::to_value(&decision).unwrap());
        let V3Error05ExecutionAction::Reselect = decision.action else {
            panic!("candidate capacity must produce target-local reselection");
        };
        assert!(decision.action.recovery_witness().is_none());
        assert_eq!(decision.exhaustion.route_pool_remaining_after_exclusion, 1);
        assert!(!decision.exhaustion.default_pool_available);
        assert!(!decision.exhaustion.same_provider_retry_available);
    }

    #[test]
    fn cooled_target_handoff_keeps_zero_available_without_fabricating_provider_admission() {
        let (projection, source) = provider_source();
        let original_source = source.clone();
        let (_, decision) = run_v3_error_02_to_05_decision_operators_with_target_recovery(
            projection,
            source,
            provider_scope(),
            0,
            false,
            false,
            None,
            true,
        )
        .unwrap();
        assert_eq!(
            decision.exhaustion.local_action.classified.source,
            original_source
        );
        assert_eq!(decision.exhaustion.route_pool_remaining_after_exclusion, 0);
        assert!(!decision.exhaustion.default_pool_available);
        assert!(!decision.exhaustion.same_provider_retry_available);
        assert!(decision.exhaustion.target_recovery_pending);
        assert!(!decision.exhaustion.target_exhausted);
        assert_eq!(decision.action, V3Error05ExecutionAction::ReevaluateTarget);
        assert!(decision.action.recovery_witness().is_none());
        assert!(decision.try_into_terminal().is_err());
    }

    #[test]
    fn terminal_composition_requires_the_existing_terminal_proof() {
        let (source_projection, source) = provider_source();
        let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
            source_projection,
            source,
            provider_scope(),
            0,
            false,
            false,
            None,
        )
        .expect("terminal composition must execute through canonical SDK nodes");
        assert_eq!(decision.action, V3Error05ExecutionAction::ProjectTerminal);
        assert!(decision.clone().try_into_terminal().is_ok());

        let (projection, projected) =
            run_v3_error_06_terminal_projection_operator(decision_projection, decision)
                .expect("validated terminal proof must execute Error06")
                .expect("terminal proof must produce an internal projection");
        assert_eq!(projection, serde_json::to_value(&projected).unwrap());
        assert_eq!(projected.status, 502);
    }

    #[test]
    fn nonterminal_composition_does_not_enter_error_06() {
        let (source_projection, source) = provider_source();
        let failure_scope =
            V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a").unwrap();
        let witness = V3Error05RecoveryAdmissionWitness::new(
            failure_scope,
            "provider-a:key-a:model-a",
            "provider_transport_failure",
            23,
        )
        .unwrap();
        let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
            source_projection,
            source,
            provider_scope(),
            1,
            false,
            false,
            Some(witness),
        )
        .expect("recoverable composition must execute through canonical SDK nodes");

        assert!(
            run_v3_error_06_terminal_projection_operator(decision_projection, decision)
                .expect("nonterminal proof failure is not an SDK failure")
                .is_none()
        );
    }

    #[test]
    fn canonical_sdk_failure_is_returned_without_typed_reconstruction() {
        let (_, source) = provider_source();
        let error = run_v3_error_02_to_05_decision_operators(
            json!(null),
            source,
            provider_scope(),
            1,
            false,
            false,
            None,
        )
        .expect_err("the canonical Error02 input contract must reject a non-object value");

        assert_eq!(
            error.message,
            "graph input ARC `error-source` violates schema"
        );
    }
}
