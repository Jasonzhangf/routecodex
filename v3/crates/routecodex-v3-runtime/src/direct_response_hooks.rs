//! Typed Direct response lifecycle and target-selected compatibility plan.
//!
//! This module owns hook ordering and compat selection only. It does not parse
//! SSE frames, classify provider errors, observe continuation, or mutate
//! client payloads. Those operations remain adjacent stage owners.

use crate::hub_v1::V3HubProviderWireProtocol;
use crate::hub_v1::V3ToolThinkingTurnContext;
use crate::runtime_timing::V3RuntimeTimingState;

pub(crate) use crate::tool_markup::RawObject as V3DirectRawObject;
pub(crate) use crate::tool_markup::{
    normalize_v3_direct_dsml_response, rewrite_v3_direct_dsml_attempt, V3DirectDsmlContext,
};

pub(crate) use crate::tool_markup::V3DirectResponseHookFailure;

// @table:decisions object=DirectReasoningCapabilityAliases module=runtime-direct-response-hooks
const DIRECT_REASONING_CAPABILITY_ALIASES: &[(&str, bool)] =
    &[("reasoning", true), ("thinking", true)];

fn direct_hooks_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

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
        Some((rewritten, _)) => crate::kernel::rewrite_v3_direct_thinking_attempt(rewritten),
        None => crate::kernel::rewrite_v3_direct_thinking_attempt(frames),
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
) {
    provider_protocol.project_response_cipher(payload);
    if strip_client_response_id {
        crate::shared_parts::strip_v3_response_id_from_json_body(payload);
    }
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

pub(crate) fn apply_v3_memory_raw_capture_json_payload_with_config(
    payload: &mut serde_json::Value,
    memory_raw_capture: &routecodex_v3_config::V3MemoryRawCaptureManifest,
    request_id: &str,
) {
    if !memory_raw_capture.enabled {
        return;
    }
    let host_id = routecodex_v3_agent_memory::stable_host_id(&format!(
        "{}{}",
        memory_raw_capture.host_id_prefix, request_id
    ));
    let report =
        match routecodex_v3_agent_memory::capture_responses_json(payload, &host_id, request_id) {
            Ok(report) => report,
            Err(error) => {
                eprintln!("memory capture diagnostic request_id={request_id}: {error}");
                return;
            }
        };
    if report.memory_unit_found {
        routecodex_v3_agent_memory::strip_memory_envelope_from_responses_payload(payload, &report);
        for captured in &report.captured {
            if let Err(error) = routecodex_v3_agent_memory::publish_l3_entry(
                &memory_raw_capture.project_root,
                captured,
            ) {
                eprintln!("memory l3 publication diagnostic request_id={request_id}: {error}");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3DirectResponseCompatBlock {
    Passthrough,
    ThinkingTags,
    DeepseekConsoleGoResponseShape,
    /// Provider-private response compatibility (the `chat:*` / other
    /// non-`responses:*` profiles). The payload rewrite itself is owned by the
    /// single provider response compat owner
    /// (`provider_resp_compat_02_provider_compat` -> `run_resp_inbound_stage3_compat`),
    /// never by this Direct plan. This block only records that the Direct
    /// response path must invoke that owner with the configured profile.
    ProviderResponseCompat,
}

#[derive(Debug, Clone)]
pub struct V3DirectResponseCompatFacts<'a> {
    pub provider_protocol: V3HubProviderWireProtocol,
    pub canonical_model_id: &'a str,
    pub model_capabilities: &'a [&'a str],
    pub compatibility_profile: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3DirectResponseCompatPlan {
    pub provider_protocol: V3HubProviderWireProtocol,
    pub canonical_model_id: String,
    pub blocks: Vec<V3DirectResponseCompatBlock>,
    /// Configured provider-private compat profile carried for the
    /// `ProviderResponseCompat` block. `None` when the plan does not select it.
    pub provider_compat_profile: Option<String>,
    pub custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
}

impl V3DirectResponseCompatPlan {
    pub fn has_block(&self, block: V3DirectResponseCompatBlock) -> bool {
        self.blocks.contains(&block)
    }

    /// The provider-private compat profile the Direct response path must pass
    /// to the provider response compat owner. Only present when the plan
    /// selected `ProviderResponseCompat`.
    pub fn provider_response_compat_profile(&self) -> Option<&str> {
        self.provider_compat_profile.as_deref()
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectCompatProfileKind {
    Absent,
    ChatOpenAi,
    CompatPassthrough,
    ResponsesThinking,
    ResponsesDeepseekConsoleGo,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirectCompatPlanOutcome {
    Block(V3DirectResponseCompatBlock),
    UnsupportedForProtocol,
    RequiresReasoningCapability,
}

type DirectCompatPlanRule = (
    DirectCompatProfileKind,
    Option<V3HubProviderWireProtocol>,
    Option<bool>,
    DirectCompatPlanOutcome,
);

// @table:decisions object=DirectResponseCompatPlan module=direct-response-hooks
const DIRECT_RESPONSE_COMPAT_PLAN_RULES: &[DirectCompatPlanRule] = &[
    (
        DirectCompatProfileKind::Absent,
        None,
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::Passthrough),
    ),
    (
        DirectCompatProfileKind::CompatPassthrough,
        None,
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::Passthrough),
    ),
    (
        DirectCompatProfileKind::ChatOpenAi,
        Some(V3HubProviderWireProtocol::OpenAiChat),
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::Passthrough),
    ),
    (
        DirectCompatProfileKind::ChatOpenAi,
        Some(V3HubProviderWireProtocol::Responses),
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ProviderResponseCompat),
    ),
    (
        DirectCompatProfileKind::ChatOpenAi,
        Some(V3HubProviderWireProtocol::Anthropic),
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ProviderResponseCompat),
    ),
    (
        DirectCompatProfileKind::ChatOpenAi,
        Some(V3HubProviderWireProtocol::Gemini),
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ProviderResponseCompat),
    ),
    (
        DirectCompatProfileKind::ResponsesThinking,
        Some(V3HubProviderWireProtocol::Responses),
        Some(true),
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ThinkingTags),
    ),
    (
        DirectCompatProfileKind::ResponsesThinking,
        Some(V3HubProviderWireProtocol::Responses),
        Some(false),
        DirectCompatPlanOutcome::RequiresReasoningCapability,
    ),
    (
        DirectCompatProfileKind::ResponsesThinking,
        Some(V3HubProviderWireProtocol::OpenAiChat),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::ResponsesThinking,
        Some(V3HubProviderWireProtocol::Anthropic),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::ResponsesThinking,
        Some(V3HubProviderWireProtocol::Gemini),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
        Some(V3HubProviderWireProtocol::Responses),
        Some(true),
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::DeepseekConsoleGoResponseShape),
    ),
    (
        DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
        Some(V3HubProviderWireProtocol::Responses),
        Some(false),
        DirectCompatPlanOutcome::RequiresReasoningCapability,
    ),
    (
        DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
        Some(V3HubProviderWireProtocol::OpenAiChat),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
        Some(V3HubProviderWireProtocol::Anthropic),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
        Some(V3HubProviderWireProtocol::Gemini),
        None,
        DirectCompatPlanOutcome::UnsupportedForProtocol,
    ),
    (
        DirectCompatProfileKind::Other,
        None,
        None,
        DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ProviderResponseCompat),
    ),
];

