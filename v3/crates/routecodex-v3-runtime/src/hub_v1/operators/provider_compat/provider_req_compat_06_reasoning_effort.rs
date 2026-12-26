use super::{
    is_deepseek_compat_profile, is_v3_deepseek_v4_compat_model, V3HubProviderWireProtocol,
    V3ProviderCompatError,
};
use crate::projection_drop_log::V3ProjectionDropRecord;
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
    V3HubProviderWireProtocol,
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
        V3HubProviderWireProtocol::Responses,
        Some("/reasoning/effort"),
        "responses",
        "$.reasoning.effort",
        MinimaxEffortCleanup::Noop,
        DropEffortCleanup::Responses,
        ApplyEffortPolicy::Responses,
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        Some("/reasoning_effort"),
        "openai_chat",
        "$.reasoning_effort",
        MinimaxEffortCleanup::Chat,
        DropEffortCleanup::Chat,
        ApplyEffortPolicy::Chat,
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        Some("/output_config/effort"),
        "anthropic",
        "$.output_config.effort",
        MinimaxEffortCleanup::Anthropic,
        DropEffortCleanup::Noop,
        ApplyEffortPolicy::Unreachable,
    ),
    (
        V3HubProviderWireProtocol::Gemini,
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

pub(super) fn project_reasoning_effort_for_selected_target_with_drops(
    payload: &mut Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
    drops: &mut Vec<V3ProjectionDropRecord>,
) -> Result<(), V3ProviderCompatError> {
    if selected.reasoning_effort.is_some() {
        return Ok(());
    }
    let is_deepseek = is_deepseek_compat_profile(selected.compatibility_profile.as_deref())
        || is_v3_deepseek_v4_compat_model(&selected.model_id)
        || is_v3_deepseek_v4_compat_model(&selected.wire_model);
    let is_minimax = selected.compatibility_profile.as_deref() == Some("chat:minimax");
    let is_opencode_go_zen = selected.provider_id == "opencode-go-zen";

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
        .ok_or_else(|| {
            V3ProviderCompatError::other(
                "request_reasoning_effort_projection",
                selected
                    .compatibility_profile
                    .clone()
                    .unwrap_or_else(|| "protocol-default".to_string()),
                format!("non_empty_string_required path={effort_path}"),
            )
        })?
        .to_ascii_lowercase();

    if is_minimax {
        run_minimax_cleanup(payload, effort.as_str(), minimax_cleanup);
        return Ok(());
    }

    // Anthropic `output_config.effort` is a standard wire field. The
    // protocol codec has already validated/projected it; only provider
    // deviations belong in this compat owner. Do not rewrite the standard
    // Anthropic value here.
    if matches!(provider_protocol, V3HubProviderWireProtocol::Anthropic) {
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
    .map_err(|error| {
        V3ProviderCompatError::other(
            "request_reasoning_effort_projection",
            selected
                .compatibility_profile
                .clone()
                .unwrap_or_else(|| "protocol-default".to_string()),
            format!("reasoning effort projection table conflict ({error:?})"),
        )
    })?;

    let Some(projected) = projected else {
        drops.push(V3ProjectionDropRecord::new(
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
    use routecodex_v3_config::{
        V3ProviderRequestCleanupAuthoringConfig, V3ResponsesTransportKind, V3WebSearchExecutionMode,
    };
    use routecodex_v3_target::V3TargetCandidate;
    use serde_json::json;

    fn candidate(provider_id: &str, profile: Option<&str>) -> V3TargetCandidate {
        V3TargetCandidate {
            provider_id: provider_id.to_string(),
            provider_type: "responses".to_string(),
            interface_id: "default".to_string(),
            auth_alias: "primary".to_string(),
            model_id: "gpt-test".to_string(),
            wire_model: "gpt-test".to_string(),
            visible_model_ids: vec!["gpt-test".to_string()],
            model_capabilities: vec!["text".to_string()],
            web_search_execution_mode: V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens: None,
            context_token_estimate_scale_bps: 10_000,
            base_url: "https://example.invalid/v1".to_string(),
            responses_process: None,
            responses_transport: V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: V3ProviderRequestCleanupAuthoringConfig::default(),
            reasoning_effort: None,
            request_timeout_ms: 300_000,
            priority: 0,
            weight: 1,
            sse_first_frame_timeout_ms: None,
            initial_concurrency_budget: 8,
            concurrency_acquire_timeout_ms: 60_000,
            is_local: false,
            supply_kind: routecodex_v3_config::V3ProviderSupplyKind::QuotaPool,
            cache_stable: true,
            concurrency_wait_until_slot: false,
            concurrency_backoff_ladder_ms: None,
            compatibility_profile: profile.map(str::to_string),
            headers: Default::default(),
            env_name: Some("TEST_TOKEN".to_string()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["default".to_string()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "default".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: true,
            path: vec!["responses".to_string()],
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
        project_reasoning_effort_for_selected_target_with_drops(
            &mut payload,
            &candidate("opencode-go-zen", None),
            V3HubProviderWireProtocol::Responses,
            &mut drops,
        )
        .unwrap();
        assert!(payload.get("reasoning").is_none());
        assert_eq!(drops.len(), 1);
    }
}
