// @chip:circuit-pure
//! RouteCodex V4 upstream wire transport domain anchor (M0).
//!
//! Owns `ProviderAttempt` transitions and consumes linear `DispatchAuth`
//! tokens by value; HTTP/SSE/WS drivers land in M1-M2.

pub use v4_ontology::sealed::DispatchAuth;
pub use v4_ontology::states::{
    ProviderAttemptAction, ProviderAttemptEvent, ProviderAttemptState,
    PROVIDER_ATTEMPT_TRANSITIONS,
};
