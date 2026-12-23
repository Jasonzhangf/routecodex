pub mod chip_registry;
pub mod projection_drop_log;
pub mod protocol_tables;
pub mod sse_object_pipeline;
pub mod sse_trees;
pub mod stage_tables;
pub mod tool_markup;

pub trait SseObservationErrorSink {
    fn record_observation_error(&self, message: &str) -> Result<(), String>;
}