fn classify_direct_compat_profile(profile: Option<&str>) -> DirectCompatProfileKind {
    match profile {
        None => DirectCompatProfileKind::Absent,
        Some("chat:openai") => DirectCompatProfileKind::ChatOpenAi,
        Some("compat:passthrough") => DirectCompatProfileKind::CompatPassthrough,
        Some("responses:thinking-tags" | "responses:cc") => {
            DirectCompatProfileKind::ResponsesThinking
        }
        Some("responses:deepseek-console-go") => {
            DirectCompatProfileKind::ResponsesDeepseekConsoleGo
        }
        Some(_) => DirectCompatProfileKind::Other,
    }
}

fn evaluate_direct_response_compat_plan_rules(
    rules: &[DirectCompatPlanRule],
    profile_kind: DirectCompatProfileKind,
    provider_protocol: V3HubProviderWireProtocol,
    supports_reasoning: bool,
) -> Result<DirectCompatPlanOutcome, routecodex_v3_config::table_fsm::DecisionError> {
    routecodex_v3_config::table_fsm::decide_one(
        rules,
        |row| {
            row.0 == profile_kind
                && row.1.is_none_or(|protocol| protocol == provider_protocol)
                && row.2.is_none_or(|required| required == supports_reasoning)
        },
        |row| row.3,
    )
}

