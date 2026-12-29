use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use routecodex_v3_config::table_fsm::{decide, find_rule, Mode};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

#[path = "support/fa22072_test_home.rs"]
mod fa22072_test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static TEST_LOCK: fa22072_test_home::ServerTestLock = fa22072_test_home::ServerTestLock::new();
const KEY_ENV: &str = "V3_NO_RESPONSE_TEST_KEY";
const RECOVERY_KEY_ENV: &str = "V3_NO_RESPONSE_RECOVERY_KEY";

#[derive(Debug)]
struct ConsumedResponse {
    status: Option<StatusCode>,
    body: String,
    transport_error: Option<reqwest::Error>,
}

async fn consume_response(result: Result<reqwest::Response, reqwest::Error>) -> ConsumedResponse {
    match result {
        Err(error) => ConsumedResponse {
            status: None,
            body: String::new(),
            transport_error: Some(error),
        },
        Ok(mut response) => {
            let status = Some(response.status());
            let mut body = Vec::new();
            let mut transport_error = None;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => body.extend_from_slice(&chunk),
                    Ok(None) => break,
                    Err(error) => {
                        transport_error = Some(error);
                        break;
                    }
                }
            }
            ConsumedResponse {
                status,
                body: String::from_utf8_lossy(&body).into_owned(),
                transport_error,
            }
        }
    }
}

struct ProviderState {
    status: StatusCode,
    content_type: &'static str,
    body: String,
    captures: mpsc::UnboundedSender<Value>,
    attempt_bodies: Vec<String>,
    attempt_heads: Vec<(StatusCode, &'static str)>,
    attempts: AtomicUsize,
}

async fn controlled_upstream(
    State(state): State<Arc<ProviderState>>,
    axum::Json(body): axum::Json<Value>,
) -> Response<Body> {
    state.captures.send(body).unwrap();
    let attempt = state
        .attempts
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let wire = state
        .attempt_bodies
        .get(attempt)
        .cloned()
        .unwrap_or_else(|| state.body.clone());
    let (status, content_type) = state
        .attempt_heads
        .get(attempt)
        .copied()
        .unwrap_or((state.status, state.content_type));
    Response::builder()
        .status(status)
        .header("content-type", content_type)
        .body(Body::from(wire))
        .unwrap()
}

async fn start_entry_with_recovery(
    attempt_heads: Vec<(StatusCode, &'static str)>,
    attempt_bodies: Vec<String>,
) -> (
    String,
    V3ServerAggregateHandle,
    mpsc::UnboundedReceiver<Value>,
    oneshot::Sender<()>,
) {
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("public regression requires loopback sockets");
    let upstream_addr = upstream.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/chat/completions", post(controlled_upstream))
        .fallback(post(controlled_upstream))
        .with_state(Arc::new(ProviderState {
            status: StatusCode::OK,
            content_type: "text/event-stream",
            body: String::new(),
            captures: captures_tx,
            attempt_bodies,
            attempt_heads,
            attempts: AtomicUsize::new(0),
        }));
    tokio::spawn(async move {
        axum::serve(upstream, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });

    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("a");
    routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    let port = test_ports::free_port();
    let provider_base_url = format!("http://{upstream_addr}/v1");
    let source = format!(
        r#"
version = 3
{declaration}
[servers.a]
bind = "127.0.0.1"
port = {port}
routing_group = "default"
endpoints = ["responses", "openai_chat", "anthropic", "gemini"]
{execution}
[providers.test]
type = "openai_chat"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "{KEY_ENV}" }}] }}
health = {{ enabled = false }}
responses = {{ process = "chat", streaming = "always" }}
[providers.test.models.test]
wire_name = "wire-test"
capabilities = ["text", "tools", "vision"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[providers.recovery]
type = "openai_chat"
base_url = "{provider_base_url}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "{RECOVERY_KEY_ENV}" }}] }}
health = {{ enabled = false }}
responses = {{ process = "chat", streaming = "always" }}
[providers.recovery.models.test]
wire_name = "wire-recovery"
capabilities = ["text", "tools", "vision"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 10 }},
  {{ kind = "provider_model", provider = "recovery", model = "test", key = "key", priority = 1 }}
]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    (
        format!("http://{}/v1/chat/completions", handle.listeners[0].addr),
        handle,
        captures_rx,
        shutdown_tx,
    )
}

async fn stop_entry(handle: V3ServerAggregateHandle, shutdown: oneshot::Sender<()>) {
    handle.shutdown().await;
    let _ = shutdown.send(());
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .unwrap()
}

fn events(body: &str) -> Vec<Value> {
    body.lines()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        .filter(|data| !data.is_empty() && *data != "[DONE]")
        .map(|data| serde_json::from_str(data).expect("client SSE must preserve valid JSON"))
        .collect()
}

fn assert_no_error_payload(body: &str) {
    for forbidden in [
        "\"error\"",
        "event: error",
        "response.failed",
        "response.error",
        "network_error",
        "provider_response_empty",
        "500-211",
        "internal_599",
        "\"502\"",
    ] {
        assert!(
            !body.contains(forbidden),
            "client must not receive {forbidden:?}: {body}"
        );
    }
}

