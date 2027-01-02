// @chip:circuit-pure
//! RouteCodex V4 declarative provider compatibility rule engine.

mod apply_circuit;
#[cfg(test)]
mod compat_tests;
mod profiles;
mod restore;
mod sanitize;

pub use apply_circuit::{
    v4_compat_apply_circuit, CompatApplyInput, CompatApplyOutput, V4CompatApplyColdPolicy,
    COMPAT_PROFILE_PLA, DEFAULT_COMPAT_APPLY_POLICY,
};
pub use profiles::{CompatOp, CompatRule, COMPAT_PROFILES, COMPAT_PROFILE_ALIASES};
pub use restore::{
    restore_compat_response, restore_tool_namespace, sanitize_tool_namespace,
    CUSTOM_TOOL_WIRE_PREFIX,
};
pub use sanitize::{normalize_responses_function_tools, strip_foreign_encrypted_content};
pub use v4_ontology::sealed::ProviderId;
