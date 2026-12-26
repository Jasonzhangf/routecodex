use super::V3HubProviderWireProtocol;
use routecodex_v3_config::table_fsm::decide_one;
use serde_json::{Map, Value};

// @table:decisions object=ProviderOutputCapProtocolSpec module=provider-compat
const PROVIDER_OUTPUT_CAP_PROTOCOL_TABLE: &[(
    V3HubProviderWireProtocol,
    Option<&str>,
    &str,
    &[&str],
)] = &[
    (
        V3HubProviderWireProtocol::Responses,
        None,
        "max_output_tokens",
        // Direct Responses standardization is lossless and a Responses-shaped
        // body can carry any of the three aliases, so all three are treated
        // as a client-supplied limit.
        &["max_output_tokens", "max_completion_tokens", "max_tokens"],
    ),
    (
        V3HubProviderWireProtocol::OpenAiChat,
        None,
        "max_completion_tokens",
        &["max_completion_tokens", "max_tokens"],
    ),
    (
        V3HubProviderWireProtocol::Anthropic,
        None,
        "max_tokens",
        &["max_tokens"],
    ),
    (
        V3HubProviderWireProtocol::Gemini,
        Some("generationConfig"),
        "maxOutputTokens",
        &["maxOutputTokens"],
    ),
];

/// Local safety ceiling for output token limits.
///
/// Whatever the provider declares (or fails to declare), a client-supplied
/// `max_tokens`-style limit above this value is clamped locally before the
/// request leaves the hub: an oversized value either gets rejected upstream or
/// drives generation billing out of control, and a provider that advertises
/// nothing at all would otherwise let any client value through verbatim.
const LOCAL_OUTPUT_CAP_CEILING: u64 = 32_768;

