// @chip:circuit-pure
//! RouteCodex V4 routing, health tracking, and active key slot owner crate.
//!
//! Re-exports cyclic `ProviderHealth` / `ActiveKeySlot` state machines, the
//! allowlisted `HealthStore` shell, the `routecodex.v4.router.classify_route`
//! classification circuit, and the `routecodex.v4.router.select_target` SESE
//! circuit that mints linear `DispatchAuth` capability tokens.

pub mod classify_circuit;
pub mod concurrency_circuit;
pub mod health_store;
pub mod rotation_circuit;
#[cfg(test)]
mod router_tests;
pub mod select_circuit;

pub use classify_circuit::{
    v4_router_classify_route_circuit, RouteClassifyInput, RouteClassifyOutput, RoutePoolClass,
    V4RouteClassifyColdPolicy, DEFAULT_ROUTE_CLASSIFY_POLICY, POOL_FALLBACK_CHAINS,
    ROUTE_POOL_CLASSIFY_PLA,
};
pub use concurrency_circuit::{
    v4_router_concurrency_admit_circuit, AdmitDecision, ConcurrencyAdmitInput,
    ConcurrencyAdmitOutcome, V4ConcurrencyAdmitColdPolicy, CONCURRENCY_ADMIT_PLA,
    DEFAULT_CONCURRENCY_ADMIT_POLICY,
};
pub use health_store::{HealthStore, DEFAULT_COOLDOWN_MS};
pub use rotation_circuit::{
    estimate_request_turns, v4_router_turn_window_circuit, TurnWindowDecision, TurnWindowInput,
    TurnWindowOutcome, V4TurnWindowColdPolicy, DEFAULT_TURN_WINDOW_POLICY, TURN_WINDOW_FILTER_PLA,
};
pub use select_circuit::{
    v4_router_select_circuit, CandidateSpec, RouteSelectInput, RouteSelectOutcome,
    SelectedDispatch, V4RouterSelectColdPolicy, CANDIDATE_ELIGIBILITY_PLA,
    DEFAULT_ROUTER_SELECT_POLICY,
};
pub use v4_ontology::sealed::{issue_dispatch_auth, AttemptId, DispatchAuth, ProviderId};
pub use v4_ontology::states::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthAction,
    ProviderHealthEvent, ProviderHealthState, ACTIVE_KEY_SLOT_TRANSITIONS,
    PROVIDER_HEALTH_TRANSITIONS,
};
