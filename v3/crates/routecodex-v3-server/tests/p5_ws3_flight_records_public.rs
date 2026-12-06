//! WS-3 public-entry flight record contract.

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
use std::path::PathBuf;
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
    seen: mpsc::UnboundedSender<(HeaderMap, Value)>,
}

async fn upstream(
    State(state): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    state.seen.send((headers, body.clone())).unwrap();
    if body["input"] == "recover" && body["model"] == "main-wire" {
        return Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .header("content-type", "application/json")
            .body(Body::from(
                br#"{"error":{"message":"controlled first candidate failure"}}"#.to_vec(),
            ))
            .unwrap();
    }
    if body["stream"] == true {
        let chunk = bytes::Bytes::from_static(
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"before-cut\"}\n\n",
        );
        let stream = futures_util::stream::unfold(Some(chunk), |chunk| async move {
            match chunk {
                Some(chunk) => Some((Ok::<bytes::Bytes, std::io::Error>(chunk), None)),
                None => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    Some((
                        Err(std::io::Error::new(
                            std::io::ErrorKind::ConnectionReset,
                            "controlled upstream stream break",
                        )),
                        None,
                    ))
                }
            }
        });
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id":"resp_flight","object":"response","status":"completed",
                "output":[{"type":"message","role":"assistant","content":
                    [{"type":"output_text","text":"flight-ok","annotations":[]}]}]
            })
            .to_string(),
        ))
        .unwrap()
}

struct Fixture {
    handle: V3ServerAggregateHandle,
    seen: mpsc::UnboundedReceiver<(HeaderMap, Value)>,
    upstream_stop: oneshot::Sender<()>,
    upstream_task: tokio::task::JoinHandle<()>,
    _home: test_home::TestHomeGuard,
}

impl Fixture {
    fn base(&self) -> String {
        format!("http://{}", self.handle.listeners[0].addr)
    }
    fn samples(&self) -> PathBuf {
        self._home
            .codex_samples_root(self.handle.listeners[0].addr.port())
    }
    async fn stop(self) {
        let report = self.handle.shutdown().await;
        assert!(report.codex_sample_persist_failures.is_empty());
        let _ = self.upstream_stop.send(());
        self.upstream_task.await.unwrap();
    }
}

async fn start(home: test_home::TestHomeGuard) -> Fixture {
    std::env::set_var("P5_WS3_FLIGHT_KEY", "flight-key");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen, seen_rx) = mpsc::unbounded_channel();
    let (upstream_stop, stop) = oneshot::channel();
    let upstream_app = Router::new()
        .route("/v1/responses", post(upstream))
        .with_state(Upstream { seen });
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, upstream_app)
            .with_graceful_shutdown(async {
                let _ = stop.await;
            })
            .await
            .unwrap();
    });
    let port = test_ports::free_port();
    let source = format!(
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
base_url = "http://{addr}/v1"
default_model = "main"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "P5_WS3_FLIGHT_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 3, cooldown_ms = 60000 }}
[providers.main.models.main]
wire_name = "main-wire"
capabilities = ["text"]
supports_streaming = true
[providers.backup]
type = "responses"
base_url = "http://{addr}/v1"
default_model = "main"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "P5_WS3_FLIGHT_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 3, cooldown_ms = 60000 }}
[providers.backup.models.main]
wire_name = "backup-wire"
capabilities = ["text"]
supports_streaming = true
[debug]
log_console = false
snapshots = false
codex_samples = false
[route_groups.default.pools.default]
targets = [
  {{ kind = "provider_model", provider = "main", model = "main", key = "key", priority = 2 }},
  {{ kind = "provider_model", provider = "backup", model = "main", key = "key", priority = 1 }},
]
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        hub_v1_fixture::hub_v1_server_execution("main"),
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    Fixture {
        handle,
        seen: seen_rx,
        upstream_stop,
        upstream_task,
        _home: home,
    }
}

