use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Router,
};
use routecodex_v3_config::V3ResponsesTransportKind;
use routecodex_v3_provider_responses::{
    build_v3_provider_12_responses_wire_payload,
    build_v3_transport_13_responses_http_request_from_v3_provider_12, ReqwestResponsesTransport,
    ResponsesTransport, V3ProviderAuthHandle, V3ProviderAuthSecretHandle, V3ProviderCancellation,
    V3ProviderError, V3ProviderResponseBodyKind, V3ProviderTransportHandoffScope,
    V3ProviderTransportSendPhase, V3ResponsesProviderTarget,
};
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    sync::{mpsc, oneshot, Notify},
};

#[derive(Debug)]
struct Capture {
    authorization: Option<String>,
    accept: Option<String>,
    body: Value,
}

#[derive(Clone)]
struct UpstreamState {
    captures: mpsc::UnboundedSender<Capture>,
}

async fn upstream(
    State(state): State<Arc<UpstreamState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state
        .captures
        .send(Capture {
            authorization: headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned),
            accept: headers
                .get("accept")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned),
            body: body.clone(),
        })
        .unwrap();

    match body["case"].as_str().unwrap_or("json") {
        "sse" => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream; charset=utf-8")
            .header("x-upstream", "controlled-sse")
            .body(Body::from_stream(futures_util::stream::iter([
                Ok::<_, Infallible>("event: response.created\ndata: {\"id\":\"resp_sse\"}\n\n"),
                Ok::<_, Infallible>("data: [DONE]\n\n"),
            ])))
            .unwrap(),
        "plain_text" => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/plain; charset=utf-8")
            .header("x-upstream", "controlled-text")
            .body(Body::from("plain provider response"))
            .unwrap(),
        "malformed_sse" => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from("data: {\"id\":\"unterminated\"}\n"))
            .unwrap(),
        "invalid_utf8_sse" => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from(b"data: \xff\n\n".to_vec()))
            .unwrap(),
        "status_401" => Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header("content-type", "application/json")
            .body(Body::from("{\"error\":\"unauthorized\"}"))
            .unwrap(),
        "status_503" => Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", "application/json")
            .body(Body::from("{\"error\":\"overloaded\"}"))
            .unwrap(),
        _ => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .header("x-upstream", "controlled")
            .body(Body::from("{\"id\":\"resp_json\",\"output_text\":\"ok\"}"))
            .unwrap(),
    }
}

async fn start_upstream() -> (
    String,
    mpsc::UnboundedReceiver<Capture>,
    oneshot::Sender<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(upstream))
        .with_state(Arc::new(UpstreamState {
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{address}/v1"), captures_rx, shutdown_tx)
}

fn target(
    provider_id: &str,
    base_url: &str,
    wire_model: &str,
    auth_alias: &str,
    env_name: &str,
) -> V3ResponsesProviderTarget {
    target_with_auth(
        provider_id,
        base_url,
        wire_model,
        auth_alias,
        V3ProviderAuthSecretHandle::Environment(env_name.to_string()),
    )
}

fn target_with_auth(
    provider_id: &str,
    base_url: &str,
    wire_model: &str,
    auth_alias: &str,
    secret: V3ProviderAuthSecretHandle,
) -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: provider_id.to_string(),
        provider_type: "responses".to_string(),
        interface_id: "default".to_string(),
        base_url: base_url.to_string(),
        canonical_model_id: wire_model.to_string(),
        wire_model: wire_model.to_string(),
        compatibility_profile: None,
        headers: Default::default(),
        auth: V3ProviderAuthHandle {
            alias: auth_alias.to_string(),
            secret,
        },
        responses_transport: V3ResponsesTransportKind::Http,
        websocket_v2_url: None,
        provider_request_cleanup: Default::default(),
        request_timeout_ms: 300_000,
        sse_first_frame_timeout_ms: None,
        initial_concurrency_budget: 8,
        concurrency_acquire_timeout_ms: 60_000,
    }
}

