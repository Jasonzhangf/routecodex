use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};

fn session(session_id: &str) -> V3ProviderFailureSessionScope {
    V3ProviderFailureSessionScope::new("server-a", "group-a", session_id).unwrap()
}

fn probe_stored_snapshot(
    store: &V3ProviderHealthStore,
    permit: &V3ProviderHealthProbePermit,
) -> (String, String) {
    let state = store.state.read().unwrap();
    let key = provider_cooldown_probe_key_for_interface(
        permit.provider_id(),
        permit.interface_id(),
        permit.auth_alias(),
        permit.model_id(),
    );
    let mut probe = state.provider_cooldown_probes[&key].clone();
    probe.active_probe = None;
    (
        format!("{probe:?}"),
        format!("{:?}", state.adaptive_history.get(&key)),
    )
}

fn finish_owned_probe(
    store: &V3ProviderHealthStore,
    permit: &V3ProviderHealthProbePermit,
    outcome: &str,
    now_ms: u64,
) {
    match outcome {
        "cancel" => store.cancel_provider_cooldown_probe(permit).unwrap(),
        "success" => {
            let settled = store
                .complete_provider_business_recovery_success_with_permit(permit, now_ms)
                .unwrap();
            if !settled {
                store.cancel_provider_cooldown_probe(permit).unwrap();
            }
        }
        "failure" => store
            .complete_provider_cooldown_probe_failure_with_permit(permit, now_ms)
            .unwrap(),
        _ => unreachable!(),
    }
}

fn acquire_business_trial(
    store: &V3ProviderHealthStore,
    provider_id: &str,
    interface_id: &str,
    auth_alias: Option<&str>,
    model_id: Option<&str>,
    now_ms: u64,
) -> Option<V3ProviderHealthProbePermit> {
    match store
        .acquire_provider_business_recovery_trial_for_interface(
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            now_ms,
        )
        .unwrap()
    {
        crate::key_health::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) => Some(permit),
        _ => None,
    }
}

fn cool_exact_identity(
    store: &V3ProviderHealthStore,
    provider_id: &str,
    interface_id: &str,
    auth_alias: &str,
    model_id: &str,
    now_ms: u64,
) {
    let action = V3ProviderFailureAction::recoverable("transport");
    for offset in 0..5 {
        store
            .record_provider_failure_action_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                &action,
                now_ms + offset,
            )
            .unwrap();
    }
    let stage2_start = now_ms + 1_800_005;
    for offset in 0..5 {
        store
            .record_provider_failure_action_for_interface(
                provider_id,
                interface_id,
                auth_alias,
                model_id,
                &action,
                stage2_start + offset,
            )
            .unwrap();
    }
}

fn record_shared_failure(
    store: &V3ProviderHealthStore,
    session_id: &str,
    now_ms: u64,
) -> V3ProviderFailureRecord {
    store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session(session_id),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("controlled failure"),
            None,
            now_ms,
            None,
        )
        .unwrap()
}

#[test]
fn old_probe_outcomes_release_only_their_owner_and_preserve_stored_health() {
    for outcome in ["cancel", "success", "failure"] {
        let store = V3ProviderHealthStore::default();
        cool_exact_identity(&store, "p", "alternate", "k", "m", 100);
        let a = acquire_business_trial(&store, "p", "alternate", Some("k"), Some("m"), 5_400_109)
            .unwrap();
        assert!(store
            .remove_cooldown_entry_for_interface("p", "alternate", Some("k"), Some("m"), "probe")
            .unwrap());
        cool_exact_identity(&store, "p", "alternate", "k", "m", 200);
        assert!(
            acquire_business_trial(&store, "p", "alternate", Some("k"), Some("m"), 5_400_200)
                .is_none()
        );
        let before = probe_stored_snapshot(&store, &a);
        finish_owned_probe(&store, &a, outcome, 5_400_300);
        assert_eq!(
            before,
            probe_stored_snapshot(&store, &a),
            "{outcome} changed stored health/schedule"
        );
        let state = store.state.read().unwrap();
        let key = provider_cooldown_probe_key_for_interface("p", "alternate", Some("k"), Some("m"));
        let probe = &state.provider_cooldown_probes[&key];
        assert!(
            probe.active_probe.is_none(),
            "{outcome} left ownerless probing"
        );
        let due = probe.blocked_until_ms.unwrap();
        drop(state);
        assert!(
            acquire_business_trial(&store, "p", "alternate", Some("k"), Some("m"), due - 1)
                .is_none()
        );
        let b =
            acquire_business_trial(&store, "p", "alternate", Some("k"), Some("m"), due).unwrap();
        assert_ne!(a.acquisition_id, b.acquisition_id);
        store.cancel_provider_cooldown_probe(&b).unwrap();
    }
}

