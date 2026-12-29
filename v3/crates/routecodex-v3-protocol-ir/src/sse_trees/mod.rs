pub mod openai_chat_delta_policy;
pub mod openai_chat_sse_tree;
pub mod relay_sse;
pub mod responses_sse_tree;
pub mod sse_table_engine;
pub mod sse_terminal_fsm;

pub use openai_chat_sse_tree::*;
pub use responses_sse_tree::*;

pub(crate) fn apply_sse_semantic_hook_observation<E>(
    observation: Option<&dyn crate::SseObservationErrorSink>,
    label: &str,
    notify_error: Option<String>,
    project_error: impl Fn(String) -> E,
) -> Result<(), E> {
    let Some(error) = notify_error else {
        return Ok(());
    };
    if let Some(observation) = observation {
        observation
            .record_observation_error(&format!("{label}: {error}"))
            .map_err(project_error)?;
        Ok(())
    } else {
        Err(project_error(error))
    }
}
