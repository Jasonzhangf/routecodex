use routecodex_v3_provider_responses::{V3ProviderHealthStore, V3ProviderKeyRef};

fn real_http_failure_action(
    status: u16,
    code: &str,
) -> routecodex_v3_provider_responses::V3ProviderFailureAction {
    let classified = routecodex_v3_error::build_v3_error_02_classified_from_v3_error_01(
        routecodex_v3_error::build_v3_error_01_source_raised_external(
            routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            code,
            "controlled provider failure",
            routecodex_v3_error::V3ExternalErrorLink {
                kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                status: Some(status),
                code: Some(code.into()),
                provider_id: Some("p".into()),
                upstream_request_id: None,
                message: Some("controlled provider failure".into()),
            },
        ),
    );
    routecodex_v3_error::build_v3_provider_failure_action_from_v3_error_02(&classified)
}

#[test]
fn acquired_owner_release_preserves_due_time_and_rejects_late_a_after_actual_b() {
    for late in ["cancel", "success", "failure"] {
        let store = V3ProviderHealthStore::default();
        let action =
            routecodex_v3_provider_responses::V3ProviderFailureAction::recoverable("transport");
        for now_ms in 100..105 {
            store
                .record_provider_failure_action_for_interface(
                    "p",
                    "alternate",
                    "k",
                    "m",
                    &action,
                    now_ms,
                )
                .unwrap();
        }
        for now_ms in 1_800_105..1_800_110 {
            store
                .record_provider_failure_action_for_interface(
                    "p",
                    "alternate",
                    "k",
                    "m",
                    &action,
                    now_ms,
                )
                .unwrap();
        }
        let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(a) =
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    5_400_109,
                )
                .unwrap()
        else {
            panic!("expired cooldown must yield business trial A");
        };
        assert!(store
            .remove_cooldown_entry_for_interface("p", "alternate", Some("k"), Some("m"), "probe")
            .unwrap());
        for off in 0..5 {
            store
                .record_provider_failure_action_for_interface(
                    "p",
                    "alternate",
                    "k",
                    "m",
                    &action,
                    5_400_200 + off,
                )
                .unwrap();
        }
        for off in 0..5 {
            store
                .record_provider_failure_action_for_interface(
                    "p",
                    "alternate",
                    "k",
                    "m",
                    &action,
                    7_200_205 + off,
                )
                .unwrap();
        }
        let newer = store
            .record_provider_failure_action_for_interface(
                "p",
                "alternate",
                "k",
                "m",
                &action,
                7_200_210,
            )
            .unwrap();
        assert!(newer.score_generation > a.expected_generation());
        store.cancel_provider_cooldown_probe(&a).unwrap();
        let due = store
            .provider_cooldown_probe_next_deadline_ms_for_interface(
                "p",
                "alternate",
                Some("k"),
                Some("m"),
            )
            .unwrap()
            .unwrap();
        assert_eq!(due, 7_205_209);
        let ready_at = 10_800_209;
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    ready_at - 1
                )
                .unwrap(),
            routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
        ));
        let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(b) =
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    ready_at,
                )
                .unwrap()
        else {
            panic!("expired cooldown must yield business trial B");
        };
        match late {
            "cancel" => store.cancel_provider_cooldown_probe(&a).unwrap(),
            "success" => assert!(!store
                .complete_provider_business_recovery_success_with_permit(&a, ready_at)
                .unwrap()),
            "failure" => store
                .complete_provider_cooldown_probe_failure_with_permit(&a, ready_at)
                .unwrap(),
            _ => unreachable!(),
        }
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    ready_at
                )
                .unwrap(),
            routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
        ));
        assert_eq!(
            store
                .scheduling_projection_for_key_with_interface(
                    V3ProviderKeyRef::new("p", "k", "m"),
                    "alternate",
                    1,
                    1,
                    ready_at
                )
                .unwrap()
                .score_generation,
            newer.score_generation
        );
        store
            .complete_provider_cooldown_probe_failure_with_permit(&b, ready_at)
            .unwrap();
        assert_eq!(
            store
                .provider_cooldown_probe_next_deadline_ms_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m")
                )
                .unwrap(),
            Some(ready_at + 10_000),
            "failed business trial must advance recovery cadence"
        );
        let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(c) =
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    ready_at + 10_000,
                )
                .unwrap()
        else {
            panic!("due retry must yield business trial C");
        };
        // A failed probe does not advance health generation: B cannot release C either.
        assert_eq!(b.expected_generation(), c.expected_generation());
        store.cancel_provider_cooldown_probe(&b).unwrap();
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    "p",
                    "alternate",
                    Some("k"),
                    Some("m"),
                    ready_at + 10_000
                )
                .unwrap(),
            routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
        ));
        assert!(store
            .complete_provider_business_recovery_success_with_permit(&c, ready_at + 10_000)
            .unwrap());
        assert!(
            store
                .scheduling_projection_for_key_with_interface(
                    V3ProviderKeyRef::new("p", "k", "m"),
                    "alternate",
                    1,
                    1,
                    ready_at + 10_000
                )
                .unwrap()
                .available
        );
    }
}

