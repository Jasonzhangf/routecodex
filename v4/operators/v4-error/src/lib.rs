// @chip:circuit-pure
//! RouteCodex V4 sealed Error01-06 adjudication domain anchor (M0).
//!
//! Owns `ErrorSettlement` transitions; Error01-06 classification and terminal
//! projection circuits land in M1.

pub use v4_ontology::states::{
    ErrorSettlementAction, ErrorSettlementEvent, ErrorSettlementState,
    ERROR_SETTLEMENT_TRANSITIONS,
};
