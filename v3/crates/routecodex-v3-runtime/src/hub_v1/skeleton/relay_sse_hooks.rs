//! Relay typed SSE hook catalog facade.
//!
//! The catalog, protocol identity scrub and typed hook dispatch are owned by
//! `routecodex-v3-protocol-ir::direct_sse`; runtime keeps only the call-site
//! alias and transport/control ownership.

pub(crate) use routecodex_v3_protocol_ir::direct_sse::ProtocolSseTypedHookCatalog as V3RelaySseHookCatalog;
