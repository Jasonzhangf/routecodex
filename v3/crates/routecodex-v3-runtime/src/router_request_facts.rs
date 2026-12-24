use routecodex_v3_route_classifier::{
    build_v3_current_turn_route_facts_from_value, classify_route, V3CurrentTurnRouteFacts,
};
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) fn build_v3_router_request_facts_for_entry_with_control(
    body: &Value,
    entry_protocol: &str,
    longcontext_threshold_tokens: Option<u64>,
    is_compaction: bool,
    _manifest: Option<&routecodex_v3_config::V3Config05ManifestPublished>,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let mut capabilities = BTreeSet::from(["text".to_string()]);
    let input_tokens = estimate_v3_routing_input_tokens(body);
    let current_turn_tokens = crate::token_estimation::estimate_v3_current_turn_tokens(body);
    let active_turn = build_v3_current_turn_route_facts_from_value(body);
    let has_image_attachment = active_turn.has_current_turn_image;
    let route_facts = V3CurrentTurnRouteFacts {
        reached_long_context: longcontext_threshold_tokens
            .is_some_and(|threshold| current_turn_tokens >= threshold),
        is_compaction: is_compaction || active_turn.is_compaction,
        has_image_attachment,
        latest_message_from_user: active_turn.latest_message_from_user,
        has_current_turn_tool_output: active_turn.has_current_turn_tool_output,
        has_current_turn_tool_execution_error: active_turn.has_current_turn_tool_execution_error,
        last_assistant_tool_category: active_turn
            .last_assistant_tool
            .as_ref()
            .map(|tool| tool.category.clone()),
        current_turn_tool_categories: active_turn.current_turn_tool_categories.clone(),
        has_background_keyword: false,
        current_user_text: active_turn.current_user_text.clone(),
    };
    let route_classification = classify_route(&route_facts);
    for capability in &route_classification.required_capabilities {
        capabilities.insert(capability.clone());
    }
    if has_image_attachment {
        capabilities.insert("multimodal".to_string());
        capabilities.insert("vision".to_string());
    }
    if active_turn.has_current_turn_tool_output {
        capabilities.insert("tool_outputs".to_string());
    }
    if request_declares_v3_client_tool_surface(body) {
        capabilities.insert("tools".to_string());
    }
    routecodex_v3_virtual_router::V3RouterRequestFacts {
        entry_protocol: entry_protocol.to_string(),
        client_model: body
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned),
        capabilities,
        input_tokens,
        current_turn_input_tokens: current_turn_tokens,
        estimated_history_turns: (!route_facts.is_compaction)
            .then(|| estimate_history_turns(body, entry_protocol)),
        route_classification,
    }
}

pub(crate) fn estimate_history_turns(body: &Value, entry_protocol: &str) -> u64 {
    let field = match entry_protocol {
        "responses" => "input",
        "gemini" => "contents",
        _ => "messages",
    };
    let Some(items) = body.get(field).and_then(Value::as_array).or_else(|| {
        ["input", "messages", "contents"]
            .into_iter()
            .find_map(|field| body.get(field).and_then(Value::as_array))
    }) else {
        return 0;
    };

    let mut count = 0_u64;
    let mut last_is_user = false;
    for item in items {
        let kind = item.get("type").and_then(Value::as_str);
        match kind {
            Some("agent_message") => {
                count += 1;
                last_is_user = false;
            }
            Some(kind) if kind.ends_with("_call") => {
                // A standalone call can be the entire model reply (function_call,
                // custom_tool_call, web_search_call, local_shell_call, apply_patch_call, ...).
                // Counting each call is conservative when a reply contains parallel calls.
                count += 1;
                last_is_user = false;
            }
            Some(kind) if kind.ends_with("_call_output") || kind == "tool_search_output" => {
                last_is_user = false;
            }
            _ => {}
        }
        if kind.is_some_and(|kind| kind != "message") {
            continue;
        }
        let role = item.get("role").and_then(Value::as_str).or_else(|| {
            (entry_protocol == "gemini" && item.get("parts").is_some()).then_some("user")
        });
        match role {
            Some("user") => {
                let tool_result = item
                    .get("content")
                    .or_else(|| item.get("parts"))
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        !parts.is_empty()
                            && parts.iter().all(|part| {
                                part.get("type").is_some_and(|kind| kind == "tool_result")
                                    || part.get("functionResponse").is_some()
                            })
                    });
                if tool_result {
                    last_is_user = false;
                    continue;
                }
                last_is_user = true;
            }
            Some("assistant" | "model") => last_is_user = false,
            Some("tool") => {
                last_is_user = false;
                continue;
            }
            _ => continue,
        }
        count += 1;
    }
    count.saturating_sub(u64::from(last_is_user))
}

/// Resolve-target uses the same complete facts builder as direct routing,
/// including compaction and current-turn context.
pub(crate) fn build_v3_router_request_facts_for_resolve_target(
    body: &Value,
    entry_protocol: &str,
    endpoint: &str,
    longcontext_threshold_tokens: Option<u64>,
    is_compaction: bool,
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
) -> routecodex_v3_virtual_router::V3RouterRequestFacts {
    let compaction = is_compaction || is_v3_compaction_endpoint(endpoint);
    let mut facts = build_v3_router_request_facts_for_entry_with_control(
        body,
        entry_protocol,
        longcontext_threshold_tokens,
        compaction,
        Some(manifest),
    );
    if compaction && entry_protocol != "openai_chat" {
        facts.client_model = None;
    }
    facts
}

pub(crate) fn is_v3_compaction_endpoint(endpoint: &str) -> bool {
    endpoint
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .is_some_and(|segment| segment.eq_ignore_ascii_case("compact"))
}

fn request_declares_v3_client_tool_surface(body: &Value) -> bool {
    body.get("tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| tools.iter().any(is_v3_client_tool_declaration))
        || body
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items.iter().any(|item| {
                    item.get("type").and_then(Value::as_str) == Some("additional_tools")
                        && item
                            .get("tools")
                            .and_then(Value::as_array)
                            .is_some_and(|tools| tools.iter().any(is_v3_client_tool_declaration))
                })
            })
}

fn is_v3_client_tool_declaration(tool: &Value) -> bool {
    let kind = tool
        .get("type")
        .and_then(Value::as_str)
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(kind.as_str(), "web_search" | "web_search_preview") {
        return false;
    }
    let name = tool
        .pointer("/function/name")
        .or_else(|| tool.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    !name.is_empty() && matches!(kind.as_str(), "function" | "custom" | "")
}

pub fn configured_v3_longcontext_threshold_tokens(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    server_id: &str,
) -> Option<u64> {
    manifest
        .servers
        .get(server_id)
        .and_then(|server| manifest.route_groups.get(&server.routing_group))
        .and_then(|group| group.pools.get("longcontext"))
        .and_then(|pool| pool.match_rule.as_ref())
        .and_then(|match_rule| match_rule.min_input_tokens)
}

fn estimate_v3_routing_input_tokens(body: &Value) -> u64 {
    crate::token_estimation::estimate_v3_request_tokens(body)
}
