//! A committed business cooldown lasts one hour. Its initial cadence cannot
//! shorten that minimum. Only owned business trials advance recovery.
use routecodex_v3_config::internal::v3_internal_health_policy;
use routecodex_v3_error::{V3ProviderFailureAction, V3ProviderFailureSessionScope};
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityReader,
    V3ProviderBusinessRecoveryAcquisition::{Acquired, Contended},
    V3ProviderHealthProbePermit, V3ProviderHealthStore,
};

fn threshold() -> u64 {
    u64::from(v3_internal_health_policy().recoverable_streak_threshold)
}

fn minimum_cooldown_ms() -> u64 {
    v3_internal_health_policy().recoverable_cooldown_ms
}

const LADDER_MS: [u64; 7] = [
    5_000,     // first probe after block (probe failure count 0)
    10_000,    // after probe failure 1
    30_000,    // after probe failure 2
    60_000,    // after probe failure 3
    120_000,   // after probe failure 4
    900_000,   // after probe failure 5
    1_800_000, // after probe failure 6 (capped)
];

fn acquire_trial(
    store: &V3ProviderHealthStore,
    (provider, key, model): (&str, &str, &str),
    at: u64,
) -> V3ProviderHealthProbePermit {
    let Acquired(permit) = store
        .acquire_provider_business_recovery_trial_for_interface(
            provider,
            "default",
            Some(key),
            Some(model),
            at,
        )
        .unwrap()
    else {
        panic!("the business trial must be eligible at {at}");
    };
    permit
}

fn scope() -> V3ProviderFailureSessionScope {
    V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a").unwrap()
}

fn reach_threshold(
    store: &V3ProviderHealthStore,
    identity: (&str, &str, &str),
    started_at: u64,
    action: &V3ProviderFailureAction,
) -> u64 {
    let (provider, key, model) = identity;
    let stage1_end = started_at + threshold() - 1;
    for now_ms in started_at..=stage1_end {
        let health = store
            .record_provider_failure_action(provider, key, model, action, now_ms)
            .unwrap();
        assert_eq!(health.cooldown, now_ms == stage1_end);
    }
    let stage2_start = stage1_end + v3_internal_health_policy().tiered_stage1_cooldown_ms + 1;
    let blocked_at = stage2_start + threshold() - 1;
    for now_ms in stage2_start..=blocked_at {
        let health = store
            .record_provider_failure_action(provider, key, model, action, now_ms)
            .unwrap();
        assert_eq!(health.cooldown, now_ms == blocked_at);
    }
    blocked_at
}

#[test]
fn first_probe_is_due_at_five_seconds_and_success_restores_at_expiry() {
    let store = V3ProviderHealthStore::default();
    let blocked_at = reach_threshold(
        &store,
        ("provider-a", "key-a", "model-a"),
        1,
        &V3ProviderFailureAction::recoverable("provider_http_500"),
    );
    let first_due = blocked_at + 5_000;
    assert!(
        store
            .provider_cooldown_probe_keys_due(first_due - 1)
            .unwrap()
            .is_empty(),
        "first probe must not be due before 5s"
    );
    assert_eq!(
        store
            .provider_cooldown_probe_keys_due(first_due)
            .unwrap()
            .len(),
        1,
        "first probe must be due at 5s"
    );
    // A due diagnostic must not end the one-hour minimum.
    assert!(
        !store
            .availability_for_session(
                &scope(),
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
        Contended
    ));
    let expiry = blocked_at + minimum_cooldown_ms();
    assert!(
        !store
            .availability("provider-a", Some("key-a"), Some("model-a"), expiry - 1)
            .available
    );
    let trial = acquire_trial(&store, ("provider-a", "key-a", "model-a"), expiry);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&trial, expiry)
        .unwrap());
    assert!(
        store
            .availability("provider-a", Some("key-a"), Some("model-a"), expiry)
            .available,
        "owned business success restores the exact identity"
    );
}

