//! Deterministic memory and disk retention primitives for RouteCodex V3.

pub mod bounded_ttl_map;
pub mod disk_ring_quota;

pub use bounded_ttl_map::BoundedTtlMap;
pub use disk_ring_quota::{DiskQuotaReport, DiskRingQuota};
