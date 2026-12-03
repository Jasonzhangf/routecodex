//! WS-3 public-entry OAuth single-flight refresh contract.

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::sync::{mpsc, oneshot};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

#[derive(Clone)]
struct Upstream {
    seen: mpsc::UnboundedSender<(HeaderMap, Value, usize)>,
    calls: Arc<AtomicUsize>,
}

async fn upstream(
    State(state): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    let call = state.calls.fetch_add(1, Ordering::SeqCst) + 1;
    state
        .seen
        .send((headers.clone(), body.clone(), call))
        .unwrap();
    if body["input"] == "oauth-slow" || body["input"] == "oauth-403" {
        if body["input"] == "oauth-slow" {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let status = if body["input"] == "oauth-403" {
            StatusCode::FORBIDDEN
        } else if headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            == Some("Bearer stale-token")
        {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::OK
        };
        if status == StatusCode::OK {
            return Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "id":"resp_oauth","object":"response","status":"completed",
                        "output":[{"type":"message","role":"assistant","content":[
                            {"type":"output_text","text":"oauth-ok","annotations":[]}
                        ]}]
                    })
                    .to_string(),
                ))
                .unwrap();
        }
        return Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Body::from(
                br#"{"error":{"message":"expired access token"}}"#.to_vec(),
            ))
            .unwrap();
    }
    if body["input"] == "api-key-401" {
        return Response::builder()
            .status(StatusCode::UNAUTHORIZED)
            .header("content-type", "application/json")
            .body(Body::from(
                br#"{"error":{"message":"bad api key"}}"#.to_vec(),
            ))
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id":"resp_oauth","object":"response","status":"completed",
                "output":[{"type":"message","role":"assistant","content":[
                    {"type":"output_text","text":"oauth-ok","annotations":[]}
                ]}]
            })
            .to_string(),
        ))
        .unwrap()
}

#[derive(Clone)]
struct TokenState {
    calls: Arc<AtomicUsize>,
    token: String,
}

async fn token(State(state): State<TokenState>, Json(body): Json<Value>) -> Response<Body> {
    state.calls.fetch_add(1, Ordering::SeqCst);
    assert_eq!(body["grant_type"], "refresh_token");
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"access_token":state.token,"refresh_token":"rotated"}).to_string(),
        ))
        .unwrap()
}

struct Fixture {
    handle: V3ServerAggregateHandle,
    seen: mpsc::UnboundedReceiver<(HeaderMap, Value, usize)>,
    token_calls: Arc<AtomicUsize>,
    upstream_stop: oneshot::Sender<()>,
    token_stop: oneshot::Sender<()>,
    upstream_task: tokio::task::JoinHandle<()>,
    token_task: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn base(&self) -> String {
        format!("http://{}", self.handle.listeners[0].addr)
    }
    async fn stop(self) {
        let report = self.handle.shutdown().await;
        assert!(report.codex_sample_persist_failures.is_empty());
        let _ = self.upstream_stop.send(());
        let _ = self.token_stop.send(());
        self.upstream_task.await.unwrap();
        self.token_task.await.unwrap();
    }
}

async fn start(oauth: bool, dry_run: bool) -> Fixture {
    std::env::set_var("P5_WS3_OAUTH_KEY", "api-key");
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let token_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let token_addr = token_listener.local_addr().unwrap();
    let (upstream_stop, stop) = oneshot::channel();
    let (token_stop, token_stopped) = oneshot::channel();
    let (seen, seen_rx) = mpsc::unbounded_channel();
    let token_calls = Arc::new(AtomicUsize::new(0));
    let upstream_task = tokio::spawn(async move {
        axum::serve(
            upstream_listener,
            Router::new()
                .route("/v1/responses", post(upstream))
                .with_state(Upstream {
                    seen,
                    calls: Arc::new(AtomicUsize::new(0)),
                }),
        )
        .with_graceful_shutdown(async {
            let _ = stop.await;
        })
        .await
        .unwrap();
    });
    let token_calls_for_server = Arc::clone(&token_calls);
    let token_task = tokio::spawn(async move {
        axum::serve(
            token_listener,
            Router::new()
                .route("/refresh", post(token))
                .with_state(TokenState {
                    calls: token_calls_for_server,
                    token: "refreshed-token".into(),
                }),
        )
        .with_graceful_shutdown(async {
            let _ = token_stopped.await;
        })
        .await
        .unwrap();
    });
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("auth.json");
    let store = dir.path().join("store.json");
    std::fs::write(&source, serde_json::to_vec(&json!({
        "tokens":{"access_token":"stale-token","refresh_token":"refresh-one","expires_at":4_000_000_000_i64}
    })).unwrap()).unwrap();
    let auth = if oauth {
        format!(
            r#"auth = {{ type = "oauth", entries = [{{ alias = "oauth", oauth_source = {{ kind = "codex_auth_json", path = "{}" }}, refresh_endpoint = "http://{token_addr}/refresh", client_id = "ws3-client", oauth_store = {{ kind = "file", path = "{}" }} }}] }}"#,
            source.display(),
            store.display()
        )
    } else {
        r#"auth = { type = "api_key", entries = [{ alias = "key", env = "P5_WS3_OAUTH_KEY" }] }"#
            .to_string()
    };
    let key = if oauth { "oauth" } else { "key" };
    let port = test_ports::free_port();
    let source_toml = format!(
        r#"
version = 3
{}
[servers.main]
bind = "127.0.0.1"
port = {port}
routing_group = "default"
endpoints = ["responses"]
{}
[providers.main]
type = "responses"
base_url = "http://{upstream_addr}/v1"
default_model = "main"
{auth}
health = {{ enabled = false, failure_threshold = 3, cooldown_ms = 60000 }}
[providers.main.models.main]
wire_name = "main-wire"
capabilities = ["text"]
supports_streaming = true
[debug]
log_console = false
snapshots = {dry_run}
codex_samples = false
dry_run = {dry_run}
[route_groups.default.pools.default]
targets = [{{ kind = "provider_model", provider = "main", model = "main", key = "{key}", priority = 1 }}]
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        hub_v1_fixture::hub_v1_server_execution("main")
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source_toml).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    Fixture {
        handle,
        seen: seen_rx,
        token_calls,
        upstream_stop,
        token_stop,
        upstream_task,
        token_task,
        _dir: dir,
    }
}

