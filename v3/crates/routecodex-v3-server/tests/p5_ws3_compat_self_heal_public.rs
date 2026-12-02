//! WS-3 public compatibility self-heal entry test.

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
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Mutex};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

#[derive(Clone)]
struct Peer {
    seen: mpsc::UnboundedSender<(HeaderMap, Value)>,
    calls: Arc<Mutex<u32>>,
}

fn completed(text: &str) -> Value {
    json!({
        "id":"resp_ws3","object":"response","status":"completed",
        "model":"wire-main",
        "output":[
            {"id":"msg_ws3","type":"message","role":"assistant",
                "status":"completed","content":[{"type":"output_text","text":text,
                "annotations":[]}]},
            {"id":"rs_ws3","type":"reasoning",
                "summary":[{"type":"summary_text","text":"done"}]}
        ],
        "usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}
    })
}

async fn upstream(
    State(peer): State<Peer>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    peer.seen.send((headers, body.clone())).unwrap();
    {
        let mut calls = peer.calls.lock().await;
        *calls += 1;
    }
    let bad_optional = body.pointer("/metadata/optional").is_some();
    if bad_optional {
        return Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"error":{"message":"Unknown parameter: 'metadata.optional'"}}).to_string(),
            ))
            .unwrap();
    }
    if body["input"].as_str() == Some("protected") {
        return Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(Body::from(completed("protected-kept").to_string()))
            .unwrap();
    }
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(completed("compat-ok").to_string()))
        .unwrap()
}

struct Fixture {
    handle: V3ServerAggregateHandle,
    seen: mpsc::UnboundedReceiver<(HeaderMap, Value)>,
    upstream_shutdown: oneshot::Sender<()>,
    upstream_task: tokio::task::JoinHandle<()>,
}

impl Fixture {
    fn base(&self) -> String {
        format!("http://{}", self.handle.listeners[0].addr)
    }
    async fn stop(self) {
        let report = self.handle.shutdown().await;
        assert!(report.codex_sample_persist_failures.is_empty());
        let _ = self.upstream_shutdown.send(());
        self.upstream_task.await.unwrap();
    }
}

async fn start() -> Fixture {
    std::env::set_var("P5_WS3_COMPAT_KEY", "compat-key");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (seen, seen_rx) = mpsc::unbounded_channel();
    let (upstream_shutdown, stop) = oneshot::channel();
    let peer = Peer {
        seen,
        calls: Arc::new(Mutex::new(0)),
    };
    let upstream_task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/responses", post(upstream))
                .with_state(peer),
        )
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
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "P5_WS3_COMPAT_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 3, cooldown_ms = 60000 }}
[providers.main.models.main]
wire_name = "wire-main"
aliases = ["client-main"]
capabilities = ["text", "tools"]
supports_streaming = true
[debug]
log_console = false
snapshots = false
codex_samples = false
[route_groups.default.pools.default]
targets = [{{ kind = "provider_model", provider = "main", model = "main", key = "key", priority = 1 }}]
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
        upstream_shutdown,
        upstream_task,
    }
}

async fn send_response(fixture: &Fixture, body: Value) -> reqwest::Response {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(format!("{}/v1/responses", fixture.base()))
        .header("x-session-id", "ws3-compat")
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn pool_failures(fixture: &Fixture) -> u64 {
    let pool: Value = reqwest::Client::new()
        .get(format!(
            "{}/_routecodex/health/cooldown-pool",
            fixture.base()
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    pool["entries"].as_array().map_or(0, |entries| {
        entries
            .iter()
            .filter_map(|entry| entry["failure_count"].as_u64())
            .sum()
    })
}

#[tokio::test]
async fn optional_parameter_self_heals_once_replays_and_learns_without_settling() {
    let (_home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start().await;
    let first_body = json!({
        "model":"client-main","input":"compat","stream":false,
        "metadata":{"optional":true,"sibling":"keep"}
    });
    let first = send_response(&fixture, first_body.clone()).await;
    assert_eq!(
        first.status(),
        StatusCode::OK,
        "{}",
        first.text().await.unwrap()
    );
    let first_attempt = fixture.seen.recv().await.unwrap().1;
    let replay = fixture.seen.recv().await.unwrap().1;
    assert_eq!(
        first_attempt.pointer("/metadata/optional"),
        Some(&json!(true))
    );
    assert!(replay.pointer("/metadata/optional").is_none());
    assert_eq!(replay.pointer("/metadata/sibling"), Some(&json!("keep")));

    // The configured upstream rejects the initial candidate once. The second
    // request must use the listener's learned cache and strip before first send.
    let second = send_response(
        &fixture,
        json!({"model":"client-main","input":"compat","stream":false,
            "metadata":{"optional":true,"sibling":"keep"}}),
    )
    .await;
    assert_eq!(second.status(), StatusCode::OK);
    let learned = fixture.seen.recv().await.unwrap().1;
    assert!(learned.pointer("/metadata/optional").is_none());
    assert_eq!(learned.pointer("/metadata/sibling"), Some(&json!("keep")));
    assert_eq!(pool_failures(&fixture).await, 0);
    fixture.stop().await;
}

#[tokio::test]
async fn protected_core_fields_and_tool_roundtrip_are_preserved() {
    let (_home, _lock) = TEST_LOCK.lock().await;
    let mut fixture = start().await;
    let response = send_response(
        &fixture,
        json!({"model":"client-main","input":"protected","stream":false,
            "tools":[{"type":"function","function":{"name":"tool_ws3",
                "description":"preserve","parameters":{"type":"object"}}}]
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let (_, body) = fixture.seen.recv().await.unwrap();
    assert_eq!(body["input"], "protected");
    assert_eq!(
        body["tools"][0]["name"]
            .as_str()
            .or_else(|| body["tools"][0]["function"]["name"].as_str()),
        Some("tool_ws3")
    );
    assert_eq!(body["metadata"], Value::Null);
    let call = json!({"type":"function_call","id":"fc_ws3","call_id":"call_ws3",
        "name":"tool_ws3","arguments":"{}"});
    let followup = send_response(
        &fixture,
        json!({"model":"client-main","input":[
            {"role":"user","content":"protected"}, call.clone(),
            {"type":"function_call_output","call_id":"call_ws3","output":"done"}
        ],"stream":false}),
    )
    .await;
    assert_eq!(followup.status(), StatusCode::OK);
    let (_, body) = fixture.seen.recv().await.unwrap();
    let input = body["input"].as_array().unwrap();
    assert!(input.contains(&call));
    assert!(input
        .iter()
        .any(|item| item["type"] == "function_call_output"
            && item["call_id"] == "call_ws3"
            && item["output"] == "done"));
    fixture.stop().await;
}
