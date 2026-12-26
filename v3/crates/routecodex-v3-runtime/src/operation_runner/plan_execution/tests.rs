use super::*;
use crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::build_v3_error_01_source_raised;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn planning_residence_timeout_executes_error01() {
    // The SDK journal recorder is process-wide. Run this case alone in a
    // child so other tests cannot register an Err01 event in its window.
    #[cfg(feature = "test-hooks")]
    if std::env::var_os("ROUTECODEX_V3_PLANNING_TIMEOUT_JOURNAL_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "operation_runner::plan_execution::tests::planning_residence_timeout_executes_error01",
                "--nocapture",
            ])
            .env("ROUTECODEX_V3_PLANNING_TIMEOUT_JOURNAL_CHILD", "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        print!("{stdout}");
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "focused SDK journal test failed: {stdout}\n{stderr}"
        );
        return;
    }

    let before = crate::operation_runner::err01_execution_count_for_test();
    #[cfg(feature = "test-hooks")]
    let journal_before = crate::operation_runner::v3_test_error_operator_executions()[0];
    let result = await_v3_plan_execution_with_deadline(
        std::time::Instant::now(),
        std::future::pending::<Result<(), V3PlanExecutionStop>>(),
    )
    .await;
    let Err(V3PlanExecutionStop::Failed(source)) = result else {
        panic!("the planning deadline must produce the typed timeout source");
    };
    #[cfg(feature = "test-hooks")]
    {
        let completions =
            crate::operation_runner::v3_test_error_operator_executions()[0] - journal_before;
        println!("planning timeout SDK Err01 NodeCompleted delta: {completions}");
        assert_eq!(
            completions, 1,
            "SDK journal must complete Err01 exactly once"
        );
    }
    assert_eq!(
        crate::operation_runner::err01_execution_count_for_test() - before,
        1,
        "the timeout must execute the Err01 operator on this thread"
    );
    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert_eq!(source.source_stage, "V3OperationRunnerPlanExecution");
    assert_eq!(source.code, "request_residence_deadline_exceeded");
    assert_eq!(
        source.message,
        "target planning exceeded the request residence deadline"
    );
}

pub(crate) fn test_manifest(provider_id: &str) -> V3Config05ManifestPublished {
    let authoring = parse_v3_config_02_authoring(
            r#"
version = 3
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
[providers.__PROVIDER__]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key1", env = "ROUTECODEX_V3_PLAN_EXECUTION_TEST_KEY" }] }
[providers.__PROVIDER__.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text"]
[forwarders.responses]
model = "client-model"
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "__PROVIDER__", model = "gpt-test", key = "key1", priority = 1 }]
[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "forwarder", id = "responses", priority = 1 }]
"#.replace("__PROVIDER__", provider_id).as_str(),
        )
        .unwrap();
    compile_v3_config_05_manifest(authoring).unwrap()
}

