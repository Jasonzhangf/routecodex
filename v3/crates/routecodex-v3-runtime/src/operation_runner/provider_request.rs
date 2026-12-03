use super::{
    define_graph_callback_operator, precompiled::run_typed_precompiled_node, V3OperationGraph,
};
use serde_json::Value;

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
pub(crate) enum ProviderRequestStage {
    Compat,
    Wire,
    Transport,
}

impl ProviderRequestStage {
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
