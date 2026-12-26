include!("../../tests/support/kernel_unit.rs");

#[test]
fn direct_terminal_receipt_requires_the_current_complete_http_witness() {
    use crate::operation_runner::{
        derive_request_finalize_reason, V3RequestFinalizeReason as Reason,
    };
    let witness = V3ExternalHttpWitness::new(429, vec![], b"limited".to_vec());
    for (disposition, reason) in [
        (
            V3ProviderTerminalDisposition::ExternalHttp(witness.clone()),
            Reason::UnqualifiedTerminal,
        ),
        (
            V3ProviderTerminalDisposition::ProjectExternalHttp(witness),
            Reason::QualifiedFinalHttpProjection,
        ),
        (
            V3ProviderTerminalDisposition::NoResponse,
            Reason::UnqualifiedTerminal,
        ),
    ] {
        assert_eq!(
            derive_request_finalize_reason(false, false, Some(&disposition), None),
            reason
        );
    }
}

#[tokio::test]
async fn direct_terminal_receipt_preserves_fsm_failure_and_private_evidence() {
    use super::direct_runtime_helpers::{
        apply_v3_direct_policy_result, V3DirectPolicyApplyOptions, V3DirectPolicyStepOutcome,
        V3DirectProviderFailurePolicyResult,
    };
    use crate::operation_runner::{V3RequestExecutionDriver, V3RequestFinalizeReason as Reason};
    let manifest = test_manifest();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        test_failure_session_scope("default"),
        "terminal".into(),
        "terminal-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let now = v3_direct_selection_now_ms(&health).unwrap();
    let selected = test_protocol_plan(&manifest, raw, health, now)
        .decision
        .target;
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "rate_limit_error",
        "limited",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: None,
            provider_id: Some(selected.candidate.provider_id.clone()),
            upstream_request_id: None,
            message: None,
        },
    );
    let decision = V3ErrorHandlingCenter::decide_provider(
        routecodex_v3_error::V3ErrorHandlingCenterInput {
            source: source.clone(),
            action_scope: V3ErrorActionScope::None,
            candidates_remaining: 0,
            source_status: Some(429),
        },
        false,
    );
    let apply = |driver: &mut V3RequestExecutionDriver, witness| {
        let result = apply_v3_direct_policy_result(
            V3DirectProviderFailurePolicyResult {
                decision: decision.clone(),
                retry_selected: None,
                event: None,
                durability_diagnostic: None,
            },
            &selected,
            "responses",
            "json",
            None,
            &mut vec![],
            1,
            Some(witness),
            &mut vec![],
            None,
            None,
            Ok(source.clone()),
            &crate::hooks::register_responses_direct_hooks(),
            V3DirectPolicyApplyOptions {
                failed_attempt_evidence: None,
                observability_status: None,
                terminal_timing: None,
                release_after_error: None,
            },
            Some(driver),
        );
        let V3DirectPolicyStepOutcome::Return(output) = result else {
            panic!("expected terminal")
        };
        output
    };
    let witness = V3ExternalHttpWitness::new(429, vec![], b"limited".to_vec());
    let mut driver = V3RequestExecutionDriver::start(
        "direct",
        "terminal",
        crate::operation_runner::V3RequestOriginKind::ClientEntry,
    )
    .unwrap();
    let output = apply(
        &mut driver,
        witness.clone().with_body_read_failure("truncated"),
    );
    assert!(matches!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(_))
    ));
    let rejected = apply(&mut driver, witness.clone());
    assert_eq!(rejected.diagnostic_cause.as_ref(), Some(&source));
    assert_eq!(
        rejected.diagnostic_source.as_ref().unwrap().source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        rejected.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert_eq!(driver.attempt_cleanups().len(), 1);
    assert_eq!(
        driver.finalize_receipt().unwrap().reason,
        Reason::UnqualifiedTerminal
    );
    let mut fresh = V3RequestExecutionDriver::start(
        "direct",
        "complete",
        crate::operation_runner::V3RequestOriginKind::ClientEntry,
    )
    .unwrap();
    let complete = apply(
        &mut fresh,
        V3ExternalHttpWitness::new(429, vec![], b"limited".to_vec()),
    );
    assert!(matches!(
        complete.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ProjectExternalHttp(_))
    ));
    assert_eq!(
        fresh.finalize_receipt().unwrap().reason,
        Reason::QualifiedFinalHttpProjection
    );
}

#[test]
fn direct_successor_compact_block_keeps_its_own_reason_and_clears_without_a_retry() {
    use crate::provider_failure_runtime_policy::observe_v3_failure_successor_candidates;
    let manifest = provider_concurrency_two_provider_manifest("sent", "blocked", 80);
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "compact".into(),
        "compact-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let now = v3_direct_selection_now_ms(&health).unwrap();
    let mut expanded = test_protocol_plan(&manifest, raw, health.clone(), now).expanded;
    expanded.route.estimated_history_turns = Some(1);
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    control.record_dispatched_provider_failure("sent");
    health.record_session_turn_limit(&scope, "blocked");
    let observe = || {
        observe_v3_failure_successor_candidates(
            &expanded,
            &health.session_bound_availability(&scope),
            &health,
            Some(&control),
            &scope,
            None,
            now,
            0,
        )
    };
    let blocked = observe();
    assert_eq!(blocked.remaining, 0);
    assert!(
        blocked
            .exhausted_attempted_candidates
            .iter()
            .any(|key| key.starts_with("blocked:")
                && key.ends_with(":session_blocked_until_compact")),
        "{:?}",
        blocked.exhausted_attempted_candidates
    );
    health.clear_turn_limits_after_compaction(
        &scope,
        health.compaction_turn_limit_generation(&scope).unwrap(),
        &crate::nodes::V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
    );
    assert_eq!(
        observe().retry_alternative.unwrap().candidate.provider_id,
        "blocked"
    );
    assert!(control.is_provider_excluded("sent"));
}

