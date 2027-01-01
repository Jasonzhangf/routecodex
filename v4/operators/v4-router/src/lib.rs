// @chip:circuit-pure
//! RouteCodex V4 routing, health, and active key slot domain anchor (M0).
//!
//! Owns `ProviderHealth` and `ActiveKeySlot` transitions and is the sole
//! domain owner authorized to mint linear `DispatchAuth` tokens.

pub use v4_ontology::sealed::issue_dispatch_auth;
pub use v4_ontology::states::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthAction,
    ProviderHealthEvent, ProviderHealthState, ACTIVE_KEY_SLOT_TRANSITIONS,
    PROVIDER_HEALTH_TRANSITIONS,
};
