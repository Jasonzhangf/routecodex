use axum::{
    body::Body, extract::State, http::StatusCode, response::Response, routing::post, Json, Router,
};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, Semaphore};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const KEY_ENV: &str = "P5_WS2_PUBLIC_KEY";

struct HomeGuard {
    _temp: tempfile::TempDir,
    previous_home: Option<OsString>,
    previous_key: Option<OsString>,
}

impl HomeGuard {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let previous_home = std::env::var_os("HOME");
        let previous_key = std::env::var_os(KEY_ENV);
        std::env::set_var("HOME", temp.path());
        std::env::set_var(KEY_ENV, "fixture-key");
        Self {
            _temp: temp,
            previous_home,
            previous_key,
        }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        restore("HOME", self.previous_home.take());
        restore(KEY_ENV, self.previous_key.take());
    }
}

fn restore(name: &str, value: Option<OsString>) {
    if let Some(value) = value {
        std::env::set_var(name, value);
    } else {
        std::env::remove_var(name);
    }
}

#[derive(Clone)]
struct Upstream {
    captures: Arc<Mutex<Vec<Value>>>,
    entered: mpsc::UnboundedSender<Value>,
    release: Arc<Semaphore>,
    concurrent: Arc<AtomicBool>,
    attempts: Arc<AtomicUsize>,
}

async fn upstream_handler(
    State(state): State<Upstream>,
    Json(body): Json<Value>,
) -> Response<Body> {
    let attempt = state.attempts.fetch_add(1, Ordering::SeqCst);
    state.captures.lock().unwrap().push(body.clone());
    if state.concurrent.load(Ordering::SeqCst) {
        state.entered.send(body.clone()).unwrap();
        state.release.acquire().await.unwrap().forget();
    }

    let tool_name = body
        .pointer("/tool_choice/function/name")
        .and_then(Value::as_str)
        .or_else(|| {
            body["tools"].as_array()?.iter().find_map(|tool| {
                tool.pointer("/function/name")
                    .and_then(Value::as_str)
                    .filter(|name| name.len() > 30)
            })
        });
    let followup = body["messages"]
        .as_array()
        .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"));
    let message = if followup || attempt > 0 && tool_name.is_none() {
        json!({"role":"assistant","content":"p5-ws2 complete"})
    } else if let Some(name) = tool_name {
        assert!(
            name.len() <= 64,
            "provider tool name exceeds Chat wire limit"
        );
        json!({"role":"assistant","content":null,"tool_calls":[{
            "id":"call_p5_ws2_long","type":"function",
            "function":{"name":name,"arguments":"{\"a\":19,\"b\":23}"}
        }]})
    } else {
        json!({"role":"assistant","content":"p5-ws2 complete"})
    };
    let response = json!({
        "id":"chatcmpl_p5_ws2","object":"chat.completion","model":"wire-model",
        "choices":[{"index":0,"message":message,
            "finish_reason":if tool_name.is_some() && !followup {"tool_calls"} else {"stop"}}],
        "usage":{"prompt_tokens":2,"completion_tokens":2,"total_tokens":4}
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(response.to_string()))
        .unwrap()
}

struct Entry {
    base: String,
    handle: V3ServerAggregateHandle,
    upstream: Arc<Upstream>,
    upstream_shutdown: oneshot::Sender<()>,
    upstream_task: tokio::task::JoinHandle<()>,
    entered_rx: Option<mpsc::UnboundedReceiver<Value>>,
    _home: HomeGuard,
}

impl Entry {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = listener.local_addr().unwrap();
        let (entered, entered_rx) = mpsc::unbounded_channel();
        let upstream = Arc::new(Upstream {
            captures: Arc::new(Mutex::new(Vec::new())),
            entered,
            release: Arc::new(Semaphore::new(0)),
            concurrent: Arc::new(AtomicBool::new(false)),
            attempts: Arc::new(AtomicUsize::new(0)),
        });
        let (upstream_shutdown, shutdown_rx) = oneshot::channel();
        let app = Router::new()
            .route("/v1/chat/completions", post(upstream_handler))
            .with_state(upstream.as_ref().clone());
        let upstream_task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = shutdown_rx.await;
                })
                .await
                .unwrap();
        });
        let home = HomeGuard::new();
        let source = format!(
            r#"version = 3
{declaration}
[servers.public]
bind = "127.0.0.1"
port = 0
routing_group = "public"
endpoints = ["responses"]
{execution}
[providers.mock]
type = "openai_chat"
base_url = "http://{upstream_addr}/v1"
default_model = "wire-model"
auth = {{ type = "api_key", entries = [{{ alias = "fixture", env = "{KEY_ENV}" }}] }}
responses = {{ process = "chat", streaming = "client" }}
[providers.mock.models.wire-model]
wire_name = "wire-model"
aliases = ["client-model"]
supports_streaming = true
capabilities = ["text", "tools"]
[route_groups.public.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "mock", model = "wire-model", key = "fixture", priority = 1 }}]
"#,
            declaration = hub_v1_fixture::hub_v1_test_declaration(),
            execution = hub_v1_fixture::hub_v1_server_execution("public"),
        );
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(&source).expect("public authoring"),
        )
        .expect("public manifest");
        let handle = spawn_v3_server_aggregate(manifest).await.unwrap();
        let port = handle.listeners[0].addr.port();
        Self {
            base: format!("http://127.0.0.1:{port}"),
            handle,
            upstream,
            upstream_shutdown,
            upstream_task,
            entered_rx: Some(entered_rx),
            _home: home,
        }
    }

    async fn post(&self, body: Value, session: &str) -> reqwest::Response {
        reqwest::Client::new()
            .post(format!("{}/v1/responses", self.base))
            .header("x-session-id", session)
            .json(&body)
            .send()
            .await
            .unwrap()
    }

    async fn stop(self) {
        self.handle.shutdown().await;
        let _ = self.upstream_shutdown.send(());
        self.upstream_task.await.unwrap();
    }
}