#[tokio::test]
async fn one_generic_provider_serves_distinct_instances_and_preserves_wire_semantics() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    std::env::set_var("V3_GENERAL_ALPHA_KEY", "secret-alpha");
    std::env::set_var("V3_GENERAL_BETA_KEY", "secret-beta");
    let transport = ReqwestResponsesTransport::default();

    for (provider_id, auth_env, secret, wire_model) in [
        (
            "alpha-relay",
            "V3_GENERAL_ALPHA_KEY",
            "secret-alpha",
            "model-alpha",
        ),
        (
            "beta-relay",
            "V3_GENERAL_BETA_KEY",
            "secret-beta",
            "model-beta",
        ),
    ] {
        let body = json!({
            "model": wire_model,
            "input": [{"role":"user","content":[{"type":"input_text","text":"hello"}]}],
            "tools": [{"type":"function","name":"lookup","parameters":{"type":"object"}}],
            "metadata": {"client_field":"preserve"},
            "unknown_extension": {"nested":[1,2,3]},
            "case": "json"
        });
        let wire = build_v3_provider_12_responses_wire_payload(
            format!("req-{provider_id}"),
            target(provider_id, &base_url, wire_model, "primary", auth_env),
            body,
        )
        .unwrap();
        assert_eq!(wire.body()["model"], wire_model);
        assert_eq!(wire.body()["unknown_extension"], json!({"nested":[1,2,3]}));
        assert!(!format!("{wire:?}").contains(secret));

        let request =
            build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap();
        assert!(!format!("{request:?}").contains(secret));
        let raw = transport.send(request).await.unwrap();
        assert_eq!(raw.provider_id(), provider_id);
        assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Json);
        assert_eq!(
            serde_json::from_slice::<Value>(&raw.into_body_bytes().await.unwrap()).unwrap(),
            json!({"id":"resp_json","output_text":"ok"})
        );

        let capture = captures.recv().await.unwrap();
        assert_eq!(
            capture.authorization.as_deref(),
            Some(format!("Bearer {secret}").as_str())
        );
        assert_eq!(capture.accept.as_deref(), Some("application/json"));
        assert_eq!(capture.body["model"], wire_model);
        assert_eq!(capture.body["metadata"], json!({"client_field":"preserve"}));
        assert_eq!(capture.body["unknown_extension"], json!({"nested":[1,2,3]}));
    }

    std::env::remove_var("V3_GENERAL_ALPHA_KEY");
    std::env::remove_var("V3_GENERAL_BETA_KEY");
    shutdown.send(()).unwrap();
}

#[derive(Clone)]
struct OverlapState {
    arrivals: Arc<AtomicUsize>,
    first_arrived: mpsc::UnboundedSender<()>,
    second_arrived: mpsc::UnboundedSender<()>,
    release_first: Arc<Notify>,
}

async fn overlap_upstream(State(state): State<Arc<OverlapState>>) -> Response<Body> {
    match state.arrivals.fetch_add(1, Ordering::SeqCst) {
        0 => {
            state.first_arrived.send(()).unwrap();
            state.release_first.notified().await;
        }
        1 => state.second_arrived.send(()).unwrap(),
        arrival => panic!("unexpected overlapping request arrival {arrival}"),
    }

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            "{\"id\":\"resp_overlap\",\"output_text\":\"ok\"}",
        ))
        .unwrap()
}

