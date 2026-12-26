use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::V3ProviderAvailabilityProjection;
use routecodex_v3_virtual_router::{RouteClassification, V3RouterRequestFacts, V3VirtualRouter};

fn test_route(route: &str, candidates: &[&str]) -> RouteClassification {
    RouteClassification {
        route_name: route.to_string(),
        reasoning: format!("test:{route}"),
        candidates: candidates
            .iter()
            .map(|candidate| (*candidate).to_string())
            .collect(),
        required_capabilities: Vec::new(),
    }
}

struct Availability {
    blocked: BTreeSet<String>,
}

impl V3ProviderAvailabilityReader for Availability {
    fn availability_for_interface(
        &self,
        provider_id: &str,
        interface_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        _now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        let label = format!(
            "{provider_id}:{interface_id}:{}:{}",
            auth_alias.unwrap_or(""),
            model_id.unwrap_or("")
        );
        V3ProviderAvailabilityProjection {
            provider_id: provider_id.into(),
            interface_id: interface_id.into(),
            auth_alias: auth_alias.map(Into::into),
            model_id: model_id.map(Into::into),
            available: !self.blocked.contains(&label),
            blocked_scopes: self
                .blocked
                .contains(&label)
                .then_some(label)
                .into_iter()
                .collect(),
        }
    }

    fn availability(
        &self,
        provider_id: &str,
        auth_alias: Option<&str>,
        model_id: Option<&str>,
        now_ms: u64,
    ) -> V3ProviderAvailabilityProjection {
        self.availability_for_interface(provider_id, "default", auth_alias, model_id, now_ms)
    }
}

#[test]
fn context_admission_estimate_is_advisory_ordering() {
    let source = r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.short]
type = "responses"
base_url = "http://short.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "SHORT_KEY" }] }
[providers.short.models.m]
capabilities = ["text"]
max_context_tokens = 1000
[providers.long]
type = "responses"
base_url = "http://long.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "key", env = "LONG_KEY" }] }
[providers.long.models.m]
capabilities = ["text"]
max_context_tokens = 4000
context_token_estimate_scale_bps = 17000
[route_groups.g.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "short", model = "m", key = "key", priority = 1 },
  { kind = "provider_model", provider = "long", model = "m", key = "key", priority = 2 }
]
"#;
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(source).unwrap()).unwrap();
    let router = V3VirtualRouter::default();
    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 899,
                current_turn_input_tokens: 899,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let target = V3TargetInterpreter::default();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();

    assert_eq!(selected.candidate.provider_id, "long");
    assert!(selected.unavailable_candidates.is_empty());

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 950,
                current_turn_input_tokens: 950,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_near_limit = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_near_limit.candidate.provider_id, "long");

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1000,
                current_turn_input_tokens: 1000,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_at_limit = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::from(["long:default:key:m".into()]),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_at_limit.candidate.provider_id, "short");

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 1001,
                current_turn_input_tokens: 1001,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_oversized = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .unwrap();
    assert_eq!(selected_oversized.candidate.provider_id, "long");
    assert!(
        selected_oversized.unavailable_candidates.is_empty(),
        "an eligible over-estimate candidate remains selectable and is not recorded unavailable"
    );

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 2400,
                current_turn_input_tokens: 2400,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    // The estimate over-runs both windows, but the estimate is advisory: the
    // higher-priority candidate stays selectable so the request still reaches a
    // provider that can accept it, and the reason is kept as ordering evidence.
    let selected_scaled = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("an estimate over every declared window must not exhaust the pool");
    assert_eq!(selected_scaled.candidate.provider_id, "long");
    assert!(
        selected_scaled.unavailable_candidates.is_empty(),
        "eligible over-estimate ordering evidence is not recorded as unavailable"
    );

    let classified = router
        .classify_request_with_facts(
            &manifest,
            "s",
            "/v1/responses",
            V3RouterRequestFacts {
                entry_protocol: "responses".into(),
                client_model: None,
                capabilities: BTreeSet::new(),
                input_tokens: 4001,
                current_turn_input_tokens: 4001,
                estimated_history_turns: None,
                route_classification: test_route("longcontext", &["longcontext", "default"]),
            },
        )
        .unwrap();
    let plan = router
        .resolve_route_pool_plan(&manifest, classified)
        .unwrap();
    let hit = router.hit_opaque_target_plan_once(plan, 0).unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let selected_all_over = target
        .select_available(
            expanded,
            &Availability {
                blocked: BTreeSet::new(),
            },
            0,
        )
        .expect("every candidate over the estimate still yields a selectable candidate");
    assert_eq!(selected_all_over.candidate.provider_id, "long");
    assert!(
        selected_all_over.unavailable_candidates.is_empty(),
        "the estimate cannot make every otherwise-eligible candidate unavailable"
    );
}
