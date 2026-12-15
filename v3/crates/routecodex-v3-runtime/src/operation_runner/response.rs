pub(crate) use super::precompiled::bind_relay_response_chain;
use super::{precompiled::run_direct_typed_graph_stage, V3OperationGraph};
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

#[derive(Clone, Copy)]
pub(crate) enum ResponseStage {
    Compat,
    Govern,
    Project,
    Frame,
}

impl ResponseStage {
    const fn node_id(self) -> &'static str {
        match self {
            Self::Compat => "adjust_provider_private_response",
            Self::Govern => "govern_chat_response",
            Self::Project => "inverse_project_client_response",
            Self::Frame => "frame_committed_client_response",
        }
    }

    pub(crate) fn run<T, E>(
        self,
        input: Value,
        operation: impl FnOnce(Value) -> Result<(Value, T), E>,
        runner_error: impl FnOnce(String) -> E,
    ) -> Result<(Value, T), E> {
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
        run_direct_typed_graph_stage(
            V3OperationGraph::Response,
            self.node_id(),
            input,
            None,
            operation,
            runner_error,
        )
    }
}