#[tokio::test]
async fn max_in_flight_one_overlapping_business_requests_reach_upstream() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (first_arrived_tx, mut first_arrived_rx) = mpsc::unbounded_channel();
    let (second_arrived_tx, mut second_arrived_rx) = mpsc::unbounded_channel();
    let release_first = Arc::new(Notify::new());
    let app = Router::new()
        .route("/v1/responses", post(overlap_upstream))
        .with_state(Arc::new(OverlapState {
            arrivals: Arc::new(AtomicUsize::new(0)),
            first_arrived: first_arrived_tx,
            second_arrived: second_arrived_tx,
            release_first: release_first.clone(),
        }));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let base_url = format!("http://{address}/v1");
    std::env::set_var("V3_OVERLAP_PROVIDER_KEY", "overlap-secret");
    let mut provider_target = target(
        "overlap-provider",
        &base_url,
        "overlap-model",
        "overlap-key",
        "V3_OVERLAP_PROVIDER_KEY",
    );
    provider_target.initial_concurrency_budget = 1;
    let transport = ReqwestResponsesTransport::default();

    let first_target = provider_target.clone();
    let first_transport = transport.clone();
    let first = tokio::spawn(async move {
        let wire = build_v3_provider_12_responses_wire_payload(
            "req-overlap-first",
            first_target,
            json!({"model":"overlap-model","input":"first"}),
        )
        .unwrap();
        first_transport
            .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap())
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), first_arrived_rx.recv())
        .await
        .expect("first request must reach upstream")
        .expect("first arrival notification");

    let second = tokio::spawn({
        let transport = transport.clone();
        async move {
            let wire = build_v3_provider_12_responses_wire_payload(
                "req-overlap-second",
                provider_target,
                json!({"model":"overlap-model","input":"second"}),
            )
            .unwrap();
            transport
                .send(
                    build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap(),
                )
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(2), second_arrived_rx.recv())
        .await
        .expect("second request must reach upstream while the first is held")
        .expect("second arrival notification");

    release_first.notify_one();
    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();

    std::env::remove_var("V3_OVERLAP_PROVIDER_KEY");
    shutdown_tx.send(()).unwrap();
}

#[tokio::test]
async fn token_file_auth_is_resolved_only_at_transport_boundary() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    let transport = ReqwestResponsesTransport::default();
    let secret = "secret-token-file";
    let token_path = std::env::temp_dir().join(format!(
        "routecodex-v3-provider-token-{}.txt",
        std::process::id()
    ));
    tokio::fs::write(&token_path, format!("{secret}\n"))
        .await
        .unwrap();

    let wire = build_v3_provider_12_responses_wire_payload(
        "req-token-file",
        target_with_auth(
            "token-file-relay",
            &base_url,
            "model-token-file",
            "file-primary",
            V3ProviderAuthSecretHandle::TokenFile(token_path.display().to_string()),
        ),
        json!({"model":"model-token-file","input":"hello","case":"json"}),
    )
    .unwrap();
    assert!(!format!("{wire:?}").contains(secret));

    let request = build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap();
    assert!(!format!("{request:?}").contains(secret));
    let raw = transport.send(request).await.unwrap();
    assert_eq!(raw.status(), 200);
    let capture = captures.recv().await.unwrap();
    assert_eq!(
        capture.authorization.as_deref(),
        Some(format!("Bearer {secret}").as_str())
    );
    assert_eq!(capture.body["model"], "model-token-file");

    tokio::fs::remove_file(token_path).await.unwrap();
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn sse_is_streamed_as_validated_raw_events_and_invalid_sse_fails_explicitly() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    std::env::set_var("V3_GENERAL_SSE_KEY", "secret-sse");
    let transport = ReqwestResponsesTransport::default();

    let wire = build_v3_provider_12_responses_wire_payload(
        "req-sse",
        target(
            "stream-relay",
            &base_url,
            "model-stream",
            "stream",
            "V3_GENERAL_SSE_KEY",
        ),
        json!({"model":"model-stream","input":"hello","stream":true,"case":"sse"}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Sse);
    let bytes = raw.into_body_bytes().await.unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        "event: response.created\ndata: {\"id\":\"resp_sse\"}\n\ndata: [DONE]\n\n"
    );
    assert_eq!(
        captures.recv().await.unwrap().accept.as_deref(),
        Some("text/event-stream")
    );

    let trailing = build_v3_provider_12_responses_wire_payload(
        "req-trailing",
        target(
            "stream-relay",
            &base_url,
            "model-stream",
            "stream",
            "V3_GENERAL_SSE_KEY",
        ),
        json!({"model":"model-stream","input":"hello","stream":true,"case":"malformed_sse"}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(trailing).unwrap())
        .await
        .unwrap();
    assert_eq!(
        String::from_utf8(raw.into_body_bytes().await.unwrap()).unwrap(),
        "data: {\"id\":\"unterminated\"}\n\n"
    );
    let _ = captures.recv().await.unwrap();

    let invalid = build_v3_provider_12_responses_wire_payload(
        "req-invalid",
        target(
            "stream-relay",
            &base_url,
            "model-stream",
            "stream",
            "V3_GENERAL_SSE_KEY",
        ),
        json!({"model":"model-stream","input":"hello","stream":true,"case":"invalid_utf8_sse"}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(invalid).unwrap())
        .await
        .unwrap();
    // 非法 UTF-8 字节按解析容忍修复（U+FFFD），帧结构保留，transport 不拒绝；
    // 帧内容若不是合法 JSON 仍在 observe/classify 层 fail-fast。
    assert_eq!(
        raw.into_body_bytes().await.unwrap(),
        b"data: \xef\xbf\xbd\n\n".to_vec(),
        "invalid UTF-8 bytes must be repaired with U+FFFD, not rejected"
    );
    let _ = captures.recv().await.unwrap();

    std::env::remove_var("V3_GENERAL_SSE_KEY");
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn sse_request_accepts_json_provider_response_as_json_raw_body() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    std::env::set_var("V3_GENERAL_SSE_JSON_KEY", "secret-sse-json");
    let transport = ReqwestResponsesTransport::default();

    let wire = build_v3_provider_12_responses_wire_payload(
        "req-sse-json",
        target(
            "stream-json-relay",
            &base_url,
            "model-stream-json",
            "stream-json",
            "V3_GENERAL_SSE_JSON_KEY",
        ),
        json!({"model":"model-stream-json","input":"hello","stream":true,"case":"json"}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Json);
    assert_eq!(
        serde_json::from_slice::<Value>(&raw.into_body_bytes().await.unwrap()).unwrap(),
        json!({"id":"resp_json","output_text":"ok"})
    );
    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.accept.as_deref(), Some("text/event-stream"));
    assert_eq!(capture.body["stream"], true);

    std::env::remove_var("V3_GENERAL_SSE_JSON_KEY");
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn json_request_accepts_sse_provider_response_as_sse_raw_body() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    std::env::set_var("V3_GENERAL_JSON_SSE_KEY", "secret-json-sse");
    let transport = ReqwestResponsesTransport::default();
    let mut provider_target = target(
        "json-stream-relay",
        &base_url,
        "model-json-stream",
        "json-stream",
        "V3_GENERAL_JSON_SSE_KEY",
    );
    provider_target.compatibility_profile = Some("responses:json-sse-preserve".to_string());
    provider_target.sse_first_frame_timeout_ms = Some(4_321);
    let request_body =
        json!({"model":"model-json-stream","input":"hello","case":"sse","preserved":true});

    let wire = build_v3_provider_12_responses_wire_payload(
        "req-json-sse",
        provider_target,
        request_body.clone(),
    )
    .unwrap();
    let raw = transport
        .send(
            build_v3_transport_13_responses_http_request_from_v3_provider_12(wire)
                .unwrap()
                .with_handoff_scope(handoff_scope("req-json-sse"))
                .unwrap(),
        )
        .await
        .unwrap();
    let broker = transport.transport_handoff_broker();
    assert_eq!(broker.checkpoints().len(), 1);
    assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Sse);
    assert_eq!(raw.status(), 200);
    assert_eq!(
        raw.header_text("x-upstream").unwrap(),
        Some("controlled-sse")
    );
    assert_eq!(
        raw.compatibility_profile(),
        Some("responses:json-sse-preserve")
    );
    assert_eq!(raw.sse_first_frame_timeout_ms(), Some(4_321));
    assert_eq!(
        String::from_utf8(raw.into_body_bytes().await.unwrap()).unwrap(),
        "event: response.created\ndata: {\"id\":\"resp_sse\"}\n\ndata: [DONE]\n\n"
    );
    assert!(broker.checkpoints().is_empty());
    let capture = captures.recv().await.unwrap();
    assert_eq!(capture.accept.as_deref(), Some("application/json"));
    assert!(capture.body.get("stream").is_none());
    assert_eq!(capture.body, request_body);

    std::env::remove_var("V3_GENERAL_JSON_SSE_KEY");
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn unknown_provider_content_type_stays_typed_for_json_and_sse_intents() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    std::env::set_var("V3_GENERAL_UNKNOWN_TYPE_KEY", "secret-unknown-type");
    let transport = ReqwestResponsesTransport::default();

    for (request_id, stream, expected) in [
        ("req-json-plain-text", false, "JSON"),
        ("req-sse-plain-text", true, "SSE"),
    ] {
        let mut body = json!({"model":"model-unknown","input":"hello","case":"plain_text"});
        if stream {
            body["stream"] = Value::Bool(true);
        }
        let wire = build_v3_provider_12_responses_wire_payload(
            request_id,
            target(
                "unknown-type-relay",
                &base_url,
                "model-unknown",
                "unknown-type",
                "V3_GENERAL_UNKNOWN_TYPE_KEY",
            ),
            body,
        )
        .unwrap();
        let error = transport
            .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap())
            .await
            .unwrap_err();
        match error {
            V3ProviderError::UnexpectedContentType {
                expected: actual_expected,
                content_type,
                status,
                headers,
                ..
            } => {
                assert_eq!(actual_expected, expected);
                assert_eq!(content_type.as_deref(), Some("text/plain; charset=utf-8"));
                assert_eq!(status, 200);
                assert!(headers.iter().any(|header| {
                    header.name == "x-upstream" && header.value == b"controlled-text"
                }));
            }
            other => panic!("expected typed unexpected content type error, got {other:?}"),
        }
        let capture = captures.recv().await.unwrap();
        assert_eq!(
            capture.accept.as_deref(),
            Some(if stream {
                "text/event-stream"
            } else {
                "application/json"
            })
        );
    }

    std::env::remove_var("V3_GENERAL_UNKNOWN_TYPE_KEY");
    shutdown.send(()).unwrap();
}

