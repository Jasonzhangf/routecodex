//! Facade for hook-owned provider-failure and registry entry points used by
//! hub_v1, policy and operation_runner.

#[cfg(test)]
pub(crate) use crate::hooks::register_responses_direct_hooks;
pub(crate) use crate::hooks::{
    build_v3_provider_error_source, provider_failure_mapping_chain_descriptor,
    source_code_for_external_provider_error,
};
