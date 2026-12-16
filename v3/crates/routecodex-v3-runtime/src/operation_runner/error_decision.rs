use super::operators::{
    execute_v3_operation_runner_error_err06_client_projected, run_v3_err01_source_raised_operator,
    V3Err01SourceInput,
};
use super::precompiled::{
    native_request_response_chain_descriptors, precompiled_error_02_to_05_circuit,
    run_direct_typed_error_stage, run_precompiled_error_02_to_05,
    V3PrecompiledErrorDecisionContext,
};
use super::{compiled_graph_node_ids, OperationRunnerError, V3OperationGraph};
use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use routecodex_v3_config::ontology::describe_chip_inspection;
use routecodex_v3_error::{
    build_v3_error_03_target_local_action_from_v3_error_02,
    build_v3_error_04_target_exhaustion_decision_with_provider_availability,
    build_v3_error_05_execution_decision_from_v3_error_04,
    build_v3_error_06_client_projected_from_v3_error_05,
    try_build_v3_error_02_classified_from_v3_error_01, V3Error01SourceRaised, V3Error02Classified,
    V3Error03TargetLocalAction, V3Error04TargetExhaustionDecision, V3Error05ExecutionDecision,
    V3Error05TerminalDecision, V3Error06ClientProjected, V3ErrorActionScope, V3ErrorSourceKind,
};
use serde_json::{json, Value};
use std::ops::ControlFlow::{self, Break, Continue};

#[derive(Clone, Copy)]
pub(super) enum ErrorStage {
    Source,
    Classify,
    #[cfg(test)]
    Exhaustion,
    #[cfg(test)]
    Decision,
    Terminal,
}

impl ErrorStage {
    const fn node_id(self) -> &'static str {
        match self {
            Self::Source => "error_err01_source_raised",
            Self::Classify => "error_err02_classified",
            #[cfg(test)]
            Self::Exhaustion => "error_err04_target_exhaustion",
            #[cfg(test)]
            Self::Decision => "error_err05_execution_decision",
            Self::Terminal => "error_err06_client_projected",
        }
    }

    pub(super) fn run<T>(
        self,
        input: Value,
        operation: impl FnOnce(Value) -> Result<(Value, T), OperationRunnerError>,
    ) -> Result<(Value, T), OperationRunnerError> {
        run_direct_typed_error_stage(self.node_id(), input, operation)
    }
}

pub(crate) fn run_v3_error_02_to_05_decision_operators(
    source_projection: Value,
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    route_pool_remaining_after_exclusion: usize,
    default_pool_available: bool,
) -> Result<(Value, V3Error05ExecutionDecision), OperationRunnerError> {
    let context = V3PrecompiledErrorDecisionContext {
        source_projection,
        scope,
        route_pool_remaining_after_exclusion,
        default_pool_available,
        classify: |source| {
            try_build_v3_error_02_classified_from_v3_error_01(source, None).map_err(str::to_owned)
        },
        local_action: |classified, scope, remaining| {
            build_v3_error_03_target_local_action_from_v3_error_02(classified, scope, remaining)
        },
        exhaustion: |local, remaining, default_available| {
            build_v3_error_04_target_exhaustion_decision_with_provider_availability(
                local,
                remaining,
                default_available,
            )
        },
        decide: |exhaustion| build_v3_error_05_execution_decision_from_v3_error_04(exhaustion),
    };
    run_precompiled_error_02_to_05(&context, source)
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

#[derive(Clone, Debug)]
pub struct V3ErrorSettleContext {
    pub scope: V3ErrorActionScope,
    pub route_pool_remaining_after_exclusion: usize,
    pub default_pool_available: bool,
    pub provider_global_semantic_signature: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum V3ErrorSettleOutcome {
    Reselect {
        decision_projection: Value,
        decision: V3Error05ExecutionDecision,
    },
    TerminalProjected {
        decision_projection: Value,
        projection: Value,
        projected: V3Error06ClientProjected,
    },
}

enum V3ErrorSettleState {
    RaiseInput {
        source_kind: V3ErrorSourceKind,
        source_stage: &'static str,
        code: String,
        message: String,
        input: V3Err01SourceInput,
    },
    SourceRaised(V3Error01SourceRaised),
    Classified(V3Error02Classified),
    LocalAction(V3Error03TargetLocalAction),
    Exhaustion(V3Error04TargetExhaustionDecision),
    TerminalReady {
        decision_projection: Value,
        terminal: V3Error05TerminalDecision,
    },
}

type V3ErrorSettleChain =
    StaticChain<V3ErrorSettleContext, V3ErrorSettleState, V3ErrorSettleOutcome, 6>;

fn chip_settle_err01_raise_source(
    _: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    match state {
        V3ErrorSettleState::SourceRaised(_) => Ok(Continue(state)),
        V3ErrorSettleState::RaiseInput {
            source_kind,
            source_stage,
            code,
            message,
            input,
        } => {
            let (_, source) = run_v3_err01_source_raised_operator(
                source_kind,
                source_stage,
                code,
                message,
                input,
            )
            .map_err(|error| error.to_string())?;
            Ok(Continue(V3ErrorSettleState::SourceRaised(source)))
        }
        _ => Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into()),
    }
}

fn chip_settle_err02_classify(
    ctx: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    let V3ErrorSettleState::SourceRaised(source) = state else {
        return Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into());
    };
    let classified = try_build_v3_error_02_classified_from_v3_error_01(
        source,
        ctx.provider_global_semantic_signature.clone(),
    )?;
    #[cfg(feature = "test-hooks")]
    super::precompiled::record_error_completion("error_err02_classified");
    Ok(Continue(V3ErrorSettleState::Classified(classified)))
}