#[test]
fn late_probe_outcomes_cannot_release_replacement_or_sibling_owners() {
    for outcome in ["cancel", "success", "failure"] {
        let store = V3ProviderHealthStore::default();
        let mut siblings = Vec::new();
        for (p, i, k, m) in [
            ("p", "alternate", "k", "m"),
            ("p", "default", "k", "m"),
            ("p", "alternate", "sibling", "m"),
            ("p", "alternate", "k", "sibling"),
            ("sibling", "alternate", "k", "m"),
        ] {
            cool_exact_identity(&store, p, i, k, m, 100);
            siblings
                .push(acquire_business_trial(&store, p, i, Some(k), Some(m), 5_400_109).unwrap());
        }
        let a = siblings.remove(0);
        store.cancel_provider_cooldown_probe(&a).unwrap();
        let b = acquire_business_trial(&store, "p", "alternate", Some("k"), Some("m"), 5_400_109)
            .unwrap();
        assert_eq!(a.expected_generation(), b.expected_generation());
        assert_ne!(a.acquisition_id, b.acquisition_id);
        siblings.push(b);
        let snapshots: Vec<_> = siblings
            .iter()
            .map(|p| probe_stored_snapshot(&store, p))
            .collect();
        finish_owned_probe(&store, &a, outcome, 5_400_300);
        for (permit, snapshot) in siblings.iter().zip(snapshots) {
            assert_eq!(probe_stored_snapshot(&store, permit), snapshot);
            let state = store.state.read().unwrap();
            let key = provider_cooldown_probe_key_for_interface(
                permit.provider_id(),
                permit.interface_id(),
                permit.auth_alias(),
                permit.model_id(),
            );
            assert_eq!(
                state.provider_cooldown_probes[&key].active_probe,
                Some(permit.acquisition_id)
            );
            drop(state);
            store.cancel_provider_cooldown_probe(permit).unwrap();
        }
    }
}

#[test]
fn probe_acquisition_exhaustion_is_explicit_without_reusing_the_last_number() {
    use crate::key_health::V3ProbeAcquisitionId;
    use std::sync::atomic::{AtomicU64, Ordering};
    let sequence = AtomicU64::new(u64::MAX - 1);
    assert_eq!(
        V3ProbeAcquisitionId::next_number(&sequence).unwrap(),
        u64::MAX
    );
    for _ in 0..2 {
        assert!(matches!(
            V3ProbeAcquisitionId::next_number(&sequence),
            Err(V3ProviderHealthError::ProbeAcquisitionExhausted)
        ));
        assert_eq!(sequence.load(Ordering::Relaxed), u64::MAX);
    }
}

#[test]
fn probe_acquisition_is_not_reused_after_cooldown_removal() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "p", "default", "k", "m", 100);
    let a =
        acquire_business_trial(&store, "p", "default", Some("k"), Some("m"), 5_400_109).unwrap();
    // Explicit administrative removal has its declared scope; it is not an
    // acquired-probe completion. Reinsert the same identity while A still exists.
    store
        .remove_cooldown_entry_for_interface("p", "default", Some("k"), Some("m"), "probe")
        .unwrap();
    cool_exact_identity(&store, "p", "default", "k", "m", 5_400_200);
    let b =
        acquire_business_trial(&store, "p", "default", Some("k"), Some("m"), 10_800_209).unwrap();
    assert_ne!(a.acquisition_id, b.acquisition_id);
    for outcome in ["cancel", "success", "failure"] {
        finish_owned_probe(&store, &a, outcome, 10_800_300);
        assert!(
            acquire_business_trial(&store, "p", "default", Some("k"), Some("m"), 10_800_300)
                .is_none()
        );
    }
    store.cancel_provider_cooldown_probe(&b).unwrap();
}

#[test]
fn manifest_disabled_provider_is_projected_as_unavailable_by_provider_owner() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.disabled]
enabled = false
type = "responses"
base_url = "http://disabled.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k", env = "KEY" }] }
[providers.disabled.models.m]
[providers.enabled]
type = "responses"
base_url = "http://enabled.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k", env = "KEY" }] }
[providers.enabled.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "enabled", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let availability = V3ProviderAvailabilityRegistry::from_manifest(&manifest);
    assert!(
        !availability
            .availability("disabled", Some("k"), Some("m"), 0)
            .available
    );
    assert!(
        availability
            .availability("enabled", Some("k"), Some("m"), 0)
            .available
    );
}

#[test]
fn ten_failures_cool_the_same_provider_key_across_sessions() {
    let store = V3ProviderHealthStore::default();
    for index in 0..5 {
        let record = record_shared_failure(
            &store,
            if index % 2 == 0 {
                "session-a"
            } else {
                "session-b"
            },
            100 + index,
        );
        assert_eq!(record.failure_count, index as u32 + 1);
        assert_eq!(
            record.state,
            if index == 4 { "cooldown" } else { "healthy" }
        );
        if index == 4 {
            assert_eq!(record.cooldown_until_ms, Some(1_800_104));
        }
    }
    assert!(
        !store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                103,
            )
            .available
    );
    assert!(
        !store
            .availability_for_session(
                &session("session-b"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                103,
            )
            .available
    );
}

#[test]
fn operator_can_remove_exact_identity_cooldown_and_probe_state() {
    let store = V3ProviderHealthStore::default();
    for index in 0..10 {
        record_shared_failure(
            &store,
            if index % 2 == 0 {
                "session-a"
            } else {
                "session-b"
            },
            100 + index,
        );
    }
    assert!(store
        .cooldown_entries(103)
        .iter()
        .any(|entry| entry.kind == "probe" && entry.model_id.as_deref() == Some("gpt-5.5")));
    assert!(store
        .remove_cooldown_entry("provider-a", Some("key-a"), Some("gpt-5.5"), "probe")
        .unwrap());
    assert!(!store
        .cooldown_entries(103)
        .iter()
        .any(|entry| entry.kind == "probe" && entry.model_id.as_deref() == Some("gpt-5.5")));
    assert!(
        store
            .availability("provider-a", Some("key-a"), Some("gpt-5.5"), 103)
            .available
    );
    let next = record_shared_failure(&store, "session-a", 104);
    assert_eq!(next.failure_count, 1);
    assert_eq!(next.state, "healthy");
    assert_eq!(next.cooldown_until_ms, None);
}

