//! Facade for provider health global-probe helpers consumed by policy.

pub use crate::provider_failure_global_probe::build_v3_provider_global_probe_target;
pub(crate) use crate::provider_failure_global_probe::probe_v3_provider_global_target_impl;