fn chip_settle_err03_local_action(
    ctx: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    let V3ErrorSettleState::Classified(classified) = state else {
        return Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into());
    };
    let local = build_v3_error_03_target_local_action_from_v3_error_02(
        classified,
        ctx.scope.clone(),
        ctx.route_pool_remaining_after_exclusion,
    );
    #[cfg(feature = "test-hooks")]
    super::precompiled::record_error_completion("error_err03_target_local_action");
    Ok(Continue(V3ErrorSettleState::LocalAction(local)))
}

fn chip_settle_err04_exhaustion(
    ctx: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    let V3ErrorSettleState::LocalAction(local) = state else {
        return Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into());
    };
    let exhaustion = build_v3_error_04_target_exhaustion_decision_with_provider_availability(
        local,
        ctx.route_pool_remaining_after_exclusion,
        ctx.default_pool_available,
    );
    #[cfg(feature = "test-hooks")]
    super::precompiled::record_error_completion("error_err04_target_exhaustion");
    Ok(Continue(V3ErrorSettleState::Exhaustion(exhaustion)))
}

fn chip_settle_err05_decision(
    _: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    let V3ErrorSettleState::Exhaustion(exhaustion) = state else {
        return Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into());
    };
    let decision = build_v3_error_05_execution_decision_from_v3_error_04(exhaustion);
    let decision_projection = serde_json::to_value(&decision).map_err(|error| error.to_string())?;
    #[cfg(feature = "test-hooks")]
    super::precompiled::record_error_completion("error_err05_execution_decision");
    match decision.clone().try_into_terminal() {
        Ok(terminal) => Ok(Continue(V3ErrorSettleState::TerminalReady {
            decision_projection,
            terminal,
        })),
        Err(_) => Ok(Break(V3ErrorSettleOutcome::Reselect {
            decision_projection,
            decision,
        })),
    }
}

fn chip_settle_err06_project_terminal(
    _: &V3ErrorSettleContext,
    state: V3ErrorSettleState,
) -> Result<ControlFlow<V3ErrorSettleOutcome, V3ErrorSettleState>, String> {
    let V3ErrorSettleState::TerminalReady {
        decision_projection,
        terminal,
    } = state
    else {
        return Err("V3_ERROR_SETTLE_INVALID_STEP_ORDER".into());
    };
    let projected = build_v3_error_06_client_projected_from_v3_error_05(terminal);
    let projection = serde_json::to_value(&projected).map_err(|error| error.to_string())?;
    #[cfg(feature = "test-hooks")]
    super::precompiled::record_error_completion("error_err06_client_projected");
    Ok(Break(V3ErrorSettleOutcome::TerminalProjected {
        decision_projection,
        projection,
        projected,
    }))
}

