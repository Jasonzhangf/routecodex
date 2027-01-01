// @chip:circuit-pure
//! RouteCodex V4 supervisor and handoff lease domain anchor (M0).
//!
//! Owns `ServerSupervisor` and `HandoffLease` transitions; managed hot
//! restart execution circuits land in M3.

pub use v4_ontology::states::{
    HandoffLeaseAction, HandoffLeaseEvent, HandoffLeaseState, ServerSupervisorAction,
    ServerSupervisorEvent, ServerSupervisorState, HANDOFF_LEASE_TRANSITIONS,
    SERVER_SUPERVISOR_TRANSITIONS,
};
