use super::health::classify_v3_provider_health_source_via_err02;
use super::*;
use crate::operation_runner::{
    run_v3_err01_source_raised_operator, run_v3_error_02_to_05_decision_operators,
    OperationRunnerError, V3Err01SourceInput,
};
use routecodex_v3_error::{
    build_v3_internal_error_envelope, V3ErrorActionScope, V3ErrorSourceKind, V3ExternalErrorKind,
    V3ExternalErrorLink, V3InternalErrorCode,
};
use serde_json::json;

fn real_client_disconnect_source() -> (serde_json::Value, V3Error01SourceRaised) {
    run_v3_err01_source_raised_operator(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ProviderReqOutbound09TransportRequest",
        "client_disconnect",
        "client disconnected while the provider request was in flight",
        V3Err01SourceInput::Plain,
    )
    .expect("real Error01 SDK must raise the source")
}

fn real_provider_failure_source() -> (serde_json::Value, V3Error01SourceRaised) {
    raise_v3_source_via_err01(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_unavailable",
        "provider unavailable",
        V3Err01SourceInput::External(V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(503),
            code: Some("provider_unavailable".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: Some("request-a".to_string()),
            message: Some("provider unavailable".to_string()),
        }),
    )
    .expect("real Error01 SDK must raise the provider failure source")
}

#[tokio::test]
async fn relay_http_policy_fault_keeps_the_witness_on_its_direct_terminal_exit() {
    use routecodex_v3_config::{
        V3ActiveKeyFailureAction, V3ActiveKeyMember, V3ActiveKeyPolicy, V3SelectionStrategy,
    };
    let scope = "relay_sdk_fault_http_witness";
    let mut manifest = target_resolution_manifest(scope);
    let pool = manifest
        .route_groups
        .get_mut(scope)
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap();
    pool.selection.strategy = V3SelectionStrategy::ActiveQueue;
    pool.active_keys = Some(V3ActiveKeyPolicy {
        members: vec![V3ActiveKeyMember {
            provider: "primary".into(),
            alias: "key1".into(),
        }],
        retries: 0,
        on_failure: V3ActiveKeyFailureAction::Hold,
    });
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let target = V3TargetInterpreter::default();
    let hit = resolve_v3_relay_opaque_target_once(
        &manifest,
        scope,
        "responses",
        "/v1/responses",
        &json!({"model":"auto","input":"hello"}),
        0,
    )
    .unwrap();
    let expanded = target
        .expand_candidates(&manifest, target.classify_kind(hit), 0)
        .unwrap();
    let keys = routecodex_v3_target::V3ActiveKeySelectionState::default();
    let active = V3ActiveKeySelectionContext {
        listener_id: scope,
        session_id: None,
        state: &keys,
        excluded: &BTreeSet::new(),
    };
    let failure_scope = test_provider_failure_scope(scope, scope, "request").unwrap();
    let selected = select_v3_target_with_session_then_global(
        &target,
        expanded.clone(),
        &failure_scope,
        &health.session_bound_availability(&failure_scope),
        &health,
        &BTreeMap::new(),
        None,
        1,
        0,
        Some(&active),
    )
    .unwrap();
    let selection = selected.active_selection.clone().unwrap();
    for _ in 0..3 {
        let mut episode = routecodex_v3_target::V3ActiveKeyEpisode::new(selection.clone());
        episode.begin_attempt().unwrap();
        keys.record_delivery_failure(&mut episode).unwrap();
        keys.close_failure(&mut episode).unwrap();
    }
    let mut episode = routecodex_v3_target::V3ActiveKeyEpisode::new(selection.clone());
    episode.begin_attempt().unwrap();
    let mut original = real_provider_failure_source().1;
    let internal_code = V3InternalErrorCode::V3ProviderResp14Raw;
    original.internal_error = Some(Box::new(build_v3_internal_error_envelope(
        internal_code,
        original.source_stage,
    )));
    let response = routecodex_v3_provider_responses::V3ProviderHttpFailure {
        request_id: "relay-policy-fault".into(),
        provider_id: selected.candidate.provider_id.clone(),
        status: 429,
        headers: vec![routecodex_v3_provider_responses::V3ProviderResponseHeader {
            name: "retry-after".into(),
            value: b"7".to_vec(),
        }],
        body: br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
        body_read_failure: None,
    };
    let error = V3ProviderError::HttpStatus {
        response: Box::new(response),
    };
    let witness = crate::hub_v1::external_http_witness_from_provider_error(&error).unwrap();
    let mut failure =
        crate::hub_v1::provider_runtime_failure(error, &selected.candidate.provider_id);
    failure.attempt_source = Some(original.clone());
    let mut last_http = Some(witness.clone());
    let mut state = V3RelayProviderFailurePolicyState {
        failed_candidates: &mut BTreeMap::new(),
        trace: &mut Vec::new(),
        last_external_http: &mut last_http,
    };
    let context = V3RelayProviderFailurePolicyContext {
        manifest: &manifest,
        captured_target_09: Some(&expanded),
        failure_session_scope: failure_scope,
        provider_health: &health,
        recovery_control: Some(
            &crate::execution_control::V3RequestExecutionControl::for_isolated_tests(),
        ),
        deterministic_sample: 0,
    };
    let output = crate::hub_v1::handle_provider_failure_with_response_code_and_active_keys(
        &context,
        selected,
        failure,
        &mut state,
        &mut None,
        &mut Vec::new(),
        Some(internal_code),
        Some(&keys),
        Some(&mut episode),
        true,
    )
    .await
    .expect("the SDK rejection is a typed fault")
    .expect("the fault exits directly to the terminal consumer");
    let fault = output
        .error_operator_fault
        .expect("the configured Error stage must reject the invalid source");
    assert_eq!(fault.original_source.as_deref(), Some(&original));
    assert!(output.terminal_projection.is_none());
    assert_eq!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness))
    );
    assert!(
        keys.snapshot(&selection.scope)
            .unwrap()
            .held
            .contains(&selection.identity),
        "the fourth dispatched failure must hold the active account even when Error faults"
    );
}