pub fn compile_direct_response_compat_plan(
    facts: V3DirectResponseCompatFacts<'_>,
) -> Result<V3DirectResponseCompatPlan, String> {
    let profile = facts
        .compatibility_profile
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let supports_reasoning = facts.model_capabilities.iter().any(|capability| {
        direct_hooks_table_contains(DIRECT_REASONING_CAPABILITY_ALIASES, capability.trim())
    });
    let profile_kind = classify_direct_compat_profile(profile.as_deref());
    let outcome = evaluate_direct_response_compat_plan_rules(
        DIRECT_RESPONSE_COMPAT_PLAN_RULES,
        profile_kind,
        facts.provider_protocol,
        supports_reasoning,
    )
    .map_err(|error| {
        format!(
            "direct response compatibility table resolution failed ({error:?}) for protocol {:?} model {}",
            facts.provider_protocol, facts.canonical_model_id
        )
    })?;
    let block = match outcome {
        DirectCompatPlanOutcome::Block(block) => block,
        DirectCompatPlanOutcome::UnsupportedForProtocol => {
            return Err(format!(
                "unsupported direct response compatibility profile {} for protocol {:?} model {}",
                profile.as_deref().unwrap_or_default(),
                facts.provider_protocol,
                facts.canonical_model_id
            ));
        }
        DirectCompatPlanOutcome::RequiresReasoningCapability => {
            return Err(format!(
                "direct response compatibility profile requires reasoning capability for model {}",
                facts.canonical_model_id
            ));
        }
    };
    Ok(V3DirectResponseCompatPlan {
        provider_protocol: facts.provider_protocol,
        canonical_model_id: facts.canonical_model_id.to_string(),
        blocks: vec![block],
        provider_compat_profile: (block == V3DirectResponseCompatBlock::ProviderResponseCompat)
            .then(|| profile.unwrap_or_default().to_string()),
        custom_tool_function_binding: None,
    })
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

    #[test]
    fn direct_response_compat_plan_table_covers_every_variant_and_rejects_conflicts() {
        for kind in [
            DirectCompatProfileKind::Absent,
            DirectCompatProfileKind::ChatOpenAi,
            DirectCompatProfileKind::CompatPassthrough,
            DirectCompatProfileKind::ResponsesThinking,
            DirectCompatProfileKind::ResponsesDeepseekConsoleGo,
            DirectCompatProfileKind::Other,
        ] {
            for protocol in [
                V3HubProviderWireProtocol::Responses,
                V3HubProviderWireProtocol::OpenAiChat,
                V3HubProviderWireProtocol::Anthropic,
                V3HubProviderWireProtocol::Gemini,
            ] {
                for supports_reasoning in [false, true] {
                    assert!(
                        evaluate_direct_response_compat_plan_rules(
                            DIRECT_RESPONSE_COMPAT_PLAN_RULES,
                            kind,
                            protocol,
                            supports_reasoning,
                        )
                        .is_ok(),
                        "expected unique rule for ({kind:?}, {protocol:?}, {supports_reasoning})"
                    );
                }
            }
        }

        let mut mutated = DIRECT_RESPONSE_COMPAT_PLAN_RULES.to_vec();
        mutated[0].3 =
            DirectCompatPlanOutcome::Block(V3DirectResponseCompatBlock::ProviderResponseCompat);
        assert_eq!(
            evaluate_direct_response_compat_plan_rules(
                &mutated,
                DirectCompatProfileKind::Absent,
                V3HubProviderWireProtocol::Responses,
                false,
            ),
            Ok(DirectCompatPlanOutcome::Block(
                V3DirectResponseCompatBlock::ProviderResponseCompat,
            ))
        );

        let mut conflicting = DIRECT_RESPONSE_COMPAT_PLAN_RULES.to_vec();
        conflicting.push(conflicting[0]);
        assert_eq!(
            evaluate_direct_response_compat_plan_rules(
                &conflicting,
                DirectCompatProfileKind::Absent,
                V3HubProviderWireProtocol::Responses,
                false,
            ),
            Err(routecodex_v3_config::table_fsm::DecisionError::Ambiguous)
        );
    }
}