async fn post_response(fixture: &Fixture, body: Value, debug: bool) -> reqwest::Response {
    let mut request = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/v1/responses", fixture.base()))
        .json(&body);
    if debug {
        request = request.header("x-routecodex-debug", "1");
    }
    request.send().await.unwrap()
}

fn bundles(root: &std::path::Path) -> Vec<PathBuf> {
    if !root.exists() {
        return Vec::new();
    }
    fn walk(path: &std::path::Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                if path.join("manifest.json").exists() {
                    out.push(path);
                } else {
                    walk(&path, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

#[tokio::test]
async fn ordinary_2xx_creates_no_sample_directory() {
    let (home, _lock) = TEST_LOCK.lock().await;
    let fixture = start(home).await;
    let response = post_response(
        &fixture,
        json!({"model":"main.main","input":"ordinary","stream":false}),
        false,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    fixture
        .handle
        .wait_for_codex_sample_persistence()
        .await
        .unwrap();
    assert!(bundles(&fixture.samples()).is_empty());
    fixture.stop().await;
}

#[tokio::test]
async fn explicit_debug_creates_bundle_and_strips_header_upstream() {
    let (home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start(home).await;
    let response = post_response(
        &fixture,
        json!({"model":"main.main","input":"debug","stream":false}),
        true,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    fixture
        .handle
        .wait_for_codex_sample_persistence()
        .await
        .unwrap();
    let records = bundles(&fixture.samples());
    assert_eq!(records.len(), 1, "{records:?}");
    let (headers, body) = fixture.seen.recv().await.unwrap();
    assert_eq!(body["input"], "debug");
    assert!(!headers.contains_key("x-routecodex-debug"));
    fixture.stop().await;
}

#[tokio::test]
async fn recovered_2xx_creates_one_bundle() {
    let (home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start(home).await;
    let response = post_response(&fixture, json!({"input":"recover","stream":false}), false).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.json::<Value>().await.unwrap();
    assert_eq!(body["status"], "completed");
    assert_eq!(body["output"][0]["content"][0]["text"], "flight-ok");
    let main = fixture.seen.try_recv().unwrap().1;
    let backup = fixture.seen.try_recv().unwrap().1;
    assert_eq!(main["input"], "recover");
    assert_eq!(main["model"], "main-wire");
    assert_eq!(backup["input"], "recover");
    assert_eq!(backup["model"], "backup-wire");
    assert!(fixture.seen.try_recv().is_err());
    fixture
        .handle
        .wait_for_codex_sample_persistence()
        .await
        .unwrap();
    let records = bundles(&fixture.samples());
    assert_eq!(records.len(), 1, "{records:?}");
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(records[0].join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["record"]["final_outcome"]["kind"],
        "business_success"
    );
    fixture.stop().await;
}

#[tokio::test]
async fn stream_break_creates_bundle_with_preceding_chunk() {
    let (home, _lock) = TEST_LOCK.lock().await;
    let fixture = start(home).await;
    let response = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/v1/responses", fixture.base()))
        .header("accept", "text/event-stream")
        .json(&json!({"model":"main.main","input":"stream","stream":true}))
        .send()
        .await
        .unwrap();
    let mut response = response;
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Err(_) => break,
            Ok(None) => panic!("stream break must be detectable by the client"),
        }
    }
    let body = String::from_utf8(body).unwrap();
    assert!(
        !body.contains("data:"),
        "failed attempt leaked a business frame: {body}"
    );
    fixture
        .handle
        .wait_for_codex_sample_persistence()
        .await
        .unwrap();
    let records = bundles(&fixture.samples());
    assert_eq!(records.len(), 1, "{records:?}");
    let artifact =
        std::fs::read_to_string(records[0].join("attempts/1/provider-response.sse")).unwrap();
    assert!(artifact.contains("before-cut"), "{artifact}");
    fixture.stop().await;
}
