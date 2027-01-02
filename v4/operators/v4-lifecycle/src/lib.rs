// @chip:circuit-pure
//! RouteCodex V4 supervisor and handoff lease domain owner crate (M3).
//!
//! Exports the pure `routecodex.v4.lifecycle.step` circuit alongside pure
//! supervisor planning helpers and the single-writer supervisor shell.

pub mod step_circuit;
pub mod supervisor;
pub mod supervisor_plan;

pub use step_circuit::{
    v4_lifecycle_step_circuit, LifecycleStepInput, LifecycleStepOutput, RestartGateDecision,
    V4LifecycleStepColdPolicy, DEFAULT_LIFECYCLE_STEP_POLICY, LIFECYCLE_GATE_PLA,
};
pub use supervisor::{
    is_pid_alive, query_status, read_state, remove_file_ignoring_missing, request_restart,
    request_stop, run_supervisor_loop, run_supervisor_loop_multi, spawn_detached_supervisor,
    wait_for_generation_health, write_state_atomic,
};
pub use supervisor_plan::{state_file_path, ListenerEndpoint, SupervisorStateRecord};
pub use v4_ontology::states::{
    HandoffLeaseAction, HandoffLeaseEvent, HandoffLeaseState, ServerSupervisorAction,
    ServerSupervisorEvent, ServerSupervisorState, HANDOFF_LEASE_TRANSITIONS,
    SERVER_SUPERVISOR_TRANSITIONS,
};

#[cfg(test)]
mod supervisor_tests;