#[compile_chips]
fn v3_error_settle_chain() -> V3ErrorSettleChain {
    StaticChain::bind_chips(
        "v3.error.settle",
        "source-failure",
        "internal-error-outcome",
        [
            Chip::new(
                "error_err01_source_raised",
                "source-failure",
                "error-source",
                Effect::Read,
                chip_settle_err01_raise_source,
            ),
            Chip::new(
                "error_err02_classified",
                "error-source",
                "error-classified",
                Effect::Pure,
                chip_settle_err02_classify,
            ),
            Chip::new(
                "error_err03_target_local_action",
                "error-classified",
                "error-target-local-action",
                Effect::Pure,
                chip_settle_err03_local_action,
            ),
            Chip::new(
                "error_err04_target_exhaustion",
                "error-target-local-action",
                "error-target-exhaustion",
                Effect::Read,
                chip_settle_err04_exhaustion,
            ),
            Chip::new(
                "error_err05_execution_decision",
                "error-target-exhaustion",
                "error-execution-decision",
                Effect::Pure,
                chip_settle_err05_decision,
            ),
            Chip::new(
                "error_err06_client_projected",
                "error-execution-decision",
                "internal-error-outcome",
                Effect::Pure,
                chip_settle_err06_project_terminal,
            ),
        ],
    )
}

pub fn run_v3_error_settle_chip_chain(
    ctx: &V3ErrorSettleContext,
    source: V3Error01SourceRaised,
) -> Result<V3ErrorSettleOutcome, OperationRunnerError> {
    v3_error_settle_chain()
        .run(ctx, V3ErrorSettleState::SourceRaised(source))
        .map_err(OperationRunnerError::new)
}

pub fn run_v3_error_settle_from_raw_input(
    ctx: &V3ErrorSettleContext,
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    input: V3Err01SourceInput,
) -> Result<V3ErrorSettleOutcome, OperationRunnerError> {
    v3_error_settle_chain()
        .run(
            ctx,
            V3ErrorSettleState::RaiseInput {
                source_kind,
                source_stage,
                code: code.into(),
                message: message.into(),
                input,
            },
        )
        .map_err(OperationRunnerError::new)
}