#[test]
fn session_cooldown_projection_preserves_interface_identity() {
    let store = V3ProviderHealthStore::default();
    let policy = V3ProviderFailurePolicy {
        failure_threshold: 1,
        cooldown_ms: 60_000,
        probe_interval_ms: 5_000,
        max_probe_interval_ms: None,
        long_probe_backoff: false,
        until_restart: false,
        advisory_probe: false,
        cooldown_scope: V3ProviderFailureCooldownScope::Session,
    };
    store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-a"),
            "provider-a",
            "chat",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("controlled failure"),
            None,
            100,
            Some(policy),
        )
        .unwrap();

    let entry = store
        .cooldown_entries(100)
        .into_iter()
        .find(|entry| entry.kind == "session")
        .expect("session cooldown must be projected");
    assert_eq!(entry.provider_id, "provider-a");
    assert_eq!(entry.interface_id, "chat");
    assert_eq!(entry.auth_alias.as_deref(), Some("key-a"));
    assert_eq!(entry.model_id.as_deref(), Some("gpt-5.5"));
}

#[test]
fn failures_in_other_session_share_provider_key_cooldown() {
    let store = V3ProviderHealthStore::default();
    let first = store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-a"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("controlled failure"),
            None,
            100,
            None,
        )
        .unwrap();
    assert_eq!(first.state, "healthy");
    assert_eq!(first.failure_count, 1);
    let repeated = store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-b"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("controlled failure"),
            None,
            101,
            None,
        )
        .unwrap();
    assert_eq!(repeated.state, "healthy");
    assert_eq!(repeated.failure_count, 2);
    for (key, available) in [("key-a", true), ("key-b", true)] {
        assert_eq!(
            store
                .availability_for_session(
                    &session("session-b"),
                    "provider-a",
                    Some(key),
                    Some("gpt-5.5"),
                    105,
                )
                .available,
            available
        );
    }
}

#[test]
fn provider_key_model_policy_isolates_models_across_sessions() {
    let store = V3ProviderHealthStore::default();
    let policy = V3ProviderFailurePolicy {
        cooldown_scope: V3ProviderFailureCooldownScope::ProviderKeyModel,
        ..Default::default()
    };
    let first = store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-a"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("HTTP_401"),
            None,
            100,
            Some(policy),
        )
        .unwrap();
    assert_eq!(first.failure_count, 1);
    let second = store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-b"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("HTTP_401"),
            None,
            101,
            Some(policy),
        )
        .unwrap();
    assert_eq!(second.state, "healthy");
    assert_eq!(second.cooldown_until_ms, None);
    for now_ms in 102..105 {
        let r = store
            .record_provider_failure_in_session_with_policy_for_interface(
                &session(if now_ms % 2 == 0 {
                    "session-a"
                } else {
                    "session-b"
                }),
                "provider-a",
                "default",
                Some("key-a"),
                Some("gpt-5.5"),
                Some("HTTP_401"),
                None,
                now_ms,
                Some(policy),
            )
            .unwrap();
        if now_ms == 104 {
            assert_eq!(r.state, "cooldown");
            assert_eq!(r.cooldown_until_ms, Some(1_800_104));
        }
    }
    for now_ms in 1_800_105..1_800_109 {
        store
            .record_provider_failure_in_session_with_policy_for_interface(
                &session(if now_ms % 2 == 0 {
                    "session-a"
                } else {
                    "session-b"
                }),
                "provider-a",
                "default",
                Some("key-a"),
                Some("gpt-5.5"),
                Some("HTTP_401"),
                None,
                now_ms,
                Some(policy),
            )
            .unwrap();
    }
    let stage2_fifth = store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-b"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("HTTP_401"),
            None,
            1_800_109,
            Some(policy),
        )
        .unwrap();
    assert_eq!(stage2_fifth.state, "cooldown");
    assert_eq!(stage2_fifth.cooldown_until_ms, Some(5_400_109));
    assert_eq!(
        store.provider_cooldown_probe_keys_due(1_805_109).unwrap(),
        vec![(
            "provider-a".to_string(),
            Some("key-a".to_string()),
            Some("gpt-5.5".to_string()),
        )]
    );
    assert_eq!(
        store
            .provider_cooldown_probe_next_deadline_ms("provider-a", Some("key-a"), Some("gpt-5.5"),)
            .unwrap(),
        Some(1_805_109),
        "a model candidate must resolve the auth-key probe deadline"
    );
    assert!(
        acquire_business_trial(
            &store,
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            1_805_109
        )
        .is_none(),
        "business trial must remain contended before the one-hour minimum"
    );
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .expect("an expired exact identity cooldown must yield a business trial");
    assert_eq!(permit.auth_alias(), Some("key-a"));
    assert_eq!(
        permit.model_id(),
        Some("gpt-5.5"),
        "the exact identity probe permit must retain the model dimension"
    );
    assert_eq!(
        store
            .provider_cooldown_probe_next_deadline_ms("provider-a", Some("key-a"), Some("gpt-5.5"),)
            .unwrap(),
        None,
        "an in-flight probe must not expose its expired due time as a retry deadline"
    );
    store
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 5_400_109)
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                102,
            )
            .available
    );
    assert!(
        store
            .availability_for_session(
                &session("session-c"),
                "provider-a",
                Some("key-a"),
                Some("other-model"),
                102,
            )
            .available,
        "provider+key+model identity must not block another model"
    );
    assert!(
        store
            .availability_for_session(
                &session("session-c"),
                "provider-a",
                Some("key-b"),
                Some("gpt-5.5"),
                102,
            )
            .available
    );
    store
        .record_provider_key_success("provider-a", "key-a", "other-model", 103)
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                104,
            )
            .available,
        "a sibling success must not reset the exact identity cooldown"
    );
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_410_109,
    )
    .expect("a failed trial schedules the next exact-identity attempt");
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit, 5_410_109)
        .unwrap());
    assert!(
        store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                5_410_109,
            )
            .available
    );
}