fn chat_sse_chunk(delta: Value, finish_reason: Value) -> String {
    format!(
        "data: {}\n\n",
        json!({
            "id": "chatcmpl_fragmented",
            "object": "chat.completion.chunk",
            "model": "wire-test",
            "choices": [{
                "index": 0,
                "delta": delta,
                "finish_reason": finish_reason
            }]
        })
    )
}

#[tokio::test]
async fn chat_sse_provider_stream_cut_exhaustion_public() {
    let _guard = TEST_LOCK.lock().await;
    let sse_head = (StatusCode::OK, "text/event-stream");
    let http_head = (StatusCode::TOO_MANY_REQUESTS, "application/json");
    let partial = chat_sse_chunk(json!({"content":"private partial"}), Value::Null);
    let http = json!({"error":{"type":"rate_limit_error","message":"earlier witness"}}).to_string();
    let success = format!(
        "{}{}data: [DONE]\n\n",
        chat_sse_chunk(json!({"content":"ok"}), Value::Null),
        chat_sse_chunk(json!({}), json!("stop"))
    );
    let cases = [
        ("cut-then-cut", sse_head, &partial, &partial, None),
        ("http-then-cut", http_head, &http, &partial, None),
        ("cut-then-success", sse_head, &partial, &success, Some("ok")),
        ("http-then-success", http_head, &http, &success, Some("ok")),
    ];
    let attempts = decide(
        &cases,
        Mode::All,
        |_| true,
        |row| {
            find_rule(&cases, |other| other.0 == row.0)?
                .copied()
                .ok_or("missing stream case")
        },
    )
    .expect("unique public stream cases");

    for (id, first_head, first, last, expected_text) in attempts {
        std::env::set_var(KEY_ENV, "controlled-secret");
        std::env::set_var(RECOVERY_KEY_ENV, "controlled-recovery");
        let (url, handle, mut captures, shutdown) = start_entry_with_recovery(
            vec![first_head, sse_head],
            vec![first.clone(), last.clone()],
        )
        .await;
        let consumed = consume_response(
            client()
                .post(url)
                .json(&json!({
                    "model":"router-test",
                    "stream":true,
                    "messages":[{"role":"user","content":id}]
                }))
                .send()
                .await,
        )
        .await;
        stop_entry(handle, shutdown).await;
        std::env::remove_var(KEY_ENV);
        std::env::remove_var(RECOVERY_KEY_ENV);

        let mut models = Vec::new();
        while let Some(request) = captures.recv().await {
            assert_eq!(request["messages"][0]["content"], id, "{id}: {request}");
            assert_eq!(request["stream"], true, "{id}: {request}");
            models.push(request["model"].clone());
        }
        assert_eq!(models, [json!("wire-test"), json!("wire-recovery")], "{id}");
        let body = &consumed.body;
        if let Some(text) = expected_text {
            assert_eq!(consumed.status, Some(StatusCode::OK), "{id}");
            assert!(consumed.transport_error.is_none(), "{id}: {consumed:?}");
            let frames = events(body);
            let choices = frames.iter().flat_map(|frame| {
                frame["choices"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{id}: expected Chat choices, got {frame}"))
            });
            let content: String = choices
                .clone()
                .filter_map(|c| c["delta"]["content"].as_str())
                .collect();
            let finishes: Vec<_> = choices
                .filter_map(|c| c["finish_reason"].as_str())
                .collect();
            assert_eq!(content, text, "{id}: {body}");
            assert_eq!(finishes, ["stop"], "{id}: {body}");
            let data: Vec<_> = body
                .lines()
                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
                .collect();
            assert_eq!(data.last(), Some(&"[DONE]"), "{id}: {body}");
            assert_eq!(data.len(), frames.len() + 1, "{id}: {body}");
            assert!(!body.contains("earlier witness"), "{id}: {body}");
            assert_no_error_payload(body);
        } else {
            assert_eq!(consumed.status, Some(StatusCode::OK), "{id}");
            assert!(consumed.transport_error.is_none(), "{id}: {consumed:?}");
            let frames = events(body);
            assert_eq!(
                frames.len(),
                1,
                "{id}: exactly one generic terminal error event expected: {body:?}"
            );
            let frame = &frames[0];
            assert_eq!(frame["error"]["type"], "server_error", "{id}: {frame}");
            assert!(
                frame.get("type").is_none() || frame["type"] == "error",
                "{id}: optional top-level type must be error: {frame}"
            );
            assert!(
                body.lines()
                    .all(|line| matches!(line, "" | ":" | ": keepalive")
                        || line.starts_with("event: ")
                        || line.starts_with("data: ")),
                "{id}: malformed SSE terminal framing: {body:?}"
            );
            assert!(!body.contains("\"500-211\""), "{id}: {body}");
            assert!(!body.contains("internal_599"), "{id}: {body}");
            assert!(!body.contains("provider_response_empty"), "{id}: {body}");
            assert!(!body.contains("earlier witness"), "{id}: {body}");
            assert!(!body.contains("\"retryable\""), "{id}: {body}");
        }
    }
}
