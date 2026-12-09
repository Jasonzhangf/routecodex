use super::{
    precompiled::run_typed_precompiled_node, OperationRunnerError, V3OperationGraph,
    V3ResponsePipelineDriver, V3ResponsePipelineOp, V3ResponsePipelineRoute,
};
use crate::hub_v1::{
    AdjustProviderPrivateResponseGraphOperator, FrameCommittedClientResponseJsonOperator,
    GovernChatResponseGraphOperator, InverseProjectClientResponseOperator,
};
use pipeline_runtime::Operator;
use serde_json::Value;

#[cfg(feature = "test-hooks")]
static TEST_FRAME_FAULT_IDS: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub fn v3_test_set_response_frame_fault(response_id: &str, enabled: bool) {
    let mut faults = TEST_FRAME_FAULT_IDS.lock().unwrap();
    if enabled {
        faults.insert(response_id.to_owned());
    } else {
        faults.remove(response_id);
    }
}

pub(crate) fn run_routed_response_graph(
    route: V3ResponsePipelineRoute,
    input: Value,
    operators: Vec<Box<dyn Operator>>,
) -> Result<Value, OperationRunnerError> {
    match route {
        V3ResponsePipelineRoute::FullJson => {
            super::run_precompiled_response_graph(input, operators)
        }
        V3ResponsePipelineRoute::NormalizedJson => {
            super::run_precompiled_normalized_response_graph(input, operators)
        }
        V3ResponsePipelineRoute::FullDeferredFrame => {
            super::run_precompiled_response_projection_graph(input, operators, true)
        }
        V3ResponsePipelineRoute::NormalizedDeferredFrame => {
            super::run_precompiled_response_projection_graph(input, operators, false)
        }
        V3ResponsePipelineRoute::DirectSingleStage => Err(OperationRunnerError::new(
            "DirectSingleStage route must execute via ResponseStage::run",
        )),
    }
}

pub(crate) enum ResponseStage {
    Compat,
    Govern,
    Project,
    Frame,
}

impl ResponseStage {
    fn pipeline_op(&self) -> V3ResponsePipelineOp {
        match self {
            Self::Compat => V3ResponsePipelineOp::AdjustCompat,
            Self::Govern => V3ResponsePipelineOp::Govern,
            Self::Project => V3ResponsePipelineOp::Project,
            Self::Frame => V3ResponsePipelineOp::Frame,
        }
    }

    pub(crate) fn run<T, E>(
        self,
        input: Value,
        operation: impl FnOnce(Value) -> Result<(Value, T), E> + Send + 'static,
        runner_error: impl FnOnce(String) -> E,
    ) -> Result<(Value, T), E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        let mut driver = V3ResponsePipelineDriver::new(V3ResponsePipelineRoute::DirectSingleStage);
        if let Err(reason) = driver.advance(self.pipeline_op()) {
            return Err(runner_error(reason));
        }
        #[cfg(feature = "test-hooks")]
        let input = if matches!(self, Self::Frame)
            && input
                .get("id")
                .or_else(|| input.pointer("/response/id"))
                .and_then(Value::as_str)
                .is_some_and(|id| TEST_FRAME_FAULT_IDS.lock().unwrap().contains(id))
        {
            Value::Null
        } else {
            input
        };
        let result = run_typed_precompiled_node(
            V3OperationGraph::Response,
            input,
            None,
            None,
            operation,
            |callback| match self {
                Self::Compat => (
                    "adjust_provider_private_response",
                    Box::new(AdjustProviderPrivateResponseGraphOperator::new(callback)),
                ),
                Self::Govern => (
                    "govern_chat_response",
                    Box::new(GovernChatResponseGraphOperator::new(callback)),
                ),
                Self::Frame => (
                    "frame_committed_client_response",
                    Box::new(FrameCommittedClientResponseJsonOperator::new(callback)),
                ),
                Self::Project => (
                    "inverse_project_client_response",
                    Box::new(InverseProjectClientResponseOperator::new(callback)),
                ),
            },
            runner_error,
        );
        if result.is_err() {
            driver.mark_failed();
        }
        result
    }
}