/// Build one pool that declares `provider_ids` in descending priority so
/// the first declared id is selected first (larger priority wins).
fn multi_provider_manifest(provider_ids: &[&str]) -> V3Config05ManifestPublished {
    let declared = provider_ids.len();
    let mut authoring = String::from(
        r#"
version = 3
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
"#,
    );
    for id in provider_ids {
        authoring.push_str(&format!(
                r#"
[providers.{id}]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "gpt-test"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "ROUTECODEX_V3_PLAN_EXECUTION_TEST_KEY" }}] }}
[providers.{id}.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text"]
"#
            ));
    }
    authoring.push_str(
        r#"
[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [
"#,
    );
    for (index, id) in provider_ids.iter().enumerate() {
        authoring.push_str(&format!(
                "  {{ kind = \"provider_model\", provider = \"{id}\", model = \"gpt-test\", key = \"key1\", priority = {} }},\n",
                declared - index
            ));
    }
    authoring.push_str("]\n");
    let authoring = parse_v3_config_02_authoring(&authoring).unwrap();
    compile_v3_config_05_manifest(authoring).unwrap()
}

/// Build one pool whose providers all share the same priority, so the
/// request-derived deterministic sample is the only selection tiebreaker.
fn equal_priority_manifest(provider_ids: &[&str]) -> V3Config05ManifestPublished {
    let mut authoring = String::from(
        r#"
version = 3
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]
"#,
    );
    for id in provider_ids {
        authoring.push_str(&format!(
                r#"
[providers.{id}]
type = "responses"
base_url = "http://127.0.0.1:9/v1"
default_model = "gpt-test"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "ROUTECODEX_V3_PLAN_EXECUTION_TEST_KEY" }}] }}
[providers.{id}.models.gpt-test]
wire_name = "gpt-test"
capabilities = ["text"]
"#
            ));
    }
    authoring.push_str(
        r#"
[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [
"#,
    );
    for id in provider_ids {
        authoring.push_str(&format!(
                "  {{ kind = \"provider_model\", provider = \"{id}\", model = \"gpt-test\", key = \"key1\", priority = 1 }},\n",
            ));
    }
    authoring.push_str("]\n");
    let authoring = parse_v3_config_02_authoring(&authoring).unwrap();
    compile_v3_config_05_manifest(authoring).unwrap()
}

fn direct_policy() -> V3PlanExecutionModePolicy {
    V3PlanExecutionModePolicy::DirectEntry {
        entry_protocol: V3HubEntryProtocol::Responses,
        allowed_modes: vec!["direct".to_string(), "relay".to_string()],
    }
}

fn relay_policy() -> V3PlanExecutionModePolicy {
    V3PlanExecutionModePolicy::RelayOnly {
        entry_protocol: V3HubEntryProtocol::Responses,
    }
}

#[test]
fn direct_reselection_ignores_a_preferred_candidate_after_its_window_closes() {
    let mut manifest = multi_provider_manifest(&["windowed", "next"]);
    manifest
        .providers
        .get_mut("windowed")
        .unwrap()
        .models
        .get_mut("gpt-test")
        .unwrap()
        .availability = Some(
        routecodex_v3_config::V3ProviderModelAvailabilityAuthoringConfig {
            timezone: "UTC".into(),
            guard_minutes: 0,
            periods: vec![routecodex_v3_config::V3DailyTimeWindowAuthoringConfig {
                start: "00:00".into(),
                end: "00:01".into(),
            }],
        },
    );
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope =
        V3ProviderFailureSessionScope::new("test", "default", "window-reselection").unwrap();
    let request = json!({"model":"client-model", "input":"opaque"});
    let expanded = expanded_from_hit(&manifest, opaque_hit(&manifest, &request));
    let V3PlanExecutionOutcome::Selected { plan, .. } = run_v3_plan_execution_operator(
        request.clone(),
        manifest.clone(),
        V3PlanExecutionTargetSource::Expanded(expanded.clone()),
        scope.clone(),
        health.clone(),
        0,
        0,
        None,
        direct_policy(),
    )
    .unwrap() else {
        panic!("the initial target must be selected");
    };
    assert_eq!(plan.selected.candidate.provider_id, "windowed");
    let V3PlanExecutionOutcome::Selected { plan, .. } = run_v3_plan_execution_operator(
        request,
        manifest,
        V3PlanExecutionTargetSource::Expanded(expanded),
        scope,
        health,
        120_000,
        0,
        Some(plan.selected),
        direct_policy(),
    )
    .unwrap() else {
        panic!("the next eligible candidate must be selected");
    };
    assert_eq!(plan.selected.candidate.provider_id, "next");
}

fn opaque_hit(
    manifest: &V3Config05ManifestPublished,
    request: &Value,
) -> V3Router07OpaqueTargetHitOnce {
    crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
        manifest,
        "test",
        "responses",
        "/v1/responses",
        request,
        0,
    )
    .expect("opaque hit")
}

fn expanded_from_hit(
    manifest: &V3Config05ManifestPublished,
    hit: V3Router07OpaqueTargetHitOnce,
) -> V3Target09CandidateSetExpanded {
    expand_v3_relay_target_candidates_from_opaque_hit(manifest, hit, 0)
        .expect("expanded candidates")
}

