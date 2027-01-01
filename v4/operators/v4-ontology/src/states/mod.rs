// @chip:circuit-pure
//! All 10 managed RouteCodex V4 object state machines and their canonical
//! `@table:transitions` tables.

pub mod config_manifest;
pub mod execution;
pub mod lifecycle;
pub mod routing;
pub mod settlement;

pub use config_manifest::{
    ConfigManifestAction, ConfigManifestEvent, ConfigManifestState, CONFIG_MANIFEST_TRANSITIONS,
};
pub use execution::{
    ProviderAttemptAction, ProviderAttemptEvent, ProviderAttemptState, RequestExecutionAction,
    RequestExecutionEvent, RequestExecutionState, WsSessionAction, WsSessionEvent, WsSessionState,
    PROVIDER_ATTEMPT_TRANSITIONS, REQUEST_EXECUTION_TRANSITIONS, WS_SESSION_TRANSITIONS,
};
pub use lifecycle::{
    HandoffLeaseAction, HandoffLeaseEvent, HandoffLeaseState, ServerSupervisorAction,
    ServerSupervisorEvent, ServerSupervisorOp, ServerSupervisorState, HANDOFF_LEASE_TRANSITIONS,
    SERVER_SUPERVISOR_ENABLED_OPS, SERVER_SUPERVISOR_TRANSITIONS,
};
pub use routing::{
    ActiveKeySlotAction, ActiveKeySlotEvent, ActiveKeySlotState, ProviderHealthAction,
    ProviderHealthEvent, ProviderHealthState, ACTIVE_KEY_SLOT_TRANSITIONS,
    PROVIDER_HEALTH_TRANSITIONS,
};
pub use settlement::{
    ErrorSettlementAction, ErrorSettlementEvent, ErrorSettlementState, ResponseDeliveryAction,
    ResponseDeliveryEvent, ResponseDeliveryState, ERROR_SETTLEMENT_TRANSITIONS,
    RESPONSE_DELIVERY_TRANSITIONS,
};
