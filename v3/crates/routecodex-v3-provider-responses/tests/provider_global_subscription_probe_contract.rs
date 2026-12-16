use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    V3ProviderBusinessRecoveryAcquisition::Acquired, V3ProviderHealthProbePermit,
    V3ProviderHealthStore,
};

fn acquire_trial(store: &V3ProviderHealthStore, now: u64) -> V3ProviderHealthProbePermit {
    let Acquired(permit) = store
        .acquire_provider_business_recovery_trial_for_interface(
            "provider-a",
            "default",
            Some("key-a"),
            Some("model-a"),
            now,
        )
        .unwrap()
    else {
        panic!("the expired hour requires an owned business trial");
    };
    permit
}

fn scope(session_id: &str) -> V3ProviderFailureSessionScope {
    V3ProviderFailureSessionScope::new("server-a", "group-a", session_id).unwrap()
}

fn fail(store: &V3ProviderHealthStore, session_id: &str, model_id: &str, now_ms: u64) {
    store
        .record_provider_failure_in_session_with_policy_for_interface(
            &scope(session_id),
            "provider-a",
            "default",
            Some("key-a"),
            Some(model_id),
            Some("subscription_invalid"),
            None,
            now_ms,
            None,
        )
        .unwrap();
}

fn fail_n(
    store: &V3ProviderHealthStore,
    session_id: &str,
    model_id: &str,
    start_ms: u64,
    count: usize,
) {
    for offset in 0..count {
        fail(store, session_id, model_id, start_ms + offset as u64);
    }
}

fn fail_stage2(store: &V3ProviderHealthStore, session_id: &str, model_id: &str, start_ms: u64) {
    fail_n(store, session_id, model_id, start_ms, 5);
    fail_n(store, session_id, model_id, start_ms + 1_800_005, 5);
}

#[test]
fn default_failure_blocks_exact_key_model_across_sessions() {
    let store = V3ProviderHealthStore::default();
    fail_n(&store, "session-a", "model-a", 10, 10);
    assert!(
        !store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                10,
            )
            .available
    );
    fail_n(&store, "session-b", "model-a", 30, 10);
    assert!(
        !store
            .availability_for_session(
                &scope("session-b"),
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                13,
            )
            .available
    );
}

#[test]
fn different_keys_and_models_do_not_combine() {
    let store = V3ProviderHealthStore::default();
    fail(&store, "session-a", "model-a", 10);
    fail(&store, "session-a", "model-a", 12);
    assert!(
        store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-b"),
                Some("model-a"),
                13,
            )
            .available
    );
    assert!(
        store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-a"),
                Some("model-b"),
                13,
            )
            .available
    );
}

#[test]
fn cooldown_expiry_only_makes_probe_due_and_success_probe_restores() {
    let store = V3ProviderHealthStore::default();
    fail_stage2(&store, "session-a", "model-a", 1);
    let first_due = 1_805_010;
    assert!(store
        .provider_cooldown_probe_keys_due(first_due - 1)
        .unwrap()
        .is_empty());
    assert!(store
        .provider_cooldown_probe_keys_due(first_due)
        .unwrap()
        .iter()
        .any(|(_, auth, model)| {
            auth.as_deref() == Some("key-a") && model.as_deref() == Some("model-a")
        }));
    assert!(
        !store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                first_due,
            )
            .available
    );
    assert!(matches!(
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "provider-a",
                "default",
                Some("key-a"),
                Some("model-a"),
                first_due,
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
    ));
    let trial = acquire_trial(&store, 5_400_010);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&trial, 5_400_010)
        .unwrap());
    assert!(
        store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                5_400_010,
            )
            .available
    );
}

#[test]
fn due_and_inflight_probes_stay_in_pool_until_exact_success() {
    let store = V3ProviderHealthStore::default();
    fail_stage2(&store, "session-a", "model-a", 1);
    let due = store
        .cooldown_entries(1_800_012)
        .into_iter()
        .find(|entry| entry.kind == "probe")
        .unwrap()
        .until_ms
        .unwrap();
    let mut permit = None;
    for in_flight in [false, true] {
        if in_flight {
            permit = Some(acquire_trial(&store, due));
        }
        for now in [due, due + 60_000] {
            let entries = store.cooldown_entries(now);
            let entry = entries
                .iter()
                .find(|entry| entry.kind == "probe")
                .expect("unrecovered identity must remain in the cooldown pool after deadlines");
            assert_eq!(entry.provider_id, "provider-a");
            assert_eq!(entry.auth_alias.as_deref(), Some("key-a"));
            assert_eq!(entry.model_id.as_deref(), Some("model-a"));
            assert_eq!(entry.state, if in_flight { "probing" } else { "waiting" });
            if in_flight {
                assert!(
                    !store
                        .scheduling_projection_for_key("provider-a", "key-a", "model-a", 1, 1, now)
                        .unwrap()
                        .available
                );
            } else {
                assert!(
                    store
                        .scheduling_projection_for_key("provider-a", "key-a", "model-a", 1, 1, now)
                        .unwrap()
                        .available
                );
            }
            for (provider, key, model) in [
                ("provider-a", "key-b", "model-a"),
                ("provider-a", "key-a", "model-b"),
                ("provider-b", "key-a", "model-a"),
            ] {
                assert!(
                    store
                        .scheduling_projection_for_key(provider, key, model, 1, 1, now)
                        .unwrap()
                        .available
                );
            }
        }
    }
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit.unwrap(), 5_400_010)
        .unwrap());
    assert!(store
        .cooldown_entries(5_400_011)
        .iter()
        .all(|entry| entry.kind != "probe"));
    assert!(
        store
            .scheduling_projection_for_key("provider-a", "key-a", "model-a", 1, 1, 5_400_011)
            .unwrap()
            .available
    );
}

#[test]
fn failed_probe_keeps_blocked_and_stretches_next_deadline() {
    let store = V3ProviderHealthStore::default();
    fail_stage2(&store, "session-a", "model-a", 1);
    let first_due = 1_805_010;
    assert_eq!(
        store
            .provider_cooldown_probe_keys_due(first_due)
            .unwrap()
            .len(),
        1,
        "probe due cadence must be visible before the one-hour minimum"
    );
    let blocked = store
        .cooldown_entries(5_400_009)
        .into_iter()
        .find(|entry| entry.provider_id == "provider-a")
        .expect("provider-a cooldown entry");
    assert_eq!(blocked.until_ms, Some(5_400_010));
    let waiting = store
        .cooldown_entries(5_400_020)
        .into_iter()
        .find(|entry| entry.provider_id == "provider-a")
        .expect("provider-a cooldown entry");
    assert_eq!(waiting.until_ms, None);
    let first_trial = 5_400_020;
    let trial = acquire_trial(&store, first_trial);
    store
        .complete_provider_cooldown_probe_failure_with_permit(&trial, first_trial)
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &scope("session-a"),
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                first_trial + 1,
            )
            .available
    );
    assert!(store
        .provider_cooldown_probe_keys_due(first_trial + 10_000 - 1)
        .unwrap()
        .is_empty());
    assert_eq!(
        store
            .provider_cooldown_probe_keys_due(first_trial + 10_000)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn probe_acquisition_is_single_flight() {
    let store = V3ProviderHealthStore::default();
    fail_stage2(&store, "session-a", "model-a", 1);
    let _trial = acquire_trial(&store, 5_400_010);
    assert!(matches!(
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "provider-a",
                "default",
                Some("key-a"),
                Some("model-a"),
                5_400_010,
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
    ));
}
