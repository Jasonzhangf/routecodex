use super::*;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use tower_service::Service;

fn listener(root: &std::path::Path, provider: &str) -> (Router, V3DebugRuntime) {
    listener_with_base_url(root, provider, "http://localhost:0/v1")
}

fn listener_with_base_url(
    root: &std::path::Path,
    provider: &str,
    base_url: &str,
) -> (Router, V3DebugRuntime) {
    let (_, router, debug) = listener_state_with_base_url(root, provider, base_url);
    (router, debug)
}

fn listener_state_with_base_url(
    root: &std::path::Path,
    provider: &str,
    base_url: &str,
) -> (Arc<V3ListenerState>, Router, V3DebugRuntime) {
    let source = format!(
        r#"
version = 3
{}
[servers.snapshot]
bind = "127.0.0.1"
port = 5555
routing_group = "default"
endpoints = ["responses"]
{}
[providers.test]
type = "{provider}"
base_url = "{base_url}"
default_model = "wire"
auth = {{ type = "api_key", entries = [{{ alias = "test", api_key = "fixture" }}] }}
[providers.test.models.wire]
wire_name = "wire"
capabilities = ["text"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[route_groups.default.pools.default]
targets = [{{ kind = "provider_model", provider = "test", model = "wire", key = "test", priority = 1 }}]
[debug]
snapshots = true
dry_run = true
log_console = false
[debug.retention]
raw_requests = 0
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        hub_v1_fixture::hub_v1_server_execution("snapshot"),
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let mut state = (*test_v3_listener_state_with_debug(
        &root.join("listener.log"),
        5555,
        true,
        false,
        None,
        false,
    ))
    .clone();
    state.console_enabled = false;
    state.server = manifest.servers["snapshot"].clone();
    state.debug = build_v3_debug_runtime_from_manifest(&manifest.debug).unwrap();
    state.provider_health = Arc::new(test_v3_provider_health(&manifest));
    state.manifest = Arc::new(manifest);
    let debug = state.debug.clone();
    let state = Arc::new(state);
    let router = build_v3_listener_router((*state).clone());
    (state, router, debug)
}

fn request(stream: bool, dry_run: bool) -> Request {
    let mut builder = Request::post("/v1/responses").header("content-type", "application/json");
    if dry_run {
        builder = builder.header("x-routecodex-dry-run", "provider-request");
    }
    builder
        .body(Body::from(
            json!({"model":"wire","input":"hello","stream":stream}).to_string(),
        ))
        .unwrap()
}

// The isolated listener has a single request. Probe with a different scope so
// even a leaked session is never mutated by the assertion.
fn session_probe(debug: &V3DebugRuntime) -> V3DebugError {
    let received = debug
        .logs()
        .unwrap()
        .into_iter()
        .find(|event| event.node_id == "V3Server03HttpRequestRaw")
        .unwrap();
    let id = format!("snap-live-{}", received.sequence + 1);
    let other = debug.start_trace("other", "other", "other").unwrap();
    debug
        .record_snapshot(&other, &id, "probe", Value::Null)
        .unwrap_err()
}

async fn cancelled_request(stream: bool) {
    let _lock = TEST_HOME_LOCK.lock().await;
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let hold_upstream = tokio::spawn(async move {
        if let Ok((_socket, _)) = upstream.accept().await {
            futures_util::future::pending::<()>().await;
        }
    });
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (mut router, debug) = listener_with_base_url(
        root.path(),
        "responses",
        &format!("http://{upstream_addr}/v1"),
    );
    let mut pending = Box::pin(router.call(request(stream, false)));
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert!(matches!(
        session_probe(&debug),
        V3DebugError::SnapshotScopeMismatch(_)
    ));
    drop(pending);
    hold_upstream.abort();
    let after = session_probe(&debug);
    assert!(
        matches!(after, V3DebugError::SnapshotSessionNotFound(_)),
        "stream={stream}: {after:?}"
    );
}

#[tokio::test]
async fn cancelled_json_releases_live_session() {
    cancelled_request(false).await;
}

#[tokio::test]
async fn cancelled_sse_releases_live_session() {
    cancelled_request(true).await;
}

/// A non-streaming model-entry outcome can reach the transport break after the
/// request no longer carries a Front connection identity (the client is gone).
/// That path must break without a payload and without a panic, and the request's
/// live snapshot session must still be released when the request scope ends.
#[tokio::test]
async fn json_no_response_without_front_connection_breaks_and_releases_live_session() {
    let root = tempfile::tempdir().unwrap();
    let (state, _router, debug) =
        listener_state_with_base_url(root.path(), "responses", "http://localhost:0/v1");
    let scope = debug
        .start_trace(
            "server-snapshot",
            "req-no-front-connection",
            "exec-no-front-connection",
        )
        .unwrap();
    let session = start_v3_live_snapshot_session(&state, &scope)
        .unwrap()
        .expect("live snapshot session must start");
    let session_id = session.id.clone();
    let response = commit_model_transport_outcome(&state, None, model_no_response_output(false));
    assert_eq!(response.status().as_u16(), 200);
    let body = collect_body_bytes(response).await.unwrap();
    assert!(
        body.is_empty(),
        "a no-response break must not fabricate a client payload: {body:?}"
    );
    drop(session);
    let after = debug
        .record_snapshot(&scope, &session_id, "probe", Value::Null)
        .unwrap_err();
    assert!(
        matches!(after, V3DebugError::SnapshotSessionNotFound(_)),
        "{after:?}"
    );
}

#[tokio::test]
async fn relay_sse_terminal_releases_live_session() {
    let _lock = TEST_HOME_LOCK.lock().await;
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let upstream_task = tokio::spawn(async move {
        if let Ok((socket, _)) = upstream.accept().await {
            let _ = release_rx.await;
            drop(socket);
        }
    });
    let root = tempfile::tempdir().unwrap();
    let _home = TestHomeGuard::set(root.path());
    let (mut router, debug) = listener_with_base_url(
        root.path(),
        "openai_chat",
        &format!("http://{upstream_addr}/v1"),
    );
    let mut pending = Box::pin(router.call(request(true, false)));
    assert!(futures_util::poll!(&mut pending).is_pending());
    assert!(matches!(
        session_probe(&debug),
        V3DebugError::SnapshotScopeMismatch(_)
    ));
    let _ = release_tx.send(());
    let response = pending.await.unwrap();
    let _ = upstream_task.await;
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    let mut body = response.into_body().into_data_stream();
    assert_eq!(body.next().await.unwrap().unwrap().as_ref(), b":\n\n");
    assert!(body.next().await.unwrap().is_err());
    assert!(debug
        .logs()
        .unwrap()
        .iter()
        .any(|e| e.node_id == "V3Error06ClientProjected"));
    let after = session_probe(&debug);
    assert!(
        matches!(after, V3DebugError::SnapshotSessionNotFound(_)),
        "{after:?}"
    );
}

#[tokio::test]
async fn successful_projection_preserves_debug_snapshots() {
    for stream in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (mut router, debug) = listener(root.path(), "responses");
        let response = router.call(request(stream, true)).await.unwrap();
        let body = collect_body_bytes(response).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["evidence"]["providerNetworkSend"], false, "{value}");
        let snapshots = debug.snapshots().unwrap();
        assert!(!snapshots.is_empty());
        assert!(snapshots.iter().all(|s| s.payload["status"] == 200));
        assert!(matches!(
            session_probe(&debug),
            V3DebugError::SnapshotSessionNotFound(_)
        ));
    }
}