/// Effective cap = `min(provider declared cap, LOCAL_OUTPUT_CAP_CEILING)`.
///
/// A provider declaring 128K still ends up clamped to the local ceiling, and an
/// undeclared provider falls back to the local ceiling as the clamp bound for
/// client-supplied values (it never becomes an injected default).
fn effective_output_cap(declared: Option<u64>) -> u64 {
    match declared {
        Some(declared) => declared.min(LOCAL_OUTPUT_CAP_CEILING),
        None => LOCAL_OUTPUT_CAP_CEILING,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct V3OutputCapFacts {
    /// The provider declares a model cap (`selected.max_tokens`).
    ///
    /// Injection is only ever driven by a declared cap: when the provider
    /// declares nothing the hub must not invent an output limit the client
    /// never asked for. The local ceiling still clamps client-supplied values.
    provider_declares_cap: bool,
    has_client_limit: bool,
    /// Client integer limit exceeds the effective cap
    /// (`min(declared, LOCAL_OUTPUT_CAP_CEILING)`), not merely the declared one.
    client_exceeds_ceiling: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3OutputCapAction {
    /// Client omitted the limit: inject the effective cap.
    InjectDeclared,
    /// Client integer limit exceeds the effective cap: clamp it down to the cap.
    ClampToDeclared,
    /// Client integer limit is within the effective cap (or is non-integer): untouched.
    KeepClient,
}

type V3OutputCapRuleRow = (
    &'static str,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    V3OutputCapAction,
);

// @table:decisions object=ProviderOutputCapAction module=provider-compat
#[rustfmt::skip]
const PROVIDER_OUTPUT_CAP_ACTION_TABLE: &[V3OutputCapRuleRow] = &[
    (
        "inject_cap_when_provider_declares_and_client_omitted",
Some(true), Some(false), None, V3OutputCapAction::InjectDeclared,
    ),
    (
        "clamp_to_cap_when_client_exceeds_cap",
        None, Some(true), Some(true), V3OutputCapAction::ClampToDeclared,
    ),
    (
        "keep_client_when_within_cap",
        None, Some(true), Some(false), V3OutputCapAction::KeepClient,
    ),
    (
        // The hub never invents an output limit the client did not ask for:
        // with no declared provider cap there is nothing to inject.
        "keep_when_provider_undeclared_and_client_omitted",
Some(false), Some(false), None, V3OutputCapAction::KeepClient,
    ),
];

fn output_cap_rule_matches(row: &V3OutputCapRuleRow, facts: &V3OutputCapFacts) -> bool {
    let (_, provider_declares_cap, has_client_limit, client_exceeds_ceiling, _) = *row;
    let flag_matches = |expected: Option<bool>, actual: bool| expected.is_none_or(|v| v == actual);
    flag_matches(provider_declares_cap, facts.provider_declares_cap)
        && flag_matches(has_client_limit, facts.has_client_limit)
        && flag_matches(client_exceeds_ceiling, facts.client_exceeds_ceiling)
}

fn lookup_output_cap_protocol_spec(
    provider_protocol: V3HubProviderWireProtocol,
) -> (Option<&'static str>, &'static str, &'static [&'static str]) {
    decide_one(
        PROVIDER_OUTPUT_CAP_PROTOCOL_TABLE,
        |&(protocol, _, _, _)| protocol == provider_protocol,
        |&(_, container_key, default_key, alias_keys)| (container_key, default_key, alias_keys),
    )
    .expect("ProviderOutputCapProtocolSpec table must match exactly one row")
}

fn decide_v3_output_cap_action(facts: &V3OutputCapFacts) -> V3OutputCapAction {
    decide_one(
        PROVIDER_OUTPUT_CAP_ACTION_TABLE,
        |row| output_cap_rule_matches(row, facts),
        |&(_, _, _, _, action)| action,
    )
    .expect("ProviderOutputCapAction table must match exactly one row")
}

fn derive_output_cap_facts(
    target: Option<&Map<String, Value>>,
    alias_keys: &[&str],
    cap: u64,
    provider_declares_cap: bool,
) -> V3OutputCapFacts {
    let Some(obj) = target else {
        return V3OutputCapFacts {
            provider_declares_cap,
            has_client_limit: false,
            client_exceeds_ceiling: false,
        };
    };
    let has_client_limit = alias_keys.iter().any(|key| obj.contains_key(*key));
    let client_exceeds_ceiling = alias_keys.iter().any(|key| {
        obj.get(*key)
            .and_then(Value::as_u64)
            .is_some_and(|value| value > cap)
    });
    V3OutputCapFacts {
        provider_declares_cap,
        has_client_limit,
        client_exceeds_ceiling,
    }
}

// The effective output cap is `min(provider declared max_tokens, LOCAL_OUTPUT_CAP_CEILING)`.
// It acts as both the default when the client omits an output limit and the upper
// ceiling when the client supplies a larger integer limit. A provider that declares
// nothing no longer short-circuits: the client value is still clamped to the local
// ceiling. Smaller client limits and non-integer values are preserved untouched.
// This runs after the standard protocol projection and the provider compat
// profile, because the wire field names are protocol-specific: a canonical
// `max_completion_tokens` would not be representable for Gemini.
pub(crate) fn project_provider_declared_output_cap(
    payload: &mut Value,
    selected: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: V3HubProviderWireProtocol,
) {
    let cap = effective_output_cap(selected.max_tokens);
    let Some(root) = payload.as_object_mut() else {
        return;
    };
    let (container_key, default_key, alias_keys) =
        lookup_output_cap_protocol_spec(provider_protocol);
    // `generationConfig` is admitted by the Gemini whitelist without a shape
    // check, so a pre-existing non-object value is left exactly as it is rather
    // than failing a passable request.
    let target_ref = match container_key {
        Some(container) => match root.get(container) {
            Some(Value::Object(map)) => Some(map),
            Some(_) => return,
            None => None,
        },
        None => Some(&*root),
    };
    let facts = derive_output_cap_facts(target_ref, alias_keys, cap, selected.max_tokens.is_some());
    match decide_v3_output_cap_action(&facts) {
        V3OutputCapAction::InjectDeclared => {
            let value = Value::from(cap);
            match container_key {
                Some(container) => {
                    let container_val = root
                        .entry(container.to_string())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(config) = container_val.as_object_mut() {
                        config.insert(default_key.to_string(), value);
                    }
                }
                None => {
                    root.insert(default_key.to_string(), value);
                }
            }
        }
        V3OutputCapAction::ClampToDeclared => {
            let value = Value::from(cap);
            let target_mut = match container_key {
                Some(container) => root.get_mut(container).and_then(Value::as_object_mut),
                None => Some(root),
            };
            if let Some(obj) = target_mut {
                for key in alias_keys {
                    if let Some(slot) = obj.get_mut(*key) {
                        if slot.as_u64().is_some_and(|current| current > cap) {
                            *slot = value.clone();
                        }
                    }
                }
            }
        }
        V3OutputCapAction::KeepClient => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_target::V3TargetCandidate;
    use serde_json::json;

    fn candidate_with_max_tokens(max_tokens: Option<u64>) -> V3TargetCandidate {
        V3TargetCandidate {
            provider_id: "mock".into(),
            interface_id: "openai".into(),
            provider_type: "openai_chat".into(),
            auth_alias: "key1".into(),
            model_id: "mock-model".into(),
            wire_model: "mock-model".into(),
            visible_model_ids: vec!["mock-model".into()],
            model_capabilities: vec!["text".into(), "tools".into()],
            web_search_execution_mode: routecodex_v3_config::V3WebSearchExecutionMode::None,
            model_availability: None,
            max_context_tokens: None,
            max_tokens,
            context_token_estimate_scale_bps: 10_000,
            base_url: "http://127.0.0.1:1/v1".into(),
            responses_process: None,
            responses_transport: routecodex_v3_config::V3ResponsesTransportKind::Http,
            websocket_v2_url: None,
            provider_request_cleanup: Default::default(),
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
            compatibility_profile: None,
            headers: Default::default(),
            env_name: Some("V3_TEST_KEY".into()),
            token_file: None,
            secret_file: None,
            secret_key: None,
            api_key: None,
            oauth_declaration: None,
            required_capabilities: Vec::new(),
            pool_ids: vec!["test".into()],
            occurrences: vec![routecodex_v3_target::V3TargetOccurrence {
                pool_id: "test".into(),
                tier_index: 0,
                plan_index: 0,
            }],
            default_pool_member: false,
            path: vec!["mock".into()],
        }
    }

    #[test]
    fn decision_table_covers_every_facts_combination_unambiguously() {
        let cases = [
            (true, false, false, V3OutputCapAction::InjectDeclared),
            (true, true, true, V3OutputCapAction::ClampToDeclared),
            (true, true, false, V3OutputCapAction::KeepClient),
            (false, false, false, V3OutputCapAction::KeepClient),
            (false, true, true, V3OutputCapAction::ClampToDeclared),
            (false, true, false, V3OutputCapAction::KeepClient),
        ];
        for (provider_declares_cap, has_client_limit, client_exceeds_ceiling, expected) in cases {
            assert_eq!(
                decide_v3_output_cap_action(&V3OutputCapFacts {
                    provider_declares_cap,
                    has_client_limit,
                    client_exceeds_ceiling,
                }),
                expected,
                "declares={provider_declares_cap} has_client={has_client_limit} exceeds={client_exceeds_ceiling}"
            );
        }
    }

    #[test]
    fn clamps_responses_aliases_without_adding_duplicates() {
        let selected = candidate_with_max_tokens(Some(32_768));
        for alias in ["max_output_tokens", "max_completion_tokens", "max_tokens"] {
            let mut payload = json!({ "input": "hi" });
            payload[alias] = json!(128_000);
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::Responses,
            );
            assert_eq!(payload[alias], json!(32_768));
            assert_eq!(payload.as_object().unwrap().len(), 2);
        }

        let mut both = json!({
            "input": "hi",
            "max_output_tokens": 128_000,
            "max_tokens": 64
        });
        project_provider_declared_output_cap(
            &mut both,
            &selected,
            V3HubProviderWireProtocol::Responses,
        );
        assert_eq!(both["max_output_tokens"], json!(32_768));
        assert_eq!(both["max_tokens"], json!(64));
        assert!(both.get("max_completion_tokens").is_none());
    }

    #[test]
    fn clamps_openai_chat_and_anthropic_above_declared_and_preserves_equal_or_smaller() {
        let selected = candidate_with_max_tokens(Some(32_768));

        for alias in ["max_completion_tokens", "max_tokens"] {
            let mut payload = json!({ "messages": [] });
            payload[alias] = json!(128_000);
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::OpenAiChat,
            );
            assert_eq!(payload[alias], json!(32_768));
            assert_eq!(payload.as_object().unwrap().len(), 2);
        }

        let mut equal_chat = json!({ "messages": [], "max_tokens": 32_768 });
        project_provider_declared_output_cap(
            &mut equal_chat,
            &selected,
            V3HubProviderWireProtocol::OpenAiChat,
        );
        assert_eq!(equal_chat["max_tokens"], json!(32_768));

        let mut smaller_chat = json!({ "messages": [], "max_tokens": 64 });
        project_provider_declared_output_cap(
            &mut smaller_chat,
            &selected,
            V3HubProviderWireProtocol::OpenAiChat,
        );
        assert_eq!(smaller_chat["max_tokens"], json!(64));

        let mut anthropic = json!({ "messages": [], "max_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut anthropic,
            &selected,
            V3HubProviderWireProtocol::Anthropic,
        );
        assert_eq!(anthropic["max_tokens"], json!(32_768));
    }

    #[test]
    fn clamps_gemini_generation_config_preserving_siblings_and_non_object() {
        let selected = candidate_with_max_tokens(Some(32_768));

        let mut payload = json!({
            "contents": [],
            "generationConfig": { "temperature": 0.2, "maxOutputTokens": 128_000 }
        });
        project_provider_declared_output_cap(
            &mut payload,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(
            payload["generationConfig"]["maxOutputTokens"],
            json!(32_768)
        );
        assert_eq!(payload["generationConfig"]["temperature"], json!(0.2));

        let mut non_object = json!({
            "contents": [],
            "generationConfig": "raw"
        });
        project_provider_declared_output_cap(
            &mut non_object,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(non_object["generationConfig"], json!("raw"));
    }

    #[test]
    fn local_ceiling_wins_when_provider_declares_more() {
        // Provider declares 128K: the local ceiling is the tighter bound, so a
        // 128K client request is clamped to 32K on every protocol.
        let selected = candidate_with_max_tokens(Some(128_000));

        let mut responses = json!({ "input": "hi", "max_output_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut responses,
            &selected,
            V3HubProviderWireProtocol::Responses,
        );
        assert_eq!(responses["max_output_tokens"], json!(32_768));

        let mut chat = json!({ "messages": [], "max_completion_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut chat,
            &selected,
            V3HubProviderWireProtocol::OpenAiChat,
        );
        assert_eq!(chat["max_completion_tokens"], json!(32_768));

        let mut anthropic = json!({ "messages": [], "max_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut anthropic,
            &selected,
            V3HubProviderWireProtocol::Anthropic,
        );
        assert_eq!(anthropic["max_tokens"], json!(32_768));

        let mut gemini = json!({
            "contents": [],
            "generationConfig": { "maxOutputTokens": 128_000 }
        });
        project_provider_declared_output_cap(
            &mut gemini,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(gemini["generationConfig"]["maxOutputTokens"], json!(32_768));
    }

    #[test]
    fn declared_cap_still_wins_when_below_local_ceiling() {
        let selected = candidate_with_max_tokens(Some(4_096));

        let mut payload = json!({ "messages": [], "max_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut payload,
            &selected,
            V3HubProviderWireProtocol::OpenAiChat,
        );
        assert_eq!(payload["max_tokens"], json!(4_096));
    }

    #[test]
    fn undeclared_provider_clamps_oversized_client_limit_to_local_ceiling() {
        // The key new behaviour: an undeclared provider no longer passes the
        // client value through verbatim.
        let selected = candidate_with_max_tokens(None);

        for alias in ["max_output_tokens", "max_completion_tokens", "max_tokens"] {
            let mut payload = json!({ "input": "hi" });
            payload[alias] = json!(128_000);
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::Responses,
            );
            assert_eq!(payload[alias], json!(32_768));
            assert_eq!(payload.as_object().unwrap().len(), 2);
        }

        for alias in ["max_completion_tokens", "max_tokens"] {
            let mut payload = json!({ "messages": [] });
            payload[alias] = json!(128_000);
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::OpenAiChat,
            );
            assert_eq!(payload[alias], json!(32_768));
            assert_eq!(payload.as_object().unwrap().len(), 2);
        }

        let mut anthropic = json!({ "messages": [], "max_tokens": 128_000 });
        project_provider_declared_output_cap(
            &mut anthropic,
            &selected,
            V3HubProviderWireProtocol::Anthropic,
        );
        assert_eq!(anthropic["max_tokens"], json!(32_768));

        let mut gemini = json!({
            "contents": [],
            "generationConfig": { "temperature": 0.2, "maxOutputTokens": 128_000 }
        });
        project_provider_declared_output_cap(
            &mut gemini,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(gemini["generationConfig"]["maxOutputTokens"], json!(32_768));
        assert_eq!(gemini["generationConfig"]["temperature"], json!(0.2));

        // Aliases stay independently judged: the oversized one is clamped and
        // the small one is kept, with no extra keys created.
        let mut both = json!({
            "input": "hi",
            "max_output_tokens": 128_000,
            "max_tokens": 64
        });
        project_provider_declared_output_cap(
            &mut both,
            &selected,
            V3HubProviderWireProtocol::Responses,
        );
        assert_eq!(both["max_output_tokens"], json!(32_768));
        assert_eq!(both["max_tokens"], json!(64));
        assert!(both.get("max_completion_tokens").is_none());
        assert_eq!(both.as_object().unwrap().len(), 3);
    }

    #[test]
    fn undeclared_provider_preserves_client_limit_within_local_ceiling() {
        let selected = candidate_with_max_tokens(None);

        for protocol in [
            V3HubProviderWireProtocol::OpenAiChat,
            V3HubProviderWireProtocol::Anthropic,
            V3HubProviderWireProtocol::Responses,
        ] {
            let mut payload = json!({ "max_tokens": 64, "max_completion_tokens": 64 });
            project_provider_declared_output_cap(&mut payload, &selected, protocol);
            assert_eq!(payload["max_tokens"], json!(64));
            assert_eq!(payload["max_completion_tokens"], json!(64));
        }

        let mut at_ceiling = json!({ "max_tokens": 32_768 });
        project_provider_declared_output_cap(
            &mut at_ceiling,
            &selected,
            V3HubProviderWireProtocol::Anthropic,
        );
        assert_eq!(at_ceiling["max_tokens"], json!(32_768));

        let mut gemini = json!({
            "contents": [],
            "generationConfig": { "maxOutputTokens": 64 }
        });
        project_provider_declared_output_cap(
            &mut gemini,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(gemini["generationConfig"]["maxOutputTokens"], json!(64));
    }

    #[test]
    fn undeclared_provider_never_injects_an_output_limit() {
        // The hub only clamps client-supplied values; it never invents a cap the
        // client did not ask for when the provider declares nothing.
        let selected = candidate_with_max_tokens(None);

        let mut chat = json!({ "messages": [] });
        project_provider_declared_output_cap(
            &mut chat,
            &selected,
            V3HubProviderWireProtocol::OpenAiChat,
        );
        assert!(chat.get("max_completion_tokens").is_none());
        assert!(chat.get("max_tokens").is_none());
        assert_eq!(chat.as_object().unwrap().len(), 1);

        let mut anthropic = json!({ "messages": [] });
        project_provider_declared_output_cap(
            &mut anthropic,
            &selected,
            V3HubProviderWireProtocol::Anthropic,
        );
        assert!(anthropic.get("max_tokens").is_none());

        let mut responses = json!({ "input": "hi" });
        project_provider_declared_output_cap(
            &mut responses,
            &selected,
            V3HubProviderWireProtocol::Responses,
        );
        assert!(responses.get("max_output_tokens").is_none());
        assert!(responses.get("max_completion_tokens").is_none());
        assert!(responses.get("max_tokens").is_none());

        let mut gemini = json!({ "contents": [] });
        project_provider_declared_output_cap(
            &mut gemini,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert!(gemini.get("generationConfig").is_none());

        // A pre-existing non-object `generationConfig` is still left untouched.
        let mut non_object = json!({ "contents": [], "generationConfig": "raw" });
        project_provider_declared_output_cap(
            &mut non_object,
            &selected,
            V3HubProviderWireProtocol::Gemini,
        );
        assert_eq!(non_object["generationConfig"], json!("raw"));
    }

    #[test]
    fn undeclared_provider_leaves_non_integer_client_limits_untouched() {
        let selected = candidate_with_max_tokens(None);
        for raw in [json!(null), json!("128000"), json!(128000.5)] {
            let mut payload = json!({ "messages": [], "max_tokens": raw.clone() });
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::OpenAiChat,
            );
            assert_eq!(payload["max_tokens"], raw);
        }
    }

    #[test]
    fn leaves_non_integer_client_limits_untouched() {
        let selected = candidate_with_max_tokens(Some(32_768));
        for raw in [json!(null), json!("128000"), json!(128000.5)] {
            let mut payload = json!({ "messages": [], "max_tokens": raw.clone() });
            project_provider_declared_output_cap(
                &mut payload,
                &selected,
                V3HubProviderWireProtocol::OpenAiChat,
            );
            assert_eq!(payload["max_tokens"], raw);
        }
    }
}
