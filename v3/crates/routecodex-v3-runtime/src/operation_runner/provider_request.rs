use super::{define_graph_callback_operator, precompiled::run_precompiled_request_node};
use pipeline_runtime::Operator;
use serde_json::Value;
use std::sync::{Arc, Mutex};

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
        let result = Arc::new(Mutex::new(None));
        let outcome = Arc::clone(&result);
        let callback = move |input| {
            let (result, payload) = match operation(input) {
                Ok((payload, typed)) => (Ok(typed), Ok(payload)),
                Err(error) => (
                    Err(error),
                    Err("provider request operator failed".to_string()),
                ),
            };
            *outcome
                .lock()
                .map_err(|_| "provider request operator outcome is poisoned".to_string())? =
                Some(result);
            payload
        };
        let (node, operator): (_, Box<dyn Operator>) = match self {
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
        };
        let output = run_precompiled_request_node(node, input, operator, trace);
        let result = result.lock().ok().and_then(|mut result| result.take());
        match (output, result) {
            (Ok(output), Some(Ok(typed))) => Ok((output, typed)),
            (_, Some(Err(error))) => Err(error),
            (Err(error), _) => Err(runner_error(error.to_string())),
            _ => Err(runner_error(format!("{node} omitted its typed outcome"))),
        }
    }
}
