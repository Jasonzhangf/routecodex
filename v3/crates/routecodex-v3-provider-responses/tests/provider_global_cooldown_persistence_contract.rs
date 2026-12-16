use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::V3ProviderFailureSessionScope;
use routecodex_v3_provider_responses::{
    V3ProviderAvailabilityReader, V3ProviderCooldownCoordinator, V3ProviderCooldownFailureClass,
    V3ProviderCooldownKey, V3ProviderHealthStore, V3ProviderSessionAvailabilityReader,
};

fn health_disabled_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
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
health = { enabled = false, failure_threshold = 3, cooldown_ms = 900000 }
[providers.p.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn health_disabled_provider_ignores_persisted_cooldown_and_never_writes_one() {
    let manifest = health_disabled_manifest();
    let seeded_path = std::env::temp_dir().join(format!(
        "routecodex-health-disabled-seeded-cooldown-{}.json",
        std::process::id()
    ));
    // Seed a durable semantic cooldown for the same identity, as a real
    // runtime instance would leave behind, then load it with health disabled.
    let mut coordinator = V3ProviderCooldownCoordinator::new(seeded_path.clone());
    let persisted_until_ms = 1_000 + 5 * 60 * 60_000;
    coordinator
        .replace_entries(vec![(
            V3ProviderCooldownKey {
                provider_id: "p".into(),
                interface_id: "default".into(),
                auth_alias: Some("k".into()),
                model_id: Some("m".into()),
                failure_class: V3ProviderCooldownFailureClass::Semantic,
            },
            persisted_until_ms,
            persisted_until_ms,
        )])
        .unwrap();

    let store = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, seeded_path);
    let scope = V3ProviderFailureSessionScope::new("s", "g", "session").unwrap();
    let reader = V3ProviderSessionAvailabilityReader::new(store.clone(), scope);
    assert!(
        reader
            .availability("p", Some("k"), Some("m"), 2_000)
            .available,
        "health.enabled=false must not inherit a persisted cooldown"
    );

    // A disabled provider must also not create a fresh durable cooldown.
    let fresh_path = std::env::temp_dir().join(format!(
        "routecodex-health-disabled-fresh-cooldown-{}.json",
        std::process::id()
    ));
    let fresh_store =
        V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, fresh_path.clone());
    let timeout_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("timeout");
    for offset in 0..10 {
        fresh_store
            .record_provider_failure_action("p", "k", "m", &timeout_action, 3_000 + offset)
            .unwrap();
    }
    fresh_store
        .flush_persistence()
        .expect("disabled provider persistence flush must succeed");
    assert!(
        V3ProviderCooldownCoordinator::load(fresh_path)
            .unwrap()
            .persisted_entries()
            .is_empty(),
        "disabled provider must not persist a cooldown"
    );
}

