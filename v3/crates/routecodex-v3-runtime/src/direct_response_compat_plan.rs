use crate::hub_v1::V3HubProviderWireProtocol;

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

// @table:decisions object=DirectReasoningCapabilityAliases module=runtime-direct-response-hooks
const DIRECT_REASONING_CAPABILITY_ALIASES: &[(&str, bool)] =
    &[("reasoning", true), ("thinking", true)];

pub fn compile_direct_response_compat_plan(
    facts: V3DirectResponseCompatFacts<'_>,
) -> Result<V3DirectResponseCompatPlan, String> {
    let profile = facts
        .compatibility_profile
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_lowercase);
    let supports_reasoning = facts.model_capabilities.iter().any(|capability| {
        routecodex_v3_config::table_fsm::contains_key(
            DIRECT_REASONING_CAPABILITY_ALIASES,
            capability.trim(),
        )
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