#[test]
fn source_helper_preserves_real_sdk_output_for_plain_internal_and_external() {
    let (plain_projection, plain_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::InvalidRequest,
        "",
        "",
        "",
        V3Err01SourceInput::Plain,
    )
    .expect("the real SDK must accept empty Plain source fields");
    assert_eq!(
        plain_projection,
        serde_json::to_value(&plain_source).unwrap()
    );
    assert_eq!(plain_source.source_kind, V3ErrorSourceKind::InvalidRequest);
    assert_eq!(plain_source.source_stage, "");
    assert_eq!(plain_source.code, "");
    assert_eq!(plain_source.message, "");
    assert!(plain_source.internal_error.is_none());
    assert!(plain_source.external_error.is_none());

    let internal_code = V3InternalErrorCode::V3Provider12ResponsesWirePayload;
    let internal_stage = "V3Provider12ResponsesWirePayload";
    let (internal_projection, internal_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        internal_stage,
        "provider_wire_projection_failed",
        "wire projection failed",
        V3Err01SourceInput::Internal(internal_code),
    )
    .expect("the real SDK must raise an Internal source");
    assert_eq!(
        internal_projection,
        serde_json::to_value(&internal_source).unwrap()
    );
    assert_eq!(
        internal_source.internal_error,
        Some(Box::new(build_v3_internal_error_envelope(
            internal_code,
            internal_stage
        )))
    );
    assert!(internal_source.external_error.is_none());

    let external_error = V3ExternalErrorLink {
        kind: V3ExternalErrorKind::Provider,
        status: Some(503),
        code: Some("provider_unavailable".to_string()),
        provider_id: Some("provider-a".to_string()),
        upstream_request_id: Some("request-a".to_string()),
        message: Some("provider unavailable".to_string()),
    };
    let (external_projection, external_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_unavailable",
        "provider unavailable",
        V3Err01SourceInput::External(external_error.clone()),
    )
    .expect("the real SDK must raise an External source");
    assert_eq!(
        external_projection,
        serde_json::to_value(&external_source).unwrap()
    );
    assert_eq!(
        external_source.external_error,
        Some(Box::new(external_error))
    );
    assert!(external_source.internal_error.is_none());
}

