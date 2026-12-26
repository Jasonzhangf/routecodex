//! DeepSeek-family provider-compat helpers for stage 6.
//!
//! Split out of `provider_req_compat_06_provider_compat.rs` to keep that file
//! under the module line limit. Behaviour is unchanged.

use serde_json::Value;

pub(super) use provider_compat_core::{
    is_deepseek_compat_profile, is_deepseek_v4_compat_model as is_v3_deepseek_v4_compat_model,
};

pub(super) fn normalize_deepseek_tool_choice(
    payload: &mut Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) {
    let is_deepseek_target = provider_compat_core::is_deepseek_compat_target(
        selected.compatibility_profile.as_deref(),
        &selected.model_id,
        &selected.wire_model,
    );
    if matches!(
        provider_protocol,
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat
            | crate::hub_v1::V3HubProviderWireProtocol::Responses
    ) && is_deepseek_target
    {
        provider_compat_core::apply_deepseek_v4_request_compat(payload);
    }
}
