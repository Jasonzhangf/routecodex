//! DeepSeek consumer adapter. Capability policy lives in provider-compat-core.
use provider_compat_core::deepseek_capability::{
    plan_deepseek_compat, DeepseekCompatFacts, DeepseekCompatPlan,
};
use serde_json::Value;

pub(super) fn deepseek_compat_plan(
    selected: &routecodex_v3_target::V3TargetCandidate,
    protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> DeepseekCompatPlan {
    use crate::hub_v1::V3HubProviderWireProtocol;
    let protocol = match protocol {
        V3HubProviderWireProtocol::OpenAiChat => "openai_chat",
        V3HubProviderWireProtocol::Responses => "responses",
        V3HubProviderWireProtocol::Anthropic => "anthropic",
        V3HubProviderWireProtocol::Gemini => "gemini",
    };
    plan_deepseek_compat(DeepseekCompatFacts {
        // Runtime historically trims profile ids; wire intentionally does not.
        profile: selected.compatibility_profile.as_deref().map(str::trim),
        canonical_model: &selected.model_id,
        wire_model: &selected.wire_model,
        protocol,
    })
}

pub(super) fn normalize_deepseek_tool_choice(
    payload: &mut Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) {
    if deepseek_compat_plan(selected, provider_protocol).apply_request_compat {
        provider_compat_core::apply_deepseek_v4_request_compat(payload);
    }
}