#[test]
fn consecutive_failures_commit_independent_provider_key_deadlines() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_http_500");
    let fast = reach_threshold(&store, ("provider-fast", "key", "model"), 100, &action);
    let slow = reach_threshold(&store, ("provider-slow", "key", "model"), 102, &action);
    let entries = store.cooldown_entries(slow);
    let fast_until = entries
        .iter()
        .find(|entry| entry.provider_id == "provider-fast")
        .and_then(|entry| entry.until_ms);
    let slow_until = entries
        .iter()
        .find(|entry| entry.provider_id == "provider-slow")
        .and_then(|entry| entry.until_ms);
    assert_eq!(fast_until, Some(fast + minimum_cooldown_ms()));
    assert_eq!(slow_until, Some(slow + minimum_cooldown_ms()));
}

#[test]
fn successful_recovery_restarts_the_business_streak_and_probe_cadence() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_http_502");
    let blocked_at = reach_threshold(&store, ("provider-a", "key", "model"), 100, &action);
    let expiry = blocked_at + minimum_cooldown_ms();
    assert_eq!(
        store
            .cooldown_entries(blocked_at)
            .iter()
            .find(|entry| entry.provider_id == "provider-a")
            .and_then(|entry| entry.until_ms),
        Some(expiry)
    );
    let permit = acquire_trial(&store, ("provider-a", "key", "model"), expiry);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit, expiry)
        .unwrap());
    let next_block = reach_threshold(&store, ("provider-a", "key", "model"), expiry + 1, &action);
    assert_eq!(
        store
            .provider_cooldown_probe_next_deadline_ms("provider-a", Some("key"), Some("model"))
            .unwrap(),
        Some(next_block + 5_000),
        "the new business streak starts a fresh probe cadence"
    );
}

#[test]
fn session_business_success_does_not_remove_pending_probe() {
    let store = V3ProviderHealthStore::default();
    let session = scope();
    let blocked_at = reach_threshold(
        &store,
        ("provider-a", "key-a", "model-a"),
        1,
        &V3ProviderFailureAction::recoverable("provider_http_500"),
    );
    store
        .record_provider_success_in_session(
            &session,
            "provider-a",
            Some("key-a"),
            Some("model-a"),
            blocked_at + 30_000,
        )
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &session,
                "provider-a",
                Some("key-a"),
                Some("model-a"),
                blocked_at + 30_001,
            )
            .available,
        "a session success without ownership cannot end the committed hour"
    );
}

#[test]
fn qualifying_probe_recovers_exact_model_without_clearing_sibling_probe() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_http_500");
    let blocked_at = reach_threshold(&store, ("provider-a", "key-a", "model-a"), 1, &action);
    reach_threshold(&store, ("provider-a", "key-a", "model-c"), 1, &action);
    let expiry = blocked_at + minimum_cooldown_ms();
    let permit = acquire_trial(&store, ("provider-a", "key-a", "model-a"), expiry);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit, expiry)
        .unwrap());
    assert!(
        store
            .availability_for_session(
                &scope(),
                "provider-a",
                Some("key-a"),
                Some("model-b"),
                expiry,
            )
            .available,
        "a failed model cannot block a sibling model"
    );
    assert_eq!(
        store.provider_cooldown_probe_keys_due(expiry).unwrap(),
        vec![(
            "provider-a".into(),
            Some("key-a".into()),
            Some("model-c".into())
        )],
        "the owned trial clears exactly its model"
    );
    assert!(
        store
            .scheduling_projection("provider-a", "key-a", "model-a", 1, 1, expiry)
            .unwrap()
            .available
    );
}