#[test]
fn health_store_restores_durable_cooldown_without_reconstructing_trial_ownership() {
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
    let path = std::env::temp_dir().join(format!(
        "routecodex-health-cooldown-{}.json",
        std::process::id()
    ));
    let first = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path.clone());
    let quota_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("quota");
    for offset in 0..5 {
        first
            .record_provider_failure_action("p", "k", "m", &quota_action, 1_000 + offset)
            .unwrap();
    }
    for offset in 0..5 {
        first
            .record_provider_failure_action("p", "k", "m", &quota_action, 1_801_005 + offset)
            .unwrap();
    }
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(
        abandoned,
    ) = first
        .acquire_provider_business_recovery_trial_for_interface(
            "p",
            "default",
            Some("k"),
            Some("m"),
            5_401_009,
        )
        .unwrap()
    else {
        panic!("expired cooldown must acquire business trial");
    };
    assert_eq!(
        first
            .cooldown_entries(5_401_009)
            .iter()
            .find(|entry| entry.kind == "probe")
            .unwrap()
            .state,
        "probing"
    );
    first
        .flush_persistence()
        .expect("cooldown persistence must be durable before restart");
    drop(first);
    drop(abandoned);
    let restored =
        V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path.clone());
    let scope = V3ProviderFailureSessionScope::new("s", "g", "session").unwrap();
    let reader = V3ProviderSessionAvailabilityReader::new(restored.clone(), scope.clone());
    assert!(
        !reader
            .availability("p", Some("k"), Some("m"), 1_802_000)
            .available
    );
    let projection = reader.availability("p", Some("k"), Some("m"), 5_401_009);
    assert_ne!(
        restored
            .cooldown_entries(5_401_009)
            .iter()
            .find(|entry| entry.kind == "probe")
            .unwrap()
            .state,
        "probing",
        "durable cooldown must never reconstruct a process-local owner"
    );
    assert!(projection.available);
    assert!(!projection
        .blocked_scopes
        .contains(&"provider_cooldown_probe_pending".to_string()));

    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(
        startup_trial,
    ) = restored
        .acquire_provider_business_recovery_trial_for_interface(
            "p",
            "default",
            Some("k"),
            Some("m"),
            5_401_009,
        )
        .unwrap()
    else {
        panic!("restored expired cooldown must expose a business trial");
    };
    restored
        .complete_provider_cooldown_probe_failure_with_permit(&startup_trial, 5_401_009)
        .unwrap();
    assert!(
        !reader
            .availability("p", Some("k"), Some("m"), 5_401_010)
            .available
    );

    assert_eq!(
        restored
            .provider_cooldown_probe_keys_due(5_411_009)
            .unwrap(),
        vec![("p".into(), Some("k".into()), Some("m".into()))]
    );
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(
        recovery_trial,
    ) = restored
        .acquire_provider_business_recovery_trial_for_interface(
            "p",
            "default",
            Some("k"),
            Some("m"),
            5_411_009,
        )
        .unwrap()
    else {
        panic!("failed trial must remain retryable");
    };
    assert!(restored
        .complete_provider_business_recovery_success_with_permit(&recovery_trial, 5_411_010)
        .unwrap());
    assert!(
        reader
            .availability("p", Some("k"), Some("m"), 3_611_011)
            .available
    );
    restored
        .flush_persistence()
        .expect("successful trial must remove the durable semantic cooldown");
    let reloaded = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path);
    assert!(
        V3ProviderSessionAvailabilityReader::new(reloaded, scope)
            .availability("p", Some("k"), Some("m"), 3_611_012)
            .available,
        "successful trial must not resurrect after restart"
    );
}

#[test]
fn failed_probe_uses_ten_second_second_probe_cadence() {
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
    let path = std::env::temp_dir().join(format!(
        "routecodex-health-probe-cadence-{}.json",
        std::process::id()
    ));
    let store = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path);
    let action = routecodex_v3_error::V3ProviderFailureAction::recoverable("timeout");
    for offset in 0..5 {
        store
            .record_provider_failure_action("p", "k", "m", &action, 1_000 + offset)
            .unwrap();
    }
    for offset in 0..5 {
        store
            .record_provider_failure_action("p", "k", "m", &action, 1_801_005 + offset)
            .unwrap();
    }
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                5_401_009,
            )
            .unwrap()
    else {
        panic!("expired cooldown must acquire business trial");
    };
    store
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 5_401_009)
        .unwrap();
    assert!(store
        .provider_cooldown_probe_keys_due(5_411_008)
        .unwrap()
        .is_empty());
    assert_eq!(
        store.provider_cooldown_probe_keys_due(5_411_009).unwrap(),
        vec![("p".into(), Some("k".into()), Some("m".into()))]
    );
}

#[test]
fn restart_restores_long_probe_cadence_for_persisted_long_class() {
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
    let path = std::env::temp_dir().join(format!(
        "routecodex-restart-ordinary-long-probes-{}.json",
        std::process::id()
    ));
    let mut coordinator = V3ProviderCooldownCoordinator::new(path.clone());
    coordinator
        .replace_entries(vec![(
            V3ProviderCooldownKey {
                provider_id: "p".into(),
                interface_id: "default".into(),
                auth_alias: Some("k".into()),
                model_id: Some("m".into()),
                failure_class: V3ProviderCooldownFailureClass::ProbeLong,
            },
            61_000,
            61_000,
        )])
        .unwrap();

    let restored = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path);
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                61_000,
            )
            .unwrap()
    else {
        panic!("persisted long-policy cooldown must expose a business trial");
    };
    assert_eq!(permit.provider_id(), "p");
    restored
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 61_000)
        .unwrap();
    assert!(restored
        .provider_cooldown_probe_keys_due(70_999)
        .unwrap()
        .is_empty());
    assert!(restored
        .provider_cooldown_probe_keys_due(71_000)
        .unwrap()
        .contains(&("p".into(), Some("k".into()), Some("m".into()))));
}