#[tokio::test]
async fn success_in_any_session_publishes_availability_change_for_waiters() {
    let store = V3ProviderHealthStore::default();
    store
        .record_provider_failure_in_session_with_policy_for_interface(
            &session("session-a"),
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            Some("controlled failure"),
            None,
            100,
            None,
        )
        .unwrap();
    let observed_generation = store.availability_generation();
    store
        .record_provider_success_in_session(
            &session("session-b"),
            "provider-a",
            Some("key-a"),
            Some("gpt-5.5"),
            101,
        )
        .unwrap();
    let changed = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        store.wait_for_availability_change(observed_generation),
    )
    .await
    .expect("session success must wake anyone waiting for availability change")
    .expect("availability watch must remain live");
    assert_ne!(
        changed, observed_generation,
        "success in any session must publish a new availability generation"
    );
}

#[test]
fn success_in_any_session_recovers_non_expired_manual_cooldown_or_keeps_business_cooldown_until_trial(
) {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    // An ordinary unowned session success does not clear a committed one-hour
    // cooldown before expiry; only the owned BusinessRecovery trial does.
    store
        .record_provider_success_in_session(
            &session("session-a"),
            "provider-a",
            Some("key-a"),
            Some("gpt-5.5"),
            1_800_110,
        )
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                1_800_110,
            )
            .available,
        "an unowned session success must preserve the committed cooldown"
    );
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .unwrap();
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit, 5_400_109)
        .unwrap());
    assert!(
        store
            .availability_for_session(
                &session("session-a"),
                "provider-a",
                Some("key-a"),
                Some("gpt-5.5"),
                5_400_109,
            )
            .available,
        "owned business trial success must recover provider cooldown"
    );
    assert_eq!(
        store
            .provider_cooldown_probe_next_deadline_ms("provider-a", Some("key-a"), Some("gpt-5.5"),)
            .unwrap(),
        None
    );
}

#[test]
fn cooldown_probe_pending_scope_is_projected_once_for_exact_and_auth_key_probes() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    store
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new("provider-a", Some("key-a"), None),
            "default",
            "auth_key",
            900_000,
            100,
        )
        .unwrap();

    let projection = store.availability_for_session(
        &session("session-a"),
        "provider-a",
        Some("key-a"),
        Some("gpt-5.5"),
        101,
    );
    assert_eq!(
        projection
            .blocked_scopes
            .iter()
            .filter(|scope| scope.as_str() == "provider_cooldown_probe_pending")
            .count(),
        1
    );
}

#[test]
fn cancelled_probe_releases_single_flight_for_the_same_generation() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .expect("blocked provider must acquire one trial");
    store.cancel_provider_cooldown_probe(&permit).unwrap();
    assert!(
        acquire_business_trial(
            &store,
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            5_400_109,
        )
        .is_some(),
        "cancellation must release the single-flight permit"
    );
}

#[tokio::test]
async fn cancelled_probe_wakes_cooldown_exhaustion_waiter() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .expect("blocked provider must acquire one trial");

    let observed_generation = store.availability_generation();
    let wait = store.wait_for_availability_change(observed_generation);
    tokio::pin!(wait);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(5), &mut wait)
            .await
            .is_err()
    );

    store.cancel_provider_cooldown_probe(&permit).unwrap();

    let next_generation = tokio::time::timeout(std::time::Duration::from_millis(100), &mut wait)
        .await
        .expect("probe cancellation must wake exhaustion rescue so it can reselect")
        .expect("availability-change notification must remain readable");
    assert_ne!(next_generation, observed_generation);
}

#[test]
fn stale_probe_cancellation_cannot_release_a_replacement_owner() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    let permit = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .expect("blocked provider must acquire one trial");
    store.cancel_provider_cooldown_probe(&permit).unwrap();
    let replacement = acquire_business_trial(
        &store,
        "provider-a",
        "default",
        Some("key-a"),
        Some("gpt-5.5"),
        5_400_109,
    )
    .unwrap();
    assert_eq!(
        permit.expected_generation(),
        replacement.expected_generation()
    );
    store.cancel_provider_cooldown_probe(&permit).unwrap();
    assert!(
        acquire_business_trial(
            &store,
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            5_400_109,
        )
        .is_none(),
        "stale cancellation must not release a replacement probe at the same health generation"
    );
}