#[test]
fn source_fault_converter_preserves_complete_typed_origins() {
    let (_, plain_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::InvalidRequest,
        "V3Server03HttpRequestRaw",
        "malformed_json",
        "request body is not JSON",
        V3Err01SourceInput::Plain,
    )
    .unwrap();
    let internal_code = V3InternalErrorCode::V3Provider12ResponsesWirePayload;
    let internal_stage = "V3Provider12ResponsesWirePayload";
    let (_, internal_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        internal_stage,
        "provider_wire_projection_failed",
        "wire projection failed",
        V3Err01SourceInput::Internal(internal_code),
    )
    .unwrap();
    let external_error = V3ExternalErrorLink {
        kind: V3ExternalErrorKind::Provider,
        status: Some(429),
        code: Some("rate_limit_exceeded".to_string()),
        provider_id: Some("provider-a".to_string()),
        upstream_request_id: Some("request-a".to_string()),
        message: Some("retry later".to_string()),
    };
    let (_, external_source) = raise_v3_source_via_err01(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_rate_limited",
        "provider rate limited",
        V3Err01SourceInput::External(external_error),
    )
    .unwrap();
    let runner_error = OperationRunnerError {
        message: "synthetic Source01 SDK carrier failure".to_string(),
    };

    for original_source in [plain_source, internal_source, external_source] {
        let fault = relay_error_operator_fault_from_err01_source(
            original_source.source_stage,
            original_source.clone(),
            runner_error.clone(),
        );

        assert_eq!(
            fault.original_source,
            Some(Box::new(original_source.clone()))
        );
        assert_eq!(
            fault.policy_failure.source_kind,
            V3ErrorSourceKind::RuntimeFailure
        );
        assert_eq!(fault.policy_failure.source_stage, "V3Error01SourceRaised");
        assert_eq!(
            fault.policy_failure.code,
            "err01_source_operator_sdk_failure"
        );
        assert!(fault.policy_failure.message.contains(&runner_error.message));
        assert!(fault
            .policy_failure
            .message
            .contains(original_source.source_stage));
        assert!(fault.policy_failure.message.contains(&original_source.code));
        assert!(fault.policy_failure.internal_error.is_none());
        assert!(fault.policy_failure.external_error.is_none());
    }
}

#[test]
fn project_v3_relay_error_source_succeeds_with_real_err01_projection() {
    let (source_projection, source) = real_client_disconnect_source();

    let projected = project_v3_relay_error_source(
        source.clone(),
        V3ErrorActionScope::ProviderInstance {
            provider_id: "provider-a".to_string(),
        },
        0,
        None,
    )
    .expect("real Error01 source must finish through the Relay error SDK chain");

    assert_eq!(projected.status, 499);
    assert_eq!(
        source_projection,
        serde_json::to_value(&source).expect("Source serialization")
    );
    assert_eq!(projected.diagnostic_source, source);
    assert_eq!(projected.body["error"]["code"], "client_disconnect");
}

#[test]
fn project_v3_relay_error_source_keeps_real_sdk_rejection_as_fault() {
    let (_, source) = real_client_disconnect_source();
    let scope = V3ErrorActionScope::ProviderInstance {
        provider_id: "provider-a".to_string(),
    };
    let runner_error = run_v3_error_02_to_05_decision_operators(
        json!(null),
        source.clone(),
        scope.clone(),
        0,
        false,
        false,
        None,
    )
    .expect_err("the real Error02 SDK must reject a non-object source projection");
    let fault =
        project_v3_relay_error_source_with_projection(source.clone(), json!(null), scope, 0, None)
            .expect_err("the real Error02 SDK must reject a non-object source projection");

    assert_eq!(
        fault.policy_failure.source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        fault.policy_failure.code,
        "relay_error_operator_sdk_failure"
    );
    assert_eq!(fault.original_source, Some(Box::new(source)));
    assert_eq!(fault.policy_failure.message, runner_error.message);
}

