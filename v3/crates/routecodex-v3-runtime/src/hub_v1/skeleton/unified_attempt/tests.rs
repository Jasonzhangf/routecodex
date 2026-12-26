use super::*;
use crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityReader, V3ProviderIdentityRef, V3ProviderKeyRef,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
use routecodex_v3_target::{
    V3RequestFactScope, V3Target09CandidateSetExpanded, V3TargetInterpreter,
};

#[test]
fn request_fsm_failure_after_dispatch_is_not_a_successful_attempt() {
    use crate::operation_runner::{
        V3RequestExecutionDriver, V3RequestFinalizeReason, V3RequestOriginKind,
    };
    let budget = crate::nodes::V3AttemptBudget::process_default();
    let mut driver =
        V3RequestExecutionDriver::start("req", "inv", V3RequestOriginKind::ClientEntry).unwrap();
    driver.finalize(V3RequestFinalizeReason::Cancel).unwrap();
    let mut witness = Some(routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![],
        vec![],
    ));
    assert_eq!(
        admit_dispatched_attempt(false, &mut witness, &budget, Some(&mut driver), "relay").unwrap(),
        0
    );
    assert!(witness.is_some());
    let error = admit_dispatched_attempt(true, &mut witness, &budget, Some(&mut driver), "relay")
        .unwrap_err();
    assert!(
        matches!(error, crate::nodes::V3AttemptStoreError::InvalidAttemptState(message) if message.contains("already finalized"))
    );
    assert!(witness.is_none());
    assert_eq!(budget.transport_attempts(), 1);
    assert_eq!(
        driver.finalize_receipt().unwrap().reason,
        V3RequestFinalizeReason::Cancel
    );
}

fn skeleton() -> V3UnifiedAttemptSkeleton<V3SelectedWireDialect> {
    V3UnifiedAttemptSkeleton::new(BTreeSet::new())
}

fn fixture() -> (
    routecodex_v3_config::V3Config05ManifestPublished,
    V3Target09CandidateSetExpanded,
) {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.attempt]
bind = "127.0.0.1"
port = 5555
routing_group = "attempt"
endpoints = ["responses"]
[servers.attempt.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.primary]
type = "responses"
base_url = "http://primary.invalid/v1"
default_model = "model"
auth = { type = "api_key", entries = [{ alias = "key", env = "P5_UNUSED_KEY" }] }
[providers.primary.models.model]
wire_name = "model"
[route_groups.attempt.pools.classified]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client"] }
targets = [{ kind = "provider_model", provider = "primary", model = "model", key = "key", priority = 1 }]
[route_groups.attempt.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "primary", model = "model", key = "key", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        "attempt",
        "responses",
        "/v1/responses",
        &serde_json::json!({"model":"client","input":"hello"}),
        0,
    )
    .unwrap();
    let mut classified = hit.target_plan[0].clone();
    classified.pool_id = "classified".into();
    classified.tier_index = 0;
    hit.target_plan = vec![classified.clone(), classified];
    hit.target_plan[1].pool_id = "default".into();
    hit.target_plan[1].tier_index = 1;
    hit.pool_id = "classified".into();
    let interpreter = V3TargetInterpreter::default();
    let mut expanded = interpreter
        .expand_candidates(&manifest, interpreter.classify_kind(hit), 0)
        .unwrap();
    let base = expanded.candidates[0].clone();
    expanded.candidates.clear();
    expanded.occurrence_candidates.clear();
    for (id, tier, priority) in [("a", 0, 1), ("b", 0, 2), ("c", 1, 1), ("d", 1, 2)] {
        let mut candidate = base.clone();
        candidate.provider_id = id.into();
        candidate.priority = priority;
        candidate.occurrences.truncate(1);
        candidate.occurrences[0].tier_index = tier;
        candidate.occurrences[0].plan_index = tier;
        candidate.occurrences[0].pool_id = if tier == 0 { "classified" } else { "default" }.into();
        candidate.default_pool_member = tier == 1;
        expanded.candidates.push(candidate.clone());
        expanded.occurrence_candidates.push(candidate);
    }
    (manifest, expanded)
}

#[derive(Default)]
struct Scheduling {
    cooldown: std::collections::BTreeMap<String, u64>,
}
impl V3ProviderSchedulingReader for Scheduling {
    fn scheduling_projection(
        &self,
        provider: &str,
        key: &str,
        model: &str,
        priority: i32,
        weight: u32,
        _: u64,
    ) -> V3ProviderSchedulingProjection {
        let mut projection = V3ProviderSchedulingProjection::new(
            provider, "default", key, model, priority, 1000, weight,
        );
        if self.cooldown.contains_key(provider) {
            projection.available = false;
            projection.blocked_scopes = vec!["provider_key_health_cooldown".into()];
        }
        projection
    }
    fn scheduling_cooldown_until_ms_for_interface(
        &self,
        key: V3ProviderKeyRef<'_>,
        _: &str,
    ) -> Option<u64> {
        self.cooldown.get(key.provider_id).copied()
    }
}

