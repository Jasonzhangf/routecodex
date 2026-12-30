//! Runtime boundary for the ProviderReqCompat06 projected stage result.
//!
//! The generic carrier (`ProjectedWithDrops<T>`) and request-scope drop
//! restamping/emission live in `routecodex-v3-protocol-ir::projection_drop_log`.
//! Runtime keeps only the hub-node type alias and node-specific accessors
//! because `ProviderReqCompat06ProviderCompat` is a runtime request payload
//! node; no pure protocol table remains here.

use super::provider_req_compat_06_provider_compat::ProviderReqCompat06ProviderCompat;
use super::V3ProviderCompatProfileId;

pub use routecodex_v3_protocol_ir::projection_drop_log::record_projected_drops;

/// Runtime hub-node specialization of the protocol-ir projected stage carrier.
pub type ProviderReqCompat06Projected =
    routecodex_v3_protocol_ir::projection_drop_log::ProjectedWithDrops<
        ProviderReqCompat06ProviderCompat,
    >;

impl ProviderReqCompat06ProviderCompat {
    pub fn profile(&self) -> &V3ProviderCompatProfileId {
        &self.profile
    }

    pub(crate) fn custom_tool_function_binding(
        &self,
    ) -> Option<&provider_compat_core::CustomToolFunctionBinding> {
        self.custom_tool_function_binding.as_ref()
    }
}
