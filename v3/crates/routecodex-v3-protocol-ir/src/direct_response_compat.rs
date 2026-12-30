//! Direct response compatibility protocol ownership: pure plan, hook composition and JSON compat ordering.

use crate::direct_thinking_compat::{
    normalize_v3_direct_thinking_json, rewrite_v3_direct_thinking_attempt,
};
use crate::tool_markup::{
    normalize_v3_direct_dsml_response, rewrite_v3_direct_dsml_attempt, V3DirectDsmlContext,
    V3DirectResponseHookFailure,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectResponseCompatProtocol {
    Responses,
    Anthropic,
    Gemini,
    OpenAiChat,
    OpenAiImages,
}

pub trait DirectResponseCompatWireProtocol: Copy + std::fmt::Debug {
    fn direct_response_compat_protocol(self) -> DirectResponseCompatProtocol;
}

impl DirectResponseCompatWireProtocol for DirectResponseCompatProtocol {
    fn direct_response_compat_protocol(self) -> DirectResponseCompatProtocol {
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3DirectResponseCompatBlock {
    Passthrough,
    ThinkingTags,
    DeepseekConsoleGoResponseShape,
    /// Provider-private response profile; the runtime compat owner performs the payload rewrite.
    ProviderResponseCompat,
}

#[derive(Debug, Clone)]
pub struct DirectResponseCompatFacts<
    'a,
    P: DirectResponseCompatWireProtocol = DirectResponseCompatProtocol,
> {
    pub provider_protocol: P,
    pub canonical_model_id: &'a str,
    pub model_capabilities: &'a [&'a str],
    pub compatibility_profile: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectResponseCompatPlan<
    P: DirectResponseCompatWireProtocol = DirectResponseCompatProtocol,
> {
    pub provider_protocol: P,
    pub canonical_model_id: String,
    pub blocks: Vec<V3DirectResponseCompatBlock>,
    pub provider_compat_profile: Option<String>,
    pub custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
}

impl<P: DirectResponseCompatWireProtocol> DirectResponseCompatPlan<P> {
    pub fn has_block(&self, block: V3DirectResponseCompatBlock) -> bool {
        self.blocks.contains(&block)
    }

    pub fn provider_response_compat_profile(&self) -> Option<&str> {
        self.provider_compat_profile.as_deref()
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
    Option<DirectResponseCompatProtocol>,
    Option<bool>,
    DirectCompatPlanOutcome,
);

use DirectCompatPlanOutcome::{
    Block as RuleBlock, RequiresReasoningCapability as NeedsReasoning,
    UnsupportedForProtocol as Unsupported,
};
use DirectCompatProfileKind::{
    Absent, ChatOpenAi, CompatPassthrough, Other, ResponsesDeepseekConsoleGo as Deepseek,
    ResponsesThinking as Thinking,
};
use DirectResponseCompatProtocol as P;
use V3DirectResponseCompatBlock::{
    DeepseekConsoleGoResponseShape as DeepseekBlock, Passthrough as Pass,
    ProviderResponseCompat as Provider, ThinkingTags as Tags,
};

// @table:decisions object=DirectResponseCompatPlan module=direct-response-compat
const DIRECT_RESPONSE_COMPAT_PLAN_RULES: &[DirectCompatPlanRule] = &[
    (Absent, None, None, RuleBlock(Pass)),
    (CompatPassthrough, None, None, RuleBlock(Pass)),
    (ChatOpenAi, Some(P::OpenAiChat), None, RuleBlock(Pass)),
    (ChatOpenAi, Some(P::Responses), None, RuleBlock(Provider)),
    (ChatOpenAi, Some(P::Anthropic), None, RuleBlock(Provider)),
    (ChatOpenAi, Some(P::Gemini), None, RuleBlock(Provider)),
    (Thinking, Some(P::Responses), Some(true), RuleBlock(Tags)),
    (Thinking, Some(P::Responses), Some(false), NeedsReasoning),
    (Thinking, Some(P::OpenAiChat), None, Unsupported),
    (Thinking, Some(P::Anthropic), None, Unsupported),
    (Thinking, Some(P::Gemini), None, Unsupported),
    (
        Deepseek,
        Some(P::Responses),
        Some(true),
        RuleBlock(DeepseekBlock),
    ),
    (Deepseek, Some(P::Responses), Some(false), NeedsReasoning),
    (Deepseek, Some(P::OpenAiChat), None, Unsupported),
    (Deepseek, Some(P::Anthropic), None, Unsupported),
    (Deepseek, Some(P::Gemini), None, Unsupported),
    (Other, None, None, RuleBlock(Provider)),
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
    provider_protocol: DirectResponseCompatProtocol,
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

const DIRECT_REASONING_CAPABILITY_ALIASES: &[&str] = &["reasoning", "thinking"];

pub fn compile_direct_response_compat_plan<P: DirectResponseCompatWireProtocol>(
    facts: DirectResponseCompatFacts<'_, P>,
) -> Result<DirectResponseCompatPlan<P>, String> {
    let profile = facts
        .compatibility_profile
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let supports_reasoning = facts
        .model_capabilities
        .iter()
        .any(|capability| DIRECT_REASONING_CAPABILITY_ALIASES.contains(&capability.trim()));
    let profile_kind = classify_direct_compat_profile(profile.as_deref());
    let provider_protocol = facts.provider_protocol.direct_response_compat_protocol();
    let outcome = evaluate_direct_response_compat_plan_rules(
        DIRECT_RESPONSE_COMPAT_PLAN_RULES,
        profile_kind,
        provider_protocol,
        supports_reasoning,
    )
    .map_err(|error| {
        format!(
            "direct response compatibility table resolution failed ({error:?}) for protocol {:?} model {}",
            provider_protocol, facts.canonical_model_id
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
    Ok(DirectResponseCompatPlan {
        provider_protocol: facts.provider_protocol,
        canonical_model_id: facts.canonical_model_id.to_string(),
        blocks: vec![block],
        provider_compat_profile: (block == V3DirectResponseCompatBlock::ProviderResponseCompat)
            .then(|| profile.unwrap_or_default().to_string()),
        custom_tool_function_binding: None,
    })
}

/// Complete Direct JSON response hook: tool-markup normalization then thinking-tag normalization.
pub fn normalize_v3_direct_complete_json_response(
    payload: &mut Value,
    context: &V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure> {
    normalize_v3_direct_dsml_response(payload, context)?;
    normalize_v3_direct_thinking_json(payload);
    Ok(())
}

/// Complete Direct SSE attempt hook: tool-markup rewrite then thinking-tag rewrite.
pub fn rewrite_v3_direct_complete_response_attempt(
    frames: &[bytes::Bytes],
    flushed: usize,
    context: &V3DirectDsmlContext,
) -> Result<Option<(Vec<Vec<u8>>, usize)>, V3DirectResponseHookFailure> {
    let serialized_tools = rewrite_v3_direct_dsml_attempt(frames, flushed, context)?;
    let thinking = match &serialized_tools {
        Some((rewritten, _)) => rewrite_v3_direct_thinking_attempt(rewritten),
        None => rewrite_v3_direct_thinking_attempt(frames),
    };
    Ok(thinking.or(serialized_tools))
}

/// Pure JSON response compat order: cc-sol thinking-tag shape, then DeepSeek console-go shape.
pub fn apply_v3_direct_json_response_compat(
    mut payload: Value,
    thinking_tags: bool,
    deepseek_console_go: bool,
) -> Value {
    if thinking_tags {
        payload = provider_compat_core::apply_cc_sol_response_compat(payload);
    }
    if deepseek_console_go {
        payload = provider_compat_core::apply_deepseek_console_go_response_compat(payload);
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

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
                DirectResponseCompatProtocol::Responses,
                DirectResponseCompatProtocol::OpenAiChat,
                DirectResponseCompatProtocol::Anthropic,
                DirectResponseCompatProtocol::Gemini,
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
                DirectResponseCompatProtocol::Responses,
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
                DirectResponseCompatProtocol::Responses,
                false,
            ),
            Err(routecodex_v3_config::table_fsm::DecisionError::Ambiguous)
        );
    }
}