#[tokio::test]
async fn direct_expired_sse_timeout_releases_owned_trial_without_deferring_it() {
    use crate::execution_control::V3RequestExecutionControl;
    use futures_util::{stream, StreamExt};
    use routecodex_v3_provider_responses::V3ProviderIdentityRef;

    let mut manifest = provider_concurrency_two_provider_manifest("trial", "backup", 80);
    manifest
        .servers
        .get_mut("test")
        .unwrap()
        .execution
        .as_mut()
        .unwrap()
        .attempt_store
        .residence_timeout_ms = 1;
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "trial".into(),
        "trial-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let now = v3_direct_selection_now_ms(&health).unwrap();
    let plan = test_protocol_plan(&manifest, raw, health.clone(), now);
    let selected = plan.decision.target;
    let c = &selected.candidate;
    assert_eq!(c.provider_id, "trial");
    assert_eq!(plan.expanded.candidates[1].provider_id, "backup");
    let store = health.store();
    store
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(&c.provider_id, Some(&c.auth_alias), Some(&c.model_id)),
            &c.interface_id,
            "probe",
            1_000,
            now - 1_000,
        )
        .unwrap();
    let acquire = |control: &V3RequestExecutionControl| {
        control
            .acquire_business_recovery_trial(
                &store,
                &c.provider_id,
                &c.interface_id,
                &c.auth_alias,
                &c.model_id,
                now,
            )
            .unwrap()
    };
    let control = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    let next = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    assert!(acquire(&control));
    assert!(!acquire(&next));
    let first = b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"early\"}\n\n".to_vec();
    let mut stream = crate::shared_parts::observed_sse_client_stream_with_timeout(
        c.provider_id.clone(),
        Box::pin(stream::iter([Ok(first.into())]).chain(stream::pending())),
        V3RuntimeStreamObservation::default(),
        Duration::from_millis(20),
        None,
    );
    assert!(stream.next().await.unwrap().is_ok());
    let source = expect_ordinary_source(stream.next().await.unwrap());
    assert_eq!(source.code, "provider_response_sse_inter_event_timeout");
    // With an eligible backup provider, even an expired SSE timeout MUST switch.
    let switch_result = run_v3_direct_provider_failure_policy(
        &V3DirectProviderFailurePolicyContext {
            manifest: Some(&manifest),
            failure_session_scope: &scope,
            provider_health: &health,
            recovery_control: Some(&control),
            availability: &health.session_bound_availability(&scope),
            expanded: Some(&plan.expanded),
            deterministic_sample: 0,
        },
        &selected,
        source.clone(),
        200,
        &mut V3DirectProviderFailurePolicyState {
            trace: &mut Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        switch_result.decision.action,
        V3Error05ExecutionAction::Reselect
    );
    assert_eq!(
        switch_result
            .retry_selected
            .as_ref()
            .expect("must select backup provider")
            .candidate
            .provider_id,
        "backup"
    );
    let switch_event = switch_result.event.unwrap();
    assert_eq!(switch_event.action, "switch_provider");
    assert!(switch_event.next_provider_key.is_some());

    // When truly exhausted (no remaining eligible backup), an expired SSE
    // timeout projects terminal and releases the owned trial cleanly without a
    // cadence penalty. Use a fresh control/store so the switch assertion above
    // has not already deferred the trial episode.
    let exhausted_health =
        V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let exhausted_store = exhausted_health.store();
    exhausted_store
        .add_cooldown_entry_for_interface(
            V3ProviderIdentityRef::new(&c.provider_id, Some(&c.auth_alias), Some(&c.model_id)),
            &c.interface_id,
            "probe",
            1_000,
            now - 1_000,
        )
        .unwrap();
    let acquire_exhausted = |ctrl: &V3RequestExecutionControl| {
        ctrl.acquire_business_recovery_trial(
            &exhausted_store,
            &c.provider_id,
            &c.interface_id,
            &c.auth_alias,
            &c.model_id,
            now,
        )
        .unwrap()
    };
    let exhausted_control = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    let exhausted_next = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    assert!(acquire_exhausted(&exhausted_control));
    assert!(!acquire_exhausted(&exhausted_next));
    let mut exhausted_expanded = plan.expanded.clone();
    exhausted_expanded
        .candidates
        .retain(|candidate| candidate.provider_id == "trial");
    let result = run_v3_direct_provider_failure_policy(
        &V3DirectProviderFailurePolicyContext {
            manifest: Some(&manifest),
            failure_session_scope: &scope,
            provider_health: &exhausted_health,
            recovery_control: Some(&exhausted_control),
            availability: &exhausted_health.session_bound_availability(&scope),
            expanded: Some(&exhausted_expanded),
            deterministic_sample: 0,
        },
        &selected,
        source,
        200,
        &mut V3DirectProviderFailurePolicyState {
            trace: &mut Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        result.decision.action,
        V3Error05ExecutionAction::ProjectTerminal
    );
    assert!(result.retry_selected.is_none());
    let event = result.event.unwrap();
    assert!(event.next_provider_key.is_none());
    assert_eq!(event.action, "terminal_default_floor_exhausted");
    assert!(
        acquire_exhausted(&exhausted_next),
        "terminal failure must release the owned trial without a cadence penalty"
    );
    assert!(
        !acquire_exhausted(&exhausted_control),
        "the next request must hold a real exclusive trial, not an erased cooldown"
    );
    assert_eq!(event.health_state, "last_candidate_terminal");
    assert_eq!(event.failure_count, 0);
    assert_eq!(event.cooldown_until_ms, None);
}

#[tokio::test]
async fn direct_ordinary_429_streak_uses_the_failure_observation_time() {
    let manifest = provider_concurrency_two_key_then_other_provider_manifest(
        "observed_429",
        "observed_429_spare",
        80,
    );
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "observe-429".into(),
        "observe-429-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let now = v3_direct_selection_now_ms(&health).unwrap();
    let plan = test_protocol_plan(&manifest, raw, health.clone(), now);
    let selected = plan.decision.target;
    let source = crate::shared_parts::direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "rate_limit_error",
        "rate limited",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(429),
            code: Some("rate_limit_error".into()),
            provider_id: Some(selected.candidate.provider_id.clone()),
            upstream_request_id: None,
            message: Some("rate limited".into()),
        },
    )
    .unwrap();
    for offset in 0..9 {
        record_v3_direct_provider_failure_record(
            &health,
            None,
            &scope,
            &selected,
            &source,
            429,
            now - 125_000 + offset * 1_000,
        )
        .unwrap();
    }
    let availability = health.session_bound_availability(&scope);
    let result = run_v3_direct_provider_failure_policy(
        &V3DirectProviderFailurePolicyContext {
            manifest: Some(&manifest),
            failure_session_scope: &scope,
            provider_health: &health,
            recovery_control: Some(
                &crate::execution_control::V3RequestExecutionControl::for_isolated_tests(),
            ),
            availability: &availability,
            expanded: Some(&plan.expanded),
            deterministic_sample: 0,
        },
        &selected,
        source.clone(),
        429,
        &mut V3DirectProviderFailurePolicyState {
            trace: &mut Vec::new(),
        },
        None,
    )
    .await
    .unwrap();
    assert!(matches!(
        result.decision.action,
        V3Error05ExecutionAction::Reselect
    ));
    assert!(
        health.store().cooldown_entries(now).is_empty(),
        "the tenth 429 observed after 120 seconds must remain routable"
    );
    let next = v3_direct_selection_now_ms(&health).unwrap() + 1;
    let eleventh = record_v3_direct_provider_failure_record(
        &health, None, &scope, &selected, &source, 429, next,
    )
    .unwrap();
    assert_eq!(eleventh.failure_count, 11);
    assert_eq!(eleventh.cooldown_until_ms, Some(next + 3_600_000));
}

