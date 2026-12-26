use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_debug::{FlightRecordCapture, FlightRecordOutcome};
use serde_json::json;
use std::{collections::BTreeMap, sync::Mutex};

fn fixture() -> (
    V3Config05ManifestPublished,
    V3TargetCandidate,
    V3ProviderFailureRuntimeHealth,
    V3ProviderFailureSessionScope,
    V3RequestExecutionControl,
) {
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
[servers.test]
bind = "127.0.0.1"
port = 5555
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.primary]
type = "responses"
base_url = "http://provider.invalid/v1"
default_model = "gpt-test"
auth = { type = "api_key", entries = [{ alias = "key", api_key = "test-key" }] }
[providers.primary.models.gpt-test]
capabilities = ["text", "tools"]
[route_groups.default.pools.default]
targets = [{kind = "provider_model", provider = "primary", model = "gpt-test", key = "key", priority = 1}]
"#).unwrap()).unwrap();
    let hit = crate::provider_failure_runtime_policy::resolve_v3_relay_opaque_target_once(
        &manifest,
        "test",
        "responses",
        "/v1/responses",
        &json!({"model":"gpt-test", "input":"hi"}),
        0,
    )
    .unwrap();
    let expanded =
        crate::provider_failure_runtime_policy::expand_v3_relay_target_candidates_from_opaque_hit(
            &manifest, hit, 0,
        )
        .unwrap();
    let candidate = expanded.candidates[0].clone();
    let health = V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
    let scope = V3ProviderFailureSessionScope::new("test", "default", "conversation").unwrap();
    let control = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    (manifest, candidate, health, scope, control)
}

fn capture() -> FlightRecordCapture {
    FlightRecordCapture {
        request_id: "ws3".into(),
        listener: "test".into(),
        port: 5555,
        entry_protocol: "responses".into(),
        method: "POST".into(),
        endpoint: "/v1/responses".into(),
        client_headers: BTreeMap::new(),
        client_request: Arc::new(Bytes::from_static(br#"{"input":"hi"}"#)),
        attempts: Vec::new(),
        triggers: Default::default(),
    }
}

fn request(candidate: &V3TargetCandidate, payload: Value) -> V3Transport13ResponsesRequest {
    build_v3_transport_13_responses_http_request_with_provider_headers_from_parts(
        "ws3",
        &candidate.provider_id,
        "http://provider.invalid/v1/responses",
        V3ProviderAuthHandle {
            alias: "key".into(),
            secret: V3ProviderAuthSecretHandle::ApiKey("test-key".into()),
        },
        V3ResponsesStreamIntent::Json,
        payload,
        vec![V3ProviderRequestHeader::new("x-routecodex-debug", "1")],
    )
    .unwrap()
}

struct Controlled {
    statuses: Mutex<std::collections::VecDeque<u16>>,
    bodies: Mutex<Vec<Value>>,
}
#[async_trait::async_trait]
impl ResponsesTransport for Controlled {
    async fn send(
        &self,
        request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        assert!(!request
            .provider_headers()
            .iter()
            .any(|h| h.name() == "x-routecodex-debug"));
        let status = self
            .statuses
            .lock()
            .unwrap()
            .pop_front()
            .expect("bounded sends");
        let mut bodies = self.bodies.lock().unwrap();
        if !bodies.is_empty() {
            assert_eq!(bodies[0]["input"], request.body()["input"]);
        }
        bodies.push(request.body().clone());
        if status != 200 {
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: "ws3".into(),
                    provider_id: request.provider_id().into(),
                    status,
                    headers: vec![],
                    body: br#"{"error":{"message":"Unknown parameter: 'metadata.optional'"}}"#
                        .to_vec(),
                    body_read_failure: None,
                }),
            });
        }
        assert!(request.body().pointer("/metadata/optional").is_none());
        assert_eq!(
            request.body().pointer("/metadata/sibling"),
            Some(&json!("keep"))
        );
        Ok(V3ProviderResp14Raw::from_json(
            "ws3",
            request.provider_id(),
            200,
            vec![],
            br#"{"output_text":"ok"}"#.to_vec(),
        ))
    }
}

fn payload() -> Value {
    json!({"model":"gpt-test", "input":[{"role":"user","content":"hi"}], "metadata":{"optional":true,"sibling":"keep"}})
}