#[test]
fn project_v3_relay_error_source_keeps_provider_failure_status_path() {
    let (_, source) = run_v3_err01_source_raised_operator(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderRespInbound01Raw",
        "provider_transport_failure",
        "provider transport failed",
        V3Err01SourceInput::External(V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(503),
            code: Some("provider_transport_failure".to_string()),
            provider_id: Some("provider-a".to_string()),
            upstream_request_id: None,
            message: Some("provider transport failed".to_string()),
        }),
    )
    .expect("real Error01 SDK must raise the provider failure source");
    let scope = V3ErrorActionScope::ProviderKeyModel {
        provider_id: "provider-a".to_string(),
        auth_alias: "key-a".to_string(),
        model_id: "model-a".to_string(),
    };

    let overridden = project_v3_relay_error_source(source.clone(), scope, 0, Some(429))
        .expect("source status must finish through the Relay error SDK chain");
    assert_eq!(overridden.status, 429);
    assert_eq!(overridden.diagnostic_source, source);
}

#[test]
fn project_v3_client_disconnect_returns_real_client_disconnect_error06() {
    let source_stage = "V3ProviderReqOutbound09TransportRequest";
    let projected = project_v3_client_disconnect("provider-a", source_stage, "client disconnected")
        .expect("real disconnect projection must return Error06");

    assert_eq!(
        projected.diagnostic_source.source_kind,
        V3ErrorSourceKind::ClientDisconnect
    );
    assert_eq!(projected.diagnostic_source.source_stage, source_stage);
    assert_eq!(projected.diagnostic_source.code, "client_disconnect");
    assert_eq!(projected.diagnostic_source.message, "client disconnected");
    assert!(projected.health_action.is_none());
    assert_eq!(projected.body["error"]["code"], "client_disconnect");
}

#[test]
fn target_resolution_failure_carries_canonical_error01_into_error06() {
    let scope = "target_origin_error_slice";
    let manifest = target_resolution_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let resolution = resolve_target(
        &manifest,
        "missing-server",
        &std::collections::BTreeMap::new(),
        &health,
    );
    let V3RelayProviderTargetResolution::Failed(failure) = resolution else {
        panic!("missing server must produce a target-resolution failure");
    };
    let V3RelayProviderTargetResolutionFailure { projection, source } = failure;

    assert_eq!(projection, serde_json::to_value(&source).unwrap());
    assert_eq!(source.source_kind, V3ErrorSourceKind::RuntimeFailure);

    let (decision_projection, decision) = run_v3_error_02_to_05_decision_operators(
        projection,
        source.clone(),
        V3ErrorActionScope::None,
        0,
        false,
        false,
        None,
    )
    .expect("target-origin failure must run canonical Error02 through Error05");
    assert_eq!(
        decision.action,
        routecodex_v3_error::V3Error05ExecutionAction::RejectNonProviderError
    );
    let (_, projected) =
        run_v3_error_06_terminal_projection_operator(decision_projection, decision)
            .expect("terminal target failure must run canonical Error06")
            .expect("terminal target failure must produce a typed projection");

    assert_eq!(
        projected.chain,
        routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS
    );
    assert_eq!(projected.diagnostic_source, source);
    assert_eq!(
        projected.body["error"]["code"],
        "target_resolution_classification_failed"
    );
}

#[test]
fn sdk_error_keeps_original_source_and_runner_message() {
    let (_, source) = real_client_disconnect_source();
    let runner_error = run_v3_error_02_to_05_decision_operators(
        json!(null),
        source.clone(),
        V3ErrorActionScope::ProviderInstance {
            provider_id: "provider-a".to_string(),
        },
        0,
        false,
        false,
        None,
    )
    .expect_err("the real Error02 SDK must reject a non-object projection");
    let fault = finish_v3_relay_error_projection(source.clone(), Err(runner_error.clone()))
        .expect_err("an SDK error cannot be converted into a fake Error06");

    assert_eq!(
        fault.policy_failure.source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        fault.policy_failure.code,
        "relay_error_operator_sdk_failure"
    );
    assert!(fault.policy_failure.message.contains(&runner_error.message));
    assert_eq!(fault.original_source, Some(Box::new(source)));
}
#[test]
fn omitted_terminal_projection_is_a_typed_contract_fault() {
    let (_, source) = real_client_disconnect_source();
    let fault = finish_v3_relay_error_projection(source.clone(), Ok(None))
        .expect_err("Ok(None) must not be represented as a successful Error06");

    assert_eq!(
        fault.policy_failure.source_kind,
        V3ErrorSourceKind::RuntimeFailure
    );
    assert_eq!(
        fault.policy_failure.code,
        "relay_error_projection_nonterminal"
    );
    assert_eq!(fault.original_source, Some(Box::new(source)));
}

