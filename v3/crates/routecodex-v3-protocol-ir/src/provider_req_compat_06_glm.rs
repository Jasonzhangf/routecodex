//! Provider-wire-scoped provider-compat rules for GLM targets on the OpenAI Chat wire.
//!
//! A provider such as `nvidia` can host both GLM and non-GLM models, and paid
//! or unrelated GLM hosts can accept `prompt_cache_key` and `verbosity`. The
//! rule therefore keys on the selected wire model inside the known free GLM
//! Chat provider/interface scope and never overrides an explicit profile.

use serde_json::Value;

/// Affected free GLM Chat interfaces reject these OpenAI Chat fields.
/// The rule stays a mechanical field removal and never rejects the request.
pub fn drop_glm_unsupported_chat_fields(
    payload: &mut Value,
    provider_id: &str,
    interface_id: &str,
    model_id: &str,
    wire_model: &str,
    compatibility_profile: Option<&str>,
    provider_protocol: &str,
) {
    if provider_protocol != "openai_chat"
        || compatibility_profile.is_some()
        || !is_affected_glm_chat_wire_scope(provider_id, interface_id)
        || !is_glm_model(model_id, wire_model)
    {
        return;
    }
    if let Some(root) = payload.as_object_mut() {
        root.remove("prompt_cache_key");
        root.remove("verbosity");
    }
}

// This is a provider wire scope: the rule targets the free GLM Chat interfaces
// that reject these fields. Paid or unrelated hosts and explicit profiles keep
// their declared semantics.
fn is_affected_glm_chat_wire_scope(provider_id: &str, interface_id: &str) -> bool {
    provider_id.eq_ignore_ascii_case("xcreate-free")
        || (provider_id.eq_ignore_ascii_case("xcreate")
            && interface_id.eq_ignore_ascii_case("openai_free"))
        || provider_id.eq_ignore_ascii_case("nvidia")
}

fn is_glm_model(model_id: &str, wire_model: &str) -> bool {
    [model_id.trim(), wire_model.trim()].iter().any(|model| {
        model
            .rsplit('/')
            .next()
            .is_some_and(|name| name.to_ascii_lowercase().starts_with("glm"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn drops_unsupported_fields_only_in_affected_glm_chat_scope() {
        for (provider_id, interface_id, model_id, wire_model) in [
            ("xcreate-free", "default", "glm-4.7", "glm-4.7"),
            ("xcreate", "openai_free", "zhipu/glm-4.7", "zhipu/glm-4.7"),
            ("nvidia", "default", "GLM-4.7", "GLM-4.7"),
        ] {
            let mut payload =
                json!({"prompt_cache_key": "cache", "verbosity": "low", "messages": []});
            drop_glm_unsupported_chat_fields(
                &mut payload,
                provider_id,
                interface_id,
                model_id,
                wire_model,
                None,
                "openai_chat",
            );
            assert_eq!(payload, json!({"messages": []}));
        }

        let original = json!({"prompt_cache_key": "cache", "verbosity": "low"});
        for (provider_id, interface_id, model_id, profile, protocol) in [
            ("nvidia", "default", "llama-4", None, "openai_chat"),
            ("xcreate", "default", "glm-4.7", None, "openai_chat"),
            (
                "nvidia",
                "default",
                "glm-4.7",
                Some("provider:xcreate-free"),
                "openai_chat",
            ),
            ("nvidia", "default", "glm-4.7", None, "responses"),
        ] {
            let mut payload = original.clone();
            drop_glm_unsupported_chat_fields(
                &mut payload,
                provider_id,
                interface_id,
                model_id,
                model_id,
                profile,
                protocol,
            );
            assert_eq!(payload, original);
        }
    }
}