#[test]
fn plan_execution_operator_selects_and_decides_mode_without_admission() {
    let manifest = test_manifest("r05_sdk_success");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "plan-execution")
        .expect("session scope");
    let hit = opaque_hit(
        &manifest,
        &json!({"model": "client-model", "input": "opaque"}),
    );
    let request = json!({"model": "client-model", "input": "opaque"});
    let now_ms = crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms()
        .expect("clock");
    let outcome = run_v3_plan_execution_operator(
        request.clone(),
        manifest,
        V3PlanExecutionTargetSource::OpaqueHit(hit),
        scope,
        health,
        now_ms,
        0,
        None,
        direct_policy(),
    )
    .expect("operator run");
    let V3PlanExecutionOutcome::Selected {
        execution_planned_request,
        plan,
    } = outcome
    else {
        panic!("expected selected plan");
    };
    assert_eq!(execution_planned_request, request);
    assert!(!plan.expanded.candidates.is_empty());
    assert!(plan.selected.candidate_count > 0);
    assert_eq!(plan.selected.candidate.provider_id, "r05_sdk_success");
    assert_eq!(plan.execution_mode, V3HubExecutionMode::Direct);
}

#[test]
fn immediate_selection_reaches_tenth_declared_candidate_direct() {
    immediate_selection_reaches_tenth_declared_candidate(
        direct_policy(),
        V3HubExecutionMode::Direct,
    );
}

#[test]
fn immediate_selection_reaches_tenth_declared_candidate_relay() {
    immediate_selection_reaches_tenth_declared_candidate(relay_policy(), V3HubExecutionMode::Relay);
}

fn immediate_selection_reaches_tenth_declared_candidate(
    mode_policy: V3PlanExecutionModePolicy,
    expected_mode: V3HubExecutionMode,
) {
    let provider_ids: Vec<String> = (1..=10)
        .map(|index| format!("e37891a_p{index:02}"))
        .collect();
    let provider_refs: Vec<&str> = provider_ids.iter().map(String::as_str).collect();
    let manifest = multi_provider_manifest(&provider_refs);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "ten-candidates").unwrap();
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit);
    assert_eq!(expanded.candidates.len(), 10);
    let now_ms = crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms()
        .expect("clock");
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
            .expect("control");
    for (index, expected) in provider_ids.iter().enumerate() {
        let outcome = run_v3_plan_execution_operator_with_selection_state(
            request.clone(),
            manifest.clone(),
            V3PlanExecutionTargetSource::Expanded(expanded.clone()),
            scope.clone(),
            health.clone(),
            None,
            Some(control.clone()),
            now_ms,
            0,
            None,
            mode_policy.clone(),
            false,
        )
        .unwrap_or_else(|error| {
            panic!("candidate {index} ({expected}) must be reachable: {error:?}")
        });
        let V3PlanExecutionOutcome::Selected { plan, .. } = outcome else {
            panic!("candidate {index} ({expected}) must be selected, not exhausted");
        };
        assert_eq!(
            &plan.selected.candidate.provider_id, expected,
            "declared candidate order must follow the pool priority order"
        );
        assert_eq!(plan.execution_mode, expected_mode);
        control.record_dispatched_provider_failure(&plan.selected.candidate.provider_id);
    }
}

#[test]
fn cooldown_only_exhaustion_returns_without_waiting_for_probes() {
    let provider_ids = ["e37891a_cool_a", "e37891a_cool_b", "e37891a_cool_c"];
    let manifest = multi_provider_manifest(&provider_ids);
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "cooled-exhaustion").unwrap();
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit);
    let now_ms = crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms()
        .expect("clock");
    let failure =
        routecodex_v3_provider_responses::V3ProviderFailureAction::recoverable("transport");
    for id in provider_ids {
        for _ in 0..routecodex_v3_config::internal::v3_internal_health_policy()
            .recoverable_streak_threshold
        {
            health
                .record_provider_key_failure_action(
                    id,
                    Some("key1"),
                    Some("gpt-test"),
                    &failure,
                    now_ms,
                )
                .expect("cooldown setup");
        }
    }
    let budget =
        crate::execution_control::V3AttemptBudget::from_manifest(&manifest, "test").unwrap();
    let selection = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async move {
            tokio::time::timeout(
                Duration::from_millis(500),
                run_v3_plan_execution_operator_with_probes(
                    budget,
                    request,
                    &manifest,
                    V3PlanExecutionTargetSource::Expanded(expanded),
                    &scope,
                    &health,
                    &BTreeSet::new(),
                    now_ms,
                    0,
                    true,
                    None,
                    direct_policy(),
                ),
            )
            .await
        });
    let selection = selection.expect(
        "cooldown-only exhaustion must return immediately instead of awaiting rescue probes",
    );
    assert!(
        matches!(
            selection,
            Ok((_, ref plan)) if plan.selected.selected_via_auto_cooldown_revival
        ),
        "cooldown-only auto-revival must revive immediately without waiting for probes"
    );
}

