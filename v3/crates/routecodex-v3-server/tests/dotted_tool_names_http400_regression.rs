//! Public-entry black-box regression tests for Anthropic `/v1/messages` requests
//! carrying dotted tool names (`code.search`, `task.inspect`) and cached system
//! blocks routed to OpenAI Responses (`responses:xingchiapi-agent-message`) and
//! OpenAI Chat (`raccoon`-style) upstreams that reject dotted tool names or
//! `routecodex_chat_extension` with HTTP 400.

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use routecodex_v3_config::{
    compile_v3_config_05_manifest, parse_v3_config_02_authoring, V3Config05ManifestPublished,
};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

const TEST_KEY_ENV: &str = "V3_DOTTED_TOOL_HTTP400_TEST_KEY";

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn has_invalid_tool_name(name: &str) -> bool {
    !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

#[derive(Clone, Default)]
struct StrictUpstreamState {
    captured: Arc<Mutex<Vec<Value>>>,
}

async fn strict_responses_handler(
    State(state): State<StrictUpstreamState>,
    Json(body): Json<Value>,
) -> Response {
    state.captured.lock().unwrap().push(body.clone());
    if body.get("routecodex_chat_extension").is_some() {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error": {"message": "Upstream request failed", "type": "upstream_error"}}),
            ),
        )
            .into_response();
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for tool in tools {
            if let Some(name) = tool.get("name").and_then(Value::as_str) {
                if has_invalid_tool_name(name) {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error": {"message": "Upstream request failed", "type": "upstream_error"}})),
                    )
                        .into_response();
                }
            }
        }
    }
    if let Some(items) = body.get("input").and_then(Value::as_array) {
        for item in items {
            if item.get("type").and_then(Value::as_str) == Some("function_call") {
                if let Some(name) = item.get("name").and_then(Value::as_str) {
                    if has_invalid_tool_name(name) {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error": {"message": "Upstream request failed", "type": "upstream_error"}})),
                        )
                            .into_response();
                    }
                }
            }
        }
    }
    (
        StatusCode::OK,
        Json(json!({
            "id": "resp_strict_ok",
            "object": "response",
            "status": "completed",
            "model": "gpt-6.1-sol",
            "output": [{
                "id": "fc_1",
                "type": "function_call",
                "call_id": "call_code_search_1",
                "name": "code_search",
                "arguments": "{\"query\":\"LatestFactBytes\"}"
            }],
            "usage": {"input_tokens": 12, "output_tokens": 8, "total_tokens": 20}
        })),
    )
        .into_response()
}

async fn strict_openai_chat_handler(
    State(state): State<StrictUpstreamState>,
    Json(body): Json<Value>,
) -> Response {
    state.captured.lock().unwrap().push(body.clone());
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        for tool in tools {
            if let Some(name) = tool.pointer("/function/name").and_then(Value::as_str) {
                if has_invalid_tool_name(name) {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error": {"message": "上游返回 400: Invalid request parameters", "type": "invalid_request_error", "upstream_code": 11133}})),
                    )
                        .into_response();
                }
            }
        }
    }
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for message in messages {
            if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                for call in calls {
                    if let Some(name) = call.pointer("/function/name").and_then(Value::as_str) {
                        if has_invalid_tool_name(name) {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({"error": {"message": "上游返回 400: Invalid request parameters", "type": "invalid_request_error", "upstream_code": 11133}})),
                            )
                                .into_response();
                        }
                    }
                }
            }
        }
    }
    (
        StatusCode::OK,
        Json(json!({
            "id": "chatcmpl_strict_ok",
            "object": "chat.completion",
            "created": 1796742200,
            "model": "deepseek-v4.1-flash",
            "choices": [{
                "index": 0,
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_code_search_2",
                        "type": "function",
                        "function": {
                            "name": "code_search",
                            "arguments": "{\"query\":\"LatestFactBytes\"}"
                        }
                    }]
                }
            }],
            "usage": {"prompt_tokens": 12, "completion_tokens": 8, "total_tokens": 20}
        })),
    )
        .into_response()
}

