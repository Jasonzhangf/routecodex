// @chip:circuit-pure
//! RouteCodex V4 runtime composition root.

pub mod access_log;
pub mod candidate_plan;
pub mod continuation_store;
pub mod driver;
pub mod event_ring;
pub mod images;
pub mod provider_ops;
pub mod sample_capture;
pub mod server;
pub mod slot_store;
pub mod watch;
pub mod watch_format;
pub mod webui;
pub mod ws;

pub use v4_ontology::states::{
    RequestExecutionAction, RequestExecutionEvent, RequestExecutionState, WsSessionAction,
    WsSessionEvent, WsSessionState, REQUEST_EXECUTION_TRANSITIONS, WS_SESSION_TRANSITIONS,
};

pub fn run_config_check(path: &std::path::Path) -> Result<serde_json::Value, String> {
    v4_config::check_config_file(path)
        .map_err(|err| err.to_string())
        .and_then(|report| serde_json::to_value(report).map_err(|err| err.to_string()))
}

pub fn run_ontology_inspect() -> serde_json::Value {
    v4_ontology::registry::inspect_ontology_json()
}
