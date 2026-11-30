use super::*;
use crate::provider_failure_runtime_policy::{
    candidate_attempt_counts_for_target, resolve_v3_relay_opaque_target_once,
    V3_RETRY_BACKOFF_SCHEDULE_MS,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityReader, V3ProviderIdentityRef, V3ProviderKeyRef,
    V3ProviderSchedulingProjection, V3ProviderSchedulingReader,
};
use routecodex_v3_target::{V3Target09CandidateSetExpanded, V3TargetInterpreter};

fn skeleton() -> V3UnifiedAttemptSkeleton<V3SelectedWireDialect> {
    V3UnifiedAttemptSkeleton::new(BTreeMap::new(), BTreeSet::new())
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
    cooldown: BTreeMap<String, u64>,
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
    state: &V3UnifiedAttemptSkeleton<V3SelectedWireDialect>,
) -> V3Target10ConcreteProviderSelected {
    V3TargetInterpreter::default()
        .select_available_with_health_attempts(
            expanded.clone(),
            scheduling,
            0,
            0,
            None,
            &candidate_attempt_counts_for_target(expanded, state),
        )
        .unwrap()
}

#[test]
fn p5_ws1_four_layer_selection_uses_shared_policy_input() {
    let (_, expanded) = fixture();
    let mut state = skeleton();
    let mut scheduling = Scheduling::default();
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "b"
    );
    scheduling
        .cooldown
        .extend([("a".into(), 10), ("b".into(), 20)]);
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "d"
    );
    scheduling
        .cooldown
        .extend([("c".into(), 30), ("d".into(), 40)]);
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "a"
    );
    for _ in 0..3 {
        let selected = select(&expanded, &scheduling, &state);
        state.record_failure(&selected);
    }
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "d"
    );
}

#[test]
fn p5_ws1_cooldown_rotation_tuple_order() {
    let (_, expanded) = fixture();
    let mut state = skeleton();
    let mut scheduling = Scheduling {
        cooldown: [("a", 20), ("b", 20), ("c", 10), ("d", 10)]
            .into_iter()
            .map(|(id, time)| (id.into(), time))
            .collect(),
    };
    let d = select(&expanded, &scheduling, &state);
    assert_eq!(
        d.candidate.provider_id, "d",
        "earlier cooldown, then higher priority"
    );
    state.record_failure(&d);
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "c",
        "fewer request failures wins first"
    );
    scheduling.cooldown.values_mut().for_each(|time| *time = 10);
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "b",
        "higher tier, then higher priority"
    );
    let b = select(&expanded, &scheduling, &state);
    state.record_failure(&b);
    assert_eq!(
        select(&expanded, &scheduling, &state).candidate.provider_id,
        "a",
        "tier wins over lower-tier priority"
    );
}

#[tokio::test]
async fn p5_ws1_attempt_backoff_ladder_and_cancellation() {
    let (manifest, expanded) = fixture();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let mut state = skeleton();
    let selected = select(&expanded, &Scheduling::default(), &state);
    let deadline = Instant::now() + std::time::Duration::from_secs(600);
    assert!(matches!(
        state
            .prepare_candidate(&selected, &health, 0, deadline, None)
            .await,
        V3RetryBackoffOutcome::Ready
    ));
    assert_eq!(state.retry_backoff_step, 0);
    state.record_failure(&selected);
    assert_eq!(
        V3_RETRY_BACKOFF_SCHEDULE_MS,
        [1000, 2000, 5000, 10000, 20000, 30000]
    );
    for step in 1..=8 {
        let cancellation = routecodex_v3_provider_responses::V3ProviderCancellation::new();
        let trigger = cancellation.clone();
        let cancel = async move {
            tokio::task::yield_now().await;
            trigger.cancel();
            cancellation.cancelled().await;
        };
        let mut cancel = std::pin::pin!(cancel);
        assert!(matches!(
            state
                .prepare_candidate(&selected, &health, 0, deadline, Some(cancel.as_mut()))
                .await,
            V3RetryBackoffOutcome::ClientDisconnected
        ));
        assert_eq!(state.retry_backoff_step, step);
    }
}

#[test]
fn p5_ws1_attempt_plan_exclusions_are_the_shared_control_input() {
    let mut skeleton = skeleton();
    skeleton.apply_plan_exclusions(BTreeMap::from([
        ("candidate-b".to_string(), 1),
        ("candidate-a".to_string(), 2),
    ]));
    assert_eq!(skeleton.get("candidate-a"), Some(&2));
    assert_eq!(skeleton.get("candidate-b"), Some(&1));
    skeleton.busy_candidates.insert("candidate-b".into());
    skeleton.apply_plan_exclusions(BTreeMap::new());
    assert!(skeleton.busy_candidates.is_empty());
}

#[test]
fn p5_ws1_complete_business_success_settles_only_matching_identity() {
    let (manifest, expanded) = fixture();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let control = V3RequestExecutionControl::from_manifest(&manifest, "attempt").unwrap();
    let scope = V3ProviderFailureSessionScope::new("attempt", "attempt", "success").unwrap();
    let selected = select(&expanded, &Scheduling::default(), &skeleton());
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
    state.record_failure(&selected);
    let mut incomplete = crate::nodes::V3CommittedClientSseBuilder::new();
    incomplete.push(b"data: first-delta\n\n".to_vec()).unwrap();
    assert!(incomplete.seal_after_validated_terminal().is_err());
    assert_eq!(
        state.get(&V3SelectedWireDialect::candidate_key(&selected)),
        Some(&1)
    );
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
    assert!(state.is_empty());
}