async fn assert_first_byte_timeout_excludes_failed_provider(
    source_stage: &'static str,
    code: &'static str,
    // The in-flight counter is process-global, so call sites that run in
    // parallel must not share provider identities or one test's reserved slot
    // saturates the other test's candidate pool.
    failed_provider: &'static str,
    sibling_provider: &'static str,
) {
    use crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth;
    use routecodex_v3_error::V3Error05ExecutionAction;

    let manifest = provider_concurrency_two_key_then_other_provider_manifest(
        failed_provider,
        sibling_provider,
        80,
    );
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "hang-sibling".into(),
        "hang-sibling-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let plan = test_protocol_plan(&manifest, raw, health.clone(), 0);
    let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
        route: plan.expanded.route.clone(),
        candidate: plan.expanded.candidates[0].clone(),
        candidate_count: plan.expanded.candidates.len(),
        unavailable_candidates: Vec::new(),
        attempts: 1,
        default_floor_protected: false,
        occurrence: plan.expanded.candidates[0].occurrences[0].clone(),
        active_selection: None,
        account_rotation: None,
        selected_via_auto_cooldown_revival: false,
    };
    let selected_key = candidate_key(&selected.candidate);
    let sibling_key = candidate_key(&plan.expanded.candidates[1]);
    let other_provider_key = candidate_key(&plan.expanded.candidates[2]);
    assert_eq!(selected.candidate.provider_id, failed_provider);
    assert_eq!(selected.candidate.auth_alias, "key1");
    assert_eq!(sibling_key, format!("{failed_provider}:default:key2:test"));
    assert_eq!(
        other_provider_key,
        format!("{sibling_provider}:default:key:test")
    );

    let availability = health.session_bound_availability(&scope);
    let source = crate::shared_parts::direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        source_stage,
        code,
        "provider did not produce a first byte within the configured first-frame timeout",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: None,
            code: Some(code.to_string()),
            provider_id: Some(failed_provider.to_string()),
            upstream_request_id: None,
            message: Some(
                "provider did not produce a first byte within the configured first-frame timeout"
                    .to_string(),
            ),
        },
    )
    .expect("typed first-byte timeout source");
    let mut trace = Vec::new();
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let result = run_v3_direct_provider_failure_policy(
        &V3DirectProviderFailurePolicyContext {
            manifest: Some(&manifest),
            failure_session_scope: &scope,
            provider_health: &health,
            recovery_control: Some(&control),
            availability: &availability,
            expanded: Some(&plan.expanded),
            deterministic_sample: 0,
        },
        &selected,
        source,
        502,
        &mut V3DirectProviderFailurePolicyState { trace: &mut trace },
        None,
    )
    .await
    .expect("first-byte timeout policy");
    let matches_reselect = matches!(result.decision.action, V3Error05ExecutionAction::Reselect);
    if !matches_reselect {
        let tracker =
            routecodex_v3_provider_responses::in_flight_tracker::V3InFlightTracker::process_shared(
            );
        panic!(
            "{code} must reselect away from the failed provider: {:?}; exhaustion={:?}; in_flight_a_key1={} a_key2={} b={}",
            result.decision.action,
            result.decision.exhaustion,
            tracker.in_flight(&format!("{failed_provider}:key1")),
            tracker.in_flight(&format!("{failed_provider}:key2")),
            tracker.in_flight(&format!("{sibling_provider}:key")),
        );
    }
    let retry_key = result
        .event
        .as_ref()
        .and_then(|event| event.next_provider_key.clone())
        .expect("first-byte timeout must publish the concrete next candidate");
    assert_eq!(
        retry_key, other_provider_key,
        "{code} must select another Provider before any sibling auth key"
    );
    let _ = (&selected_key, &sibling_key);
    assert!(
        control
            .dispatched_failed_providers()
            .contains(failed_provider),
        "failed provider must be excluded in RequestExecutionControl"
    );
    assert!(
        !control
            .dispatched_failed_providers()
            .contains(sibling_provider),
        "another provider stays eligible for this request"
    );
}