#[tokio::test]
async fn p5_ws3_400_422_replay_is_failure_neutral_and_learned_by_listener() {
    for status in [400, 422] {
        let (manifest, candidate, health, scope, control) = fixture();
        control.attach_flight_record(capture());
        let transport = Controlled {
            statuses: Mutex::new([status, 200, 200].into()),
            bodies: Mutex::default(),
        };
        let result = send_with_recovery(
            &transport,
            request(&candidate, payload()),
            &manifest,
            &candidate,
            &health,
            &scope,
            &control,
        )
        .await;
        assert!(result.is_ok());
        assert!(!control.is_provider_excluded(&candidate.provider_id));
        assert_eq!(control.wire_dispatch_ordinal.load(Ordering::Relaxed), 2);
        let bundle = control
            .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
            .unwrap();
        assert!(bundle
            .capture
            .triggers
            .contains(&FlightRecordTrigger::CompatSelfHeal));
        assert!(bundle
            .capture
            .triggers
            .contains(&FlightRecordTrigger::ProviderHttpError));
        assert_eq!(
            bundle.capture.attempts[0].compat_patches[0].path,
            "/metadata/optional"
        );
        assert!(control
            .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
            .is_none());
        let next = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
        send_with_recovery(
            &transport,
            request(&candidate, payload()),
            &manifest,
            &candidate,
            &health,
            &scope,
            &next,
        )
        .await
        .unwrap();
        assert_eq!(transport.bodies.lock().unwrap().len(), 3);
        let other_health =
            V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest);
        assert!(other_health.learned_compat.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn p5_ws3_replay_template_builds_from_shared_body_without_eager_value_clone() {
    let (manifest, candidate, health, scope, control) = fixture();
    let mut request = request(&candidate, payload());
    let shared = Bytes::from(serde_json::to_vec(request.body()).expect("encode shared body"));
    request.attach_shared_json_body(shared.clone());
    assert_eq!(request.shared_json_body(), Some(shared));
    let transport = Controlled {
        statuses: Mutex::new([400, 200].into()),
        bodies: Mutex::default(),
    };
    send_with_recovery(
        &transport, request, &manifest, &candidate, &health, &scope, &control,
    )
    .await
    .expect("replay template must materialize the shared body on demand");
    let bodies = transport.bodies.lock().unwrap();
    assert_eq!(bodies.len(), 2);
    assert_eq!(bodies[0]["model"], "gpt-test");
    assert_eq!(bodies[0]["metadata"]["optional"], true);
    assert_eq!(bodies[1]["metadata"]["sibling"], "keep");
    assert!(bodies[1].pointer("/metadata/optional").is_none());
}

#[tokio::test]
async fn p5_ws3_failed_replay_settles_once_and_cannot_strip_recursively() {
    let (manifest, candidate, health, scope, control) = fixture();
    let transport = Controlled {
        statuses: Mutex::new([400, 422].into()),
        bodies: Mutex::default(),
    };
    let result = send_with_recovery(
        &transport,
        request(&candidate, payload()),
        &manifest,
        &candidate,
        &health,
        &scope,
        &control,
    )
    .await;
    if result.is_err() {
        control.record_dispatched_provider_failure(&candidate.provider_id);
    }
    assert!(control.is_provider_excluded(&candidate.provider_id));
    assert_eq!(transport.bodies.lock().unwrap().len(), 2);
    assert!(
        matches!(result, Err(V3ProviderError::HttpStatus {response}) if response.status == 422)
    );
}

#[test]
fn p5_ws3_oauth_401_once_api_key_and_403_excluded() {
    let body = br#"{"error":{"message":"unauthorized"}}"#;
    let mut episode = Episode::default();
    assert_eq!(
        episode.action(401, true, body, &payload(), false),
        V3AttemptRecoveryAction::None
    );
    assert_eq!(
        episode.action(403, true, body, &payload(), true),
        V3AttemptRecoveryAction::None
    );
    assert_eq!(
        episode.action(401, true, body, &payload(), true),
        V3AttemptRecoveryAction::RefreshOAuth
    );
    assert_eq!(
        episode.action(401, true, body, &payload(), true),
        V3AttemptRecoveryAction::None
    );
}

#[test]
fn p5_ws3_flight_record_2xx_releases_shared_bytes_without_diagnostic_value_clone() {
    let (_, _, _, _, control) = fixture();
    let record = capture();
    let original = record.client_request.clone();
    control.attach_flight_record(record);
    assert_eq!(Arc::strong_count(&original), 2);
    assert!(control
        .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
        .is_none());
    assert_eq!(Arc::strong_count(&original), 1);
    for trigger_value in [
        FlightRecordTrigger::ProviderHttpError,
        FlightRecordTrigger::AbnormalStreamTermination,
        FlightRecordTrigger::CompatSelfHeal,
        FlightRecordTrigger::ExplicitDebug,
    ] {
        control.attach_flight_record(capture());
        trigger(&control, trigger_value);
        assert!(control
            .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
            .unwrap()
            .capture
            .triggers
            .contains(&trigger_value));
    }
}

struct RotateCredential {
    store: std::path::PathBuf,
    declaration: routecodex_v3_oauth::V3OAuthDeclaration,
    generations: Mutex<Vec<routecodex_v3_oauth::V3OAuthCredentialGeneration>>,
}

struct RejectedCredential;

#[async_trait::async_trait]
impl ResponsesTransport for RejectedCredential {
    async fn send(
        &self,
        _request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Err(V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id: "ws3".into(),
                provider_id: "primary".into(),
                status: 401,
                headers: vec![V3ProviderResponseHeader {
                    name: "www-authenticate".into(),
                    value: b"Bearer error=invalid_token".to_vec(),
                }],
                body: br#"{"error":{"message":"original provider rejection"}}"#.to_vec(),
                body_read_failure: None,
            }),
        })
    }
}