#[test]
fn held_preceding_probe_does_not_block_healthy_candidate_selection() {
    let mut manifest = test_manifest("r05_held_cooled");
    let mut healthy = manifest.providers["r05_held_cooled"].clone();
    healthy.id = "r05_healthy_sibling".to_string();
    manifest
        .providers
        .insert("r05_healthy_sibling".to_string(), healthy);
    let forwarder = manifest.forwarders.get_mut("responses").unwrap();
    let mut healthy_target = forwarder.targets[0].clone();
    healthy_target.provider = Some("r05_healthy_sibling".to_string());
    healthy_target.priority = Some(2);
    forwarder.targets.push(healthy_target);

    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope =
        V3ProviderFailureSessionScope::new("test", "default", "held-preceding-probe").unwrap();
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit);
    assert_eq!(expanded.candidates.len(), 2);
    let now_ms =
        crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms().unwrap();
    let failure =
        routecodex_v3_provider_responses::V3ProviderFailureAction::recoverable("transport");
    for _ in
        0..routecodex_v3_config::internal::v3_internal_health_policy().recoverable_streak_threshold
    {
        health
            .record_provider_key_failure_action(
                "r05_held_cooled",
                Some("key1"),
                Some("gpt-test"),
                &failure,
                now_ms,
            )
            .unwrap();
    }
    let trial_now_ms = now_ms
        + routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms;
    let trial_control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
            .unwrap();
    assert!(trial_control
        .acquire_business_recovery_trial(
            &health.store(),
            "r05_held_cooled",
            "default",
            "key1",
            "gpt-test",
            trial_now_ms,
        )
        .unwrap());
    let outcome = run_v3_plan_execution_operator(
        request,
        manifest,
        V3PlanExecutionTargetSource::Expanded(expanded),
        scope,
        health,
        trial_now_ms,
        0,
        None,
        direct_policy(),
    )
    .unwrap();
    let V3PlanExecutionOutcome::Selected { plan, .. } = outcome else {
        panic!("a held preceding trial must not replace the healthy candidate");
    };
    assert_eq!(plan.selected.candidate.provider_id, "r05_healthy_sibling");
    drop(trial_control);
}

