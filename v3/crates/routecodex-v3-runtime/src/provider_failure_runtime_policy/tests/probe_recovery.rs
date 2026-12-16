use super::*;

#[test]
fn cancelled_business_recovery_trial_releases_exact_generation() {
    let manifest = target_resolution_manifest("unpolled_trial_guard");
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let now_ms = v3_relay_provider_policy_now_epoch_ms().unwrap();
    let seed_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("test cooldown");
    let stage1_seed_ms = now_ms.saturating_sub(
        routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms
            + routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
            + 1,
    );
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &seed_action,
                stage1_seed_ms,
            )
            .unwrap();
    }
    let seed_now_ms = now_ms.saturating_sub(
        routecodex_v3_config::internal::v3_internal_health_policy().recoverable_cooldown_ms,
    );
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &seed_action,
                seed_now_ms,
            )
            .unwrap();
    }
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    assert!(control
        .acquire_business_recovery_trial(
            &health.store,
            "primary",
            "default",
            "key1",
            "gpt-test",
            now_ms,
        )
        .unwrap());
    drop(control);
    let entries = health.store.cooldown_entries(now_ms);
    let trial = entries.iter().find(|entry| entry.kind == "probe").unwrap();
    assert_ne!(
        trial.state, "probing",
        "dropping an unpolled trial must release its health ownership"
    );
    assert_eq!(trial.failure_count, Some(0));
    let retry_control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    assert!(retry_control
        .acquire_business_recovery_trial(
            &health.store,
            "primary",
            "default",
            "key1",
            "gpt-test",
            now_ms,
        )
        .unwrap());
}

#[test]
fn post_commit_sse_failure_enters_provider_cooldown_after_ten_same_errors() {
    let manifest = target_resolution_manifest("post_commit_sse_single_retryable");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(
        "post_commit_sse_single_retryable",
        "post_commit_sse_single_retryable",
        "single-failure-session",
    )
    .expect("single failure session scope");
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_response_sse_stream",
        "Responses SSE event must be a JSON object",
    );

    let stage1_seed_ms = v3_relay_provider_policy_now_epoch_ms()
        .expect("current epoch")
        .saturating_sub(
            routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
                + 5_000,
        );
    let stage1_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("stage 1");
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &stage1_action,
                stage1_seed_ms,
            )
            .unwrap();
    }

    for _attempt in 0..5 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-commit SSE failure must remain a recoverable observation");

        let projection =
            routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
                &health,
                "primary",
                "key1",
                "gpt-test",
                1,
                1,
                v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
            );
        assert_eq!(
            projection.available,
            _attempt != 4,
            "the fifth stage-2 typed recoverable post-commit SSE failure must cool the exact identity"
        );
        assert_eq!(
            projection
                .blocked_scopes
                .iter()
                .any(|scope| scope == "provider_cooldown_probe_pending"),
            _attempt == 4,
            "only the committed fifth stage-2 failure owns a recovery probe"
        );
    }
}

#[test]
fn business_success_resets_post_commit_streak_and_preserves_committed_cooldown() {
    let manifest = target_resolution_manifest("post_commit_sse_success_reset");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(
        "post_commit_sse_success_reset",
        "post_commit_sse_success_reset",
        "success-reset-session",
    )
    .expect("success reset session scope");
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_response_sse_stream",
        "Responses SSE event must be a JSON object",
    );

    let stage1_seed_ms = v3_relay_provider_policy_now_epoch_ms()
        .expect("current epoch")
        .saturating_sub(
            routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
                + 5_000,
        );
    let stage1_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("stage 1");
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &stage1_action,
                stage1_seed_ms,
            )
            .unwrap();
    }

    for _ in 0..5 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-commit SSE failure observation");
    }
    let success = health
        .store()
        .record_provider_key_success(
            "primary",
            "key1",
            "gpt-test",
            v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
        )
        .expect("non-owner success must not alter the committed episode");
    assert_eq!(
        success.failure_streak, 5,
        "a dispatched attempt without the trial cannot reset the episode"
    );
    assert!(!success.available);
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let ready = v3_relay_provider_policy_now_epoch_ms().unwrap() + 3_600_000;
    assert!(health
        .acquire_business_recovery_trial(&control, "primary", "default", "key1", "gpt-test", ready,)
        .unwrap());
    health
        .record_provider_success_with_business_recovery(
            &control,
            &crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
            &session,
            "primary",
            "default",
            Some("key1"),
            Some("gpt-test"),
            ready,
        )
        .unwrap();

    let projection =
        routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
            &health,
            "primary",
            "key1",
            "gpt-test",
            1,
            1,
            v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
        );
    assert!(
        projection.available,
        "the exact identity must be immediately routable after the owned business trial"
    );

    for _ in 0..4 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-success failure observation");
    }
    let after_post_success_failures =
        routecodex_v3_provider_responses::V3ProviderSchedulingReader::scheduling_projection(
            &health,
            "primary",
            "key1",
            "gpt-test",
            1,
            1,
            v3_relay_provider_policy_now_epoch_ms().expect("current epoch"),
        );
    assert!(
        after_post_success_failures.available,
        "the owned success resets the streak so nine subsequent failures stay below threshold"
    );
}

#[test]
fn ten_post_commit_sse_failures_start_recovery_probe_after_five_seconds() {
    let manifest = target_resolution_manifest("post_commit_sse_probe_due");
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let session = test_provider_failure_scope(
        "post_commit_sse_probe_due",
        "post_commit_sse_probe_due",
        "probe-due-session",
    )
    .expect("probe due session scope");
    let source = build_v3_error_01_source_raised(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_response_sse_stream",
        "Responses SSE event must be a JSON object",
    );
    let before_failures_ms = v3_relay_provider_policy_now_epoch_ms().expect("current epoch");
    let stage1_seed_ms = before_failures_ms.saturating_sub(
        routecodex_v3_config::internal::v3_internal_health_policy().tiered_stage1_cooldown_ms
            + 5_000,
    );
    let stage1_action = routecodex_v3_error::V3ProviderFailureAction::recoverable("stage 1");
    for _ in 0..5 {
        health
            .store
            .record_provider_failure_action(
                "primary",
                "key1",
                "gpt-test",
                &stage1_action,
                stage1_seed_ms,
            )
            .unwrap();
    }

    for _ in 0..5 {
        health
            .record_post_commit_provider_stream_failure_from_source(
                &session,
                "primary",
                Some("key1"),
                Some("gpt-test"),
                &source,
            )
            .expect("post-commit SSE failure observation");
    }

    assert!(
        health
            .store()
            .provider_cooldown_probe_keys_due(before_failures_ms + 4_999)
            .expect("provider cooldown probe query")
            .is_empty(),
        "the recovery probe must not be due before five seconds"
    );
    let after_failures_ms = v3_relay_provider_policy_now_epoch_ms().expect("current epoch");
    let probe_keys = health
        .store()
        .provider_cooldown_probe_keys_due(after_failures_ms + 5_000)
        .expect("provider cooldown probe query");
    assert_eq!(
        probe_keys,
        vec![(
            "primary".to_string(),
            Some("key1".to_string()),
            Some("gpt-test".to_string()),
        )],
        "ten post-commit SSE failures must enter the recovery probe cadence at 5s"
    );
}