#[tokio::test]
async fn transport_hang_excludes_failed_provider_for_the_request() {
    assert_first_byte_timeout_excludes_failed_provider(
        "V3Transport13ResponsesHttpRequest",
        routecodex_v3_error::V3_TRANSIENT_TRANSPORT_HANG_CODE,
        "hang_transport_a",
        "hang_transport_b",
    )
    .await;
}

#[tokio::test]
async fn sse_first_event_timeout_excludes_failed_provider_for_the_request() {
    assert_first_byte_timeout_excludes_failed_provider(
        "V3ProviderResp14Raw",
        "provider_response_sse_first_event_timeout",
        "hang_sse_a",
        "hang_sse_b",
    )
    .await;
}

#[tokio::test]
async fn relay_serialized_tool_recovery_is_typed_exact_and_health_neutral() {
    use crate::provider_failure_runtime_policy::{
        run_v3_relay_provider_failure_policy_with_response_source,
        V3RelayProviderFailurePolicyContext, V3RelayProviderFailurePolicyState,
    };
    let manifest =
        provider_concurrency_two_provider_manifest("relay_markup_a", "relay_markup_b", 50);
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "relay-markup".into(),
        "relay-markup-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let plan = test_protocol_plan(&manifest, raw, health.clone(), 0);
    let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
        route: plan.expanded.route.clone(),
        candidate: plan.expanded.candidates[0].clone(),
        candidate_count: 2,
        unavailable_candidates: vec![],
        attempts: 1,
        default_floor_protected: false,
        occurrence: plan.expanded.candidates[0].occurrences[0].clone(),
        active_selection: None,
        account_rotation: None,
        selected_via_auto_cooldown_revival: false,
    };
    let key = candidate_key(&selected.candidate);
    let before: Vec<_> = plan
        .expanded
        .candidates
        .iter()
        .map(|candidate| {
            health.availability_for_interface(
                &candidate.provider_id,
                &candidate.interface_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
                0,
            )
        })
        .collect();
    let mut trace = Vec::new();
    let mut last = None;
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let result = run_v3_relay_provider_failure_policy_with_response_source(
        &V3RelayProviderFailurePolicyContext {
            recovery_control: Some(&control),
            manifest: &manifest,
            captured_target_09: Some(&plan.expanded),
            failure_session_scope: scope.clone(),
            provider_health: &health,
            deterministic_sample: 0,
        },
        selected.clone(),
        "V3HubRespChatProcess03Governed",
        502,
        Some("relay_unharvestable_tool_markup".into()),
        "recognized partial invocation".into(),
        None,
        &mut V3RelayProviderFailurePolicyState {
            trace: &mut trace,
            last_external_http: &mut last,
        },
        Some(routecodex_v3_error::V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup),
        None,
        None,
        None,
    )
    .await
    .expect("typed Relay recovery");
    let V3Error05ExecutionAction::Reselect = result.decision.action else {
        panic!("expected reselection")
    };
    assert!(control
        .dispatched_failed_providers()
        .contains(&selected.candidate.provider_id));
    let _ = key;
    assert!(!trace.contains(&"V3TargetPolicyRetriedSame"));
    assert_eq!(
        result.event.diagnostic_source.source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        result
            .event
            .diagnostic_source
            .internal_error
            .as_ref()
            .unwrap()
            .internal_code,
        "500-231"
    );
    assert_eq!(result.event.status, 502);
    assert_eq!(result.event.health_record.failure_count, 0);
    assert_eq!(result.event.health_record.cooldown_until_ms, None);
    for (candidate, before) in plan.expanded.candidates.iter().zip(before) {
        assert_eq!(
            health.availability_for_interface(
                &candidate.provider_id,
                &candidate.interface_id,
                Some(&candidate.auth_alias),
                Some(&candidate.model_id),
                0
            ),
            before
        );
    }
}

#[tokio::test]
async fn direct_tool_markup_recovery_is_exact_and_health_neutral() {
    let manifest = provider_concurrency_two_provider_manifest("markup_a", "markup_b", 50);
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = test_failure_session_scope("default");
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        scope.clone(),
        "markup-policy".into(),
        "markup-execution".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let plan = test_protocol_plan(&manifest, raw, health.clone(), 0);
    let selected = routecodex_v3_target::V3Target10ConcreteProviderSelected {
        route: plan.expanded.route.clone(),
        candidate: plan.expanded.candidates[0].clone(),
        candidate_count: 2,
        unavailable_candidates: vec![],
        attempts: 1,
        default_floor_protected: false,
        occurrence: plan.expanded.candidates[0].occurrences[0].clone(),
        active_selection: None,
        account_rotation: None,
        selected_via_auto_cooldown_revival: false,
    };
    let availability = health.session_bound_availability(&scope);
    let before: Vec<_> = plan
        .expanded
        .candidates
        .iter()
        .map(|c| {
            health.availability_for_interface(
                &c.provider_id,
                &c.interface_id,
                Some(&c.auth_alias),
                Some(&c.model_id),
                0,
            )
        })
        .collect();
    let source = crate::hooks::direct_complete_response_hook_failure_source(
        crate::direct_response_hooks::V3DirectResponseHookFailure::UnharvestableToolMarkup,
    )
    .expect("typed markup source");
    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    let mut trace = vec![];
    let control = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
    let result = run_v3_direct_provider_failure_policy(
        &V3DirectProviderFailurePolicyContext {
            manifest: Some(&manifest),
            failure_session_scope: &scope,
            provider_health: &health,
            recovery_control: Some(&control),
            availability: &availability,
            expanded: Some(&plan.expanded),
            deterministic_sample: 0,
        },
        &selected,
        source.clone(),
        200,
        &mut V3DirectProviderFailurePolicyState { trace: &mut trace },
        None,
    )
    .await
    .expect("response processing recovery");
    let V3Error05ExecutionAction::Reselect = &result.decision.action else {
        panic!(
            "must reselect through Error05: {:?}",
            result.decision.action
        );
    };
    assert!(control
        .dispatched_failed_providers()
        .contains(&selected.candidate.provider_id));
    assert!(trace.contains(&"V3Error01SourceRaised"));
    assert!(trace.contains(&"V3Error05ExecutionDecision"));
    let event = result.event.expect("typed failure observation");
    assert_eq!(event.status, 502);
    assert_eq!(event.external_error_status, Some(200));
    assert_eq!(event.internal_code.as_deref(), Some("500-211"));
    assert_eq!(event.failure_count, 0);
    assert_eq!(event.cooldown_until_ms, None);
    for (candidate, before) in plan.expanded.candidates.iter().zip(before) {
        let after = health.availability_for_interface(
            &candidate.provider_id,
            &candidate.interface_id,
            Some(&candidate.auth_alias),
            Some(&candidate.model_id),
            0,
        );
        assert_eq!(after, before, "no provider health mutation");
    }
}