#[test]
fn cooldown_reupsert_preserves_in_flight_probe_single_flight() {
    let store = V3ProviderHealthStore::default();
    cool_exact_identity(&store, "provider-a", "default", "key-a", "gpt-5.5", 100);
    assert!(store
        .provider_cooldown_probe_keys_due(1_805_109)
        .unwrap()
        .contains(&(
            "provider-a".to_string(),
            Some("key-a".to_string()),
            Some("gpt-5.5".to_string())
        )));
    assert!(
        acquire_business_trial(
            &store,
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            5_400_109,
        )
        .is_some(),
        "trial must be acquirable once"
    );
    // 探针在途时并发失败 re-upsert：不得清掉 in-flight 单飞锁。
    store
        .record_provider_failure_action_for_interface(
            "provider-a",
            "default",
            "key-a",
            "gpt-5.5",
            &V3ProviderFailureAction::recoverable("concurrent failure"),
            5_400_200,
        )
        .unwrap();
    assert!(
        !store
            .provider_cooldown_probe_keys_due(5_400_200 + 5_000 + 1)
            .unwrap()
            .contains(&(
                "provider-a".to_string(),
                Some("key-a".to_string()),
                Some("gpt-5.5".to_string())
            )),
        "in-flight probe must not be re-enqueued by re-upsert"
    );
    assert!(
        acquire_business_trial(
            &store,
            "provider-a",
            "default",
            Some("key-a"),
            Some("gpt-5.5"),
            7_200_200,
        )
        .is_none(),
        "second concurrent probe acquisition must be denied"
    );
}

#[test]
fn failure_count_is_provider_key_scoped_for_default_policy() {
    let store = V3ProviderHealthStore::default();
    for index in 0..5 {
        let session_id = if index % 2 == 0 {
            "session-a"
        } else {
            "session-b"
        };
        let record = store
            .record_provider_failure_in_session_with_policy_for_interface(
                &session(session_id),
                "provider-a",
                "default",
                Some("key-a"),
                Some("gpt-5.5"),
                None,
                None,
                100,
                None,
            )
            .unwrap();
        assert_eq!(
            record.state,
            if index == 4 { "cooldown" } else { "healthy" }
        );
        assert_eq!(record.failure_count, index as u32 + 1);
    }
    for (key, available) in [("key-a", false), ("key-b", true)] {
        assert_eq!(
            store
                .availability_for_session(
                    &session("session-a"),
                    "provider-a",
                    Some(key),
                    Some("gpt-5.5"),
                    101,
                )
                .available,
            available
        );
    }
}

#[test]
fn real_success_resets_pre_cooldown_failure_window_for_declared_policy() {
    for cooldown_scope in [
        V3ProviderFailureCooldownScope::Session,
        V3ProviderFailureCooldownScope::ProviderKeyModel,
    ] {
        let store = V3ProviderHealthStore::default();
        let scope = session("success-reset");
        let policy = V3ProviderFailurePolicy {
            cooldown_scope,
            ..Default::default()
        };
        let record = |now| {
            store
                .record_provider_failure_in_session_with_policy_for_interface(
                    &scope,
                    "provider-a",
                    "default",
                    Some("key-a"),
                    Some("model-a"),
                    Some("real failure"),
                    None,
                    now,
                    Some(policy),
                )
                .unwrap()
        };
        assert_eq!(record(100).failure_count, 1);
        assert_eq!(record(101).failure_count, 2);
        store
            .record_provider_success_in_session(
                &scope,
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                102,
            )
            .unwrap();
        let after_success = record(103);
        assert_eq!(
            after_success.failure_count, 1,
            "real success must break a consecutive failure window"
        );
        assert_eq!(after_success.state, "healthy");
        assert_eq!(record(104).state, "healthy");
        for now in 105..108 {
            let record = record(now);
            assert_eq!(
                record.state,
                if now == 107 { "cooldown" } else { "healthy" }
            );
        }
    }
}

#[test]
fn neutral_failure_action_preserves_real_success_streak_and_score() {
    let store = V3ProviderHealthStore::default();
    let before = store
        .record_provider_key_success("p", "k", "m", 100)
        .unwrap();
    let mut action = V3ProviderFailureAction::recoverable("local_response_codec_failure");
    action.recovery = V3ProviderRecoveryKind::NotProviderHealth;
    action.scope = V3ProviderHealthScope::None;
    let after = store
        .record_provider_failure_action("p", "k", "m", &action, 101)
        .unwrap();
    assert_eq!(
        before, after,
        "a typed local failure must not mutate provider health"
    );
}