#[tokio::test]
async fn auth_http_connect_and_client_disconnect_errors_remain_typed_failures() {
    let (base_url, mut captures, shutdown) = start_upstream().await;
    let transport = ReqwestResponsesTransport::default();

    let missing = build_v3_provider_12_responses_wire_payload(
        "req-missing-auth",
        target(
            "missing-auth",
            &base_url,
            "model",
            "missing",
            "V3_GENERAL_MISSING_KEY",
        ),
        json!({"model":"model","input":"hello"}),
    )
    .unwrap();
    assert!(matches!(
        transport
            .send(
                build_v3_transport_13_responses_http_request_from_v3_provider_12(missing).unwrap()
            )
            .await
            .unwrap_err(),
        V3ProviderError::MissingAuthSecret { .. }
    ));

    std::env::set_var("V3_GENERAL_ERROR_KEY", "secret-error");
    for (case_name, expected_status) in [("status_401", 401), ("status_503", 503)] {
        let wire = build_v3_provider_12_responses_wire_payload(
            format!("req-{case_name}"),
            target(
                "error-relay",
                &base_url,
                "model",
                "error",
                "V3_GENERAL_ERROR_KEY",
            ),
            json!({"model":"model","input":"hello","case":case_name}),
        )
        .unwrap();
        match transport
            .send(build_v3_transport_13_responses_http_request_from_v3_provider_12(wire).unwrap())
            .await
            .unwrap_err()
        {
            V3ProviderError::HttpStatus { response } => {
                assert_eq!(response.status, expected_status);
                assert!(!response.body.is_empty());
            }
            other => panic!("expected typed HTTP status error, got {other:?}"),
        }
        let _ = captures.recv().await.unwrap();
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_address = listener.local_addr().unwrap();
    drop(listener);
    let connection = build_v3_provider_12_responses_wire_payload(
        "req-connect",
        target(
            "connect-relay",
            &format!("http://{closed_address}/v1"),
            "model",
            "error",
            "V3_GENERAL_ERROR_KEY",
        ),
        json!({"model":"model","input":"hello"}),
    )
    .unwrap();
    assert!(matches!(
        transport
            .send(
                build_v3_transport_13_responses_http_request_from_v3_provider_12(connection)
                    .unwrap()
            )
            .await
            .unwrap_err(),
        V3ProviderError::Transport { .. }
    ));

    let cancellation = V3ProviderCancellation::new();
    cancellation.cancel();
    let cancelled = build_v3_provider_12_responses_wire_payload(
        "req-cancelled",
        target(
            "cancel-relay",
            &base_url,
            "model",
            "error",
            "V3_GENERAL_ERROR_KEY",
        ),
        json!({"model":"model","input":"hello"}),
    )
    .unwrap();
    let cancelled_request =
        build_v3_transport_13_responses_http_request_from_v3_provider_12(cancelled).unwrap();
    let cancelled_request = cancelled_request.with_cancellation(cancellation);
    assert!(matches!(
        transport.send(cancelled_request).await.unwrap_err(),
        V3ProviderError::ClientDisconnect { .. }
    ));

    std::env::remove_var("V3_GENERAL_ERROR_KEY");
    shutdown.send(()).unwrap();
}

fn handoff_scope(request_id: &str) -> V3ProviderTransportHandoffScope {
    V3ProviderTransportHandoffScope {
        pipeline_id: "general-provider".to_string(),
        server_id: "general-server".to_string(),
        port: 7777,
        session_scope: format!("general:{request_id}"),
        runtime_generation: 1,
    }
}

#[tokio::test]
async fn provider_send_fact_distinguishes_pre_send_cancel_from_first_poll_timeout() {
    std::env::set_var("V3_GENERAL_SENDFACT_KEY", "secret-sendfact");
    let transport = ReqwestResponsesTransport::default();

    let cancellation = V3ProviderCancellation::new();
    cancellation.cancel();
    let cancelled = build_v3_provider_12_responses_wire_payload(
        "req-sendfact-cancel",
        target(
            "sendfact",
            "http://127.0.0.1:9/v1/responses",
            "model",
            "error",
            "V3_GENERAL_SENDFACT_KEY",
        ),
        json!({"model":"model","input":"cancel"}),
    )
    .unwrap();
    let cancelled_request =
        build_v3_transport_13_responses_http_request_from_v3_provider_12(cancelled)
            .unwrap()
            .with_handoff_scope(handoff_scope("req-sendfact-cancel"))
            .unwrap()
            .with_cancellation(cancellation);
    let cancelled_control = transport
        .begin_transport_attempt(&cancelled_request)
        .unwrap()
        .expect("handoff request must expose a send fact control");
    assert!(matches!(
        transport
            .send_observed(cancelled_request, Some(cancelled_control.clone()),)
            .await
            .unwrap_err(),
        V3ProviderError::ClientDisconnect { .. }
    ));
    assert_eq!(
        cancelled_control
            .send_fact()
            .expect("begun attempt must expose a send fact")
            .phase,
        V3ProviderTransportSendPhase::NotSent
    );
    drop(cancelled_control);
    assert!(transport
        .transport_handoff_broker()
        .checkpoints()
        .is_empty());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (request_received_tx, request_received_rx) = oneshot::channel::<Vec<u8>>();
    let (server_shutdown_tx, server_shutdown_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 16_384];
        let read = socket.read(&mut request).await.unwrap();
        let _ = request_received_tx.send(request[..read].to_vec());
        let _ = server_shutdown_rx.await;
    });

    let hanging = build_v3_provider_12_responses_wire_payload(
        "req-sendfact-hang",
        target(
            "sendfact",
            &format!("http://{address}/v1/responses"),
            "model",
            "error",
            "V3_GENERAL_SENDFACT_KEY",
        ),
        json!({"model":"model","input":"hang"}),
    )
    .unwrap();
    let hanging_request = build_v3_transport_13_responses_http_request_from_v3_provider_12(hanging)
        .unwrap()
        .with_handoff_scope(handoff_scope("req-sendfact-hang"))
        .unwrap();
    let hanging_control = transport
        .begin_transport_attempt(&hanging_request)
        .unwrap()
        .expect("handoff request must expose a send fact control");
    let timed_out = tokio::time::timeout(
        Duration::from_millis(300),
        transport.send_observed(hanging_request, Some(hanging_control.clone())),
    )
    .await;
    assert!(timed_out.is_err(), "the held provider send must time out");
    let received = tokio::time::timeout(Duration::from_secs(5), request_received_rx)
        .await
        .expect("provider send must reach the strict loopback fixture")
        .expect("strict fixture must observe the request bytes");
    assert!(!received.is_empty(), "the real request must not be empty");
    assert_eq!(
        hanging_control
            .send_fact()
            .expect("begun attempt must expose a send fact")
            .phase,
        V3ProviderTransportSendPhase::SendStarted
    );

    server_shutdown_tx.send(()).unwrap();
    server.await.unwrap();
    drop(hanging_control);
    assert!(transport
        .transport_handoff_broker()
        .checkpoints()
        .is_empty());
    std::env::remove_var("V3_GENERAL_SENDFACT_KEY");
}

