use super::*;
use crate::hub_v1::V3HubEntryProtocol;
use crate::operation_runner::plan_execution::{
    run_v3_plan_execution_operator_with_probes, V3PlanExecutionModePolicy,
    V3PlanExecutionTargetSource,
};
use serde_json::json;
use std::time::Duration;

fn set_provider_interface_base_url(
    manifest: &mut V3Config05ManifestPublished,
    provider_id: &str,
    interface_id: &str,
    base_url: String,
) {
    let provider = manifest
        .providers
        .get_mut(provider_id)
        .expect("provider fixture must exist");
    provider
        .interfaces
        .get_mut(interface_id)
        .expect("provider interface fixture must exist")
        .base_url = base_url;
    if interface_id == "default" {
        provider.base_url = provider
            .interfaces
            .get(interface_id)
            .expect("default interface fixture must exist")
            .base_url
            .clone();
    }
}

fn acquire_business_trial(
    _manifest: &V3Config05ManifestPublished,
    health: &V3ProviderFailureRuntimeHealth,
    provider_id: &str,
    auth_alias: &str,
    model_id: &str,
    now_ms: u64,
) -> crate::execution_control::V3RequestExecutionControl {
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    assert!(control
        .acquire_business_recovery_trial(
            &health.store,
            provider_id,
            "default",
            auth_alias,
            model_id,
            now_ms,
        )
        .expect("business recovery trial acquisition"));
    control
}

#[test]
fn request_local_provider_failure_excludes_only_failed_candidate() {
    let scope = "request_local_provider_exclusion";
    let mut manifest = global_pool_alive_manifest(scope);
    let primary = manifest.providers.get_mut("first").expect("first provider");
    let mut key2 = primary.auth.entries[0].clone();
    key2.alias = "key2".to_string();
    primary.auth.entries.push(key2);

    let group = manifest
        .route_groups
        .get_mut(scope)
        .expect("request-local provider exclusion group");
    for pool in group.pools.values_mut() {
        for target in &mut pool.targets {
            if target.provider.as_deref() == Some("first") {
                target.key = None;
                target.priority = Some(2);
            } else {
                target.priority = Some(1);
            }
        }
    }

    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let session = test_provider_failure_scope(scope, scope, "target-resolution-session")
        .expect("session scope");
    let expanded = build_v3_relay_target_candidates(&V3RelayProviderTargetResolutionInput {
        manifest: &manifest,
        server_id: scope,
        failure_session_scope: &session,
        entry_kind: "responses",
        endpoint_path: "/v1/responses",
        body: &json!({"model":"client-responses","input":"hello"}),
        provider_health: &health,
        now_ms: 1,
        deterministic_sample: 0,
    })
    .unwrap_or_else(|_| panic!("expanded"));
    let selected = select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded.clone(),
        &session,
        &health.session_bound_availability(&session),
        &health,
        None,
        1,
        0,
        None,
    )
    .expect("first provider must be selectable before failure");
    let failed_key = selected.candidate.auth_alias.clone();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_undispatched_identity_skip(selected.candidate.active_key_identity());

    let selected = select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded,
        &session,
        &health.session_bound_availability(&session),
        &health,
        Some(&control),
        1,
        0,
        None,
    )
    .expect("the sibling key must remain selectable");
    assert_eq!(selected.candidate.provider_id, "first");
    assert_ne!(selected.candidate.auth_alias, failed_key);
}

#[test]
fn request_local_exclusion_identity_preserves_sibling_interface() {
    // Request-local exclusion is keyed by the exact
    // provider:interface:auth:model identity, so skipping the default
    // interface must leave a sibling interface candidate selectable.
    let default_id = routecodex_v3_target::V3ActiveKeyIdentity {
        provider_id: "primary".to_string(),
        interface_id: "default".to_string(),
        auth_alias: "key1".to_string(),
        model_id: "gpt-test".to_string(),
    };
    let sibling_id = routecodex_v3_target::V3ActiveKeyIdentity {
        provider_id: "primary".to_string(),
        interface_id: "sibling".to_string(),
        auth_alias: "key1".to_string(),
        model_id: "gpt-test".to_string(),
    };
    assert_ne!(default_id, sibling_id);
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_undispatched_identity_skip(default_id);
    assert!(!control
        .undispatched_skipped_identities()
        .contains(&sibling_id));
}