#[test]
fn model_success_resets_exact_identity_consecutive_failures() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_http_500");
    let threshold = threshold();
    for now_ms in 1..threshold {
        store
            .record_provider_failure_action("provider-a", "key-a", "model-a", &action, now_ms)
            .unwrap();
    }
    store
        .record_provider_key_success("provider-a", "key-a", "model-a", threshold)
        .expect("model success");
    let next = store
        .record_provider_failure_action("provider-a", "key-a", "model-a", &action, threshold + 1)
        .unwrap();
    assert!(next.available);
    assert_eq!(next.failure_streak, 1);
}

#[test]
fn probe_failures_cap_all_provider_errors_at_thirty_minutes() {
    let store = V3ProviderHealthStore::default();
    let blocked_at = reach_threshold(
        &store,
        ("provider-a", "key-a", "model-a"),
        1,
        &V3ProviderFailureAction::recoverable("provider_http_500"),
    );
    check_ladder(
        &store,
        ("provider-a", "key-a", "model-a"),
        blocked_at,
        &LADDER_MS,
    );
}

fn check_ladder(
    store: &V3ProviderHealthStore,
    identity: (&str, &str, &str),
    blocked_at: u64,
    ladder: &[u64],
) {
    let (provider, key, model) = identity;
    let mut now_ms = blocked_at;
    for (index, delta) in ladder.iter().enumerate() {
        let due_at = now_ms + delta;
        assert!(
            store
                .provider_cooldown_probe_keys_due(due_at - 1)
                .unwrap()
                .is_empty(),
            "step {index} must not be due before {due_at} (delta {delta})"
        );
        assert_eq!(
            store
                .provider_cooldown_probe_keys_due(due_at)
                .unwrap()
                .len(),
            1,
            "step {index} must be due at {due_at} (delta {delta})"
        );
        now_ms = due_at.max(blocked_at + minimum_cooldown_ms());
        assert!(matches!(
            store
                .acquire_provider_business_recovery_trial_for_interface(
                    provider,
                    "default",
                    Some(key),
                    Some(model),
                    now_ms - 1,
                )
                .unwrap(),
            Contended
        ));
        let permit = acquire_trial(store, identity, now_ms);
        store
            .complete_provider_cooldown_probe_failure_with_permit(&permit, now_ms)
            .unwrap();
        assert!(
            !store
                .availability_for_session(&scope(), provider, Some(key), Some(model), now_ms + 1,)
                .available,
            "failed probe must keep the key blocked at step {index}"
        );
    }
}

#[test]
fn long_policy_probe_is_capped_at_thirty_minutes() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_http_503");
    let identity = ("provider-a", "key-a", "model-a");
    let blocked_at = reach_threshold(&store, identity, 1, &action);
    check_ladder(&store, identity, blocked_at, &LADDER_MS);
}

#[test]
fn configured_fast_recovery_probe_caps_the_ladder_at_two_minutes() {
    let manifest = routecodex_v3_config::compile_v3_config_05_manifest(
        routecodex_v3_config::parse_v3_config_02_authoring(
            r#"
version = 3
[servers.s]
bind = "127.0.0.1"
port = 1
routing_group = "g"
[providers.p]
type = "responses"
base_url = "http://provider.invalid/v1"
default_model = "m"
auth = { type = "api_key", entries = [{ alias = "a", env = "KEY" }] }
health = { enabled = true, failure_threshold = 3, cooldown_ms = 900000, probe_interval_ms = 120000 }
[providers.p.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "a", priority = 1 }]
"#,
        )
        .expect("parse fast-recovery manifest"),
    )
    .expect("compile fast-recovery manifest");
    let store = V3ProviderHealthStore::from_manifest_without_persistence(&manifest);
    let blocked_at = reach_threshold(
        &store,
        ("p", "a", "m"),
        1,
        &V3ProviderFailureAction::recoverable("provider_http_500"),
    );
    check_ladder(
        &store,
        ("p", "a", "m"),
        blocked_at,
        &[5_000, 10_000, 30_000, 60_000, 120_000, 120_000, 120_000],
    );
}