#[test]
fn protocol_candidate_keys_raise_only_actual_failures() {
    let manifest = test_manifest();
    let raw = crate::nodes::build_v3_server_03_http_request_raw(
        "test".into(),
        test_failure_session_scope("default"),
        "protocol-candidate-errors".into(),
        "protocol-candidate-errors-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"client-model","input":"hello"}),
    );
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        raw,
        V3ProviderFailureRuntimeHealth::from_manifest(&manifest),
        0,
    )
    .expect("baseline plan");
    let mut expanded = plan.expanded;
    let mut relay_only = expanded.candidates[0].clone();
    relay_only.model_id = "relay-only".into();
    relay_only.responses_process = Some("chat".into());
    expanded.candidates.push(relay_only);
    let allowed_modes = vec!["direct".to_string()];
    let count = crate::operation_runner::err01_execution_count_for_test;
    let before = count();
    let keys = crate::nodes::v3_protocol_candidate_keys_for_decision_mode(
        &expanded,
        "responses",
        &allowed_modes,
        V3Execution11ProtocolDecisionMode::SameProtocolDirect,
    )
    .expect("retain the compatible candidate");
    assert_eq!(keys.len(), 1);
    assert_eq!(count() - before, 0, "candidate exclusions are not failures");

    let before = count();
    let source =
        expect_ordinary_source(crate::nodes::v3_protocol_candidate_keys_for_decision_mode(
            &expanded,
            "unsupported",
            &allowed_modes,
            V3Execution11ProtocolDecisionMode::SameProtocolDirect,
        ));
    assert_eq!(source.code, "entry_protocol_unresolved");
    assert_eq!(count() - before, 1);

    let before = count();
    let source =
        expect_ordinary_source(crate::nodes::v3_protocol_candidate_keys_for_decision_mode(
            &expanded,
            "gemini",
            &allowed_modes,
            V3Execution11ProtocolDecisionMode::SameProtocolDirect,
        ));
    assert_eq!(source.code, "protocol_mode_candidate_set_empty");
    assert_eq!(count() - before, 1, "only the empty-set outcome is raised");
}

#[test]
fn direct_source_fault_preserves_http_witness_observability_and_snapshots() {
    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Provider12ResponsesWirePayload",
        "seeded_direct_source",
        "seeded direct source",
    );
    let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
        source.clone(),
        Ok(None),
    )
    .expect_err("missing terminal Error06 is a typed SDK fault");
    let diagnostic_source = (*fault.policy_failure).clone();
    let diagnostic_cause = fault
        .original_source
        .clone()
        .expect("the SDK fault keeps its original source");
    assert_eq!(*diagnostic_cause, source);
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"3".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let observability = V3RuntimeObservability {
        entry_protocol: "responses".to_string(),
        execution_mode: "direct".to_string(),
        transport: "sse".to_string(),
        attempts: Some(2),
        ..Default::default()
    };
    let request_snapshot = json!({"model":"route-alias","tools":[{"name":"echo"}]});
    let trace = vec!["V3Target10ConcreteProviderSelected"];

    let output = source_failure_output_with_observability_and_snapshots(
        Err(fault),
        Some(witness.clone()),
        trace.clone(),
        &crate::hooks::register_responses_direct_hooks(),
        Some(observability.clone()),
        Some(request_snapshot.clone()),
        None,
    );

    assert_eq!(output.observability, Some(observability));
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert_eq!(output.provider_request_snapshot, Some(request_snapshot));
    assert!(output.error_chain.is_none());
    assert_eq!(output.node_trace, trace);
    assert_eq!(output.diagnostic_source, Some(diagnostic_source));
    assert_eq!(output.diagnostic_cause, Some(*diagnostic_cause));
    assert_eq!(output.client_payload.status, 599);
    assert!(matches!(
        &output.client_payload.body,
        crate::nodes::V3ClientBody::Json(value) if value.is_null()
    ));
}