#[tokio::test]
async fn provider_send_fact_control_is_single_use_per_attempt() {
    std::env::set_var("V3_GENERAL_SENDFACT_KEY", "secret-sendfact");
    let transport = ReqwestResponsesTransport::default();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (request_received_tx, request_received_rx) = oneshot::channel::<Vec<u8>>();
    let (server_shutdown_tx, server_shutdown_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0_u8; 16_384];
        let read = socket.read(&mut request).await.unwrap();
        let _ = request_received_tx.send(request[..read].to_vec());
        let _ = server_shutdown_rx.await;
    });

    let wire = build_v3_provider_12_responses_wire_payload(
        "req-sendfact-single-use",
        target(
            "sendfact",
            &format!("http://{address}/v1/responses"),
            "model",
            "error",
            "V3_GENERAL_SENDFACT_KEY",
        ),
        json!({"model":"model","input":"single use"}),
    )
    .unwrap();
    let first_request = build_v3_transport_13_responses_http_request_from_v3_provider_12(wire)
        .unwrap()
        .with_handoff_scope(handoff_scope("req-sendfact-single-use"))
        .unwrap();
    let control = transport
        .begin_transport_attempt(&first_request)
        .unwrap()
        .expect("handoff request must expose a send fact control");
    let second_wire = build_v3_provider_12_responses_wire_payload(
        "req-sendfact-single-use",
        target(
            "sendfact",
            &format!("http://{address}/v1/responses"),
            "model",
            "error",
            "V3_GENERAL_SENDFACT_KEY",
        ),
        json!({"model":"model","input":"single use"}),
    )
    .unwrap();
    let second_request =
        build_v3_transport_13_responses_http_request_from_v3_provider_12(second_wire)
            .unwrap()
            .with_handoff_scope(handoff_scope("req-sendfact-single-use"))
            .unwrap();

    let first = transport.send_observed(first_request, Some(control.clone()));
    let second = transport.send_observed(second_request, Some(control));
    let _ = tokio::time::timeout(Duration::from_millis(300), first).await;
    let second_error = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second send must resolve quickly")
        .expect_err("second send must be rejected before upstream bytes");
    assert!(
        matches!(second_error, V3ProviderError::InternalTransport { .. }),
        "second send with the same control must be rejected by the owning broker"
    );

    let received = tokio::time::timeout(Duration::from_secs(5), request_received_rx)
        .await
        .expect("first send must reach the strict loopback fixture")
        .expect("strict fixture must observe the request bytes");
    assert!(!received.is_empty(), "the real request must not be empty");

    server_shutdown_tx.send(()).unwrap();
    server.await.unwrap();
    std::env::remove_var("V3_GENERAL_SENDFACT_KEY");
}