#[test]
fn session_failure_table_mutation_controls_behavior_and_conflict_preserves_state() {
    let policy = V3ProviderFailurePolicy {
        failure_threshold: 2,
        until_restart: false,
        cooldown_scope: V3ProviderFailureCooldownScope::Session,
        ..Default::default()
    };
    let scope_a = V3ProviderFailureSessionScope::new("srv-a", "grp-a", "sess-a").unwrap();
    let scope_diff_session =
        V3ProviderFailureSessionScope::new("srv-a", "grp-a", "sess-b").unwrap();
    let scope_diff_server = V3ProviderFailureSessionScope::new("srv-b", "grp-a", "sess-a").unwrap();
    let scope_diff_group = V3ProviderFailureSessionScope::new("srv-a", "grp-b", "sess-a").unwrap();

    // Baseline SESSION_FAILURE_RULES: 1st failure stays healthy, 2nd enters timed cooldown,
    // and different server/group/session/identity scopes remain strictly isolated.
    let store = V3ProviderHealthStore::default();
    let first = store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_000,
            None,
            Some(policy),
            SESSION_FAILURE_RULES,
        )
        .unwrap();
    assert_eq!(first.state, "healthy");
    assert!(first.cooldown_until_ms.is_none());
    let second = store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_001,
            None,
            Some(policy),
            SESSION_FAILURE_RULES,
        )
        .unwrap();
    assert_eq!(second.state, "cooldown");
    assert!(second.cooldown_until_ms.is_some());
    assert!(
        !store
            .availability_for_session(&scope_a, "p", Some("k"), Some("m"), 1_002)
            .available
    );
    for (other_scope, other_key, other_model) in [
        (&scope_diff_session, "k", "m"),
        (&scope_diff_server, "k", "m"),
        (&scope_diff_group, "k", "m"),
        (&scope_a, "k2", "m"),
        (&scope_a, "k", "m2"),
    ] {
        assert!(
            store
                .availability_for_session(
                    other_scope,
                    "p",
                    Some(other_key),
                    Some(other_model),
                    1_002
                )
                .available
        );
    }

    // Mutating a single row in SESSION_FAILURE_RULES changes behavior on the same input.
    let mut mutated_rules = SESSION_FAILURE_RULES.to_vec();
    mutated_rules[1].2 = SessionFailureAction::EnterUntilRestartCooldown;
    let mutated_store = V3ProviderHealthStore::default();
    mutated_store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_000,
            None,
            Some(policy),
            &mutated_rules,
        )
        .unwrap();
    let mutated_second = mutated_store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_001,
            None,
            Some(policy),
            &mutated_rules,
        )
        .unwrap();
    assert_eq!(mutated_second.state, "cooldown");
    assert!(
        mutated_second.cooldown_until_ms.is_none(),
        "mutated row must enter until-restart cooldown instead of timed cooldown"
    );

    // Conflicting/duplicate rows fail cleanly without mutating session cooldown state.
    let mut conflicting_rules = SESSION_FAILURE_RULES.to_vec();
    conflicting_rules.push((true, Some(false), SessionFailureAction::KeepHealthy));
    let conflict_store = V3ProviderHealthStore::default();
    conflict_store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_000,
            None,
            Some(policy),
            SESSION_FAILURE_RULES,
        )
        .unwrap();
    let before_state = conflict_store.state.read().unwrap();
    let before_failures = before_state.consecutive_failures.len();
    let before_cooldowns = before_state.cooldowns.len();
    drop(before_state);
    let err = conflict_store
        .record_provider_failure_in_session_with_rules(
            &scope_a,
            "p",
            "default",
            Some("k"),
            Some("m"),
            Some("err"),
            None,
            1_001,
            None,
            Some(policy),
            &conflicting_rules,
        )
        .unwrap_err();
    assert!(matches!(err, V3ProviderHealthError::Poisoned(_)));
    let after_state = conflict_store.state.read().unwrap();
    assert_eq!(after_state.consecutive_failures.len(), before_failures);
    assert_eq!(after_state.cooldowns.len(), before_cooldowns);
    let key =
        provider_failure_session_key_for_interface(&scope_a, "p", "default", Some("k"), Some("m"));
    assert_eq!(after_state.consecutive_failures[&key].failure_count, 1);
    assert!(!after_state.cooldowns.contains_key(&key));
    drop(after_state);
    assert!(
        conflict_store
            .availability_for_session(&scope_a, "p", Some("k"), Some("m"), 1_002)
            .available
    );
}

#[test]
fn scheduling_projection_matches_availability_for_disabled_auth_and_probe_scopes() {
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.disabled]
enabled = false
type = "responses"
base_url = "http://disabled.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k", env = "KEY" }] }
[providers.disabled.models.m]
[providers.enabled]
type = "responses"
base_url = "http://enabled.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "k", env = "KEY" }] }
[providers.enabled.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "enabled", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let store = V3ProviderHealthStore::from_manifest_without_persistence(&manifest);

    // 1. configured_disabled
    let disabled_sched = store
        .scheduling_projection("disabled", "k", "m", 1, 1, 100)
        .unwrap();
    let disabled_avail = store.availability("disabled", Some("k"), Some("m"), 100);
    assert!(!disabled_sched.available);
    assert_eq!(disabled_sched.available, disabled_avail.available);
    assert_eq!(disabled_sched.blocked_scopes, disabled_avail.blocked_scopes);
    assert_eq!(
        disabled_sched.blocked_scopes,
        vec!["configured_disabled:provider_instance:disabled".to_string()]
    );

    // 2. provider_cooldown_probes
    cool_exact_identity(&store, "enabled", "default", "k", "m", 100);
    let cooled_sched = store
        .scheduling_projection("enabled", "k", "m", 1, 1, 120)
        .unwrap();
    let cooled_avail = store.availability("enabled", Some("k"), Some("m"), 120);
    assert!(!cooled_sched.available);
    assert_eq!(cooled_sched.available, cooled_avail.available);
    assert_eq!(cooled_sched.blocked_scopes, cooled_avail.blocked_scopes);
    assert_eq!(
        cooled_sched.blocked_scopes,
        vec!["provider_cooldown_probe_pending".to_string()]
    );

    store
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new("enabled", Some("k-trial"), Some("m-trial")),
            "default",
            "probe",
            10,
            100,
        )
        .unwrap();
    let in_flight_permit = acquire_business_trial(
        &store,
        "enabled",
        "default",
        Some("k-trial"),
        Some("m-trial"),
        120,
    )
    .expect("expired probe entry must yield an owned trial");
    let in_flight_sched = store
        .scheduling_projection("enabled", "k-trial", "m-trial", 1, 1, 120)
        .unwrap();
    let in_flight_avail = store.availability("enabled", Some("k-trial"), Some("m-trial"), 120);
    assert!(!in_flight_sched.available);
    assert_eq!(in_flight_sched.available, in_flight_avail.available);
    assert_eq!(
        in_flight_sched.blocked_scopes,
        in_flight_avail.blocked_scopes
    );
    assert_eq!(
        in_flight_sched.blocked_scopes,
        vec!["provider_cooldown_probe_in_flight".to_string()]
    );
    drop(in_flight_permit);

    // 3. auth_key_cooldowns
    store
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new("enabled", Some("k"), None),
            "default",
            "auth_key",
            60_000,
            100,
        )
        .unwrap();
    let auth_sched = store
        .scheduling_projection("enabled", "k", "m", 1, 1, 120)
        .unwrap();
    let auth_avail = store.availability("enabled", Some("k"), Some("m"), 120);
    assert!(!auth_sched.available);
    assert_eq!(auth_sched.available, auth_avail.available);
    assert_eq!(auth_sched.blocked_scopes, auth_avail.blocked_scopes);
    assert!(auth_sched
        .blocked_scopes
        .contains(&"auth_key:enabled:k".to_string()));
}

