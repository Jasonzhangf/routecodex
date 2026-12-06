use super::{precompiled::run_typed_precompiled_node, V3OperationGraph};
use crate::hub_v1::{
    AdjustProviderPrivateResponseGraphOperator, FrameCommittedClientResponseJsonOperator,
    GovernChatResponseGraphOperator, InverseProjectClientResponseOperator,
};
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