#[test]
fn restart_preserves_configured_maximum_probe_interval() {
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
health = { enabled = true, failure_threshold = 3, cooldown_ms = 900000, probe_interval_ms = 120000 }
[providers.p.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!(
        "routecodex-restart-fast-recovery-probes-{}.json",
        std::process::id()
    ));
    let mut coordinator = V3ProviderCooldownCoordinator::new(path.clone());
    coordinator
        .replace_entries(vec![(
            V3ProviderCooldownKey {
                provider_id: "p".into(),
                interface_id: "default".into(),
                auth_alias: Some("k".into()),
                model_id: Some("m".into()),
                failure_class: V3ProviderCooldownFailureClass::ProbeLong,
            },
            61_000,
            61_000,
        )])
        .unwrap();

    let restored = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path);
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(permit) =
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                61_000,
            )
            .unwrap()
    else {
        panic!("restored cooldown must expose a business trial");
    };
    restored
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 61_000)
        .unwrap();
    assert!(restored
        .provider_cooldown_probe_keys_due(70_999)
        .unwrap()
        .is_empty());
    assert!(restored
        .provider_cooldown_probe_keys_due(71_000)
        .unwrap()
        .contains(&("p".into(), Some("k".into()), Some("m".into()))));
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(second) =
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                71_000,
            )
            .unwrap()
    else {
        panic!("second trial permit");
    };
    restored
        .complete_provider_cooldown_probe_failure_with_permit(&second, 71_000)
        .unwrap();
    let routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(third) =
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                101_000,
            )
            .unwrap()
    else {
        panic!("third trial permit");
    };
    restored
        .complete_provider_cooldown_probe_failure_with_permit(&third, 101_000)
        .unwrap();
    assert!(restored
        .provider_cooldown_probe_keys_due(160_999)
        .unwrap()
        .is_empty());
    assert!(restored
        .provider_cooldown_probe_keys_due(161_000)
        .unwrap()
        .contains(&("p".into(), Some("k".into()), Some("m".into()))));
}

#[test]
fn restart_preserves_cooldown_minimum_despite_configured_probe_maximum() {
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
health = { enabled = true, failure_threshold = 3, cooldown_ms = 900000, probe_interval_ms = 120000 }
[providers.p.models.m]
[route_groups.g.pools.default]
targets = [{ kind = "provider_model", provider = "p", model = "m", key = "k", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!(
        "routecodex-restart-bounded-persisted-probe-{}.json",
        std::process::id()
    ));
    let mut coordinator = V3ProviderCooldownCoordinator::new(path.clone());
    coordinator
        .replace_entries(vec![(
            V3ProviderCooldownKey {
                provider_id: "p".into(),
                interface_id: "default".into(),
                auth_alias: Some("k".into()),
                model_id: Some("m".into()),
                failure_class: V3ProviderCooldownFailureClass::ProbeLong,
            },
            30 * 60_000 + 1_000,
            30 * 60_000 + 1_000,
        )])
        .unwrap();
    assert_eq!(
        coordinator.persisted_entries()[0].2,
        30 * 60_000 + 1_000,
        "fixture must persist a probe deadline beyond the configured maximum"
    );

    let restored = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path);
    assert!(restored
        .provider_cooldown_probe_keys_due(0)
        .unwrap()
        .is_empty());
    assert!(matches!(
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                0,
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Contended
    ));
    assert_eq!(
        restored
            .provider_cooldown_probe_keys_due(30 * 60_000 + 1_000)
            .unwrap(),
        vec![("p".into(), Some("k".into()), Some("m".into()))],
        "restart preserves the minimum before recovery becomes eligible"
    );
    assert!(matches!(
        restored
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                30 * 60_000 + 1_000,
            )
            .unwrap(),
        routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::Acquired(_)
    ));
}