fn select(
    expanded: &V3Target09CandidateSetExpanded,
    scheduling: &Scheduling,
    control: &V3RequestExecutionControl,
) -> V3Target10ConcreteProviderSelected {
    let excluded_providers = control.dispatched_failed_providers();
    let skipped_identities = control.undispatched_skipped_identities();
    let blocked_compact = BTreeSet::new();
    let request_scope = V3RequestFactScope {
        excluded_provider_ids: &excluded_providers,
        undispatched_skipped_identities: &skipped_identities,
        blocked_compact_providers: &blocked_compact,
        allow_sticky_slot_wait: false,
    };
    V3TargetInterpreter::default()
        .select_available_with_health_and_request_scope(
            expanded.clone(),
            scheduling,
            0,
            0,
            None,
            &request_scope,
        )
        .unwrap()
}

#[test]
fn p5_ws1_four_layer_selection_uses_shared_policy_input() {
    let (_, expanded) = fixture();
    let control = V3RequestExecutionControl::for_isolated_tests();
    let mut scheduling = Scheduling::default();
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "b"
    );
    scheduling
        .cooldown
        .extend([("a".into(), 10), ("b".into(), 20)]);
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "d"
    );
    scheduling
        .cooldown
        .extend([("c".into(), 30), ("d".into(), 40)]);
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "a"
    );
    control.record_dispatched_provider_failure("a");
    control.record_dispatched_provider_failure("b");
    control.record_dispatched_provider_failure("c");
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "d"
    );
}

#[test]
fn p5_ws1_cooldown_rotation_tuple_order() {
    let (_, expanded) = fixture();
    let control = V3RequestExecutionControl::for_isolated_tests();
    let mut scheduling = Scheduling {
        cooldown: [("a", 20), ("b", 20), ("c", 10), ("d", 10)]
            .into_iter()
            .map(|(id, time)| (id.into(), time))
            .collect(),
    };
    let d = select(&expanded, &scheduling, &control);
    assert_eq!(
        d.candidate.provider_id, "d",
        "earlier cooldown, then higher priority"
    );
    control.record_dispatched_provider_failure(&d.candidate.provider_id);
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "c",
        "excluding d leaves c in the earlier cooldown group"
    );
    scheduling.cooldown.values_mut().for_each(|time| *time = 10);
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "b",
        "higher tier, then higher priority"
    );
    let b = select(&expanded, &scheduling, &control);
    control.record_dispatched_provider_failure(&b.candidate.provider_id);
    assert_eq!(
        select(&expanded, &scheduling, &control)
            .candidate
            .provider_id,
        "a",
        "tier wins over lower-tier priority"
    );
}

#[test]
fn p5_ws1_attempt_busy_candidates_reset_between_plans() {
    let mut skeleton = skeleton();
    skeleton.busy_candidates.insert("candidate-b".into());
    assert!(skeleton.busy_candidates.contains("candidate-b"));
    skeleton.clear_busy_candidates();
    assert!(skeleton.busy_candidates.is_empty());
}

#[test]
fn p5_ws1_complete_business_success_settles_only_matching_identity() {
    let (manifest, expanded) = fixture();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let control = V3RequestExecutionControl::from_manifest(&manifest, "attempt").unwrap();
    let scope = V3ProviderFailureSessionScope::new("attempt", "attempt", "success").unwrap();
    let selected = select(&expanded, &Scheduling::default(), &control);
    let candidate = &selected.candidate;
    let mut state = skeleton();
    let initial_facts = state.candidate_facts(&selected, &health, 2000);
    assert!(!initial_facts.busy);
    assert!(!initial_facts.in_cooldown_pool);
    state.busy_candidates.insert(initial_facts.key.clone());
    assert!(state.candidate_facts(&selected, &health, 2000).busy);
    state.busy_candidates.clear();
    health
        .store()
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(
                &candidate.provider_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
            ),
            &candidate.interface_id,
            "probe",
            1000,
            1000,
        )
        .unwrap();
    assert!(control
        .acquire_business_recovery_trial(
            &health.store(),
            &candidate.provider_id,
            &candidate.interface_id,
            &candidate.auth_alias,
            &candidate.model_id,
            2000
        )
        .unwrap());
    let mut incomplete = crate::nodes::V3CommittedClientSseBuilder::new();
    incomplete.push(b"data: first-delta\n\n".to_vec()).unwrap();
    assert!(incomplete.seal_after_validated_terminal().is_err());
    assert!(
        !health
            .availability_for_interface(
                &candidate.provider_id,
                &candidate.interface_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
                2000
            )
            .available
    );
    let receipt = V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
    state
        .settle_success(&receipt, &health, &control, &scope, &selected, 2010)
        .unwrap();
    assert!(
        health
            .availability_for_interface(
                &candidate.provider_id,
                &candidate.interface_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
                2011
            )
            .available
    );
}