#[test]
fn direct_local_terminal_cannot_restore_prior_http_to_the_client() {
    let source = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3AttemptBudget",
        "residence_deadline_exceeded",
        "attempt budget elapsed before the next send",
    );
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"7".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let output = source_failure_output_with_observability_and_snapshots(
        Ok(source.clone()),
        Some(witness.clone()),
        Vec::new(),
        &crate::hooks::register_responses_direct_hooks(),
        None,
        None,
        None,
    );
    assert_eq!(output.diagnostic_source, Some(source));
    assert!(output.error_chain.is_some(), "local Error06 can complete");
    assert_eq!(
        output.terminal_disposition,
        Some(routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
}

#[test]
fn direct_ok_source_sdk_rejection_does_not_restore_prior_http_terminal() {
    let original = V3Error01SourceRaised {
        source_kind: V3ErrorSourceKind::ProviderFailure,
        source_stage: "V3ProviderResp14Raw",
        code: "provider_response_projection_failed".to_string(),
        message: "the original response projection failure".to_string(),
        internal_error: Some(Box::new(
            routecodex_v3_error::build_v3_internal_error_envelope(
                routecodex_v3_error::V3InternalErrorCode::V3ProviderResp14Raw,
                "V3ProviderResp14Raw",
            ),
        )),
        external_error: None,
    };
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"7".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let registry = crate::hooks::register_responses_direct_hooks();
    let error = registry
        .run_error(original.clone(), V3ErrorActionScope::None, 0, false)
        .expect_err("the real Error02 SDK rejects the invalid internal/provider pairing");
    let output = source_failure_output_with_observability_and_snapshots(
        Ok(original.clone()),
        Some(witness.clone()),
        vec!["V3ProviderResp14Raw"],
        &registry,
        None,
        None,
        None,
    );

    assert_eq!(output.diagnostic_cause, Some(original));
    assert_eq!(
        output.diagnostic_source,
        Some(sdk_fault_leaf_source("V3Error05ExecutionDecision", error))
    );
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert!(output.error_chain.is_none());
}

#[test]
fn direct_target_ok_source_sdk_rejection_does_not_restore_prior_http_terminal() {
    let original = V3Error01SourceRaised {
        source_kind: V3ErrorSourceKind::ProviderFailure,
        source_stage: "V3ProviderResp14Raw",
        code: "provider_response_projection_failed".to_string(),
        message: "the original endpoint failure".to_string(),
        internal_error: Some(Box::new(
            routecodex_v3_error::build_v3_internal_error_envelope(
                routecodex_v3_error::V3InternalErrorCode::V3ProviderResp14Raw,
                "V3ProviderResp14Raw",
            ),
        )),
        external_error: None,
    };
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"7".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let output = target_exhausted_output_with_observability(
        Ok(original.clone()),
        Some(witness.clone()),
        vec!["V3Target10ConcreteProviderSelected"],
        &crate::hooks::register_responses_direct_hooks(),
        None,
    );

    assert_eq!(output.diagnostic_cause, Some(original));
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert!(output.error_chain.is_none());
}

#[test]
fn relay_ok_source_sdk_rejection_cannot_reach_prior_http_terminal() {
    let original = V3Error01SourceRaised {
        source_kind: V3ErrorSourceKind::ProviderFailure,
        source_stage: "V3ProviderResp14Raw",
        code: "provider_response_projection_failed".to_string(),
        message: "the original Relay failure".to_string(),
        internal_error: Some(Box::new(
            routecodex_v3_error::build_v3_internal_error_envelope(
                routecodex_v3_error::V3InternalErrorCode::V3ProviderResp14Raw,
                "V3ProviderResp14Raw",
            ),
        )),
        external_error: None,
    };
    let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"7".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
        original.clone(),
        Err(crate::operation_runner::OperationRunnerError::new(
            "seeded Error02 rejection",
        )),
    )
    .expect_err("a missing SDK projection must remain a typed fault");
    let failure = crate::hub_v1::terminalize_provider_failure(
        crate::hub_v1::V3RelayProviderFailure {
            status: 502,
            provider_status: None,
            provider_body_read_failure: None,
            client_response: Value::Null,
            source_stage: "V3ProviderResp14Raw",
            attempt_source: None,
            terminal_projection: None,
            terminal_disposition: None,
            error_operator_fault: Some(fault),
            failed_attempt_evidence: None,
            error_shape: crate::hub_v1::V3RelayErrorShape::CodeStyle,
        },
        Some(witness.clone()),
    );

    assert_eq!(
        failure.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert!(failure.error_operator_fault.is_some());
    assert!(failure.terminal_projection.is_none());
}

#[test]
fn protocol_plan_operator_fault_keeps_original_cause_without_running_error_projection() {
    let original = routecodex_v3_error::build_v3_error_01_source_raised(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Execution11ProtocolDecision",
        "protocol_plan_failure",
        "the original planning failure",
    );
    // Seed the typed fault at the planning boundary; this does not claim that
    // a public request can force an SDK01 rejection with the fixed catalog.
    let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
        original.clone(),
        Ok(None),
    )
    .expect_err("missing terminal projection is an actual typed operator fault");
    let failure =
        protocol_plan_operator_fault(fault.clone(), vec!["V3Execution11ProtocolDecision"]);
    let returned = project_v3_protocol_execution_plan_failure(failure)
        .expect_err("an operator fault must not become a successful Error06 projection");
    assert_eq!(returned, fault);
    assert_eq!(returned.original_source, Some(Box::new(original)));
}