#[test]
fn health_error02_sdk_rejection_preserves_external_source_witness() {
    let (_, source) = real_provider_failure_source();
    let fault = classify_v3_provider_health_source_via_err02(json!(null), source.clone())
        .expect_err("the Error02 SDK must reject a non-object source projection");
    assert!(fault
        .policy_failure
        .message
        .contains("graph input ARC `error-source` violates schema"));
    assert_eq!(fault.original_source.as_deref(), Some(&source));
    assert_eq!(
        source
            .external_error
            .as_ref()
            .and_then(|error| error.status),
        Some(503)
    );
}

#[test]
fn policy_error02_to_05_sdk_rejection_preserves_original_source() {
    let scope = "h2_policy_error02_to_05_rejection";
    let manifest = target_resolution_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(
        &manifest,
        scope,
        &std::collections::BTreeMap::new(),
        &health,
    ) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let (_, source) = real_provider_failure_source();
    let fault = build_v3_relay_provider_error_05_decision(
        &selected,
        json!(null),
        source.clone(),
        0,
        false,
        false,
        None,
        false,
    )
    .expect_err("the real Error02..05 SDK chain must reject a non-object source projection");

    assert_eq!(
        fault.policy_failure.code,
        "relay_error_operator_sdk_failure"
    );
    assert_eq!(fault.original_source, Some(Box::new(source)));
}

#[test]
fn terminal_error06_rejection_preserves_decision_source_and_nonterminal_stays_none() {
    let scope = "h2_terminal_error06_rejection";
    let manifest = target_resolution_manifest(scope);
    let health = V3ProviderFailureRuntimeHealth::from_manifest(&manifest);
    let selected = match resolve_target(
        &manifest,
        scope,
        &std::collections::BTreeMap::new(),
        &health,
    ) {
        V3RelayProviderTargetResolution::Selected(selected) => selected,
        _ => panic!("valid fixture must select the provider"),
    };
    let (source_projection, source) = real_provider_failure_source();
    let recovery = V3Error05RecoveryAdmissionWitness::new(
        test_provider_failure_scope(scope, scope, "session-h2-terminal")
            .expect("test failure session scope"),
        v3_relay_provider_candidate_key(&selected.candidate),
        "provider_unavailable",
        1,
    )
    .expect("test recovery witness");
    let (decision_projection, decision) = build_v3_relay_provider_error_05_decision(
        &selected,
        source_projection.clone(),
        source.clone(),
        1,
        true,
        false,
        Some(recovery),
        false,
    )
    .expect("real Error02..05 SDK chain must produce a switch-provider decision");

    assert_eq!(
        terminal_projection_for(decision_projection.clone(), &decision, None)
            .expect("a valid nonterminal decision must not enter Error06"),
        None
    );

    let (_, terminal_decision) = build_v3_relay_provider_error_05_decision(
        &selected,
        source_projection,
        source.clone(),
        0,
        false,
        false,
        None,
        false,
    )
    .expect("real Error02..05 SDK chain must produce a terminal decision");
    assert!(terminal_decision.clone().try_into_terminal().is_ok());

    let fault = terminal_projection_for(json!(null), &terminal_decision, None)
        .expect_err("the Error06 SDK must reject a non-object decision projection");
    assert!(fault
        .policy_failure
        .message
        .contains("graph input ARC `error-execution-decision` violates schema"));
    assert_eq!(fault.original_source.as_deref(), Some(&source));
}