#[tokio::test]
async fn later_tier_selection_skips_in_flight_rescue_probes_without_waiting() {
    let server_id = "later_tier_probe";
    let mut manifest = global_pool_alive_manifest(server_id);
    set_provider_interface_base_url(
        &mut manifest,
        "first",
        "default",
        "http://127.0.0.1:1/v1".to_string(),
    );
    let third_provider = manifest
        .providers
        .get("second")
        .expect("second provider")
        .clone();
    set_provider_interface_base_url(
        &mut manifest,
        "second",
        "default",
        "http://third.invalid/v1".to_string(),
    );
    manifest
        .providers
        .insert("third".to_string(), third_provider);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failure_session_scope =
        test_provider_failure_scope(server_id, server_id, "later-tier-session")
            .expect("failure session scope");
    let body = json!({"model":"client-responses","input":"hello"});
    let mut expanded =
        match build_v3_relay_target_candidates(&V3RelayProviderTargetResolutionInput {
            manifest: &manifest,
            server_id,
            failure_session_scope: &failure_session_scope,
            entry_kind: "responses",
            endpoint_path: "/v1/responses",
            body: &body,
            provider_health: &health,
            now_ms: 20_001,
            deterministic_sample: 0,
        }) {
            Ok(expanded) => expanded,
            Err(_) => panic!("expanded candidates"),
        };

    let first = expanded
        .candidates
        .iter_mut()
        .find(|candidate| candidate.provider_id == "first")
        .expect("first candidate");
    let initial_pool_id = expanded
        .route
        .target_plan
        .first()
        .expect("initial target plan")
        .pool_id
        .clone();
    first.pool_ids = vec![initial_pool_id];
    first.occurrences = first
        .pool_ids
        .iter()
        .enumerate()
        .map(
            |(plan_index, pool_id)| routecodex_v3_target::V3TargetOccurrence {
                pool_id: pool_id.clone(),
                tier_index: plan_index,
                plan_index,
            },
        )
        .collect();
    let second = expanded
        .candidates
        .iter_mut()
        .find(|candidate| candidate.provider_id == "second")
        .expect("second candidate");
    second.pool_ids = vec!["fallback".to_string()];
    second.occurrences = vec![routecodex_v3_target::V3TargetOccurrence {
        pool_id: "fallback".into(),
        tier_index: 1,
        plan_index: 1,
    }];
    let mut third = second.clone();
    third.provider_id = "third".to_string();
    third.pool_ids = vec!["emergency".to_string()];
    third.occurrences = vec![routecodex_v3_target::V3TargetOccurrence {
        pool_id: "emergency".into(),
        tier_index: 2,
        plan_index: 2,
    }];
    expanded.occurrence_candidates.push(third.clone());
    expanded.candidates.push(third);
    let target_kind = expanded
        .route
        .target_plan
        .first()
        .expect("initial target plan")
        .target_kind
        .clone();
    expanded.route.target_plan.push(
        routecodex_v3_virtual_router::V3Router07OpaqueTargetPlanEntry {
            tier_index: 1,
            pool_id: "fallback".to_string(),
            target_index: 0,
            target_kind: target_kind.clone(),
            target_id: None,
            interface: None,
            priority: 1,
            weight: 1,
            direct_provider_model: Some(("second".to_string(), "gpt-test".to_string())),
        },
    );
    expanded.route.target_plan.push(
        routecodex_v3_virtual_router::V3Router07OpaqueTargetPlanEntry {
            tier_index: 2,
            pool_id: "emergency".to_string(),
            target_index: 0,
            target_kind: target_kind.clone(),
            target_id: None,
            interface: None,
            priority: 1,
            weight: 1,
            direct_provider_model: Some(("third".to_string(), "gpt-test".to_string())),
        },
    );
    assert_eq!(
        V3TargetInterpreter::route_tier_index_for_candidate(
            &expanded.route,
            expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "first")
                .expect("first candidate"),
        ),
        0
    );
    assert_eq!(
        V3TargetInterpreter::route_tier_index_for_candidate(
            &expanded.route,
            expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "second")
                .expect("second candidate"),
        ),
        1
    );
    assert_eq!(
        V3TargetInterpreter::route_tier_index_for_candidate(
            &expanded.route,
            expanded
                .candidates
                .iter()
                .find(|candidate| candidate.provider_id == "third")
                .expect("third candidate"),
        ),
        2
    );

    let cool_action =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("preceding tier is cooled");
    for provider_id in ["first", "second"] {
        for _ in 0..5 {
            health
                .store
                .record_provider_failure_action(
                    provider_id,
                    "key1",
                    "gpt-test",
                    &cool_action,
                    20_000,
                )
                .expect("preceding candidate stage 1 cooldown");
        }
        for _ in 0..5 {
            health
                .store
                .record_provider_failure_action(
                    provider_id,
                    "key1",
                    "gpt-test",
                    &cool_action,
                    20_000
                        + routecodex_v3_config::internal::v3_internal_health_policy()
                            .tiered_stage1_cooldown_ms
                        + 1,
                )
                .expect("preceding candidate stage 2 cooldown");
        }
    }

    let ready_now = 20_000
        + routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
        + 1
        + routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms
        + 1;
    let first_trial =
        acquire_business_trial(&manifest, &health, "first", "key1", "gpt-test", ready_now);
    let second_trial =
        acquire_business_trial(&manifest, &health, "second", "key1", "gpt-test", ready_now);

    let direct = crate::provider_failure_runtime_policy::select_v3_target_with_session_then_global(
        &V3TargetInterpreter::default(),
        expanded.clone(),
        &failure_session_scope,
        &health.session_bound_availability(&failure_session_scope),
        &health,
        None,
        ready_now,
        0,
        None,
    )
    .expect("direct later-tier selection");
    assert_eq!(direct.candidate.provider_id, "third");
    let selection = tokio::time::timeout(
        Duration::from_millis(500),
        run_v3_plan_execution_operator_with_probes(
            crate::execution_control::V3AttemptBudget::process_default(),
            json!({"model":"client-responses","input":"hello"}),
            &manifest,
            V3PlanExecutionTargetSource::Expanded(expanded),
            &failure_session_scope,
            &health,
            &BTreeSet::new(),
            ready_now,
            0,
            true,
            None,
            V3PlanExecutionModePolicy::RelayOnly {
                entry_protocol: V3HubEntryProtocol::Responses,
            },
        ),
    )
    .await
    .expect("preceding-tier trial must not hang");
    let Ok((_execution_planned_request, plan)) = selection else {
        panic!("a later tier must remain selectable while prior trials are in flight");
    };
    assert_eq!(plan.selected.candidate.provider_id, "third");
    for (provider_id, trial) in [("first", first_trial), ("second", second_trial)] {
        trial
            .settle_business_recovery_failure(
                provider_id,
                "default",
                "key1",
                "gpt-test",
                ready_now,
                true,
            )
            .expect("settle pre-existing business recovery trial");
        assert!(
            !health
                .store
                .availability(provider_id, Some("key1"), Some("gpt-test"), ready_now)
                .available,
            "skipping a trial in flight must preserve the preceding candidate cooldown"
        );
    }
}

