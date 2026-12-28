use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{V3ProviderKeyRef, V3ProviderSchedulingProjection};

const PROVIDER: &str = "recovery-provider";
const INTERFACE: &str = "responses";
const KEY: &str = "key-a";
const MODEL: &str = "model-a";
static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn manifest() -> V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.recovery]
bind = "127.0.0.1"
port = 5555
routing_group = "recovery"
endpoints = ["responses"]
[servers.recovery.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.recovery-provider]
type = "responses"
base_url = "http://recovery.invalid/v1"
default_model = "model-a"
auth = { type = "api_key", entries = [{ alias = "key-a", env = "RECOVERY_KEY" }] }
[providers.recovery-provider.models.model-a]
wire_name = "model-a"
[route_groups.recovery.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "recovery-provider", model = "model-a", key = "key-a", priority = 1 }]
"#;
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(source).expect("stale settlement authoring"),
    )
    .expect("stale settlement manifest")
}

fn health_scope(session_id: &str) -> V3ProviderFailureSessionScope {
    V3ProviderFailureSessionScope::new("recovery", "recovery", session_id)
        .expect("valid health scope")
}

fn projection(
    health: &V3ProviderFailureRuntimeHealth,
    now_ms: u64,
) -> V3ProviderSchedulingProjection {
    health
        .store()
        .scheduling_projection_for_key_with_interface(
            V3ProviderKeyRef::new(PROVIDER, KEY, MODEL),
            INTERFACE,
            1,
            1,
            now_ms,
        )
        .expect("health projection")
}

#[test]
fn superseded_business_recovery_success_does_not_mutate_newer_episode_or_skip_ordinary_success() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let manifest = manifest();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "recovery")
            .expect("request execution control");
    let scope = health_scope("stale-success");
    let receipt = crate::attempt_receipt::V3AttemptSuccessReceipt::from_buffered_terminal_attempt();

    let outage =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("controlled network outage");
    for _ in 0..3 {
        health
            .store()
            .record_provider_failure_action_for_interface(
                PROVIDER, INTERFACE, KEY, MODEL, &outage, 1_000,
            )
            .expect("seed cooling episode");
    }
    assert!(control
        .acquire_business_recovery_trial(&health.store(), PROVIDER, INTERFACE, KEY, MODEL, 11_000,)
        .expect("acquire owned trial"));
    // A failure while the trial is outstanding replaces the Probing episode
    // with the next backoff Cooling episode and invalidates the old permit.
    health
        .store()
        .record_provider_failure_action_for_interface(
            PROVIDER, INTERFACE, KEY, MODEL, &outage, 11_000,
        )
        .expect("replacement failure invalidates trial");
    let newer = projection(&health, 11_001);
    assert!(!newer.available, "the replacement episode remains cooled");

    health
        .record_provider_success_with_business_recovery(
            &control,
            &receipt,
            &scope,
            PROVIDER,
            INTERFACE,
            Some(KEY),
            Some(MODEL),
            11_002,
        )
        .expect("stale success is ignored without an operator failure");
    let settled = projection(&health, 11_003);
    assert!(!settled.available, "the replacement episode remains cooled");
    assert_eq!(
        settled.score_generation, newer.score_generation,
        "a superseded recovery result must not advance the health generation"
    );
    assert_eq!(settled.score_milli, newer.score_milli);
    assert_eq!(settled.base_weight, newer.base_weight);
    assert_eq!(settled.effective_weight_milli, newer.effective_weight_milli);
    assert_eq!(
        settled.blocked_scopes,
        vec!["provider_cooldown_probe_pending".to_string()]
    );
    assert!(
        control
            .acquire_business_recovery_trial(
                &health.store(),
                PROVIDER,
                INTERFACE,
                KEY,
                MODEL,
                31_000,
            )
            .expect("replacement trial must stay acquirable"),
        "the replacement episode must own a trial instead of inheriting a dead marker"
    );

    // A request with no recovery ownership still takes the ordinary success
    // path. This guards against turning stale-result filtering into a blanket
    // success suppression.
    let ordinary_health = V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
    let ordinary_control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "recovery")
            .expect("ordinary request control");
    let before = projection(&ordinary_health, 3_000);
    ordinary_health
        .record_provider_success_with_business_recovery(
            &ordinary_control,
            &receipt,
            &health_scope("ordinary-success"),
            PROVIDER,
            INTERFACE,
            Some(KEY),
            Some(MODEL),
            3_000,
        )
        .expect("ordinary success applies");
    let after = projection(&ordinary_health, 3_001);
    assert!(after.available);
    assert_eq!(after.available, before.available);
}

#[test]
fn current_owned_business_recovery_success_clears_the_episode() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let manifest = manifest();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "recovery")
            .expect("request execution control");
    let outage =
        routecodex_v3_error::V3ProviderFailureAction::recoverable("controlled network outage");
    for _ in 0..3 {
        health
            .store()
            .record_provider_failure_action_for_interface(
                PROVIDER, INTERFACE, KEY, MODEL, &outage, 1_000,
            )
            .expect("seed cooling episode");
    }
    assert!(control
        .acquire_business_recovery_trial(&health.store(), PROVIDER, INTERFACE, KEY, MODEL, 11_000,)
        .expect("acquire current trial"));
    health
        .record_provider_success_with_business_recovery(
            &control,
            &crate::attempt_receipt::V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
            &health_scope("current-success"),
            PROVIDER,
            INTERFACE,
            Some(KEY),
            Some(MODEL),
            11_001,
        )
        .expect("current owned success settles");
    assert!(
        projection(&health, 11_002).available,
        "the matching governed success clears the episode"
    );
}