pub fn v3_dagpipe_inspect_report() -> Result<Value, OperationRunnerError> {
    let ontology = routecodex_v3_config::ontology::v3_ontology_inspect_snapshot()
        .map_err(OperationRunnerError::new)?;
    let settle = v3_error_settle_chain();
    let decision_slice = precompiled_error_02_to_05_circuit();
    let mut native_chains = vec![
        describe_chip_inspection(&settle.inspect()),
        describe_chip_inspection(&decision_slice.inspect()),
    ];
    native_chains.extend(native_request_response_chain_descriptors()?);
    native_chains.push(super::execution_mode_policy_chain_descriptor());
    native_chains.push(super::refill_continuation_policy_chain_descriptor());
    native_chains.push(super::request_execution_policy_chain_descriptor());
    native_chains.push(crate::hooks::provider_failure_mapping_chain_descriptor());
    native_chains
        .push(routecodex_v3_protocols::sealed_harvest::v3_protocol_harvest_chain_descriptor());
    native_chains
        .push(routecodex_v3_protocols::sealed_harvest::v3_protocol_wire_encode_chain_descriptor());
    native_chains.push(routecodex_v3_virtual_router::v3_route_classify_and_hit_chain_descriptor());
    native_chains.push(routecodex_v3_target::v3_target_select_and_lease_key_chain_descriptor());
    native_chains.push(
        routecodex_v3_provider_responses::v3_health_record_and_schedule_probe_chain_descriptor(),
    );
    native_chains.push(routecodex_v3_config::v3_config_user_project_chain_descriptor());
    native_chains.push(routecodex_v3_config::v3_config_publish_manifest_chain_descriptor());
    native_chains.push(routecodex_v3_config::v3_oauth_resolve_bearer_chain_descriptor());
    native_chains.push(describe_chip_inspection(
        &routecodex_v3_hooks::v3_hooks_intent_delivery_chain().inspect(),
    ));
    Ok(json!({
        "sdk": "pipeline_runtime@0.4.0",
        "ontology": ontology,
        "native_chip_chains": native_chains,
        "canonical_operation_graphs": {
            "request": compiled_graph_node_ids(V3OperationGraph::Request)?,
            "response": compiled_graph_node_ids(V3OperationGraph::Response)?,
            "error": compiled_graph_node_ids(V3OperationGraph::Error)?,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_error::{V3Error05ExecutionAction, V3ExternalErrorKind, V3ExternalErrorLink};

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
    fn invalid_runtime_external_attachment_returns_the_table_error_through_both_sdk_paths() {
        let (_, mut source) = provider_source();
        source.source_kind = V3ErrorSourceKind::RuntimeFailure;
        let projection = serde_json::to_value(&source).unwrap();
        let expected =
            "RouteCodex internal failures must use an internal error code, not an external link";
        let composed = run_v3_error_02_to_05_decision_operators(
            projection.clone(),
            source.clone(),
            provider_scope(),
            1,
            false,
        )
        .unwrap_err();
        assert_eq!(composed.to_string(), expected);
        let single = crate::operation_runner::operators::run_v3_err02_classified_operator(
            projection, source, None,
        )
        .unwrap_err();
        assert_eq!(single.to_string(), expected);
    }

    #[test]
    fn composition_preserves_route_and_default_availability() {
        let (source_projection, source) = provider_source();

        let (projection, decision) = run_v3_error_02_to_05_decision_operators(
            source_projection,
            source,
            provider_scope(),
            1,
            false,
        )
        .expect("Error02 through Error05 must compose through canonical SDK nodes");

        assert_eq!(projection, serde_json::to_value(&decision).unwrap());
        let V3Error05ExecutionAction::Reselect = decision.action else {
            panic!("candidate capacity must produce target-local reselection");
        };
        assert_eq!(decision.exhaustion.route_pool_remaining_after_exclusion, 1);
        assert!(!decision.exhaustion.default_pool_available);
        assert!(!decision.exhaustion.target_exhausted);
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
        let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
            source_projection,
            source,
            provider_scope(),
            1,
            false,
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
        )
        .expect_err("the canonical Error02 input contract must reject a non-object value");

        assert_eq!(
            error.message,
            "graph input ARC `error-source` violates schema"
        );
    }

    #[test]
    fn settle_chip_chain_breaks_at_err05_on_reselect_and_reaches_err06_on_terminal() {
        let reselect_ctx = V3ErrorSettleContext {
            scope: provider_scope(),
            route_pool_remaining_after_exclusion: 1,
            default_pool_available: false,
            provider_global_semantic_signature: None,
        };
        let reselect = run_v3_error_settle_from_raw_input(
            &reselect_ctx,
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_transport_failure",
            "provider transport failed",
            V3Err01SourceInput::Plain,
        )
        .expect("6-chip settle chain must break cleanly on Reselect");
        assert!(matches!(reselect, V3ErrorSettleOutcome::Reselect { .. }));

        let terminal_ctx = V3ErrorSettleContext {
            route_pool_remaining_after_exclusion: 0,
            ..reselect_ctx
        };
        let terminal = run_v3_error_settle_from_raw_input(
            &terminal_ctx,
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderRespInbound01Raw",
            "provider_transport_failure",
            "provider transport failed",
            V3Err01SourceInput::Plain,
        )
        .expect("6-chip settle chain must continue into Err06 on terminal exhaustion");
        let V3ErrorSettleOutcome::TerminalProjected { projected, .. } = terminal else {
            panic!("exhausted pool must reach Err06 terminal projection");
        };
        assert_eq!(projected.status, 502);
    }

    #[test]
    fn dagpipe_inspect_report_exports_ontology_and_native_chip_effects() {
        let report = v3_dagpipe_inspect_report().expect("dagpipe inspect report must succeed");
        assert_eq!(report["sdk"], "pipeline_runtime@0.4.0");
        assert_eq!(report["ontology"]["receipt"]["status"], "ok");
        assert_eq!(
            report["ontology"]["write_guards"].as_array().unwrap().len(),
            6
        );
        assert_eq!(report["native_chip_chains"].as_array().unwrap().len(), 19);
        assert_eq!(report["native_chip_chains"][0]["id"], "v3.error.settle");
        assert_eq!(
            report["native_chip_chains"][0]["chips"][3]["effect"],
            "Read"
        );
        assert_eq!(
            report["native_chip_chains"][2]["id"],
            "v3.operation_runner.request.ingress"
        );
        assert_eq!(
            report["native_chip_chains"][4]["id"],
            "v3.operation_runner.request.outbound"
        );
        assert_eq!(
            report["native_chip_chains"][5]["id"],
            "v3.operation_runner.response.relay"
        );
        assert_eq!(
            report["native_chip_chains"][6]["id"],
            "v3.operation_runner.policy.execution_mode"
        );
        assert_eq!(
            report["native_chip_chains"][7]["id"],
            "v3.operation_runner.policy.refill_continuation"
        );
        assert_eq!(
            report["native_chip_chains"][8]["id"],
            "v3.operation_runner.policy.request_execution"
        );
        assert_eq!(
            report["native_chip_chains"][9]["id"],
            "v3.error.map_provider_failure"
        );
    }
}