#[test]
fn business_success_resets_a_subthreshold_shared_streak() {
    let store = V3ProviderHealthStore::default();
    let action = real_http_failure_action(429, "rate_limit_error");
    for time in [100, 101, 102, 60100] {
        let projection = store
            .record_provider_failure_action("p", "a", "m", &action, time)
            .unwrap();
        assert!(!projection.cooldown, "count alone cannot cool");
    }
    let recovered = store
        .record_provider_key_success("p", "a", "m", 60101)
        .unwrap();
    assert!(recovered.available);
    assert!(!recovered.cooldown);
    assert_eq!(recovered.success_streak, 1, "one real success counts once");
    for time in [120100, 180100] {
        assert!(
            store
                .record_provider_failure_action("p", "a", "m", &action, time)
                .unwrap()
                .available,
            "matching success starts a new unresolved window"
        );
    }
    assert!(
        !store
            .record_provider_failure_action("p", "a", "m", &action, 240100)
            .unwrap()
            .cooldown
    );
}

#[test]
fn consecutive_429_codes_share_window_and_post_minimum_success_invalidates_old_probe() {
    let store = V3ProviderHealthStore::default();
    let mut action = routecodex_v3_provider_responses::V3ProviderFailureAction::recoverable("429");
    for (time, code) in [
        (100, "rate_limit"),
        (60100, "insufficient_quota"),
        (120100, "other"),
    ] {
        action.failure_fingerprint = Some(
            routecodex_v3_error::V3ProviderErrorFingerprint::new(
                "recoverable_upstream",
                code,
                429,
                code,
            )
            .unwrap(),
        );
        let projection = store
            .record_provider_failure_action("p", "a", "m", &action, time)
            .unwrap();
        assert_eq!(projection.failure_streak, (time / 60_000) as u32 + 1);
        assert!(!projection.cooldown, "three 429 failures stay subthreshold");
        for (key, model) in [("a", "other-model"), ("sibling", "m")] {
            assert!(
                store
                    .scheduling_projection("p", key, model, 1, 1, time)
                    .unwrap()
                    .available
            );
        }
    }
    let availability_generation = store.availability_generation();
    store
        .record_provider_key_success("p", "a", "m", 1920101)
        .unwrap();
    assert_ne!(store.availability_generation(), availability_generation);
    assert!(
        store
            .scheduling_projection("p", "a", "m", 1, 1, 1920103)
            .unwrap()
            .available
    );
    assert!(store
        .provider_cooldown_probe_keys_due(2_000_000)
        .unwrap()
        .is_empty());
    for time in [1920104, 1920105] {
        assert!(
            store
                .record_provider_failure_action("p", "a", "m", &action, time)
                .unwrap()
                .available
        );
    }
}

#[test]
fn a_late_429_preserves_committed_cooldown_until_current_probe() {
    let store = V3ProviderHealthStore::default();
    let action = real_http_failure_action(503, "provider_http_503");
    for now_ms in 100..105 {
        store
            .record_provider_failure_action("p", "a", "m", &action, now_ms)
            .unwrap();
    }
    for now_ms in 1_800_105..1_800_109 {
        store
            .record_provider_failure_action("p", "a", "m", &action, now_ms)
            .unwrap();
    }
    let committed = store
        .record_provider_failure_action("p", "a", "m", &action, 1_800_109)
        .unwrap();
    assert!(committed.cooldown);
    let action = real_http_failure_action(429, "rate_limit_error");
    store
        .record_provider_failure_action("p", "a", "m", &action, 1_800_101)
        .unwrap();
    assert!(
        !store
            .scheduling_projection("p", "a", "m", 1, 1, 1_800_101)
            .unwrap()
            .available,
        "a429 diagnostic cannot release the existing503 exclusion"
    );
    assert!(
        !store
            .record_provider_key_success("p", "a", "m", 1_800_102)
            .unwrap()
            .available,
        "a late unowned success cannot clear a committed hour"
    );
    let at = committed.cooldown_until_ms.unwrap();
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(trial) =
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("a"),
                Some("m"),
                at,
            )
            .unwrap()
    else {
        panic!("the original HTTP cooldown must still require a trial");
    };
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&trial, at)
        .unwrap());
    assert!(matches!(
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("a"),
                Some("m"),
                at,
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::NotRequired
    ));
    assert!(
        store
            .scheduling_projection("p", "a", "m", 1, 1, at)
            .unwrap()
            .available
    );
}

#[test]
fn failed_cooldown_probe_does_not_mutate_transport_health_history() {
    let store = V3ProviderHealthStore::default();
    let action = real_http_failure_action(500, "provider_http_500");
    for now_ms in 100..105 {
        store
            .record_provider_failure_action("provider-a", "key-a", "gpt-5.5", &action, now_ms)
            .expect("record provider failure");
    }
    for now_ms in 1_800_105..1_800_110 {
        store
            .record_provider_failure_action("provider-a", "key-a", "gpt-5.5", &action, now_ms)
            .expect("record provider failure");
    }
    let before = store
        .scheduling_projection("provider-a", "key-a", "gpt-5.5", 1, 1, 1_800_110)
        .expect("health projection before probe");
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "provider-a",
                "default",
                Some("key-a"),
                Some("gpt-5.5"),
                5_400_109,
            )
            .expect("acquire trial")
    else {
        panic!("expected business recovery trial");
    };
    store
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 5_400_200)
        .expect("complete probe failure");
    let after = store
        .scheduling_projection("provider-a", "key-a", "gpt-5.5", 1, 1, 5_400_200)
        .expect("health projection after probe");
    assert_eq!(after.score_milli, before.score_milli);
    assert_eq!(after.score_generation, before.score_generation);
}
