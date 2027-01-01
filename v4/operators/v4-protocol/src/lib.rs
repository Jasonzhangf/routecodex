// @chip:circuit-pure
//! RouteCodex V4 protocol codec and response delivery domain anchor (M0).
//!
//! Owns `ResponseDelivery` transitions; 3+3 protocol projection tables and
//! the unified SSE transducer land in M1-M2.

pub use v4_ontology::states::{
    ResponseDeliveryAction, ResponseDeliveryEvent, ResponseDeliveryState,
    RESPONSE_DELIVERY_TRANSITIONS,
};