#[test]
fn tiered_stage1_to_stage2_and_success_reset_work_for_5xx_401_and_403() {
    for action in [
        V3ProviderFailureAction::recoverable("provider_http_503"),
        {
            let mut a = V3ProviderFailureAction::recoverable("provider_http_401");
            a.recovery = V3ProviderRecoveryKind::IrrecoverableGlobalCooldown;
            a.failure_fingerprint = Some(
                V3ProviderErrorFingerprint::new("provider_http_401", "401", 401, "auth").unwrap(),
            );
            a
        },
        {
            let mut a = V3ProviderFailureAction::recoverable("provider_http_403");
            a.failure_fingerprint = Some(
                V3ProviderErrorFingerprint::new("provider_http_403", "403", 403, "forbidden")
                    .unwrap(),
            );
            a
        },
    ] {
        let store = V3ProviderHealthStore::default();
        for offset in 0..4 {
            let p = store
                .record_provider_failure_action("p", "k1", "m", &action, 100 + offset)
                .unwrap();
            assert!(!p.cooldown);
        }
        let stage1 = store
            .record_provider_failure_action("p", "k1", "m", &action, 104)
            .unwrap();
        assert!(stage1.cooldown);
        assert_eq!(stage1.cooldown_until_ms, Some(1_800_104));
        assert!(
            !store
                .availability("p", Some("k1"), Some("m"), 1_800_103)
                .available
        );
        assert!(
            store
                .availability("p", Some("k1"), Some("m"), 1_800_104)
                .available
        );
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "default",
                    Some("k1"),
                    Some("m"),
                    1_800_104
                )
                .unwrap(),
            crate::V3ProviderBusinessRecoveryAcquisition::NotRequired
        ));

        for offset in 0..4 {
            let p = store
                .record_provider_failure_action("p", "k1", "m", &action, 1_800_200 + offset)
                .unwrap();
            assert!(!p.cooldown);
        }
        let stage2 = store
            .record_provider_failure_action("p", "k1", "m", &action, 1_800_204)
            .unwrap();
        assert!(stage2.cooldown);
        assert_eq!(stage2.cooldown_until_ms, Some(5_400_204));
        let stage2_permit =
            acquire_business_trial(&store, "p", "default", Some("k1"), Some("m"), 5_400_204)
                .expect("Stage 2 must yield an exclusive business trial after 1h");
        assert!(store
            .complete_provider_business_recovery_success_with_permit(&stage2_permit, 6_000_000)
            .unwrap());
        for offset in 0..5 {
            store
                .record_provider_failure_action("p", "k1", "m", &action, 6_000_100 + offset)
                .unwrap();
        }
        let reset_stage1 = store.availability("p", Some("k1"), Some("m"), 6_000_200);
        assert!(!reset_stage1.available);
        assert!(
            store
                .availability("p", Some("k1"), Some("m"), 7_800_104)
                .available
        );
    }
}

