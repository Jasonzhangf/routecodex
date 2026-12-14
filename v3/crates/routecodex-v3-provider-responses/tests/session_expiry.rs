use routecodex_v3_error::{
    build_v3_provider_global_error_fingerprint, V3ProviderFailureSessionScope,
};
use routecodex_v3_provider_responses::{
    V3ProviderFailureCooldownScope, V3ProviderFailurePolicy, V3ProviderFailureRecord,
    V3ProviderHealthStore,
};

fn fail(
    store: &V3ProviderHealthStore,
    owner: &V3ProviderFailureSessionScope,
    now: u64,
    until_restart: bool,
) -> V3ProviderFailureRecord {
    store
        .record_provider_failure_in_session_with_policy_for_interface(
            owner,
            "p",
            "default",
            Some("key"),
            Some("model"),
            Some("same-error"),
            build_v3_provider_global_error_fingerprint(500).unwrap(),
            now,
            Some(V3ProviderFailurePolicy {
                cooldown_scope: V3ProviderFailureCooldownScope::Session,
                failure_threshold: 2,
                until_restart,
                ..Default::default()
            }),
        )
        .unwrap()
}

#[test]
fn expired_session_restarts_the_streak_with_or_without_availability_reads() {
    let owner = V3ProviderFailureSessionScope::new("listener", "group", "owner").unwrap();
    let sibling = V3ProviderFailureSessionScope::new("listener", "group", "sibling").unwrap();
    for reader in [None, Some(&owner), Some(&sibling)] {
        let store = V3ProviderHealthStore::default();
        let fail = |now| fail(&store, &owner, now, false);
        let available = |session: &V3ProviderFailureSessionScope, now| {
            store
                .availability_for_session(session, "p", Some("key"), Some("model"), now)
                .available
        };
        assert_eq!(fail(10).failure_count, 1);
        let until = fail(11).cooldown_until_ms.unwrap();
        assert!(!available(&owner, until - 1));
        assert!(available(&sibling, until - 1));
        let held = fail(until - 1);
        assert_eq!(
            (held.failure_count, held.cooldown_until_ms),
            (2, Some(until))
        );
        if let Some(session) = reader {
            assert!(available(session, until));
        }
        let next = fail(until + 1);
        assert_eq!(
            (next.failure_count, next.cooldown_until_ms),
            (1, None),
            "reader {reader:?}"
        );
        assert!(available(&owner, until + 1));
        assert_eq!(fail(until + 2).failure_count, 2);
    }
}

#[test]
fn idle_expiry_resets_only_unblocked_streaks() {
    let owner = V3ProviderFailureSessionScope::new("listener", "group", "owner").unwrap();
    let sibling = V3ProviderFailureSessionScope::new("listener", "group", "sibling").unwrap();
    let at = 11 + 30 * 60_000;
    for read_first in [false, true] {
        let store = V3ProviderHealthStore::default();
        fail(&store, &owner, 10, true);
        assert_eq!(fail(&store, &owner, 11, true).state, "cooldown");
        assert_eq!(fail(&store, &sibling, 11, false).failure_count, 1);
        if read_first {
            assert!(
                !store
                    .availability_for_session(&owner, "p", Some("key"), Some("model"), at)
                    .available
            );
        }
        assert_eq!(fail(&store, &sibling, at, false).failure_count, 1);
        let held = fail(&store, &owner, at, true);
        assert_eq!(held.state, "cooldown");
        assert_eq!((held.failure_count, held.cooldown_until_ms), (2, None));
    }
}