#[test]
fn protocol_plan_failure_preserves_source_status_and_pool_exhausted() {
    let routing_group = "protocol_plan_failure";
    let mut manifest = scoped_test_manifest(responses_process_chat_manifest(), routing_group);
    manifest
        .servers
        .get_mut("test")
        .expect("test server")
        .execution
        .as_mut()
        .expect("test execution policy")
        .allowed_modes = vec!["direct".to_string()];
    let provider_health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let failure = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        test_plan_http_request(
            routing_group,
            "protocol-plan-failure-producer",
            "protocol-plan-failure-producer-execution",
        ),
        provider_health,
        100,
    )
    .expect_err("process=chat with Direct-only policy must produce a real protocol-plan failure");

    let original_source = (*failure.source).clone();
    let projected = project_v3_protocol_execution_plan_failure(failure)
        .expect("a normal protocol-plan source must finish through Error02..06");

    assert_eq!(
        original_source.source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        original_source.source_stage,
        "V3Execution11ProtocolDecision"
    );
    assert_eq!(
        original_source.code,
        "responses_process_chat_relay_not_allowed"
    );
    assert_eq!(projected.diagnostic_source, original_source);
    assert_eq!(projected.status, 598);
    assert_eq!(projected.pool_exhausted, false);
    assert_eq!(
        projected.chain,
        routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS
    );
}

#[test]
fn residence_expiry_is_not_a_local_store_598_and_never_commits_an_error() {
    let source = match direct_attempt_store_error_source(
        crate::nodes::V3AttemptStoreError::ResidenceDeadlineExceeded("expired".into()),
        "V3ExecutionAttemptPayloadStore",
        "direct_sse_attempt_store_rejected",
    ) {
        Ok(source) => source,
        Err(fault) => panic!("unexpected SDK fault: {fault:?}"),
    };
    assert_eq!(source.code, "request_residence_deadline_exceeded");
    let output = error_output(
        source,
        Vec::new(),
        &crate::hooks::register_responses_direct_hooks(),
    );
    assert_ne!(output.client_payload.status, 598);
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::NoResponse)
    );
    assert_eq!(output.error_chain.as_ref().unwrap().len(), 6);

    let source = match direct_attempt_store_error_source(
        crate::nodes::V3AttemptStoreError::LocalResourceExhausted("byte cap".into()),
        "V3ExecutionAttemptPayloadStore",
        "direct_sse_attempt_store_rejected",
    ) {
        Ok(source) => source,
        Err(fault) => panic!("unexpected SDK fault: {fault:?}"),
    };
    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);
    assert_eq!(source.code, "direct_sse_attempt_store_rejected");
}

#[cfg(test)]
#[tokio::test]
async fn normal_direct_request_does_not_consume_unrelated_provider_failure_gate() {
    run_normal_direct_request_does_not_consume_unrelated_provider_failure_gate().await;
}

#[tokio::test]
async fn direct_provider_failure_counts_until_matching_success_or_cooldown() {
    let mut manifest = test_manifest();
    manifest
        .forwarders
        .get_mut("responses")
        .expect("responses forwarder")
        .targets[0]
        .priority = Some(100);
    manifest
        .route_groups
        .get_mut("default")
        .expect("default route group")
        .pools
        .get_mut("default")
        .expect("default pool")
        .targets[0] = V3RoutePoolTargetManifest {
        kind: V3RouteTargetKind::ProviderModel,
        id: None,
        provider: Some("openai".to_string()),
        model: Some("gpt-test".to_string()),
        key: Some("key1".to_string()),
        interface: None,
        priority: Some(100),
        weight: Some(1),
    };
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let session = test_failure_session_scope_for("default", "direct-health-single-owner");
    let plan = plan_v3_responses_protocol_execution_with_provider_health(
        &manifest,
        test_plan_http_request(
            "default",
            "direct-health-single-owner-request",
            "direct-health-single-owner-execution",
        ),
        health.clone(),
        100,
    )
    .expect("direct test plan");
    let source = build_v3_error_01_source_raised_external(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_http_502",
        "controlled direct provider 502",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(502),
            code: Some("HTTP_502".to_string()),
            provider_id: Some("openai".to_string()),
            upstream_request_id: None,
            message: Some("controlled direct provider 502".to_string()),
        },
    );

    let record = record_v3_direct_provider_failure_record(
        &health,
        None,
        &session,
        &plan.decision.target,
        &source,
        502,
        100,
    )
    .expect("direct failure must be observed");
    assert_eq!(record.state, "provider_failure_observed");
    assert_eq!(record.failure_count, 1);
    assert_eq!(record.cooldown_until_ms, None);
    assert!(
        health
            .store()
            .scheduling_projection("openai", "key1", "gpt-test", 100, 100, 100)
            .unwrap()
            .available,
        "observation must not commit health cooldown"
    );
    let receipt = V3AttemptSuccessReceipt::from_buffered_terminal_attempt();
    health
        .record_provider_success_in_failure_scope(
            &receipt,
            &session,
            "openai",
            Some("key1"),
            Some("other-model"),
            101,
        )
        .unwrap();
    let second = record_v3_direct_provider_failure_record(
        &health,
        None,
        &session,
        &plan.decision.target,
        &source,
        502,
        102,
    )
    .expect("second direct failure");
    assert_eq!(
        second.failure_count, 2,
        "another model's success must not reset the streak"
    );
    health
        .record_provider_success_in_failure_scope(
            &receipt,
            &session,
            "openai",
            Some("key1"),
            Some("gpt-test"),
            103,
        )
        .unwrap();
    for count in 1..=5 {
        let record = record_v3_direct_provider_failure_record(
            &health,
            None,
            &session,
            &plan.decision.target,
            &source,
            502,
            104,
        )
        .expect("new streak after matching success");
        assert_eq!(record.failure_count, count);
        assert_eq!(record.cooldown_until_ms, (count == 5).then_some(1_800_104));
    }
}

