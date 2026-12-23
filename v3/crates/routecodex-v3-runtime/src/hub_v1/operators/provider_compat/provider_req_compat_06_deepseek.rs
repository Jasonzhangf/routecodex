//! DeepSeek-family provider-compat helpers for stage 6.
//!
//! Split out of `provider_req_compat_06_provider_compat.rs` to keep that file
//! under the module line limit. Behaviour is unchanged.

use serde_json::Value;

// @table:decisions object=DeepseekCompatProfiles module=provider-compat-deepseek
const DEEPSEEK_COMPAT_PROFILES: &[(&str, bool)] = &[
    ("chat:deepseek-max", true),
    ("responses:deepseek-console-go", true),
];
// @table:decisions object=DeepseekV4CompatModels module=provider-compat-deepseek
const DEEPSEEK_V4_COMPAT_MODELS: &[(&str, bool)] =
    &[("deepseek-v4-flash", true), ("deepseek-v4.1-flash", true)];

fn deepseek_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

pub(super) fn is_deepseek_compat_profile(profile: Option<&str>) -> bool {
    profile.is_some_and(|profile| deepseek_table_contains(DEEPSEEK_COMPAT_PROFILES, profile.trim()))
}

pub(super) fn normalize_deepseek_tool_choice(
    payload: &mut Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) {
    let is_deepseek_target = is_deepseek_compat_profile(selected.compatibility_profile.as_deref())
        || is_v3_deepseek_v4_compat_model(&selected.model_id)
        || is_v3_deepseek_v4_compat_model(&selected.wire_model);
    if matches!(
        provider_protocol,
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat
            | crate::hub_v1::V3HubProviderWireProtocol::Responses
    ) && is_deepseek_target
    {
        provider_compat_core::apply_deepseek_v4_request_compat(payload);
    }
}

pub(super) fn is_v3_deepseek_v4_compat_model(model_id: &str) -> bool {
    deepseek_table_contains(
        DEEPSEEK_V4_COMPAT_MODELS,
        model_id.trim().to_ascii_lowercase().as_str(),
    )
}
