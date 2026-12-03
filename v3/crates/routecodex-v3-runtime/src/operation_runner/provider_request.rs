use super::request_ingress::NormalizeRequestOperator;
use super::{
    define_graph_callback_operator, precompiled::run_typed_precompiled_node, V3OperationGraph,
};
use serde_json::Value;

use crate::shared_parts::{direct_plain_error, V3DirectSourceResult};
use routecodex_v3_error::V3ErrorSourceKind;
use routecodex_v3_provider_responses::V3Provider12ResponsesWirePayload;

define_graph_callback_operator!(
    ResolveTargetOperator,
    "routecodex.v3.operation.resolve_target"
);
define_graph_callback_operator!(
    PlanExecutionGraphOperator,
    "routecodex.v3.operation.plan_execution"
);
define_graph_callback_operator!(
    GovernChatRequestOperator,
    "routecodex.v3.operation.govern_chat_request"
);
define_graph_callback_operator!(
    ProjectProviderRequestOperator,
    "routecodex.v3.operation.project_standard_provider_request"
);

define_graph_callback_operator!(
    AdjustProviderPrivateRequestOperator,
    "routecodex.v3.operation.adjust_provider_private_request"
);
define_graph_callback_operator!(
    EncodeProviderWireOperator,
    "routecodex.v3.operation.encode_provider_wire"
);
define_graph_callback_operator!(
    ConstructTransportRequestOperator,
    "routecodex.v3.operation.construct_transport_request"
);

#[derive(Clone, Copy)]
pub(crate) enum RequestStage {
    Normalize,
    Resolve,
    Plan,
    Govern,
    Project,
    Compat,
    Wire,
    Transport,
}

pub(crate) fn project_v3_direct_provider_request<T: Send + 'static>(
    payload: Value,
    project: impl FnOnce(Value) -> V3DirectSourceResult<(Value, T)> + Send + 'static,
) -> V3DirectSourceResult<(Value, T)> {
    RequestStage::Project.run(payload, None, project, |error| {
        direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3RequestProjection",
            "provider_request_projection_operator_failed",
            error,
        )
    })
}

pub(crate) fn govern_v3_direct_request<T: Send + 'static>(
    body: &mut Value,
    hook: impl FnOnce(Value) -> V3DirectSourceResult<(Value, T)> + Send + 'static,
) -> V3DirectSourceResult<T> {
    let (governed, output) =
        RequestStage::Govern.run(std::mem::take(body), None, hook, |error| {
            direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3RequestGovernance",
                "direct_request_governance_operator_failed",
                error,
            )
        })?;
    *body = governed;
    Ok(output)
}

pub(crate) fn run_v3_encode_direct_provider_wire(
    payload: Value,
    encode: impl FnOnce(Value) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>
        + Send
        + 'static,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let (body, mut wire) = RequestStage::Wire.run(
        payload,
        None,
        move |input| {
            let mut wire = encode(input)?;
            Ok((std::mem::take(wire.body_mut()), wire))
        },
        |error| {
            direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3Provider12ResponsesWirePayload",
                "provider_wire_operator_failed",
                error,
            )
        },
    )?;
    *wire.body_mut() = body;
    Ok(wire)
}

impl RequestStage {
    pub(crate) fn run<T, E>(
        self,
        input: Value,
        trace: Option<&mut Vec<&'static str>>,
        operation: impl FnOnce(Value) -> Result<(Value, T), E> + Send + 'static,
        runner_error: impl FnOnce(String) -> E,
    ) -> Result<(Value, T), E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        run_typed_precompiled_node(
            V3OperationGraph::Request,
            input,
            trace,
            operation,
            |callback| match self {
                Self::Normalize => (
                    "normalize_request_losslessly",
                    Box::new(NormalizeRequestOperator::new(callback)),
                ),
                Self::Resolve => (
                    "resolve_target",
                    Box::new(ResolveTargetOperator::new(callback)),
                ),
                Self::Plan => (
                    "plan_execution",
                    Box::new(PlanExecutionGraphOperator::new(callback)),
                ),
                Self::Govern => (
                    "govern_chat_request",
                    Box::new(GovernChatRequestOperator::new(callback)),
                ),
                Self::Project => (
                    "project_standard_provider_request",
                    Box::new(ProjectProviderRequestOperator::new(callback)),
                ),
                Self::Compat => (
                    "adjust_provider_private_request",
                    Box::new(AdjustProviderPrivateRequestOperator::new(callback)),
                ),
                Self::Wire => (
                    "encode_provider_wire",
                    Box::new(EncodeProviderWireOperator::new(callback)),
                ),
                Self::Transport => (
                    "construct_transport_request",
                    Box::new(ConstructTransportRequestOperator::new(callback)),
                ),
            },
            runner_error,
        )
    }
}
