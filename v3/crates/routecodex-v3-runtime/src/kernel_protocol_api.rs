//! Facade for kernel-owned direct execution types consumed by relay handoff.

#[cfg(test)]
pub(crate) use crate::kernel::{direct_runtime_helpers_stream, finalize_direct_runtime_output};
pub(crate) use crate::kernel::{
    protocol_candidate_keys_for_decision_mode, V3ResponsesRefillPrefix,
};