#[test]
fn preferred_candidate_still_respects_request_local_exclusion_and_turn_limit() {
    let mut manifest = test_manifest("preferred_exclusion");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope =
        V3ProviderFailureSessionScope::new("test", "default", "preferred-exclusion").unwrap();
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit);
    let now_ms =
        crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms().unwrap();
    let first = run_v3_plan_execution_operator(
        request.clone(),
        manifest.clone(),
        V3PlanExecutionTargetSource::Expanded(expanded.clone()),
        scope.clone(),
        health.clone(),
        now_ms,
        0,
        None,
        direct_policy(),
    )
    .unwrap();
    let V3PlanExecutionOutcome::Selected { plan, .. } = first else {
        panic!("the first pass must select the only candidate");
    };
    let preferred = plan.selected.clone();
    drop(plan);
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "test")
            .expect("control");
    control.record_dispatched_provider_failure(&preferred.candidate.provider_id);
    let masked = run_v3_plan_execution_operator_with_selection_state(
        request.clone(),
        manifest.clone(),
        V3PlanExecutionTargetSource::Expanded(expanded.clone()),
        scope.clone(),
        health.clone(),
        None,
        Some(control),
        now_ms,
        0,
        Some(V3PreferredSelection::Fresh(preferred.clone())),
        direct_policy(),
        false,
    )
    .unwrap();
    assert!(
        matches!(masked, V3PlanExecutionOutcome::Exhausted { .. }),
        "an excluded preferred candidate must not be reselected"
    );

    // Also verify preferred candidate exceeding max_history_turns is rejected by
    // TargetCandidate via refresh_selected_dispatch without a post-selection filter.
    let mut turn_expanded = expanded;
    turn_expanded.route.estimated_history_turns = Some(5);
    manifest
        .providers
        .get_mut("preferred_exclusion")
        .unwrap()
        .models
        .get_mut("gpt-test")
        .unwrap()
        .exclude_at_estimated_turns = Some(std::num::NonZeroU64::new(2).unwrap());
    let turn_limited = run_v3_plan_execution_operator(
        request,
        manifest,
        V3PlanExecutionTargetSource::Expanded(turn_expanded),
        scope,
        health,
        now_ms,
        0,
        Some(preferred),
        direct_policy(),
    )
    .unwrap();
    assert!(
        matches!(turn_limited, V3PlanExecutionOutcome::Exhausted { .. }),
        "a preferred candidate exceeding max_history_turns must be rejected via TargetCandidate"
    );
}

#[test]
fn preplan_uses_the_request_derived_nonzero_selection_sample() {
    let manifest = equal_priority_manifest(&["r05_sample_a", "r05_sample_b"]);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "r05-preplan-sample")
        .expect("session scope");
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit.clone());
    let now_ms = crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms()
        .expect("clock");
    let deterministic_sample =
        crate::provider_failure_runtime_policy::v3_relay_provider_target_selection_sample(
            "r05-nonzero-sample",
        );
    assert_ne!(deterministic_sample, 0);
    let select = |sample| {
        select_v3_target_with_session_then_global(
            &V3TargetInterpreter::default(),
            expanded.clone(),
            &scope,
            &health.session_bound_availability(&scope),
            &health,
            None,
            now_ms,
            sample,
            None,
        )
        .expect("selection")
    };
    let zero = select(0).candidate.provider_id;
    let expected = select(deterministic_sample).candidate.provider_id;
    assert_ne!(expected, zero, "fixture must distinguish sample zero");
    let preplan = run_v3_plan_execution_preplan_operator(
        request,
        manifest,
        V3PlanExecutionTargetSource::OpaqueHit(hit),
        scope,
        health,
        now_ms,
        deterministic_sample,
        direct_policy(),
    )
    .unwrap_or_else(|stop| {
        panic!(
            "nonzero preplan failed: {}",
            match stop {
                V3PlanExecutionStop::Exhausted { .. } => "target exhaustion",
                V3PlanExecutionStop::Failed(_) => "execution failed",
                V3PlanExecutionStop::OperatorFault(_) => "operator fault",
            }
        )
    });
    assert_eq!(
        preplan.protocol_decision.target.candidate.provider_id,
        expected
    );
}

