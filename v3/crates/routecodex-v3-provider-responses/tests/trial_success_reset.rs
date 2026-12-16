use routecodex_v3_error::{
    build_v3_error_01_source_raised_external, build_v3_error_02_classified_from_v3_error_01,
    build_v3_provider_failure_action_from_v3_error_02, V3ErrorSourceKind, V3ExternalErrorKind,
    V3ExternalErrorLink,
};
use routecodex_v3_provider_responses::{
    V3ProviderBusinessRecoveryAcquisition::Acquired, V3ProviderFailureAction,
    V3ProviderHealthProbePermit, V3ProviderHealthStore, V3ProviderMatchedPolicyRule,
};

fn forbidden() -> V3ProviderFailureAction {
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderReqOutbound09TransportRequest",
        "provider_http_403",
        "controlled".to_string(),
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(403),
            code: Some("provider_http_403".into()),
            provider_id: Some("p".into()),
            upstream_request_id: None,
            message: None,
        },
    );
    build_v3_provider_failure_action_from_v3_error_02(
        &build_v3_error_02_classified_from_v3_error_01(source),
    )
}

fn acquire(store: &V3ProviderHealthStore, at: u64) -> V3ProviderHealthProbePermit {
    let Acquired(permit) = store
        .acquire_provider_business_recovery_trial_for_interface(
            "p",
            "default",
            Some("k"),
            Some("m"),
            at,
        )
        .unwrap()
    else {
        panic!("expired cooldown requires an owned business trial");
    };
    permit
}

const TRIAL_AT: u64 = 5_400_010;

#[derive(Debug, Clone, Copy)]
enum ForeignReceipt {
    Success,
    Failure,
    Cancel,
}

const RECEIPTS: [ForeignReceipt; 3] = [
    ForeignReceipt::Success,
    ForeignReceipt::Failure,
    ForeignReceipt::Cancel,
];

fn cool(store: &V3ProviderHealthStore) {
    let action = forbidden();
    for at in 1..=5 {
        let state = store
            .record_provider_failure_action("p", "k", "m", &action, at)
            .unwrap();
        assert_eq!(state.cooldown_until_ms, (at == 5).then_some(1_800_005));
    }
    for offset in 1..=5_u64 {
        let at = 1_800_005 + offset;
        let state = store
            .record_provider_failure_action("p", "k", "m", &action, at)
            .unwrap();
        assert_eq!(state.cooldown_until_ms, (offset == 5).then_some(TRIAL_AT));
    }
}

fn check_foreign_receipt(
    store: &V3ProviderHealthStore,
    foreign: &V3ProviderHealthProbePermit,
    operation: ForeignReceipt,
) {
    let owner = acquire(store, TRIAL_AT);
    let snapshot = || {
        (
            store
                .scheduling_projection("p", "k", "m", 1, 1, TRIAL_AT)
                .unwrap(),
            store
                .provider_cooldown_probe_next_deadline_ms_for_interface(
                    "p",
                    "default",
                    Some("k"),
                    Some("m"),
                )
                .unwrap(),
            serde_json::to_value(store.cooldown_entries(TRIAL_AT)).unwrap(),
            store.availability_generation(),
        )
    };
    let before = snapshot();
    match operation {
        ForeignReceipt::Success => assert!(!store
            .complete_provider_business_recovery_success_with_permit(foreign, TRIAL_AT)
            .unwrap()),
        ForeignReceipt::Failure => store
            .complete_provider_cooldown_probe_failure_with_permit(foreign, TRIAL_AT)
            .unwrap(),
        ForeignReceipt::Cancel => store.cancel_provider_cooldown_probe(foreign).unwrap(),
    }
    assert_eq!(snapshot(), before, "{operation:?}");
    assert!(matches!(
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                TRIAL_AT
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
    ));
    assert!(store
        .clone()
        .complete_provider_business_recovery_success_with_permit(&owner, TRIAL_AT)
        .unwrap());
    assert!(store.cooldown_entries(TRIAL_AT).is_empty());
}

fn first_permit(
    store: &V3ProviderHealthStore,
    _operation: ForeignReceipt,
) -> V3ProviderHealthProbePermit {
    cool(store);
    acquire(store, TRIAL_AT)
}

#[test]
fn foreign_receipt_cannot_settle_an_independent_store() {
    for operation in RECEIPTS {
        let source = V3ProviderHealthStore::default();
        let foreign = first_permit(&source, operation);
        let target = V3ProviderHealthStore::default();
        cool(&target);
        check_foreign_receipt(&target, &foreign, operation);
        assert!(source
            .complete_provider_business_recovery_success_with_permit(&foreign, TRIAL_AT)
            .unwrap());
    }
}

