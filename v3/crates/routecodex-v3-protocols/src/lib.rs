pub mod chip_registry;
pub mod projection_drop_log;
pub mod protocol_tables;
pub mod sealed_harvest;
pub mod sealed_wasm_host;
pub mod sse_object_pipeline;
pub mod sse_trees;
pub mod tool_markup;

pub trait SseObservationErrorSink {
    fn record_observation_error(&self, message: &str) -> Result<(), String>;
}