#[test]
fn eleven_key_provider_correlation_triggers_30m_then_rotates_one_fresh_key_to_1h() {
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.xc]
type = "responses"
base_url = "http://xc.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [
  { alias = "k1", env = "K1" },
  { alias = "k2", env = "K2" },
  { alias = "k3", env = "K3" },
  { alias = "k4", env = "K4" },
  { alias = "k5", env = "K5" },
  { alias = "k6", env = "K6" },
  { alias = "k7", env = "K7" },
  { alias = "k8", env = "K8" },
  { alias = "k9", env = "K9" },
  { alias = "k10", env = "K10" },
  { alias = "k11", env = "K11" },
  { alias = "k12", env = "K12" },
  { alias = "k13", env = "K13" },
] }
[providers.xc.models."gpt-test"]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "xc", model = "gpt-test", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let store = V3ProviderHealthStore::from_manifest_without_persistence(&manifest);
    let mut action = V3ProviderFailureAction::recoverable("provider_http_503");
    action.failure_fingerprint = Some(
        V3ProviderErrorFingerprint::new("provider_http_503", "503", 503, "upstream_overloaded")
            .unwrap(),
    );

    for (idx, alias) in ["k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9", "k10"]
        .iter()
        .enumerate()
    {
        for off in 0..5 {
            store
                .record_provider_failure_action(
                    "xc",
                    alias,
                    "gpt-test",
                    &action,
                    1_000 + (idx as u64) * 10 + off,
                )
                .unwrap();
        }
    }
    // 10 consecutive keys cooled must not trigger provider-level correlation cooldown yet.
    assert!(
        store
            .availability("xc", Some("k11"), Some("gpt-test"), 1_200)
            .available
    );

    for off in 0..5 {
        store
            .record_provider_failure_action("xc", "k11", "gpt-test", &action, 1_200 + off)
            .unwrap();
    }
    let k12_during = store.availability("xc", Some("k12"), Some("gpt-test"), 2_000);
    assert!(!k12_during.available);
    assert!(k12_during
        .blocked_scopes
        .contains(&"provider_correlation_cooldown".to_string()));
    assert!(
        !store
            .availability("xc", Some("k13"), Some("gpt-test"), 2_000)
            .available
    );

    assert!(
        store
            .availability("xc", Some("k12"), Some("gpt-test"), 1_801_224)
            .available
    );
    assert!(
        !store
            .availability("xc", Some("k1"), Some("gpt-test"), 1_801_224)
            .available
    );

    let permit_k12 = acquire_business_trial(
        &store,
        "xc",
        "default",
        Some("k12"),
        Some("gpt-test"),
        1_801_224,
    )
    .expect("fresh untested k12 should acquire provider correlation trial");
    assert!(permit_k12.is_provider_correlation_trial());
    assert!(
        !store
            .availability("xc", Some("k13"), Some("gpt-test"), 1_801_224)
            .available
    );

    let sig = super::provider_correlation_signature(&action);
    store
        .complete_provider_cooldown_probe_failure_with_permit_and_signature(
            &permit_k12,
            Some(&sig),
            1_801_230,
        )
        .unwrap();
    assert!(
        !store
            .availability("xc", Some("k13"), Some("gpt-test"), 2_000_000)
            .available
    );

    assert!(
        !store
            .availability("xc", Some("k12"), Some("gpt-test"), 5_401_230)
            .available
    );
    assert!(
        store
            .availability("xc", Some("k13"), Some("gpt-test"), 5_401_230)
            .available
    );
    let permit_k13 = acquire_business_trial(
        &store,
        "xc",
        "default",
        Some("k13"),
        Some("gpt-test"),
        5_401_230,
    )
    .expect("fresh untested k13 should acquire next provider correlation trial");
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit_k13, 5_401_250)
        .unwrap());
    assert!(
        store
            .availability("xc", Some("k12"), Some("gpt-test"), 5_401_250)
            .available
    );
}

#[test]
fn provider_correlation_respects_account_rotation_active_size_without_deadlock() {
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.xc]
type = "responses"
base_url = "http://xc.invalid/v1"
default_model = "gpt-test"
account_rotation = { members = ["k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9", "k10", "k11", "k12", "k13"], period_ms = 14400000, active_size = 5 }
auth = { type = "api_key", entries = [
  { alias = "k1", env = "K1" },
  { alias = "k2", env = "K2" },
  { alias = "k3", env = "K3" },
  { alias = "k4", env = "K4" },
  { alias = "k5", env = "K5" },
  { alias = "k6", env = "K6" },
  { alias = "k7", env = "K7" },
  { alias = "k8", env = "K8" },
  { alias = "k9", env = "K9" },
  { alias = "k10", env = "K10" },
  { alias = "k11", env = "K11" },
  { alias = "k12", env = "K12" },
  { alias = "k13", env = "K13" },
] }
[providers.xc.models."gpt-test"]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "xc", model = "gpt-test", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let store = V3ProviderHealthStore::from_manifest_without_persistence(&manifest);
    let mut action = V3ProviderFailureAction::recoverable("provider_http_503");
    action.failure_fingerprint = Some(
        V3ProviderErrorFingerprint::new("provider_http_503", "503", 503, "upstream_overloaded")
            .unwrap(),
    );

    // 11 distinct keys hit Stage 1 correlation cooldown (e.g. across prior rotation windows).
    for (idx, alias) in [
        "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8", "k9", "k10", "k11",
    ]
    .iter()
    .enumerate()
    {
        for off in 0..5 {
            store
                .record_provider_failure_action(
                    "xc",
                    alias,
                    "gpt-test",
                    &action,
                    1_000 + (idx as u64) * 10 + off,
                )
                .unwrap();
        }
    }

    // Once Stage 1 cooldown expires, active rotation key k1 must NOT be deadlocked by
    // tested_trial_keys.len() (11) < auth.entries.len() (13), because active_size is 5.
    assert!(
        store
            .availability("xc", Some("k1"), Some("gpt-test"), 1_801_224)
            .available
    );
    let permit_k1 = acquire_business_trial(
        &store,
        "xc",
        "default",
        Some("k1"),
        Some("gpt-test"),
        1_801_224,
    )
    .expect("active rotation key k1 should acquire trial once active_size keys were tested");
    assert!(permit_k1.is_provider_correlation_trial());
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit_k1, 1_801_250)
        .unwrap());
}
use crate::provider_identity::V3ProviderIdentityRef;
