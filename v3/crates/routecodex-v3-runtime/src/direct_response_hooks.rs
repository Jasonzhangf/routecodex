//! Typed Direct response lifecycle and target-selected compatibility plan.
//!
//! This module owns hook ordering and compat selection only. It does not parse
//! SSE frames, classify provider errors, observe continuation, or mutate
//! client payloads. Those operations remain adjacent stage owners.

use crate::hub_v1::V3HubProviderWireProtocol;
use crate::hub_v1::V3ToolThinkingTurnContext;
use crate::runtime_timing::V3RuntimeTimingState;

pub use crate::direct_response_compat_plan::{
    compile_direct_response_compat_plan, V3DirectResponseCompatBlock, V3DirectResponseCompatFacts,
    V3DirectResponseCompatPlan,
};

pub(crate) use crate::tool_markup::{
    normalize_v3_direct_dsml_response, rewrite_v3_direct_dsml_attempt, V3DirectDsmlContext,
};

pub(crate) use crate::tool_markup::V3DirectResponseHookFailure;

pub(crate) fn normalize_v3_direct_complete_json_response(
    payload: &mut serde_json::Value,
    context: &V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure> {
    normalize_v3_direct_dsml_response(payload, context)?;
    crate::shared_direct_thinking_compat::normalize_v3_direct_thinking_json(payload);
    Ok(())
}

type V3DirectCompleteRewriteResult =
    Result<Option<(Vec<Vec<u8>>, usize)>, V3DirectResponseHookFailure>;

pub(crate) fn rewrite_v3_direct_complete_response_attempt(
    frames: &[bytes::Bytes],
    flushed: usize,
    context: &V3DirectDsmlContext,
) -> V3DirectCompleteRewriteResult {
    let serialized_tools = rewrite_v3_direct_dsml_attempt(frames, flushed, context)?;
    let thinking = match &serialized_tools {
        Some((rewritten, _)) => {
            crate::direct_thinking_compat::rewrite_v3_direct_thinking_attempt(rewritten)
        }
        None => crate::direct_thinking_compat::rewrite_v3_direct_thinking_attempt(frames),
    };
    Ok(thinking.or(serialized_tools))
}

/// The sole Direct response payload hook for protocol-neutral response cleanup.
/// Both buffered JSON and SSE consumers call this owner; neither transport
/// layer may reimplement response-id or cipher projection.
pub(crate) fn apply_v3_direct_response_projection_hooks(
    payload: &mut serde_json::Value,
    strip_client_response_id: bool,
    provider_protocol: V3HubProviderWireProtocol,
) -> bool {
    let mut changed = provider_protocol.project_response_cipher(payload);
    if strip_client_response_id {
        changed |=
            crate::hub_v1::direct_provider_projection::strip_v3_response_id_from_json_body(payload);
    }
    changed
}

pub(crate) fn project_v3_direct_json_response(
    payload: &mut serde_json::Value,
    strip_client_response_id: bool,
    provider_protocol: V3HubProviderWireProtocol,
) -> crate::shared_parts::V3DirectSourceResult<()> {
    let (projected, ()) = crate::operation_runner::response::ResponseStage::Project.run(
        std::mem::take(payload),
        move |mut payload| {
            apply_v3_direct_response_projection_hooks(
                &mut payload,
                strip_client_response_id,
                provider_protocol,
            );
            Ok((payload, ()))
        },
        |error| {
            crate::shared_parts::direct_plain_error(
                routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
                "V3DirectResp14ProviderProjectionPrepared",
                "direct_response_projection_operator_failed",
                error,
            )
        },
    )?;
    *payload = projected;
    Ok(())
}

/// Direct response payload projection with the request-local declared tool
/// identity inverse. The cleanup projection above and the namespace restore
/// share this single owner so buffered JSON and SSE consumers cannot drift.
pub(crate) fn apply_v3_direct_response_projection_hooks_with_identities(
    payload: &mut serde_json::Value,
    strip_client_response_id: bool,
    provider_protocol: V3HubProviderWireProtocol,
    namespace_tool_identities: &provider_compat_core::namespace_identity::NamespaceToolAliases,
) {
    apply_v3_direct_response_projection_hooks(payload, strip_client_response_id, provider_protocol);
    crate::hub_v1::restore_v3_responses_namespace_identities(payload, namespace_tool_identities);
}

#[derive(Debug, Clone)]
pub struct V3DirectResponseCompatContext {
    pub provider_protocol: V3HubProviderWireProtocol,
    pub canonical_model_id: String,
    pub model_capabilities: Vec<String>,
    pub compatibility_profile: Option<String>,
    pub tool_thinking_enabled: bool,
    pub tool_thinking_turn_context: V3ToolThinkingTurnContext,
    pub custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    /// Request-local declared tool identity inverse (provider wire name ->
    /// client namespace + leaf). Built once from the originating request so
    /// the Direct Responses response owner restores the same identity the
    /// forward projection emitted. Never crosses a request boundary.
    pub namespace_tool_identities: provider_compat_core::namespace_identity::NamespaceToolAliases,
    pub(crate) runtime_timing: V3RuntimeTimingState,
}

impl V3DirectResponseCompatContext {
    pub(crate) fn with_runtime_timing(mut self, runtime_timing: V3RuntimeTimingState) -> Self {
        self.runtime_timing = runtime_timing;
        self
    }

    pub fn compile_plan(&self) -> Result<V3DirectResponseCompatPlan, String> {
        let capabilities = self
            .model_capabilities
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let mut plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: self.provider_protocol,
            canonical_model_id: &self.canonical_model_id,
            model_capabilities: &capabilities,
            compatibility_profile: self.compatibility_profile.as_deref(),
        })?;
        plan.custom_tool_function_binding = self.custom_tool_function_binding.clone();
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compat_plan_uses_configured_profile_and_canonical_model() {
        let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::Responses,
            canonical_model_id: "gpt-5.6-sol",
            model_capabilities: &["text", "reasoning"],
            compatibility_profile: Some("responses:thinking-tags"),
        })
        .expect("configured profile must compile");
        assert_eq!(plan.canonical_model_id, "gpt-5.6-sol");
        assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::ThinkingTags]);
    }

    #[test]
    fn compat_plan_does_not_guess_from_provider_or_model() {
        let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::Responses,
            canonical_model_id: "cc-sol-looking-model",
            model_capabilities: &["text"],
            compatibility_profile: None,
        })
        .expect("missing profile must remain passthrough");
        assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
    }

    #[test]
    fn compat_plan_accepts_chat_wire_profiles_for_direct() {
        // chat-wire same-protocol providers are routed through the Direct
        // kernel. Their configured profile is a provider-response-compat
        // profile (chat:*), not a Responses event rewriter; the plan must
        // carry it to the sole provider-response-compat owner instead of
        // rejecting the request. `chat:openai` is the one declared no-op: its
        // provider response compat is a passthrough, so the plan keeps it local
        // (asserted separately in
        // `chat_direct_accepts_openai_compat_profile_without_response_rewrite`).
        for profile in [
            "chat:glm",
            "chat:glm-unsupported-prompt-cache-key-verbosity",
            "chat:minimax",
            "chat:gemini",
            "chat:lmstudio",
        ] {
            let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
                provider_protocol: V3HubProviderWireProtocol::OpenAiChat,
                canonical_model_id: "deepseek-v4.1-flash",
                model_capabilities: &["text"],
                compatibility_profile: Some(profile),
            })
            .unwrap_or_else(|error| panic!("chat-wire profile {profile} must compile: {error}"));
            assert_eq!(
                plan.blocks,
                vec![V3DirectResponseCompatBlock::ProviderResponseCompat],
                "profile {profile} must route through the provider response compat owner"
            );
            assert_eq!(
                plan.provider_compat_profile.as_deref(),
                Some(profile),
                "profile {profile} must be carried to the owner verbatim"
            );
        }
    }

    #[test]
    fn compat_plan_routes_unknown_responses_profile_to_owner_not_err() {
        // A `responses:*` profile without a Direct-local Responses event
        // rewriter (for example `responses:lmstudio`) must reach the single
        // provider response compat owner instead of hard-failing the Direct
        // path; the Responses event rewriters above keep their Err contract.
        let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::Responses,
            canonical_model_id: "lmstudio-model",
            model_capabilities: &["text"],
            compatibility_profile: Some("responses:lmstudio"),
        })
        .expect("responses:lmstudio must compile through the owner");
        assert_eq!(
            plan.blocks,
            vec![V3DirectResponseCompatBlock::ProviderResponseCompat]
        );
        assert_eq!(
            plan.provider_compat_profile.as_deref(),
            Some("responses:lmstudio")
        );
    }

    #[test]
    fn compat_plan_keeps_passthrough_for_compat_passthrough() {
        let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::OpenAiChat,
            canonical_model_id: "glm-5.2",
            model_capabilities: &["text"],
            compatibility_profile: Some("compat:passthrough"),
        })
        .expect("compat:passthrough must compile");
        assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
    }

    #[test]
    fn compat_plan_rejects_profile_protocol_mismatch() {
        let error = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::OpenAiChat,
            canonical_model_id: "gpt-5.6-sol",
            model_capabilities: &["text"],
            compatibility_profile: Some("responses:thinking-tags"),
        })
        .expect_err("responses profile must not attach to Chat direct");
        assert!(error.contains("unsupported direct response compatibility profile"));
    }

    #[test]
    fn chat_direct_accepts_openai_compat_profile_without_response_rewrite() {
        let plan = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::OpenAiChat,
            canonical_model_id: "deepseek-v4.1-flash",
            model_capabilities: &["text", "tools"],
            compatibility_profile: Some("chat:openai"),
        })
        .expect("chat:openai is a declared Chat provider profile");
        assert_eq!(plan.blocks, vec![V3DirectResponseCompatBlock::Passthrough]);
        let mixed_case = compile_direct_response_compat_plan(V3DirectResponseCompatFacts {
            provider_protocol: V3HubProviderWireProtocol::OpenAiChat,
            canonical_model_id: "deepseek-v4.1-flash",
            model_capabilities: &["text", "tools"],
            compatibility_profile: Some("chat:OpenAI"),
        })
        .expect("profile matching follows request compat normalization");
        assert_eq!(
            mixed_case.blocks,
            vec![V3DirectResponseCompatBlock::Passthrough]
        );
    }

    #[test]
    fn direct_response_projection_preserves_function_output_cipher_only() {
        let mut payload = json!({
            "output": [
                {
                    "type": "reasoning",
                    "encrypted_content": "411bd3dd-47a6-49c0-8eef-6a826f349bf6-0",
                    "summary": [{"type": "summary_text", "text": "plain reasoning"}]
                },
                {
                    "type": "function_call_output",
                    "call_id": "call_1",
                    "encrypted_content": "113833ee-native-cipher"
                }
            ]
        });

        apply_v3_direct_response_projection_hooks(
            &mut payload,
            false,
            V3HubProviderWireProtocol::Responses,
        );

        assert!(payload["output"][0].get("encrypted_content").is_none());
        assert_eq!(
            payload["output"][0]["summary"][0]["text"],
            "plain reasoning"
        );
        assert_eq!(
            payload["output"][1]["encrypted_content"],
            "113833ee-native-cipher"
        );
    }

    #[test]
    fn direct_response_projection_keeps_signature_for_typed_anthropic_source() {
        let mut payload = json!({
            "output": [
                {
                    "type": "reasoning",
                    "encrypted_content": "typed-anthropic-signature",
                    "summary": [{"type": "summary_text", "text": "signed thought"}]
                },
                {
                    "type": "message",
                    "encrypted_content": "ordinary-message-cipher",
                    "content": [
                        {
                            "type": "output_text",
                            "text": "visible answer",
                            "encrypted_content": "ordinary-part-cipher"
                        },
                        {"type": "encrypted_content", "data": "typed-protocol-cipher"}
                    ]
                }
            ]
        });

        apply_v3_direct_response_projection_hooks(
            &mut payload,
            false,
            V3HubProviderWireProtocol::Anthropic,
        );

        assert_eq!(
            payload["output"][0]["encrypted_content"],
            "typed-anthropic-signature"
        );
        assert_eq!(payload["output"][0]["summary"][0]["text"], "signed thought");
        assert!(payload["output"][1].get("encrypted_content").is_none());
        assert!(payload["output"][1]["content"][0]
            .get("encrypted_content")
            .is_none());
        assert_eq!(payload["output"][1]["content"].as_array().unwrap().len(), 1);
        assert_eq!(payload["output"][1]["content"][0]["text"], "visible answer");
    }

    #[test]
    fn direct_response_projection_preserves_chat_wire_business_cipher() {
        let mut payload = json!({
            "output": [
                {
                    "type": "reasoning",
                    "encrypted_content": "preserved cipher",
                    "summary": [{"type": "summary_text", "text": "chat reasoning"}]
                },
                {"type": "reasoning", "encrypted_content": "rsn_CODEX_CIPHER"}
            ]
        });

        apply_v3_direct_response_projection_hooks(
            &mut payload,
            false,
            V3HubProviderWireProtocol::OpenAiChat,
        );

        assert_eq!(
            payload["output"][0]["encrypted_content"],
            "preserved cipher"
        );
        assert_eq!(payload["output"][0]["summary"][0]["text"], "chat reasoning");
        assert!(payload["output"][1].get("encrypted_content").is_none());
    }
}