#[tokio::test]
async fn p5_ws2_single_dual_unknown_and_long_tool_roundtrip() {
    let _lock = TEST_LOCK.lock().await;
    let entry = Entry::start().await;

    let single = json!({"model":"client-model","input":[{"role":"user","content":"single source"}],"future":{"nested":[1,2]}});
    assert_eq!(entry.post(single, "single").await.status(), StatusCode::OK);
    let dual = json!({"model":"client-model","input":[{"role":"user","content":"dual source"}],"messages":[{"role":"user","content":"dual source"}],"future":{"nested":[1,2]}});
    assert_eq!(entry.post(dual, "dual").await.status(), StatusCode::OK);

    let namespace = "mcp__p5_ws2__long_namespace_segment_that_exceeds_the_chat_provider_wire_limit";
    let leaf = "_long_tool_name_that_also_exceeds_the_remaining_chat_provider_limit";
    let original = format!("{namespace}__{leaf}");
    let tools = json!([{ "type":"namespace", "name":namespace, "tools":[{
        "type":"function", "name":leaf, "description":"sum",
        "parameters":{"type":"object","properties":{"a":{"type":"integer"},"b":{"type":"integer"}},
        "required":["a","b"],"additionalProperties":false}
    }]}]);
    let first = json!({"model":"client-model","input":[{"role":"user","content":"execute"}],
        "tools":tools.clone(),"tool_choice":{"type":"function","name":original}});
    let response = entry.post(first, "long-tool").await;
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value = response.json().await.unwrap();
    let call = response["output"]
        .as_array()
        .and_then(|output| output.iter().find(|item| item["type"] == "function_call"))
        .expect("client-visible function call");
    assert_eq!(call["name"], leaf);
    assert_eq!(call["namespace"], namespace);
    let call_id = call["call_id"].as_str().unwrap();
    let arguments: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(
        arguments["a"].as_i64().unwrap() + arguments["b"].as_i64().unwrap(),
        42
    );

    let followup = json!({"model":"client-model","input":[
        {"role":"user","content":"execute"}, call.clone(),
        {"type":"function_call_output","call_id":call_id,"output":"42"}
    ],"tools":tools});
    assert_eq!(
        entry.post(followup, "long-tool").await.status(),
        StatusCode::OK
    );
    let captures = entry.upstream.captures.lock().unwrap().clone();
    assert_eq!(captures.len(), 4);
    assert_eq!(captures[0]["messages"][0]["content"], "single source");
    assert_eq!(captures[1]["messages"][0]["content"], "dual source");
    assert!(captures[2]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .all(|tool| tool
            .pointer("/function/name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.len() <= 64)));
    assert!(captures[3]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|message| message["role"] == "tool" && message["content"] == "42"));
    entry.stop().await;
}

#[tokio::test]
async fn p5_ws2_multiple_sessions_reach_provider_concurrently() {
    let _lock = TEST_LOCK.lock().await;
    let mut entry = Entry::start().await;
    entry.upstream.concurrent.store(true, Ordering::SeqCst);
    let mut entered_rx = entry.entered_rx.take().unwrap();
    let body = json!({"model":"client-model","input":[{"role":"user","content":"concurrent"}]});
    let client = reqwest::Client::new();
    let first = tokio::spawn({
        let client = client.clone();
        let url = format!("{}/v1/responses", entry.base);
        let body = body.clone();
        async move {
            client
                .post(url)
                .header("x-session-id", "a")
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
        }
    });
    let second = tokio::spawn({
        let client = client.clone();
        let url = format!("{}/v1/responses", entry.base);
        let body = body.clone();
        async move {
            client
                .post(url)
                .header("x-session-id", "b")
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
        }
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        entered_rx.recv().await.expect("first provider request");
        entered_rx.recv().await.expect("second provider request");
    })
    .await
    .expect("both sessions must reach the provider before either response is released");
    entry.upstream.release.add_permits(2);
    assert_eq!(first.await.unwrap(), StatusCode::OK);
    assert_eq!(second.await.unwrap(), StatusCode::OK);
    entry.stop().await;
}