#[test]
fn persisted_shared_minimum_requires_current_probe_and_stays_removed() {
    assert_persisted_429_recovery(false);
}

#[test]
fn persisted_advisory_probe_cannot_bypass_the_shared_minimum() {
    assert_persisted_429_recovery(true);
}

fn assert_persisted_429_recovery(advisory: bool) {
    use routecodex_v3_provider_responses::V3ProviderBusinessRecoveryAcquisition::{
        Acquired, Contended, NotRequired,
    };
    let mut manifest = health_disabled_manifest();
    manifest
        .providers
        .get_mut("p")
        .unwrap()
        .health
        .as_mut()
        .unwrap()
        .enabled = true;
    // Advisory probe scheduling cannot bypass a persisted mandatory hour lock.
    manifest
        .providers
        .get_mut("p")
        .unwrap()
        .health
        .as_mut()
        .unwrap()
        .advisory_probe = advisory;
    let path = std::env::temp_dir().join(format!(
        "routecodex-shared-health-{}-{advisory}.json",
        std::process::id()
    ));
    let store = V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path.clone());
    let classified = routecodex_v3_error::build_v3_error_02_classified_from_v3_error_01(
        routecodex_v3_error::build_v3_error_01_source_raised_external(
            routecodex_v3_error::V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_http_429",
            "real controlled429",
            routecodex_v3_error::V3ExternalErrorLink {
                kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                status: Some(429),
                code: Some("HTTP_429".into()),
                provider_id: Some("p".into()),
                upstream_request_id: None,
                message: Some("real controlled429".into()),
            },
        ),
    );
    let action =
        routecodex_v3_error::build_v3_provider_failure_action_from_v3_error_02(&classified);
    for time in 100..109 {
        store
            .record_provider_failure_action("p", "k", "m", &action, time)
            .unwrap();
    }
    let tenth = store
        .record_provider_failure_action("p", "k", "m", &action, 120_101)
        .unwrap();
    assert!(tenth.available);
    let committed = store
        .record_provider_failure_action("p", "k", "m", &action, 120_102)
        .unwrap();
    assert!(committed.cooldown);
    let now = 3_720_102;
    assert_eq!(committed.cooldown_until_ms, Some(now));
    assert!(matches!(
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                now - 1
            )
            .unwrap(),
        Contended
    ));
    store.flush_persistence().unwrap();
    drop(store);
    let restored =
        V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path.clone());
    assert!(
        !restored
            .scheduling_projection("p", "k", "m", 1, 1, now - 1)
            .unwrap()
            .available,
        "a persisted 429 hold must block during its window"
    );
    let entries = V3ProviderCooldownCoordinator::load(path.clone())
        .unwrap()
        .persisted_rate_limit_episodes();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].1.failure_count, 0, "429 keeps a separate count");
    assert_eq!(entries[0].1.real_429_count, 11);
    assert_eq!(entries[0].1.last_failure_at_ms, Some(120_102));
    assert!(entries[0].1.probe_required);
    assert_eq!(entries[0].1.short_cooldown_until_ms, None);
    assert_eq!(entries[0].1.not_before_ms, Some(now));
    assert!(
        restored
            .cooldown_entries(now)
            .iter()
            .all(|entry| entry.state != "probing"),
        "restart cannot inherit an active physical owner"
    );
    let acquire = |store: &V3ProviderHealthStore| {
        store
            .acquire_provider_business_recovery_trial_for_interface(
                "p",
                "default",
                Some("k"),
                Some("m"),
                now,
            )
            .unwrap()
    };
    let Acquired(permit) = acquire(&restored) else {
        panic!("restoring the long 429 episode must retain its business trial");
    };
    assert!(matches!(acquire(&restored), Contended));
    assert!(restored
        .complete_provider_business_recovery_success_with_permit(&permit, now)
        .unwrap());
    restored.flush_persistence().unwrap();
    drop(restored);
    let restored =
        V3ProviderHealthStore::from_manifest_with_persistence_path(&manifest, path.clone());
    assert!(matches!(acquire(&restored), NotRequired));
    assert!(
        restored
            .scheduling_projection("p", "k", "m", 1, 1, now)
            .unwrap()
            .available
    );
    drop(restored);
    std::fs::remove_file(path).unwrap();
}