#[tokio::test]
async fn direct_provider_failure_thresholds_cover_400_and_401_classes() {
    let mut manifest = test_manifest();
    manifest
        .forwarders
        .get_mut("responses")
        .expect("responses forwarder")
        .targets[0]
        .priority = Some(100);
    manifest
        .route_groups
        .get_mut("default")
        .expect("default route group")
        .pools
        .get_mut("default")
        .expect("default pool")
        .targets[0] = V3RoutePoolTargetManifest {
        kind: V3RouteTargetKind::ProviderModel,
        id: None,
        provider: Some("openai".to_string()),
        model: Some("gpt-test".to_string()),
        key: Some("key1".to_string()),
        interface: None,
        priority: Some(100),
        weight: Some(1),
    };

    for (status, code, threshold) in [
        (400u16, "provider_http_400", 5u32),
        (401, "provider_http_401", 5),
        (402, "provider_http_402", 5),
        (403, "account_disabled", 5),
    ] {
        let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
        let session =
            test_failure_session_scope_for("default", &format!("direct-health-threshold-{status}"));
        let plan = plan_v3_responses_protocol_execution_with_provider_health(
            &manifest,
            test_plan_http_request(
                "default",
                &format!("direct-health-threshold-{status}-request"),
                &format!("direct-health-threshold-{status}-execution"),
            ),
            health.clone(),
            100,
        )
        .expect("direct test plan");
        let source = crate::hooks::build_v3_provider_error_source(
            "V3ProviderRespInbound01Raw",
            V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: format!("direct-health-threshold-{status}-request"),
                    provider_id: "openai".into(),
                    status,
                    headers: vec![],
                    body: json!({"error":{"code":code}}).to_string().into_bytes(),
                    body_read_failure: None,
                }),
            },
        )
        .expect("a complete HTTP failure must reach the Direct error chain");
        for offset in 0..threshold {
            let record = record_v3_direct_provider_failure_record(
                &health,
                None,
                &session,
                &plan.decision.target,
                &source,
                status,
                100 + u64::from(offset),
            )
            .expect("direct failure must be recorded");
            let under_threshold = offset + 1 < threshold;
            assert_eq!(
                record.cooldown_until_ms,
                (!under_threshold).then_some(1_800_100 + u64::from(offset)),
                "HTTP {status}, observation {}",
                offset + 1
            );
            let projection = health
                .store()
                .scheduling_projection("openai", "key1", "gpt-test", 100, 100, 300)
                .expect("direct health projection");
            assert_eq!(
                projection.available, under_threshold,
                "wrong cooldown threshold for HTTP {status}"
            );
        }
        let committed_at = 100 + u64::from(threshold);
        assert!(
            !health
                .store()
                .scheduling_projection("openai", "key1", "gpt-test", 100, 100, committed_at)
                .unwrap()
                .available,
            "HTTP {status} must cool the exact attempted identity"
        );
        assert!(
            health
                .availability("openai", Some("key1"), Some("other-model"), committed_at)
                .available,
            "the observed failure cannot cool a sibling identity"
        );
        let stage1_due = committed_at - 1 + 1_800_000;
        assert!(
            health
                .availability("openai", Some("key1"), Some("gpt-test"), stage1_due)
                .available,
            "stage 1 30m cooldown must auto-recover by timer expiry for HTTP {status}"
        );
        for offset in 0..threshold {
            let record = record_v3_direct_provider_failure_record(
                &health,
                None,
                &session,
                &plan.decision.target,
                &source,
                status,
                stage1_due + u64::from(offset),
            )
            .expect("stage 2 direct failure must be recorded");
            let under_threshold = offset + 1 < threshold;
            assert_eq!(
                record.cooldown_until_ms,
                (!under_threshold).then_some(stage1_due + u64::from(offset) + 3_600_000),
                "stage 2 HTTP {status}, observation {}",
                offset + 1
            );
        }
        let stage2_committed_at = stage1_due + u64::from(threshold);
        health
            .record_provider_success_in_failure_scope(
                &V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
                &session,
                "openai",
                Some("key1"),
                Some("gpt-test"),
                stage2_committed_at + 1,
            )
            .unwrap();
        assert!(
            !health
                .availability(
                    "openai",
                    Some("key1"),
                    Some("gpt-test"),
                    stage2_committed_at + 1
                )
                .available,
            "an in-flight success without the trial cannot clear an HTTP {status} stage 2 cooldown"
        );
        let due = stage2_committed_at - 1 + 3_600_000;
        let candidate = &plan.decision.target.candidate;
        let owner = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
        let other = crate::execution_control::V3RequestExecutionControl::for_isolated_tests();
        let acquire = |control, now| {
            health
                .acquire_business_recovery_trial(
                    control,
                    "openai",
                    &candidate.interface_id,
                    "key1",
                    "gpt-test",
                    now,
                )
                .unwrap()
        };
        assert!(!acquire(&owner, due - 1), "early trial for HTTP {status}");
        assert!(acquire(&owner, due), "trial due for HTTP {status}");
        assert!(!acquire(&other, due), "duplicate trial for HTTP {status}");
        health
            .record_provider_success_with_business_recovery(
                &owner,
                &V3AttemptSuccessReceipt::from_buffered_terminal_attempt(),
                &session,
                "openai",
                &candidate.interface_id,
                Some("key1"),
                Some("gpt-test"),
                due + 1,
            )
            .unwrap();
        assert!(health.store().cooldown_entries(due + 1).is_empty());
        assert!(
            health
                .availability("openai", Some("key1"), Some("gpt-test"), due + 1)
                .available,
            "only a completed owned business trial recovers HTTP {status}"
        );
    }
}

#[test]
fn responses_direct_transport_header_timeout_keeps_120_second_budget() {
    let manifest =
        provider_concurrency_two_key_then_other_provider_manifest("remote_a", "remote_b", 80);
    assert_eq!(
        super::default_transport::responses_direct_transport_response_timeout(
            &manifest, "remote_a"
        ),
        Duration::from_millis(60_000),
        "a provider without an explicit override keeps the published default"
    );
    assert_eq!(
        super::default_transport::responses_direct_transport_response_timeout(&manifest, "absent"),
        Duration::from_millis(120_000),
        "a missing provider entry keeps the remote first-byte budget"
    );
}