async fn request(fixture: &Fixture, input: &str) -> reqwest::Response {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/v1/responses", fixture.base()))
        .header("x-session-id", "ws3-oauth")
        .json(&json!({"model":"main.main","input":input,"stream":false}))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn oauth_provider_request_dry_run_never_refreshes_or_sends() {
    let (_home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start(true, true).await;
    let source = fixture._dir.path().join("auth.json");
    let store = fixture._dir.path().join("store.json");
    let expired_credential = serde_json::to_vec(&json!({
        "tokens": {"access_token": "stale-token", "refresh_token": "refresh-one", "expires_at": 1}
    }))
    .unwrap();
    std::fs::write(&source, &expired_credential).unwrap();
    let preview = async {
        let response = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap()
            .post(format!("{}/v1/responses", fixture.base()))
            .header("x-routecodex-dry-run", "provider-request")
            .json(&json!({"model":"main.main","input":"oauth-preview","stream":false}))
            .send()
            .await?;
        Ok::<_, reqwest::Error>((response.status(), response.json::<Value>().await?))
    }
    .await;
    let token_calls = fixture.token_calls.load(Ordering::SeqCst);
    let model_called = fixture.seen.try_recv().is_ok();
    let store_written = store.exists();
    let source_after_request = std::fs::read(&source).unwrap();
    fixture.stop().await;

    assert_eq!(
        token_calls, 0,
        "preview must not refresh the selected OAuth credential"
    );
    assert!(!model_called);
    assert!(!store_written);
    assert_eq!(source_after_request, expired_credential);
    let (status, preview) = preview.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["kind"], "provider_request");
    assert_eq!(preview["providerRequest"]["body"]["model"], "main-wire");
}

#[tokio::test]
async fn oauth_401_refreshes_once_replays_and_preserves_body() {
    let (_home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start(true, false).await;
    let response = request(&fixture, "oauth-slow").await;
    assert_eq!(response.status(), StatusCode::OK);
    let (_, first, _) = fixture.seen.recv().await.unwrap();
    let (headers, replay, _) = fixture.seen.recv().await.unwrap();
    assert_eq!(headers["authorization"], "Bearer refreshed-token");
    assert_eq!(first["input"], replay["input"]);
    assert_eq!(fixture.token_calls.load(Ordering::SeqCst), 1);
    fixture.stop().await;
}

#[tokio::test]
async fn api_key_401_and_oauth_403_do_not_refresh() {
    {
        let (_home, _lock) = TEST_LOCK.lock().await;
        let fixture = start(false, false).await;
        let response = request(&fixture, "api-key-401").await;
        assert!(response.status().is_client_error());
        assert_eq!(fixture.token_calls.load(Ordering::SeqCst), 0);
        fixture.stop().await;
    }
    let (_home, _lock) = TEST_LOCK.lock().await;
    let fixture = start(true, false).await;
    let response = request(&fixture, "oauth-403").await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(fixture.token_calls.load(Ordering::SeqCst), 0);
    fixture.stop().await;
}

#[tokio::test]
async fn concurrent_401s_share_one_refresh() {
    let (_home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start(true, false).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = fixture.base();
    let requests = (0..2).map(|index| {
        client
            .post(format!("{base}/v1/responses"))
            .header("x-session-id", format!("ws3-concurrent-{index}"))
            .json(&json!({"model":"main.main","input":"oauth-slow","stream":false}))
            .send()
    });
    let responses = futures_util::future::join_all(requests).await;
    for response in responses {
        assert_eq!(response.unwrap().status(), StatusCode::OK);
    }
    assert_eq!(fixture.token_calls.load(Ordering::SeqCst), 1);
    let mut attempts = Vec::new();
    for _ in 0..4 {
        attempts.push(fixture.seen.recv().await.unwrap());
    }
    assert!(attempts.iter().any(|(headers, _, _)| {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            == Some("Bearer stale-token")
    }));
    assert!(attempts.iter().any(|(headers, _, _)| {
        headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            == Some("Bearer refreshed-token")
    }));
    fixture.stop().await;
}
