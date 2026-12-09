//! Public-entry HTTP black-box regression test for cross-pool session sticky
//! routing (`SessionCrossPool`): switching between `tools`, `thinking`, and
//! `coding` with the same `session_id` must stick to the session's latest
//! accepted provider and never ping-pong back to a stale per-pool binding.

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const AFFINITY_TEST_KEY_ENV: &str = "V3_SESSION_AFFINITY_BLACKBOX_KEY";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[derive(Clone)]
struct MockProviderState {
    provider_name: &'static str,
    fail_once: Arc<AtomicBool>,
    hits: Arc<Mutex<Vec<&'static str>>>,
}

async fn mock_responses_handler(
    State(state): State<MockProviderState>,
    Json(_body): Json<Value>,
) -> Response {
    if state.fail_once.swap(false, Ordering::SeqCst) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error": {"message": "transient overload", "type": "server_error"}})),
        )
            .into_response();
    }
    state.hits.lock().unwrap().push(state.provider_name);
    (
        StatusCode::OK,
        Json(json!({
            "id": format!("resp_{}", state.provider_name),
            "object": "response",
            "status": "completed",
            "model": format!("wire-{}", state.provider_name),
            "output": [{
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "status": "completed",
                "content": [{
                    "type": "output_text",
                    "text": format!("served-by-{}", state.provider_name),
                    "annotations": []
                }]
            }],
            "output_text": format!("served-by-{}", state.provider_name),
            "usage": {"input_tokens": 10, "output_tokens": 4, "total_tokens": 14}
        })),
    )
        .into_response()
}

async fn spawn_provider(
    name: &'static str,
    hits: Arc<Mutex<Vec<&'static str>>>,
) -> (SocketAddr, Arc<AtomicBool>, tokio::task::JoinHandle<()>) {
    let fail_once = Arc::new(AtomicBool::new(false));
    let state = MockProviderState {
        provider_name: name,
        fail_once: Arc::clone(&fail_once),
        hits,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/v1/responses", post(mock_responses_handler))
        .with_state(state);
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, fail_once, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_cross_pool_affinity_sticks_to_latest_provider_without_ping_pong() {
    std::env::set_var(AFFINITY_TEST_KEY_ENV, "affinity-secret");
    let hits = Arc::new(Mutex::new(Vec::new()));
    let (alpha_addr, alpha_fail_once, alpha_task) =
        spawn_provider("alpha", Arc::clone(&hits)).await;
    let (beta_addr, beta_fail_once, beta_task) = spawn_provider("beta", Arc::clone(&hits)).await;

    let port = free_port();
    let source = format!(
        r#"
version = 3
{}

[servers.main]
bind = "127.0.0.1"
port = {port}
routing_group = "main"
endpoints = ["responses"]
{}

[providers.alpha]
type = "responses"
base_url = "http://{alpha_addr}/v1"
default_model = "model-a"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "{AFFINITY_TEST_KEY_ENV}" }}] }}
health = {{ enabled = true, failure_threshold = 5, cooldown_ms = 60000 }}
responses = {{ process = "direct", streaming = "client" }}
[providers.alpha.models.model-a]
wire_name = "wire-alpha"
capabilities = ["text", "tools", "thinking", "reasoning"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000

[providers.beta]
type = "responses"
base_url = "http://{beta_addr}/v1"
default_model = "model-b"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "{AFFINITY_TEST_KEY_ENV}" }}] }}
health = {{ enabled = true, failure_threshold = 5, cooldown_ms = 60000 }}
responses = {{ process = "direct", streaming = "client" }}
[providers.beta.models.model-b]
wire_name = "wire-beta"
capabilities = ["text", "tools", "thinking", "reasoning"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000

[route_groups.main.pools.default]
targets = [
  {{ kind = "provider_model", provider = "alpha", model = "model-a", key = "key1", priority = 1, weight = 100 }},
  {{ kind = "provider_model", provider = "beta", model = "model-b", key = "key1", priority = 1, weight = 100 }},
]

[route_groups.main.pools.tools]
selection = {{ strategy = "weighted" }}
match = {{ precedence = 10, required_capabilities = ["tools"] }}
targets = [
  {{ kind = "provider_model", provider = "alpha", model = "model-a", key = "key1", priority = 1, weight = 100 }},
  {{ kind = "provider_model", provider = "beta", model = "model-b", key = "key1", priority = 1, weight = 100 }},
]

[route_groups.main.pools.thinking]
selection = {{ strategy = "weighted" }}
match = {{ precedence = 20, required_capabilities = ["thinking"] }}
targets = [
  {{ kind = "provider_model", provider = "alpha", model = "model-a", key = "key1", priority = 1, weight = 100 }},
  {{ kind = "provider_model", provider = "beta", model = "model-b", key = "key1", priority = 1, weight = 100 }},
]

[debug]
log_console = false
codex_samples = false
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        hub_v1_fixture::hub_v1_server_execution("main"),
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
    let endpoint = format!("http://{}/v1/responses", handle.listeners[0].addr);
    let client = reqwest::Client::new();
    let session_id = "sess-cross-pool-no-ping-pong";

    // Turn 1: tools request lands on initial provider (`first`).
    let tools_payload = json!({
        "model": "client-auto",
        "stream": false,
        "tools": [{"type": "function", "name": "read_file", "parameters": {"type": "object"}}],
        "input": [
            {"role": "user", "content": "read file"},
            {"type": "function_call", "call_id": "call_1", "name": "read_file", "arguments": "{}"},
            {"type": "function_call_output", "call_id": "call_1", "output": "ok"}
        ]
    });
    let r1 = client
        .post(&endpoint)
        .header("x-session-id", session_id)
        .json(&tools_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    let first = *hits.lock().unwrap().last().unwrap();
    let second = if first == "alpha" { "beta" } else { "alpha" };

    // Turn 2: `first` returns a transient 503 on a thinking request -> fails over to `second`.
    if first == "alpha" {
        alpha_fail_once.store(true, Ordering::SeqCst);
    } else {
        beta_fail_once.store(true, Ordering::SeqCst);
    }
    let thinking_payload = json!({
        "model": "client-auto",
        "stream": false,
        "reasoning": {"effort": "high"},
        "input": [{"role": "user", "content": "analyze carefully"}]
    });
    let r2 = client
        .post(&endpoint)
        .header("x-session-id", session_id)
        .json(&thinking_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    assert_eq!(*hits.lock().unwrap().last().unwrap(), second);

    // Turn 3: `first` is healthy again, but the next `tools` turn MUST stick to `second`
    // (latest session provider) rather than ping-ponging back to stale `tools -> first`.
    let r3 = client
        .post(&endpoint)
        .header("x-session-id", session_id)
        .json(&tools_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::OK);
    assert_eq!(
        *hits.lock().unwrap().last().unwrap(),
        second,
        "tools turn must stick to latest session provider ({second}) instead of stale per-pool binding ({first})"
    );

    // Turn 4: `coding` / `thinking` follow-up must also stick to `second`.
    let r4 = client
        .post(&endpoint)
        .header("x-session-id", session_id)
        .json(&thinking_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(r4.status(), StatusCode::OK);
    assert_eq!(*hits.lock().unwrap().last().unwrap(), second);

    let _ = handle.shutdown().await;
    alpha_task.abort();
    beta_task.abort();
    let _ = alpha_task.await;
    let _ = beta_task.await;
}