#[tokio::test]
async fn oauth_refresh_failure_preserves_original_provider_http_witness() {
    use routecodex_v3_oauth::{V3OAuthDeclaration, V3OAuthSource, V3OAuthStore};
    let (mut manifest, mut candidate, health, scope, control) = fixture();
    let dir = std::env::temp_dir().join(format!("ws3-refresh-failure-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.json");
    // A usable access token permits dispatch; the absent refresh token makes
    // refresh fail locally without contacting an OAuth endpoint.
    std::fs::write(
        &source,
        br#"{"tokens":{"access_token":"original-test-token","expires_at":4000000000}}"#,
    )
    .unwrap();
    let declaration = V3OAuthDeclaration {
        oauth_source: V3OAuthSource::CodexAuthJson {
            path: source.display().to_string(),
        },
        refresh_endpoint: "http://127.0.0.1:1/never-called".into(),
        client_id: "ws3".into(),
        refresh_before_seconds: 300,
        oauth_store: V3OAuthStore::File {
            path: dir.join("store.json").display().to_string(),
        },
    };
    let provider = manifest.providers.get_mut("primary").unwrap();
    provider.auth.auth_type = routecodex_v3_config::V3ProviderAuthType::OAuth;
    provider.auth.entries[0].api_key = None;
    provider.auth.entries[0].oauth_declaration = Some(declaration.clone());
    candidate.oauth_declaration = Some(declaration.clone());
    candidate.api_key = None;
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "ws3",
        "primary",
        "http://provider.invalid/v1/responses",
        V3ProviderAuthHandle {
            alias: "key".into(),
            secret: V3ProviderAuthSecretHandle::OAuth(declaration),
        },
        V3ResponsesStreamIntent::Json,
        payload(),
    )
    .unwrap();
    control.attach_flight_record(capture());
    let result = send_with_recovery(
        &RejectedCredential,
        request,
        &manifest,
        &candidate,
        &health,
        &scope,
        &control,
    )
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
    let Err(V3ProviderError::HttpStatus { response }) = result else {
        panic!("refresh failure must retain the provider HTTP error: {result:?}");
    };
    assert_eq!(response.status, 401);
    assert_eq!(response.headers[0].name, "www-authenticate");
    assert_eq!(response.headers[0].value, b"Bearer error=invalid_token");
    assert_eq!(
        response.body,
        br#"{"error":{"message":"original provider rejection"}}"#
    );
    assert!(response.body_read_failure.is_none());
    assert_eq!(control.wire_dispatch_ordinal.load(Ordering::Relaxed), 1);
    let bundle = control
        .finish_flight_record(FlightRecordOutcome::ProviderHttpError { status: 401 })
        .unwrap();
    assert_eq!(bundle.capture.attempts[0].upstream_status, Some(401));
    assert_eq!(
        bundle.capture.attempts[0].refresh_replay_outcome.as_deref(),
        Some("refresh_failed")
    );
}
#[async_trait::async_trait]
impl ResponsesTransport for RotateCredential {
    async fn send(
        &self,
        request: V3Transport13ResponsesRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let resolved = request.resolve_auth(None).await?;
        assert!(resolved.is_oauth);
        let mut generations = self.generations.lock().unwrap();
        assert_eq!(request.body(), &payload());
        if generations.is_empty() {
            generations.push(resolved.oauth_generation.unwrap());
            // Another real Provider credential owner won the rotation race.
            // A late rejection must use this generation without refreshing again.
            std::fs::write(&self.store, br#"{"access_token":"rotated-test-token","refresh_token":"rotated-test-refresh","expires_at":4000000000}"#).unwrap();
            Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: "ws3".into(),
                    provider_id: "primary".into(),
                    status: 401,
                    headers: vec![],
                    body: br#"{"error":{"message":"unauthorized"}}"#.to_vec(),
                    body_read_failure: None,
                }),
            })
        } else {
            let generation = resolved.oauth_generation.unwrap();
            assert_ne!(generations[0], generation);
            generations.push(generation);
            assert_eq!(
                self.declaration.refresh_endpoint,
                "http://127.0.0.1:1/never-called"
            );
            Ok(V3ProviderResp14Raw::from_json(
                "ws3",
                "primary",
                200,
                vec![],
                br#"{"output_text":"ok"}"#.to_vec(),
            ))
        }
    }
}