#[test]
fn typed_planning_failure_is_sdk_error_and_keeps_original_source() {
    let manifest = test_manifest("r05_sdk_failure");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "r05-sdk-failure").unwrap();
    let request = json!({"model": "client-model", "input": "opaque"});
    let hit = opaque_hit(&manifest, &request);
    let expanded = expanded_from_hit(&manifest, hit);
    let now_ms =
        crate::provider_failure_runtime_policy::v3_relay_provider_policy_now_epoch_ms().unwrap();
    let disallowed_policy = V3PlanExecutionModePolicy::DirectEntry {
        entry_protocol: V3HubEntryProtocol::Responses,
        allowed_modes: vec![],
    };
    let err01_before = crate::operation_runner::operators::err01_execution_count_for_test();
    let inspection = run_v3_plan_execution_operator(
        request.clone(),
        manifest.clone(),
        V3PlanExecutionTargetSource::Expanded(expanded.clone()),
        scope.clone(),
        health.clone(),
        now_ms,
        0,
        None,
        disallowed_policy.clone(),
    )
    .expect("typed planning failure must remain a typed outcome");
    assert_eq!(
        crate::operation_runner::operators::err01_execution_count_for_test() - err01_before,
        1,
        "a real protocol decision failure must execute Error01 once"
    );
    let V3PlanExecutionOutcome::Failed(source) = inspection else {
        panic!("typed planning failure must retain the original typed source");
    };
    let expected = build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Execution11ProtocolDecision",
        "protocol_same_execution_mode_not_allowed",
        "same protocol selected target requires direct or relay mode but neither is allowed",
    );
    assert_eq!(source, expected);
    let before_preplan = crate::operation_runner::operators::err01_execution_count_for_test();
    let preplan = run_v3_plan_execution_preplan_operator(
        request.clone(),
        manifest.clone(),
        V3PlanExecutionTargetSource::Expanded(expanded.clone()),
        scope.clone(),
        health.clone(),
        now_ms,
        0,
        disallowed_policy.clone(),
    );
    let Err(V3PlanExecutionStop::Failed(preplan_source)) = preplan else {
        panic!("preplanning must retain the original typed failure");
    };
    assert_eq!(preplan_source, expected);
    assert_eq!(
        crate::operation_runner::operators::err01_execution_count_for_test() - before_preplan,
        1,
    );
    let outcome = run_v3_plan_execution_operator(
        request,
        manifest,
        V3PlanExecutionTargetSource::Expanded(expanded),
        scope,
        health,
        now_ms,
        0,
        None,
        disallowed_policy,
    )
    .unwrap();
    let V3PlanExecutionOutcome::Failed(source) = outcome else {
        panic!("caller must receive the original typed failure");
    };
    assert_eq!(source, expected);
}

#[tokio::test]
async fn sticky_bound_slot_wait_stays_on_bound_when_released_and_spills_on_timeout() {
    use routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker;
    let tracker = V3InFlightTracker::process_shared();
    let queue_key = format!("sticky-wait-test-{}:k1", std::process::id());

    // Case A: bound slot releases before sticky deadline -> stays on bound provider.
    let control_hit = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let guard_hit = tracker.enter(&queue_key);
    let qk_release = queue_key.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        drop(guard_hit);
        let _ = qk_release;
    });
    let mut attempts_hit = 0usize;
    let outcome_hit: Result<&'static str, Option<V3SaturatedWaitPolicy>> =
        run_with_concurrency_wait_shell(
            Some(&control_hit),
            None,
            false,
            || {
                attempts_hit += 1;
                if !control_hit.allow_sticky_slot_wait() {
                    return Ok("spilled-to-tier1");
                }
                if tracker.in_flight(&queue_key) == 0 {
                    Ok("kept-bound")
                } else {
                    Err(Some(V3SaturatedWaitPolicy {
                        queue_key: queue_key.clone(),
                        acquire_timeout_ms: 80,
                        wait_until_slot: false,
                        sticky_slot_wait_ms: Some(80),
                    }))
                }
            },
            |err| err.clone(),
        )
        .await;
    assert_eq!(outcome_hit, Ok("kept-bound"));
    assert!(control_hit.allow_sticky_slot_wait());
    assert!(attempts_hit >= 2);

    // Case B: bound slot stays busy past sticky deadline -> expires and spills cleanly.
    let control_spill = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let _guard_hold = tracker.enter(&queue_key);
    let outcome_spill: Result<&'static str, Option<V3SaturatedWaitPolicy>> =
        run_with_concurrency_wait_shell(
            Some(&control_spill),
            None,
            false,
            || {
                if !control_spill.allow_sticky_slot_wait() {
                    return Ok("spilled-to-tier1");
                }
                if tracker.in_flight(&queue_key) == 0 {
                    Ok("kept-bound")
                } else {
                    Err(Some(V3SaturatedWaitPolicy {
                        queue_key: queue_key.clone(),
                        acquire_timeout_ms: 50,
                        wait_until_slot: false,
                        sticky_slot_wait_ms: Some(50),
                    }))
                }
            },
            |err| err.clone(),
        )
        .await;
    assert_eq!(outcome_spill, Ok("spilled-to-tier1"));
    assert!(!control_spill.allow_sticky_slot_wait());
}
