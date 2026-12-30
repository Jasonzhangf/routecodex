//! Provider-private reasoning-effort projection and protocol cleanup.

use crate::outbound_projection::OutboundProjectionDrop;
use routecodex_v3_config::table_fsm::{decide_one, select, DecisionError};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReasoningEffortTargetFamily {
    OpencodeGoZen,
    Deepseek,
    Standard,
}

type ReasoningEffortRule = (
    ReasoningEffortTargetFamily,
    Option<&'static str>,
    Option<&'static str>,
);

// @table:decisions object=ReasoningEffortProjection module=provider-compat
const REASONING_EFFORT_PROJECTION_TABLE: &[ReasoningEffortRule] = &[
    // OpenCode Zen always thinks; standard `none` becomes `low`, unknown levels drop (`None`).
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("low"),
        Some("low"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("minimal"),
        Some("low"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("medium"),
        Some("low"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("high"),
        Some("high"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("xhigh"),
        Some("high"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("max"),
        Some("max"),
    ),
    (
        ReasoningEffortTargetFamily::OpencodeGoZen,
        Some("none"),
        Some("low"),
    ),
    (ReasoningEffortTargetFamily::OpencodeGoZen, None, None),
    (
        ReasoningEffortTargetFamily::Deepseek,
        Some("none"),
        Some("none"),
    ),
    (
        ReasoningEffortTargetFamily::Deepseek,
        Some("xhigh"),
        Some("max"),
    ),
    (
        ReasoningEffortTargetFamily::Deepseek,
        Some("max"),
        Some("max"),
    ),
    (
        ReasoningEffortTargetFamily::Deepseek,
        Some("ultra"),
        Some("max"),
    ),
    (ReasoningEffortTargetFamily::Deepseek, None, Some("high")),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("none"),
        Some("none"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("minimal"),
        Some("minimal"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("low"),
        Some("low"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("medium"),
        Some("medium"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("high"),
        Some("high"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("xhigh"),
        Some("xhigh"),
    ),
    (
        ReasoningEffortTargetFamily::Standard,
        Some("max"),
        Some("xhigh"),
    ),
    (ReasoningEffortTargetFamily::Standard, None, Some("medium")),
];

fn lookup_reasoning_effort_projection(
    rules: &[ReasoningEffortRule],
    family: ReasoningEffortTargetFamily,
    effort: &str,
) -> Result<Option<&'static str>, DecisionError> {
    match decide_one(
        rules,
        |row| row.0 == family && row.1 == Some(effort),
        |row| row.2,
    ) {
        Ok(projected) => Ok(projected),
        Err(DecisionError::Ambiguous) => Err(DecisionError::Ambiguous),
        Err(DecisionError::NoMatch) => {
            decide_one(rules, |row| row.0 == family && row.1.is_none(), |row| row.2)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MinimaxEffortCleanup {
    Noop,
    Chat,
    Anthropic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropEffortCleanup {
    Noop,
    Responses,
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyEffortPolicy {
    Responses,
    Chat,
    Unreachable,
}

type ReasoningEffortProtocolRow = (
    &'static str,
    Option<&'static str>,
    &'static str,
    &'static str,
    MinimaxEffortCleanup,
    DropEffortCleanup,
    ApplyEffortPolicy,
);

// @table:decisions object=ReasoningEffortProtocol module=provider-compat
const REASONING_EFFORT_PROTOCOL_TABLE: &[ReasoningEffortProtocolRow] = &[
    (
        "responses",
        Some("/reasoning/effort"),
        "responses",
        "$.reasoning.effort",
        MinimaxEffortCleanup::Noop,
        DropEffortCleanup::Responses,
        ApplyEffortPolicy::Responses,
    ),
    (
        "openai_chat",
        Some("/reasoning_effort"),
        "openai_chat",
        "$.reasoning_effort",
        MinimaxEffortCleanup::Chat,
        DropEffortCleanup::Chat,
        ApplyEffortPolicy::Chat,
    ),
    (
        "anthropic",
        Some("/output_config/effort"),
        "anthropic",
        "$.output_config.effort",
        MinimaxEffortCleanup::Anthropic,
        DropEffortCleanup::Noop,
        ApplyEffortPolicy::Unreachable,
    ),
    (
        "gemini",
        None,
        "gemini",
        "$.generationConfig.thinkingConfig.thinkingLevel",
        MinimaxEffortCleanup::Noop,
        DropEffortCleanup::Noop,
        ApplyEffortPolicy::Unreachable,
    ),
];

fn run_minimax_cleanup(payload: &mut Value, effort: &str, cleanup: MinimaxEffortCleanup) {
    match cleanup {
        MinimaxEffortCleanup::Noop => {}
        MinimaxEffortCleanup::Chat => {
            if let Some(root) = payload.as_object_mut() {
                root.remove("reasoning_effort");
            }
        }
        MinimaxEffortCleanup::Anthropic => {
            if let Some(root) = payload.as_object_mut() {
                if let Some(output_config) =
                    root.get_mut("output_config").and_then(Value::as_object_mut)
                {
                    output_config.remove("effort");
                    if output_config.is_empty() {
                        root.remove("output_config");
                    }
                }
                if effort != "none" {
                    root.insert(
                        "thinking".to_string(),
                        serde_json::json!({"type":"adaptive"}),
                    );
                }
            }
        }
    }
}

fn run_drop_cleanup(payload: &mut Value, cleanup: DropEffortCleanup) {
    match cleanup {
        DropEffortCleanup::Noop => {}
        DropEffortCleanup::Responses => {
            if let Some(root) = payload.as_object_mut() {
                let remove_reasoning = root
                    .get_mut("reasoning")
                    .and_then(Value::as_object_mut)
                    .map(|reasoning| {
                        reasoning.remove("effort");
                        reasoning.is_empty()
                    })
                    .unwrap_or(false);
                if remove_reasoning {
                    root.remove("reasoning");
                }
            }
        }
        DropEffortCleanup::Chat => {
            if let Some(root) = payload.as_object_mut() {
                root.remove("reasoning_effort");
            }
        }
    }
}

fn run_apply_effort(payload: &mut Value, projected: &str, policy: ApplyEffortPolicy) {
    match policy {
        ApplyEffortPolicy::Responses => {
            if let Some(reasoning) = payload.get_mut("reasoning").and_then(Value::as_object_mut) {
                reasoning.insert("effort".to_string(), Value::String(projected.to_string()));
            }
        }
        ApplyEffortPolicy::Chat => {
            if let Some(root) = payload.as_object_mut() {
                root.insert(
                    "reasoning_effort".to_string(),
                    Value::String(projected.to_string()),
                );
            }
        }
        ApplyEffortPolicy::Unreachable => {
            unreachable!("standard Anthropic effort returned before provider compat projection")
        }
    }
}

/// Neutral target context for provider-private reasoning effort projection.
pub struct ReasoningEffortProjectionTarget<'a> {
    pub compatibility_profile: Option<&'a str>,
    pub provider_id: &'a str,
    pub model_id: &'a str,
    pub wire_model: &'a str,
    pub has_configured_reasoning_effort: bool,
}

pub fn project_reasoning_effort(
    payload: &mut Value,
    provider_protocol: &str,
    target: ReasoningEffortProjectionTarget<'_>,
    drops: &mut Vec<OutboundProjectionDrop>,
) -> Result<(), String> {
    if target.has_configured_reasoning_effort {
        return Ok(());
    }
    let is_deepseek =
        provider_compat_core::is_deepseek_compat_profile(target.compatibility_profile)
            || provider_compat_core::is_deepseek_v4_compat_model(target.model_id)
            || provider_compat_core::is_deepseek_v4_compat_model(target.wire_model);
    let is_minimax = target.compatibility_profile == Some("chat:minimax");
    let is_opencode_go_zen = target.provider_id == "opencode-go-zen";

    let Some(&(
        _,
        effort_path,
        target_protocol,
        json_path,
        minimax_cleanup,
        drop_cleanup,
        apply_effort,
    )) = select(REASONING_EFFORT_PROTOCOL_TABLE, |row| {
        row.0 == provider_protocol
    })
    else {
        return Ok(());
    };
    let Some(effort_path) = effort_path else {
        return Ok(());
    };
    let Some(raw_effort) = payload.pointer(effort_path).cloned() else {
        return Ok(());
    };
    let effort = raw_effort
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("non_empty_string_required path={effort_path}"))?
        .to_ascii_lowercase();

    if is_minimax {
        run_minimax_cleanup(payload, effort.as_str(), minimax_cleanup);
        return Ok(());
    }

    // Anthropic `output_config.effort` is a standard wire field. The
    // protocol codec has already validated/projected it; only provider
    // deviations belong in this compat owner. Do not rewrite the standard
    // Anthropic value here.
    if provider_protocol == "anthropic" {
        return Ok(());
    }

    let family = if is_opencode_go_zen {
        ReasoningEffortTargetFamily::OpencodeGoZen
    } else if is_deepseek {
        ReasoningEffortTargetFamily::Deepseek
    } else {
        ReasoningEffortTargetFamily::Standard
    };
    let projected = lookup_reasoning_effort_projection(
        REASONING_EFFORT_PROJECTION_TABLE,
        family,
        effort.as_str(),
    )
    .map_err(|error| format!("reasoning effort projection table conflict ({error:?})"))?;

    let Some(projected) = projected else {
        drops.push(OutboundProjectionDrop::new(
            target_protocol,
            json_path,
            "unmapped_target_protocol_field_unrepresentable",
            raw_effort,
            "project_reasoning_effort_for_selected_target_with_drops",
        ));
        run_drop_cleanup(payload, drop_cleanup);
        return Ok(());
    };

    run_apply_effort(payload, projected, apply_effort);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target<'a>(
        provider_id: &'a str,
        profile: Option<&'a str>,
    ) -> ReasoningEffortProjectionTarget<'a> {
        ReasoningEffortProjectionTarget {
            compatibility_profile: profile,
            provider_id,
            model_id: "gpt-test",
            wire_model: "gpt-test",
            has_configured_reasoning_effort: false,
        }
    }

    #[test]
    fn reasoning_effort_table_supports_mutation_and_rejects_conflicting_rules() {
        assert_eq!(
            lookup_reasoning_effort_projection(
                REASONING_EFFORT_PROJECTION_TABLE,
                ReasoningEffortTargetFamily::OpencodeGoZen,
                "custom_unknown",
            ),
            Ok(None)
        );
        let mut mutated = REASONING_EFFORT_PROJECTION_TABLE.to_vec();
        let idx = mutated
            .iter()
            .position(|row| {
                row.0 == ReasoningEffortTargetFamily::Deepseek && row.1 == Some("xhigh")
            })
            .unwrap();
        mutated[idx].2 = Some("high");
        assert_eq!(
            lookup_reasoning_effort_projection(
                &mutated,
                ReasoningEffortTargetFamily::Deepseek,
                "xhigh",
            ),
            Ok(Some("high"))
        );

        let mut conflicting = REASONING_EFFORT_PROJECTION_TABLE.to_vec();
        conflicting.push((
            ReasoningEffortTargetFamily::Deepseek,
            Some("xhigh"),
            Some("low"),
        ));
        assert_eq!(
            lookup_reasoning_effort_projection(
                &conflicting,
                ReasoningEffortTargetFamily::Deepseek,
                "xhigh",
            ),
            Err(DecisionError::Ambiguous)
        );

        let mut payload = json!({"reasoning": {"effort": "bogus"}});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "responses",
            target("opencode-go-zen", None),
            &mut drops,
        )
        .unwrap();
        assert!(payload.get("reasoning").is_none());
        assert_eq!(drops.len(), 1);
    }

    #[test]
    fn standard_responses_and_chat_effort_are_projected() {
        let mut payload = json!({"reasoning": {"effort": "max"}});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "responses",
            target("openai", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"reasoning": {"effort": "xhigh"}}));
        assert!(drops.is_empty());

        let mut payload = json!({"reasoning_effort": "minimal"});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "openai_chat",
            target("openai", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"reasoning_effort": "minimal"}));
        assert!(drops.is_empty());
    }

    #[test]
    fn deepseek_effort_projection_maps_lower_unknown_and_high_levels() {
        for (input, expected) in [
            ("none", "none"),
            ("xhigh", "max"),
            ("max", "max"),
            ("ultra", "max"),
            ("low", "high"),
            ("unknown-custom", "high"),
        ] {
            let mut payload = json!({"reasoning": {"effort": input}});
            let mut drops = Vec::new();
            project_reasoning_effort(
                &mut payload,
                "responses",
                ReasoningEffortProjectionTarget {
                    compatibility_profile: None,
                    provider_id: "deepseek",
                    model_id: "deepseek-v4-flash",
                    wire_model: "deepseek-v4-flash",
                    has_configured_reasoning_effort: false,
                },
                &mut drops,
            )
            .unwrap();
            assert_eq!(payload, json!({"reasoning": {"effort": expected}}));
            assert!(drops.is_empty());
        }

        let mut payload = json!({"reasoning_effort": "xhigh"});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "openai_chat",
            ReasoningEffortProjectionTarget {
                compatibility_profile: Some("chat:deepseek-max"),
                provider_id: "deepseek",
                model_id: "deepseek-v4",
                wire_model: "deepseek-v4",
                has_configured_reasoning_effort: false,
            },
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"reasoning_effort": "max"}));
        assert!(drops.is_empty());
    }

    #[test]
    fn opencode_go_zen_projects_known_levels_and_drops_unknown() {
        let mut payload = json!({"reasoning": {"effort": "medium"}});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "responses",
            target("opencode-go-zen", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"reasoning": {"effort": "low"}}));
        assert!(drops.is_empty());

        let mut payload = json!({"reasoning": {"effort": "bogus"}, "input": "hi"});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "responses",
            target("opencode-go-zen", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"input": "hi"}));
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].target_protocol, "responses");
        assert_eq!(drops[0].json_path, "$.reasoning.effort");
        assert_eq!(
            drops[0].reason,
            "unmapped_target_protocol_field_unrepresentable"
        );
        assert_eq!(drops[0].canonical_value, json!("bogus"));
        assert_eq!(
            drops[0].drop_site,
            "project_reasoning_effort_for_selected_target_with_drops"
        );

        let mut payload = json!({"reasoning_effort": "bogus", "messages": []});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "openai_chat",
            target("opencode-go-zen", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"messages": []}));
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].target_protocol, "openai_chat");
        assert_eq!(drops[0].json_path, "$.reasoning_effort");
    }

    #[test]
    fn minimax_cleanup_matches_chat_and_anthropic_policies() {
        let mut payload = json!({"reasoning_effort": "high", "messages": []});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "openai_chat",
            target("minimax", Some("chat:minimax")),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"messages": []}));
        assert!(drops.is_empty());

        let mut payload = json!({
            "output_config": {"effort": "high"},
            "messages": []
        });
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "anthropic",
            target("minimax", Some("chat:minimax")),
            &mut drops,
        )
        .unwrap();
        assert_eq!(
            payload,
            json!({"messages": [], "thinking": {"type": "adaptive"}})
        );

        let mut payload = json!({
            "output_config": {"effort": "none", "other": 1},
            "messages": []
        });
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "anthropic",
            target("minimax", Some("chat:minimax")),
            &mut drops,
        )
        .unwrap();
        assert_eq!(
            payload,
            json!({"output_config": {"other": 1}, "messages": []})
        );
    }

    #[test]
    fn configured_effort_anthropic_gemini_and_non_string_payloads_are_preserved() {
        let mut payload = json!({"reasoning": {"effort": "high"}});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "responses",
            ReasoningEffortProjectionTarget {
                compatibility_profile: None,
                provider_id: "openai",
                model_id: "gpt-test",
                wire_model: "gpt-test",
                has_configured_reasoning_effort: true,
            },
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"reasoning": {"effort": "high"}}));
        assert!(drops.is_empty());

        let mut payload = json!({"output_config": {"effort": "max"}});
        let mut drops = Vec::new();
        project_reasoning_effort(
            &mut payload,
            "anthropic",
            target("openai", None),
            &mut drops,
        )
        .unwrap();
        assert_eq!(payload, json!({"output_config": {"effort": "max"}}));

        let mut payload =
            json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "high"}}});
        let mut drops = Vec::new();
        project_reasoning_effort(&mut payload, "gemini", target("openai", None), &mut drops)
            .unwrap();
        assert_eq!(
            payload,
            json!({"generationConfig": {"thinkingConfig": {"thinkingLevel": "high"}}})
        );

        let mut payload = json!({"reasoning_effort": 42});
        let mut drops = Vec::new();
        let error = project_reasoning_effort(
            &mut payload,
            "openai_chat",
            target("openai", None),
            &mut drops,
        )
        .unwrap_err();
        assert_eq!(error, "non_empty_string_required path=/reasoning_effort");

        let mut payload = json!({"reasoning_effort": "   "});
        let mut drops = Vec::new();
        let error = project_reasoning_effort(
            &mut payload,
            "openai_chat",
            target("openai", None),
            &mut drops,
        )
        .unwrap_err();
        assert_eq!(error, "non_empty_string_required path=/reasoning_effort");
    }
}