fn build_manifest(
    port: u16,
    upstream: SocketAddr,
    provider_type: &str,
    compat_profile: Option<&str>,
) -> V3Config05ManifestPublished {
    let compat_line = compat_profile
        .map(|profile| format!("compatibility_profile = \"{profile}\""))
        .unwrap_or_default();
    let extra_block = if provider_type == "responses" {
        "responses = { process = \"direct\", streaming = \"client\" }"
    } else {
        ""
    };
    let source = format!(
        r#"
version = 3
{}

[servers.main]
bind = "127.0.0.1"
port = {port}
routing_group = "main"
endpoints = ["anthropic"]
{}

[providers.strict_upstream]
type = "{provider_type}"
base_url = "http://{upstream}/v1"
default_model = "test-model"
{compat_line}
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "{TEST_KEY_ENV}" }}] }}
health = {{ enabled = true, failure_threshold = 3, cooldown_ms = 60000 }}
{extra_block}

[providers.strict_upstream.models.test-model]
wire_name = "test-model"
capabilities = ["text", "tools"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000

[route_groups.main.pools.default]
targets = [{{ kind = "provider_model", provider = "strict_upstream", model = "test-model", key = "key1", priority = 1 }}]

[debug]
log_console = false
codex_samples = false
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        hub_v1_fixture::hub_v1_server_execution("main"),
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn anthropic_request_with_dotted_tools() -> Value {
    json!({
        "model": "test-model",
        "max_tokens": 1024,
        "stream": false,
        "system": [{
            "type": "text",
            "text": "You are a helpful assistant.",
            "cache_control": {"type": "ephemeral"}
        }],
        "tools": [
            {
                "name": "read_file",
                "description": "Read a file",
                "input_schema": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"]
                }
            },
            {
                "name": "code.search",
                "description": "Search code",
                "input_schema": {
                    "type": "object",
                    "properties": {"query": {"type": "string"}},
                    "required": ["query"]
                }
            },
            {
                "name": "task.inspect",
                "description": "Inspect a task",
                "input_schema": {
                    "type": "object",
                    "properties": {"taskId": {"type": "string"}},
                    "required": ["taskId"]
                }
            }
        ],
        "messages": [
            {"role": "user", "content": "Inspect the task and search code."},
            {
                "role": "assistant",
                "content": [
                    {"type": "text", "text": "Checking task first."},
                    {
                        "type": "tool_use",
                        "id": "call_hist_1",
                        "name": "task.inspect",
                        "input": {"taskId": "task-1"}
                    }
                ]
            },
            {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "call_hist_1",
                    "content": "task state ok"
                }]
            }
        ]
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anthropic_messages_dotted_tools_roundtrip_on_xingchiapi_responses_first_attempt() {
    let (_home_guard, _lock) = TEST_LOCK.lock().await;
    std::env::set_var(TEST_KEY_ENV, "test-secret");
    let state = StrictUpstreamState::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/v1/responses", post(strict_responses_handler))
        .with_state(state.clone());
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let port = free_port();
    let handle = spawn_v3_server_aggregate(build_manifest(
        port,
        upstream_addr,
        "responses",
        Some("responses:xingchiapi-agent-message"),
    ))
    .await
    .unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/messages", handle.listeners[0].addr))
        .json(&anthropic_request_with_dotted_tools())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    let tool_use = body["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["type"] == "tool_use")
        .expect("expected tool_use block in Anthropic response");
    assert_eq!(
        tool_use["name"], "code.search",
        "sanitized wire name must be restored to original dotted client tool name"
    );

    {
        let captured = state.captured.lock().unwrap();
        assert_eq!(captured.len(), 1, "must succeed on first attempt");
        assert!(
            captured[0].get("routecodex_chat_extension").is_none(),
            "xingchiapi profile must strip top-level routecodex_chat_extension"
        );
        let wire_tool_names: Vec<&str> = captured[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(
            wire_tool_names,
            vec!["read_file", "code_search", "task_inspect"]
        );
    }
    let _ = handle.shutdown().await;
    upstream_task.abort();
    let _ = upstream_task.await;
}

// Two fixtures may nest: the inner guard sets HOME after the outer guard, so
// restoration must be last-in-first-out or the outer guard restores a path the
// inner guard already deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_home_guards_restore_in_last_in_first_out_order() {
    let (_lock_home, _lock_guard) = TEST_LOCK.lock().await;
    let original_home = std::env::var_os("HOME");
    let outer = test_home::TestHomeGuard::new();
    let outer_path = outer.path().to_path_buf();
    assert!(outer_path.is_dir());
    assert_eq!(
        std::env::var_os("HOME"),
        Some(outer_path.clone().into_os_string())
    );
    let inner = test_home::TestHomeGuard::new();
    let inner_path = inner.path().to_path_buf();
    assert_ne!(inner_path, outer_path, "each guard must own a private HOME");
    assert_eq!(
        std::env::var_os("HOME"),
        Some(inner_path.clone().into_os_string())
    );
    drop(inner);
    assert_eq!(
        std::env::var_os("HOME"),
        Some(outer_path.clone().into_os_string()),
        "dropping the inner guard must restore the outer guard HOME"
    );
    drop(outer);
    assert_eq!(
        std::env::var_os("HOME"),
        original_home,
        "the outer guard must restore the original HOME"
    );
}

// The HOME lease must outlive its own cleanup even when the guard crosses a task
// boundary. `TestHomeGuard::drop` restores HOME and removes the owned directory;
// the leased mutex lives in the guard's fields, so it is released only after
// `Drop::drop` returned and cleanup finished.
//
// This test needs two different guarantees, so it holds two different leases.
//
// The outer lease is the shared `TEST_LOCK`. `HOME` is process-global, and the
// other tests in this binary install their own fixture HOME under that shared
// lease, so without it a peer test can overwrite `HOME` between this test's
// cleanup and this test's next observation.
//
// The inner lease is a private instance. The release assertion below needs a
// mutex that nobody else can acquire: on the shared instance a peer may take
// the mutex the instant this test releases it, which makes "the lease is no
// longer held" undecidable there. The private instance removes that contention,
// so `lease_is_held` after cleanup is a happens-before fact, not a timing guess.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_home_lease_keeps_cleanup_inside_the_lock() {
    let (_outer_home, _outer_lock) = TEST_LOCK.lock().await;
    let lease = std::sync::Arc::new(test_home::ServerTestLock::new());
    let (restored_home, guard, _token) = lease.lock_observed().await;
    assert!(
        lease.lease_is_held(),
        "the fixture lease must be held for the whole guarded window"
    );
    let fixture = guard.path().to_path_buf();
    assert!(fixture.is_dir(), "fixture home must exist before cleanup");
    let worker_lease = std::sync::Arc::clone(&lease);
    let removed_path = tokio::spawn(async move {
        assert!(
            worker_lease.lease_is_held(),
            "the leased guard must still hold the mutex before cleanup"
        );
        let path = guard.path().to_path_buf();
        drop(guard);
        path
    })
    .await
    .unwrap();
    assert!(
        !removed_path.exists(),
        "cleanup must remove the owned fixture home before the lease is released"
    );
    assert!(
        !lease.lease_is_held(),
        "the lease must be released only together with the completed cleanup"
    );
    assert_eq!(
        std::env::var_os("HOME"),
        restored_home,
        "HOME must be restored before another lease owner can run"
    );
    let (observed_next, next_guard, _next_token) = lease.lock_observed().await;
    assert_eq!(
        observed_next, restored_home,
        "the next lease owner must observe the restored HOME, never a removed fixture path"
    );
    drop(next_guard);
}

// The HOME lease must cover the whole cleanup window. Cleanup (HOME restore +
// owned directory removal) runs inside `TestHomeGuard::drop`, and the mutex is a
// guard field, so it is released only after `Drop::drop` returned.
//
// The interleaving is decided by a rendezvous, not by a sleep. The owner drops
// its documented `(home, token)` lease binding and keeps the guard alive; a peer
// thread then submits its lease request and blocks. At that instant the only
// possible releaser of the mutex is the owner's live guard, so `lease_is_held()`
// is a `try_lock` fact and not a timing guess. The peer's first observation after
// it is finally admitted is then compared against the restored HOME.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_home_peer_lease_is_admitted_only_after_cleanup() {
    let (_outer_home, _outer_lock) = TEST_LOCK.lock().await;
    let home_before_private_lease = std::env::var_os("HOME");
    let lease = std::sync::Arc::new(test_home::ServerTestLock::new());
    let (home, token) = lease.lock().await;
    let fixture = home.path().to_path_buf();
    assert!(
        fixture.is_dir(),
        "the owned fixture home must exist before its cleanup"
    );

    let (attempt_tx, attempt_rx) = std::sync::mpsc::channel();
    let (admitted_tx, admitted_rx) = std::sync::mpsc::channel();
    let observed_home = std::sync::Arc::new(std::sync::Mutex::new(None));
    let peer = {
        let peer_lease = std::sync::Arc::clone(&lease);
        let peer_home = std::sync::Arc::clone(&observed_home);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("peer runtime");
            runtime.block_on(async move {
                attempt_tx
                    .send(())
                    .expect("peer must report its lease attempt");
                // `lock_observed` reports the HOME it saw while holding the
                // lease, i.e. exactly what the previous owner left behind.
                let (observed, peer_guard, _token) = peer_lease.lock_observed().await;
                *peer_home.lock().expect("peer observation lock") = observed;
                admitted_tx
                    .send(())
                    .expect("peer must report its admission");
                drop(peer_guard);
            });
        })
    };

    attempt_rx
        .recv()
        .expect("the rendezvous peer must submit its lease request first");

    // The documented release point of the fixture lease binding. The guard stays
    // alive, so this must not release the HOME lease.
    drop(token);
    assert!(
        lease.lease_is_held(),
        "releasing the documented lease binding must not free the HOME lease before cleanup"
    );
    assert_eq!(
        std::env::var_os("HOME"),
        Some(fixture.clone().into_os_string()),
        "cleanup must not restore HOME before the owner guard is dropped"
    );
    assert!(
        fixture.exists(),
        "cleanup must not remove the owned directory before the owner guard is dropped"
    );

    drop(home);
    admitted_rx
        .recv()
        .expect("the peer must be admitted after the owner cleanup completes");
    peer.join().expect("peer observation thread");

    let peer_observed_home = observed_home
        .lock()
        .expect("peer observation lock")
        .clone();
    assert_eq!(
        peer_observed_home, home_before_private_lease,
        "the admitted peer must observe the restored HOME, never the owned fixture path"
    );
    assert!(
        !fixture.exists(),
        "the owned fixture directory must be removed before the peer is admitted"
    );
    assert!(
        !lease.lease_is_held(),
        "the lease must be released together with the completed cleanup"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anthropic_messages_dotted_tools_roundtrip_on_openai_chat_first_attempt() {
    let (_home_guard, _lock) = TEST_LOCK.lock().await;
    std::env::set_var(TEST_KEY_ENV, "test-secret");
    let state = StrictUpstreamState::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/v1/chat/completions", post(strict_openai_chat_handler))
        .with_state(state.clone());
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let port = free_port();
    let handle =
        spawn_v3_server_aggregate(build_manifest(port, upstream_addr, "openai_chat", None))
            .await
            .unwrap();

    let response = reqwest::Client::new()
        .post(format!("http://{}/v1/messages", handle.listeners[0].addr))
        .json(&anthropic_request_with_dotted_tools())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    let tool_use = body["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|block| block["type"] == "tool_use")
        .expect("expected tool_use block in Anthropic response");
    assert_eq!(
        tool_use["name"], "code.search",
        "sanitized wire name must be restored to original dotted client tool name"
    );

    {
        let captured = state.captured.lock().unwrap();
        assert_eq!(captured.len(), 1, "must succeed on first attempt");
        let wire_tool_names: Vec<&str> = captured[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str))
            .collect();
        assert_eq!(
            wire_tool_names,
            vec!["read_file", "code_search", "task_inspect"]
        );
    }
    let _ = handle.shutdown().await;
    upstream_task.abort();
    let _ = upstream_task.await;
}
