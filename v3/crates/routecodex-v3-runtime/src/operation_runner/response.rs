use super::{precompiled::run_typed_precompiled_node, V3OperationGraph};
use crate::hub_v1::{
    AdjustProviderPrivateResponseGraphOperator, FrameCommittedClientResponseJsonOperator,
    GovernChatResponseGraphOperator, InverseProjectClientResponseOperator,
};
use serde_json::Value;

pub(crate) enum ResponseStage {
    Compat,
    Govern,
    Project,
    Frame,
}

impl ResponseStage {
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
        run_typed_precompiled_node(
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
        )
    }
}