#[tokio::test]
async fn later_tier_selection_does_not_wait_for_probe_transport_admission() {
    let server_id = "later_tier_probe_transport_busy";
    let first_provider = "later_tier_busy_first";
    let mut manifest =
        global_pool_alive_manifest_with_provider_names(server_id, None, first_provider, "second");
    set_provider_interface_base_url(
        &mut manifest,
        first_provider,
        "default",
        "http://127.0.0.1:1/v1".to_string(),
    );
    manifest
        .providers
        .get_mut(first_provider)
        .expect("first provider")
        .concurrency = Some(routecodex_v3_config::V3ProviderConcurrencyAuthoringConfig {
        max_in_flight: 1,
        acquire_timeout_ms: 60_000,
        stale_lease_ms: 300_000,
        wait_until_slot: false,
        backoff_ladder_ms: None,
    });
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failure_session_scope = test_provider_failure_scope(
        server_id,
        server_id,
        "later-tier-probe-transport-busy-session",
    )
    .expect("failure session scope");
    let body = json!({"model":"client-responses","input":"hello"});
    let mut expanded =
        match build_v3_relay_target_candidates(&V3RelayProviderTargetResolutionInput {
            manifest: &manifest,
            server_id,
            failure_session_scope: &failure_session_scope,
            entry_kind: "responses",
            endpoint_path: "/v1/responses",
            body: &body,
            provider_health: &health,
            now_ms: 20_001,
            deterministic_sample: 0,
        }) {
            Ok(expanded) => expanded,
            Err(_) => panic!("expanded candidates"),
        };
    let first = expanded
        .candidates
        .iter_mut()
        .find(|candidate| candidate.provider_id == first_provider)
        .expect("first candidate");
    let initial_pool_id = expanded
        .route
        .target_plan
        .first()
        .expect("initial target plan")
        .pool_id
        .clone();
    first.pool_ids = vec![initial_pool_id];
    let second = expanded
        .candidates
        .iter_mut()
        .find(|candidate| candidate.provider_id == "second")
        .expect("second candidate");
    second.pool_ids = vec!["fallback".to_string()];
    let target_kind = expanded
        .route
        .target_plan
        .first()
        .expect("initial target plan")
        .target_kind
        .clone();
    expanded.route.target_plan.push(
        routecodex_v3_virtual_router::V3Router07OpaqueTargetPlanEntry {
            tier_index: 1,
            pool_id: "fallback".to_string(),
            target_index: 0,
            target_kind,
            target_id: None,
            interface: None,
            priority: 1,
            weight: 1,
            direct_provider_model: Some(("second".to_string(), "gpt-test".to_string())),
        },
    );
    let cool_action =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("preceding tier is cooled");
    for _ in 0..10 {
        health
            .store
            .record_provider_failure_action(
                &first_provider,
                "key1",
                "gpt-test",
                &cool_action,
                20_000,
            )
            .expect("first provider cooldown");
    }

    let first_key = format!("{first_provider}:key1");
    let _active_in_flight =
        routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared()
            .enter(&first_key);

    let selection = tokio::time::timeout(
        Duration::from_millis(500),
        run_v3_plan_execution_operator_with_probes(
            crate::execution_control::V3AttemptBudget::process_default(),
            json!({"model":"client-responses","input":"hello"}),
            &manifest,
            V3PlanExecutionTargetSource::Expanded(expanded),
            &failure_session_scope,
            &health,
            &BTreeSet::new(),
            20_001,
            0,
            true,
            None,
            V3PlanExecutionModePolicy::RelayOnly {
                entry_protocol: V3HubEntryProtocol::Responses,
            },
        ),
    )
    .await
    .expect("a busy probe transport must not block later-tier selection");
    let Ok((_execution_planned_request, plan)) = selection else {
        panic!("the available later tier must remain selectable");
    };
    assert_eq!(plan.selected.candidate.provider_id, "second");
    assert!(
        !health
            .store
            .availability(first_provider, Some("key1"), Some("gpt-test"), 20_001)
            .available,
        "skipping a capacity-blocked probe must preserve provider cooldown"
    );
}
