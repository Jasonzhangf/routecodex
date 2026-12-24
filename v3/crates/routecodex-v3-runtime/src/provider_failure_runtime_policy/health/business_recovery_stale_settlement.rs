use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    V3ProviderIdentityRef, V3ProviderKeyRef, V3ProviderSchedulingProjection,
};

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

    health
        .store()
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(PROVIDER, Some(KEY), Some(MODEL)),
            INTERFACE,
            "probe",
            1_000,
            1_000,
        )
        .expect("seed current episode");
    assert!(control
        .acquire_business_recovery_trial(&health.store(), PROVIDER, INTERFACE, KEY, MODEL, 2_000,)
        .expect("acquire owned trial"));
    // A newer episode replaces the permit's deadline while the old trial is
    // still held. Its success belongs to the old episode and must be inert.
    health
        .store()
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(PROVIDER, Some(KEY), Some(MODEL)),
            INTERFACE,
            "probe",
            60_000,
            2_010,
        )
        .expect("replace current episode");
    let newer = projection(&health, 2_011);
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
            2_020,
        )
        .expect("stale success is ignored without an operator failure");
    // A superseded result must not mutate the ordinary health state of the
    // replacement episode: score, weight, availability and generation stay
    // untouched, and the episode keeps its cooling deadline.
    let settled = projection(&health, 2_021);
    assert!(!settled.available, "the replacement episode remains cooled");
    assert_eq!(
        settled.score_generation, newer.score_generation,
        "a superseded recovery result must not advance the health generation"
    );
    assert_eq!(
        settled.score_milli, newer.score_milli,
        "a superseded recovery result must not rewrite the health score"
    );
    assert_eq!(settled.base_weight, newer.base_weight);
    assert_eq!(settled.effective_weight_milli, newer.effective_weight_milli);
    // The inherited single-flight marker belongs to the superseded permit
    // itself (same acquisition id), so settling that permit releases its own
    // ownership. A marker owned by another acquisition stays untouched: that
    // contract is locked by `late_probe_outcomes_cannot_release_replacement_or_sibling_owners`.
    assert_eq!(
        settled.blocked_scopes,
        vec!["provider_cooldown_probe_pending".to_string()],
        "the superseded permit releases its own single-flight ownership only"
    );
    assert!(
        control
            .acquire_business_recovery_trial(
                &health.store(),
                PROVIDER,
                INTERFACE,
                KEY,
                MODEL,
                62_011,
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
    assert!(after.score_generation > before.score_generation);
}

#[test]
fn current_owned_business_recovery_success_clears_the_episode() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let manifest = manifest();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_tests(&manifest);
    let control =
        crate::execution_control::V3RequestExecutionControl::from_manifest(&manifest, "recovery")
            .expect("request execution control");
    health
        .store()
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(PROVIDER, Some(KEY), Some(MODEL)),
            INTERFACE,
            "probe",
            1_000,
            1_000,
        )
        .expect("seed current episode");
    assert!(control
        .acquire_business_recovery_trial(&health.store(), PROVIDER, INTERFACE, KEY, MODEL, 2_000,)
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
            2_001,
        )
        .expect("current owned success settles");
    assert!(
        projection(&health, 2_002).available,
        "the matching governed success clears the episode"
    );
}