#[test]
fn foreign_receipt_cannot_settle_a_reopened_store() {
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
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
auth = { type = "api_key", entries = [{ alias = "k", env = "KEY" }] }
[providers.p.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    for operation in RECEIPTS {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            V3ProviderHealthStore::from_manifest_with_persistence_path(
                &manifest,
                dir.path().join("cooldown.json"),
            )
        };
        let source = open();
        let foreign = first_permit(&source, operation);
        source.flush_persistence().unwrap();
        drop(source);
        let target = open();
        check_foreign_receipt(&target, &foreign, operation);
        target.flush_persistence().unwrap();
        drop(target);
        assert!(open().cooldown_entries(TRIAL_AT).is_empty());
    }
}

#[test]
fn http_403_streak_restarts_after_ordinary_and_owned_success_but_not_stale_success() {
    let action = forbidden();
    for owned in [false, true] {
        let store = V3ProviderHealthStore::default();
        let fail = |at| {
            store
                .record_provider_failure_action("p", "k", "m", &action, at)
                .unwrap()
        };
        for at in 1..4 {
            assert!(!fail(at).cooldown);
        }
        let fourth = fail(4);
        assert!(!fourth.cooldown);
        let before = if owned {
            assert_eq!(fail(5).cooldown_until_ms, Some(1_800_005));
            for offset in 1..=4_u64 {
                assert!(!fail(1_800_005 + offset).cooldown);
            }
            fail(1_800_010)
        } else {
            fourth
        };
        let at = if owned {
            assert_eq!(before.cooldown_until_ms, Some(TRIAL_AT));
            TRIAL_AT
        } else {
            5
        };
        let stale = if owned {
            let permit = acquire(&store, at);
            assert!(store
                .complete_provider_business_recovery_success_with_permit(&permit, at)
                .unwrap());
            Some(permit)
        } else {
            store
                .record_provider_key_success("p", "k", "m", at)
                .unwrap();
            None
        };
        let recovered = store
            .scheduling_projection("p", "k", "m", 1, 1, at + 1)
            .unwrap();
        assert!(recovered.available);
        assert_eq!(
            recovered.score_milli,
            if owned { 100 } else { before.score_milli + 25 }
        );
        assert_eq!(recovered.score_generation, before.score_generation + 1);
        let first = fail(at + 2);
        assert_eq!(first.failure_streak, 1, "owned={owned}");
        assert!(!first.cooldown);
        if let Some(permit) = stale {
            assert!(!store
                .complete_provider_business_recovery_success_with_permit(&permit, at + 3)
                .unwrap());
            let next = fail(at + 4);
            assert_eq!(next.failure_streak, 2);
            assert_eq!(next.score_generation, first.score_generation + 1);
        }
    }
}

#[test]
fn expired_trial_cannot_settle_twice_and_restores_exact_identity() {
    let store = V3ProviderHealthStore::default();
    let action = forbidden();
    let fail = |at| {
        store
            .record_provider_failure_action("p", "k", "m", &action, at)
            .unwrap()
    };
    for at in 1..5 {
        assert!(!fail(at).cooldown);
    }
    assert_eq!(fail(5).cooldown_until_ms, Some(1_800_005));
    for offset in 1..5 {
        assert!(!fail(1_800_005 + offset).cooldown);
    }
    let at = fail(1_800_010).cooldown_until_ms.unwrap() + 60_000;
    let trial = acquire(&store, at);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&trial, at)
        .unwrap());
    assert!(!store
        .complete_provider_business_recovery_success_with_permit(&trial, at + 1)
        .unwrap());
    assert!(store.cooldown_entries(at).is_empty());
    assert_eq!(fail(at + 1).failure_streak, 1);
}

#[test]
fn owned_success_clears_the_matching_policy_streak_only_for_its_identity() {
    let store = V3ProviderHealthStore::default();
    let action = V3ProviderFailureAction::recoverable("provider_failure");
    let fail = |key, at| {
        store
            .record_provider_failure_action_with_matched_policy_for_interface(
                "p",
                "default",
                key,
                "m",
                &action,
                at,
                Some(V3ProviderMatchedPolicyRule {
                    policy_id: "controlled",
                    failure_threshold: 2,
                    cooldown_ms: 10_000,
                }),
            )
            .unwrap()
    };
    assert!(!fail("k", 1).cooldown);
    assert!(!fail("sibling", 1).cooldown);
    let at = fail("k", 2).cooldown_until_ms.unwrap() + 60_000;
    let permit = acquire(&store, at);
    assert!(store
        .complete_provider_business_recovery_success_with_permit(&permit, at)
        .unwrap());
    assert!(fail("sibling", at + 1).cooldown);
    assert!(!fail("k", at + 1).cooldown);
    assert!(fail("k", at + 2).cooldown);
}
