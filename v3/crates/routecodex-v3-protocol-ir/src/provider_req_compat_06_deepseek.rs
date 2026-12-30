//! DeepSeek-family provider-compat pure protocol rules.

use serde_json::Value;

pub fn normalize_deepseek_tool_choice(
    payload: &mut Value,
    compatibility_profile: Option<&str>,
    model_id: &str,
    wire_model: &str,
    provider_protocol: &str,
) {
    let is_deepseek_target = provider_compat_core::is_deepseek_compat_target(
        compatibility_profile,
        model_id,
        wire_model,
    );
    if matches!(provider_protocol, "openai_chat" | "responses") && is_deepseek_target {
        provider_compat_core::apply_deepseek_v4_request_compat(payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deepseek_v4_chat_choice_projection_applies_only_on_supported_protocols() {
        let mut payload = json!({
            "model": "deepseek-v4-flash",
            "tool_choice": "required",
            "tools": [{"type": "function", "function": {"name": "fn"}}]
        });
        let original = payload.clone();
        normalize_deepseek_tool_choice(
            &mut payload,
            None,
            "deepseek-v4-flash",
            "deepseek-v4-flash",
            "anthropic",
        );
        assert_eq!(payload, original);

        let mut payload = original.clone();
        normalize_deepseek_tool_choice(
            &mut payload,
            None,
            "deepseek-v4-flash",
            "deepseek-v4-flash",
            "openai_chat",
        );
        assert_eq!(payload["tool_choice"], json!("auto"));
    }

    #[test]
    fn deepseek_profile_and_model_targets_are_recognized_without_affecting_other_models() {
        let mut profile_payload = json!({
            "model": "some-model",
            "tool_choice": "required",
            "tools": [{"type": "function", "function": {"name": "fn"}}]
        });
        let original = profile_payload.clone();
        normalize_deepseek_tool_choice(
            &mut profile_payload,
            Some("chat:deepseek-max"),
            "some-model",
            "some-model",
            "responses",
        );
        assert_eq!(profile_payload["tool_choice"], json!("auto"));
        assert_ne!(profile_payload, original);

        let mut unrelated = json!({
            "model": "gpt-4o",
            "tool_choice": "required",
            "tools": [{"type": "function", "function": {"name": "fn"}}]
        });
        let original = unrelated.clone();
        normalize_deepseek_tool_choice(&mut unrelated, None, "gpt-4o", "gpt-4o", "openai_chat");
        assert_eq!(unrelated, original);
    }
}