#[tokio::test]
async fn p5_ws3_oauth_rejected_generation_delegates_provider_refresh_and_replays_same_body() {
    use routecodex_v3_oauth::{V3OAuthDeclaration, V3OAuthSource, V3OAuthStore};
    let (mut manifest, mut candidate, health, scope, control) = fixture();
    let dir = std::env::temp_dir().join(format!("ws3-oauth-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.json");
    let store = dir.join("store.json");
    std::fs::write(&source, br#"{"tokens":{"access_token":"original-test-token","refresh_token":"original-test-refresh","expires_at":4000000000}}"#).unwrap();
    let declaration = V3OAuthDeclaration {
        oauth_source: V3OAuthSource::CodexAuthJson {
            path: source.display().to_string(),
        },
        refresh_endpoint: "http://127.0.0.1:1/never-called".into(),
        client_id: "ws3".into(),
        refresh_before_seconds: 300,
        oauth_store: V3OAuthStore::File {
            path: store.display().to_string(),
        },
    };
    let provider = manifest.providers.get_mut("primary").unwrap();
    provider.auth.auth_type = routecodex_v3_config::V3ProviderAuthType::OAuth;
    provider.auth.entries[0].api_key = None;
    provider.auth.entries[0].oauth_declaration = Some(declaration.clone());
    candidate.oauth_declaration = Some(declaration.clone());
    candidate.api_key = None;
    let request = build_v3_transport_13_responses_http_request_from_parts(
        "ws3",
        "primary",
        "http://provider.invalid/v1/responses",
        V3ProviderAuthHandle {
            alias: "key".into(),
            secret: V3ProviderAuthSecretHandle::OAuth(declaration.clone()),
        },
        V3ResponsesStreamIntent::Json,
        payload(),
    )
    .unwrap();
    let transport = RotateCredential {
        store,
        declaration,
        generations: Mutex::default(),
    };
    control.attach_flight_record(capture());
    let result = send_with_recovery(
        &transport, request, &manifest, &candidate, &health, &scope, &control,
    )
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(transport.generations.lock().unwrap().len(), 2);
    assert_eq!(control.wire_dispatch_ordinal.load(Ordering::Relaxed), 2);
    assert_eq!(
        control.transport_attempts(),
        1,
        "the caller admits initial dispatch; executor admits one replay"
    );
    let bundle = control
        .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
        .unwrap();
    assert_eq!(
        bundle.capture.attempts[0].refresh_replay_outcome.as_deref(),
        Some("refreshed")
    );
    let diagnostic = serde_json::to_string(&bundle).unwrap();
    assert!(!diagnostic.contains("test-token"));
}

#[tokio::test]
async fn p5_ws3_stream_cut_keeps_shared_preceding_chunks_and_one_trigger() {
    use futures_util::StreamExt;
    let (_, _, _, _, control) = fixture();
    let mut record = capture();
    record.record_attempt(AttemptTraceRecord {
        ordinal: 1,
        upstream_status: Some(200),
        ..Default::default()
    });
    control.attach_flight_record(record);
    let bytes = Bytes::from_static(b"data: {\"output_text\":\"hello\"}\n\n");
    let ptr = bytes.as_ptr();
    let raw = V3ProviderResp14Raw::from_sse(
        "ws3".into(),
        "primary".into(),
        200,
        vec![],
        Box::pin(futures_util::stream::iter([
            Ok(bytes),
            Err(V3ProviderError::Transport {
                request_id: "ws3".into(),
                provider_id: "primary".into(),
                reason: "cut".into(),
            }),
        ])),
    );
    let retained = retain_response(raw, &control, 1);
    if let V3ProviderResponseBody::Sse(mut stream) = retained.into_body() {
        assert_eq!(stream.next().await.unwrap().unwrap().as_ptr(), ptr);
        assert!(stream.next().await.unwrap().is_err());
    } else {
        panic!("SSE retained");
    }
    let bundle = control
        .finish_flight_record(FlightRecordOutcome::TransportFailure)
        .unwrap();
    assert_eq!(
        bundle.capture.attempts[0].provider_response[0].as_ptr(),
        ptr
    );
    assert_eq!(bundle.capture.triggers.len(), 1);
    assert!(bundle
        .capture
        .triggers
        .contains(&FlightRecordTrigger::AbnormalStreamTermination));
}

#[tokio::test]
async fn p5_ws3_json_retain_shares_wire_bytes_with_flight_record() {
    let (_, _, _, _, control) = fixture();
    let mut record = capture();
    record.record_attempt(AttemptTraceRecord {
        ordinal: 1,
        upstream_status: Some(200),
        ..Default::default()
    });
    record.trigger(FlightRecordTrigger::ProviderHttpError);
    control.attach_flight_record(record);
    let bytes = Bytes::from_static(br#"{"id":"shared-wire"}"#);
    let ptr = bytes.as_ptr();
    let raw = V3ProviderResp14Raw::from_json(
        "ws3".to_string(),
        "primary".to_string(),
        200,
        vec![],
        bytes,
    );
    let retained = retain_response(raw, &control, 1);
    assert_eq!(retained.json_body().unwrap().as_ptr(), ptr);
    let bundle = control
        .finish_flight_record(FlightRecordOutcome::BusinessSuccess)
        .unwrap();
    assert_eq!(
        bundle.capture.attempts[0].provider_response[0].as_ptr(),
        ptr
    );
}

#[tokio::test]
async fn snapshot_capture_respects_stage_selection_and_debug_scope() {
    let (mut manifest, _, _, _, _) = fixture();
    manifest.debug.snapshots = false;
    let mut diagnostic_clones = 0;
    for stage in ["provider-request", "provider-response"] {
        assert!(capture_snapshot_stage(&manifest, stage)
            .then(|| diagnostic_clones += 1)
            .is_none());
    }
    assert_eq!(diagnostic_clones, 0);

    manifest.debug.snapshots = true;
    manifest.debug.snapshot_stages = Some("all".into());
    assert!(capture_snapshot_stage(&manifest, "provider-request"));
    assert!(capture_snapshot_stage(&manifest, "provider-response"));
    manifest.debug.snapshot_stages = Some("provider-request".into());
    assert!(capture_snapshot_stage(&manifest, "provider-request"));
    assert!(!capture_snapshot_stage(&manifest, "provider-response"));

    // A supplied debug runtime can select different stages than the manifest.
    scope_snapshot_capture(false, true, async {
        assert!(!capture_snapshot_stage(&manifest, "provider-request"));
        assert!(capture_snapshot_stage(&manifest, "provider-response"));
    })
    .await;
    assert!(capture_snapshot_stage(&manifest, "provider-request"));
    assert!(!capture_snapshot_stage(&manifest, "provider-response"));
}

#[tokio::test]
async fn ingress_flight_record_is_shared_by_planning_and_protocol_controls() {
    let (manifest, _, _, _, ingress) = fixture();
    let mut record = capture();
    record.trigger(FlightRecordTrigger::ExplicitDebug);
    ingress.attach_flight_record(record);
    ingress
        .scope_flight_record(async {
            let planned = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
            let protocol = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
            assert!(Arc::ptr_eq(&ingress.flight_record, &planned.flight_record));
            assert!(Arc::ptr_eq(&ingress.flight_record, &protocol.flight_record));
            trigger(&protocol, FlightRecordTrigger::ProviderHttpError);
        })
        .await;
    let bundle = ingress
        .finish_flight_record(FlightRecordOutcome::ProviderHttpError { status: 401 })
        .expect("ingress retains capture even when planning returns no control");
    assert!(bundle
        .capture
        .triggers
        .contains(&FlightRecordTrigger::ExplicitDebug));
    assert!(bundle
        .capture
        .triggers
        .contains(&FlightRecordTrigger::ProviderHttpError));
    let unrelated = V3RequestExecutionControl::from_manifest(&manifest, "test").unwrap();
    assert!(!Arc::ptr_eq(
        &ingress.flight_record,
        &unrelated.flight_record
    ));
    assert!(unrelated.flight_record.lock().unwrap().is_none());
}

#[test]
fn attempt_recovery_action_table_mutation_changes_action_and_conflict_preserves_budget() {
    let body_401 = br#"{"error":{"message":"unauthorized"}}"#;
    let body_400 = br#"{"error":{"message":"Unknown parameter: 'metadata.optional'"}}"#;
    let req_payload = payload();

    // Mutating a single rule row changes action selection without changing caller logic.
    let mut mutated_rules = ATTEMPT_RECOVERY_ACTION_RULES.to_vec();
    let oauth_row = mutated_rules
        .iter_mut()
        .find(|row| row.fact == "http_401_oauth")
        .expect("http_401_oauth row");
    oauth_row.budget_op = None;
    oauth_row.decision_op = AttemptRecoveryDecisionOp::None;

    let mut mutated_episode = Episode::default();
    assert_eq!(
        mutated_episode
            .action_with_rules(&mutated_rules, 401, true, body_401, &req_payload, true)
            .expect("mutated table still resolves uniquely"),
        V3AttemptRecoveryAction::None
    );
    assert_eq!(
        mutated_episode.budget,
        AttemptRecoveryBudgetState::RecoveryBudgetFresh
    );

    // Conflicting rules fail cleanly with Ambiguous and never mutate budget state.
    let mut conflicting_rules = ATTEMPT_RECOVERY_ACTION_RULES.to_vec();
    conflicting_rules.push(AttemptRecoveryActionRule {
        state: "Complete",
        fact: "duplicate_http_401_oauth",
        op: "None",
        complete: Some(true),
        status_class: Some(AttemptRecoveryStatusClass::Unauthorized),
        has_unsupported_path: None,
        oauth: Some(true),
        budget_op: None,
        decision_op: AttemptRecoveryDecisionOp::None,
    });

    let mut conflict_episode = Episode::default();
    let err = conflict_episode
        .action_with_rules(&conflicting_rules, 401, true, body_401, &req_payload, true)
        .expect_err("conflicting rows must fail cleanly");
    assert_eq!(
        err,
        routecodex_v3_config::table_fsm::DecisionError::Ambiguous
    );
    assert_eq!(
        conflict_episode.budget,
        AttemptRecoveryBudgetState::RecoveryBudgetFresh,
        "conflicting table decision must not mutate budget state"
    );

    // Verify 400 compat replay only consumes budget once and leaves budget intact on 400 conflict.
    let mut compat_episode = Episode::default();
    assert!(matches!(
        compat_episode.action(400, true, body_400, &req_payload, true),
        V3AttemptRecoveryAction::StripUnsupportedOptionalParameter { .. }
    ));
    assert_eq!(
        compat_episode.budget,
        AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed
    );
    assert_eq!(
        compat_episode.action(400, true, body_400, &req_payload, true),
        V3AttemptRecoveryAction::None
    );
    assert_eq!(
        compat_episode.budget,
        AttemptRecoveryBudgetState::RecoveryBudgetCompatUsed
    );
}
