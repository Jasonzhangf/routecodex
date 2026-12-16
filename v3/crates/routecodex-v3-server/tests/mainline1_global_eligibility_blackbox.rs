//! Mainline 1 Public-Entry Black-Box Acceptance Suite (Scenarios s01..s12)
//! Verifies (request_id, provider_id) exclusion uniqueness, 6-layer caller-blind
//! candidate eligibility, pre-send revalidation, zero-mutation dry-run preview,
//! live topology equivalence, and explicit 503 listener_unreachable in Admin.

use axum::{
    body::Body,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use routecodex_v3_config::{
    compile_v3_config_05_manifest, parse_v3_config_02_authoring, V3AdminWebuiManifest,
};
use routecodex_v3_server::{spawn_v3_server_aggregate, spawn_v3_server_aggregate_with_admin};
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};
use tokio::{
    sync::{oneshot, Mutex, Notify},
    time::{timeout, Duration},
};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

#[path = "support/fa22072_test_home.rs"]
mod test_home;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

#[derive(Default)]
struct ControlledUpstream {
    /// Total hits per provider route prefix ("a" | "b")
    provider_hits: Mutex<BTreeMap<String, usize>>,
    /// Exact hits per "<provider>:<auth_header>:<wire_model>"
    identity_hits: Mutex<BTreeMap<String, usize>>,
    /// Optional gate holding provider "a" in-flight to saturate concurrency
    hold_a_entered: Notify,
    hold_a_release: Notify,
    /// Controlled status overrides per marker
    fail_markers: Mutex<BTreeMap<String, u16>>,
}

fn extract_marker(body: &Value) -> String {
    if let Some(s) = body.get("input").and_then(Value::as_str) {
        return s.to_string();
    }
    if let Some(arr) = body.get("input").and_then(Value::as_array) {
        if let Some(last) = arr.last() {
            if let Some(s) = last.get("content").and_then(Value::as_str) {
                return s.to_string();
            }
            if let Some(parts) = last.get("content").and_then(Value::as_array) {
                if let Some(s) = parts
                    .last()
                    .and_then(|p| p.get("text"))
                    .and_then(Value::as_str)
                {
                    return s.to_string();
                }
            }
        }
    }
    if let Some(msgs) = body.get("messages").and_then(Value::as_array) {
        if let Some(s) = msgs
            .last()
            .and_then(|m| m.get("content"))
            .and_then(Value::as_str)
        {
            return s.to_string();
        }
    }
    String::new()
}

fn ok_responses_payload(provider_tag: &str, marker: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": format!("resp_{provider_tag}"),
                "object": "response",
                "status": "completed",
                "output": [{
                    "type": "message",
                    "id": format!("msg_{provider_tag}"),
                    "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": format!("{provider_tag}:{marker}"), "annotations": []}]
                }]
            })
            .to_string(),
        ))
        .unwrap()
}

fn ok_chat_payload(provider_tag: &str, marker: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": format!("chatcmpl_{provider_tag}"),
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "message": {"role": "assistant", "content": format!("{provider_tag}:{marker}")},
                    "finish_reason": "stop"
                }]
            })
            .to_string(),
        ))
        .unwrap()
}

fn err_payload(status: u16, code: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap())
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"error": {"type": code, "code": code, "message": "controlled upstream failure"}})
                .to_string(),
        ))
        .unwrap()
}

async fn handle_upstream(
    provider_tag: &'static str,
    is_chat: bool,
    state: Arc<ControlledUpstream>,
    headers: HeaderMap,
    body: Value,
) -> Response<Body> {
    let marker = extract_marker(&body);
    if marker.contains("ping; reply pong") {
        return err_payload(503, "probe_blocked");
    }
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("no-auth")
        .replace("Bearer ", "");
    let model = body.get("model").and_then(Value::as_str).unwrap_or("-");
    *state
        .provider_hits
        .lock()
        .await
        .entry(format!("{provider_tag}:{marker}"))
        .or_default() += 1;
    *state
        .identity_hits
        .lock()
        .await
        .entry(format!("{provider_tag}:{auth}:{model}:{marker}"))
        .or_default() += 1;

    if (provider_tag == "a" && marker.starts_with("hold-a:"))
        || (provider_tag == "c" && marker.starts_with("hold-c:"))
    {
        state.hold_a_entered.notify_one();
        state.hold_a_release.notified().await;
    }
    if let Some(&status) = state
        .fail_markers
        .lock()
        .await
        .get(&format!("{provider_tag}:{marker}"))
    {
        return err_payload(status, "upstream_failed");
    }
    if is_chat {
        ok_chat_payload(provider_tag, &marker)
    } else {
        ok_responses_payload(provider_tag, &marker)
    }
}

async fn spawn_controlled_upstreams() -> (
    String,
    Arc<ControlledUpstream>,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(ControlledUpstream::default());
    let (tx, rx) = oneshot::channel::<()>();
    let app = Router::new()
        .route(
            "/a/v1/responses",
            post({
                let s = state.clone();
                move |h: HeaderMap, Json(b): Json<Value>| {
                    handle_upstream("a", false, s.clone(), h, b)
                }
            }),
        )
        .route(
            "/a/v1/chat/completions",
            post({
                let s = state.clone();
                move |h: HeaderMap, Json(b): Json<Value>| {
                    handle_upstream("a", true, s.clone(), h, b)
                }
            }),
        )
        .route(
            "/b/v1/responses",
            post({
                let s = state.clone();
                move |h: HeaderMap, Json(b): Json<Value>| {
                    handle_upstream("b", false, s.clone(), h, b)
                }
            }),
        )
        .route(
            "/b/v1/chat/completions",
            post({
                let s = state.clone();
                move |h: HeaderMap, Json(b): Json<Value>| {
                    handle_upstream("b", true, s.clone(), h, b)
                }
            }),
        )
        .route(
            "/c/v1/responses",
            post({
                let s = state.clone();
                move |h: HeaderMap, Json(b): Json<Value>| {
                    handle_upstream("c", false, s.clone(), h, b)
                }
            }),
        );
    let handle = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await
            .unwrap();
    });
    (format!("http://{addr}"), state, tx, handle)
}

/// Scenarios 1, 2, 3 & 11:
/// - s01: Provider A saturated (max_in_flight=1) -> routes immediately to Provider B
/// - s02: Provider A saturated & Provider B in revivable auto-cooldown -> revives B
/// - s03: Dispatched failure on Provider A with sibling auth_alias (ak1/ak2),
///        interfaces (responses/chat), and models (m1/m2) -> excludes ALL of Provider A
///        for that request (A receives exactly 1 hit; request succeeds on B)
/// - s11: Independent next request still routes to healthy Provider A (zero cross-request bleed)
#[tokio::test]
async fn s01_s02_s03_s11_concurrency_revival_provider_wide_exclusion_and_request_isolation() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M1_AK1", "ak1-secret");
    std::env::set_var("V3_M1_AK2", "ak2-secret");
    std::env::set_var("V3_M1_BK1", "bk1-secret");

    let (upstream, state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses", "openai_chat"]
{execution}
[providers.a]
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
auth = {{ type = "api_key", entries = [
  {{ alias = "ak1", env = "V3_M1_AK1" }},
  {{ alias = "ak2", env = "V3_M1_AK2" }}
] }}
[providers.a.interfaces.resp]
type = "responses"
base_url = "{upstream}/a/v1"
[providers.a.interfaces.chat]
type = "openai_chat"
base_url = "{upstream}/a/v1"
[providers.a.models.m1]
wire_name = "m1"
[providers.a.models.m2]
wire_name = "m2"
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[debug]
log_console = false
snapshots = false
codex_samples = false
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "m1", priority = 100 }},
  {{ kind = "provider_model", provider = "a", model = "m2", priority = 90 }},
  {{ kind = "provider_model", provider = "b", model = "m1", priority = 10 }}
]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // s03: Inject failure on Provider A for marker "s03-fail-a".
    // Provider A has 2 keys x 2 interfaces x 2 models = 8 concrete candidates!
    // Under (request_id, provider_id) exclusion, A MUST be hit ONLY ONCE, then switch to B!
    state
        .fail_markers
        .lock()
        .await
        .insert("a:s03-fail-a".to_string(), 502);
    let resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s03-fail-a", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("b:s03-fail-a"),
        "must succeed on provider b: {text}"
    );
    assert_eq!(
        state.provider_hits.lock().await.get("a:s03-fail-a"),
        Some(&1),
        "s03: failed Provider A must NOT retry sibling auth_alias, interface, or model in same request"
    );

    // s11: Independent request immediately afterward still routes to healthy Provider A!
    let resp_indep = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s11-indep", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_indep.status(), 200);
    assert!(resp_indep.text().await.unwrap().contains("a:s11-indep"));

    // s01: Hold both auth keys (ak1 & ak2) of Provider A (max_in_flight = 1 each);
    // next request must route immediately to Provider B!
    let mut holders = Vec::new();
    for slot in ["hold-a:slot1", "hold-a:slot2"] {
        let c_hold = client.clone();
        let b_hold = base.clone();
        holders.push(tokio::spawn(async move {
            c_hold
                .post(format!("{b_hold}/v1/responses"))
                .json(&json!({"model": "m1", "input": slot, "stream": false}))
                .send()
                .await
                .unwrap()
        }));
        timeout(Duration::from_secs(5), state.hold_a_entered.notified())
            .await
            .unwrap();
    }

    let resp_s01 = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s01-while-a-full", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_s01.status(), 200);
    assert!(resp_s01
        .text()
        .await
        .unwrap()
        .contains("b:s01-while-a-full"));

    state.hold_a_release.notify_waiters();
    for holder in holders {
        let _ = holder.await.unwrap();
    }

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

/// Scenario 10: Admin `/api/routing/topology` returns explicit 503 `listener_unreachable`
/// (never fake 200 healthy/routable from static manifest) when business listener stops.
#[tokio::test]
async fn s10_admin_topology_returns_explicit_503_when_business_listener_stopped() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    let home_dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    std::env::set_var("V3_M1_BK1", "bk1-secret");
    let (upstream, _state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses"]
{execution}
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "b", model = "m1", priority = 10 }}]
"#
    );
    let config_path = home_dir.join("config.v3.toml");
    std::fs::write(&config_path, &config_toml).unwrap();
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let admin_cfg = V3AdminWebuiManifest {
        enabled: true,
        bind: "127.0.0.1".to_string(),
        port: 0,
    };
    let mut server =
        spawn_v3_server_aggregate_with_admin(manifest, Some(admin_cfg), Some(config_path))
            .await
            .unwrap();
    let admin_addr = server
        .listeners
        .iter()
        .find(|l| l.server_id == "admin_webui")
        .unwrap()
        .addr;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Live listener -> 200 OK
    let live_resp = client
        .get(format!(
            "http://{admin_addr}/api/routes/topology?server_id=gw"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(live_resp.status(), 200);

    // Release ONLY the business listener port while keeping admin_webui alive!
    let mut ports = std::collections::BTreeSet::new();
    ports.insert(bus_port);
    server.shutdown_listener_ports(&ports).await;

    // Stopped business listener -> MUST return 503 listener_unreachable, NEVER fake 200!
    let dead_resp = client
        .get(format!(
            "http://{admin_addr}/api/routes/topology?server_id=gw"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(dead_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value = dead_resp.json().await.unwrap();
    assert_eq!(body["topology_status"], "listener_unreachable");
    assert!(body["routable"].is_null());

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

/// Scenarios 2 & 12:
/// - s02: Prove B is in 1h revivable auto-cooldown (via 10x 500 + topology check),
///        then saturate A and prove B receives request immediately before cooldown expires.
/// - s12: Only the owned business trial after expiry can clear B's cooldown.
#[tokio::test]
async fn s02_s12_auto_cooldown_revival_and_state_independence() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    let home_dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    std::env::set_var("V3_M1_AK1", "ak1-secret");
    std::env::set_var("V3_M1_BK1", "bk1-secret");

    let (upstream, state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses"]
{execution}
[providers.a]
type = "responses"
base_url = "{upstream}/a/v1"
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
auth = {{ type = "api_key", entries = [{{ alias = "ak1", env = "V3_M1_AK1" }}] }}
[providers.a.models.m1]
wire_name = "m1"
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[providers.c]
type = "responses"
base_url = "{upstream}/c/v1"
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.c.models.m1]
wire_name = "m1"
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "m1", priority = 100 }},
  {{ kind = "provider_model", provider = "b", model = "m1", priority = 50 }},
  {{ kind = "provider_model", provider = "c", model = "m1", priority = 10 }}
]
"#
    );
    let config_path = home_dir.join("config.s02.toml");
    std::fs::write(&config_path, &config_toml).unwrap();
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let admin_cfg = V3AdminWebuiManifest {
        enabled: true,
        bind: "127.0.0.1".to_string(),
        port: 0,
    };
    let mut server =
        spawn_v3_server_aggregate_with_admin(manifest.clone(), Some(admin_cfg), Some(config_path))
            .await
            .unwrap();
    let base = format!(
        "http://{}",
        server
            .listeners
            .iter()
            .find(|l| l.server_id == "gw")
            .unwrap()
            .addr
    );
    let admin_addr = server
        .listeners
        .iter()
        .find(|l| l.server_id == "admin_webui")
        .unwrap()
        .addr;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Hold A saturated while driving B into 1h revivable auto-cooldown via 10x HTTP 500
    let c_hold = client.clone();
    let b_hold = base.clone();
    let holder = tokio::spawn(async move {
        c_hold
            .post(format!("{b_hold}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-a:s02", "stream": false}))
            .send()
            .await
            .unwrap()
    });
    if timeout(Duration::from_secs(5), state.hold_a_entered.notified())
        .await
        .is_err()
    {
        panic!(
            "s01b hold-a timed out; provider_hits={:?}, holder_finished={}",
            *state.provider_hits.lock().await,
            holder.is_finished()
        );
    }

    {
        let mut markers = state.fail_markers.lock().await;
        for i in 0..5 {
            markers.insert(format!("b:s02-cool-b-{i}"), 500);
        }
    }
    for i in 0..5 {
        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({"model": "m1", "input": format!("s02-cool-b-{i}"), "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            200,
            "b 500 switches to c 200 so b is not last-candidate health-neutral"
        );
        assert!(resp
            .text()
            .await
            .unwrap()
            .contains(&format!("c:s02-cool-b-{i}")));
    }

    // Prove B is in 1h auto-cooldown via Admin topology
    let topo: Value = client
        .get(format!(
            "http://{admin_addr}/api/routes/topology?server_id=gw"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b_node = topo["pools"][0]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["provider_id"] == "b")
        .unwrap();
    assert_eq!(b_node["routable"], false);
    assert_eq!(b_node["blocked_reason"], "health_blocked");
    assert!(
        b_node["cooldown_remaining_ms"].as_i64().unwrap_or(0) > 1_500_000,
        "s02: B must be in 30m stage 1 cooldown before revival test: {b_node:?}"
    );

    // Also hold C saturated so A and C are both saturated while B is in 1h cooldown
    let c_hold2 = client.clone();
    let b_hold2 = base.clone();
    let holder_c = tokio::spawn(async move {
        c_hold2
            .post(format!("{b_hold2}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-c:s02", "stream": false}))
            .send()
            .await
            .unwrap()
    });
    if timeout(Duration::from_secs(5), state.hold_a_entered.notified())
        .await
        .is_err()
    {
        panic!(
            "s01b hold-a timed out; provider_hits={:?}, holder_finished={}",
            *state.provider_hits.lock().await,
            holder.is_finished()
        );
    }

    // Now send s02-revive-b while A and C are saturated and B's 1h cooldown has NOT expired
    let revive_resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s02-revive-b", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(revive_resp.status(), 200);
    assert!(revive_resp.text().await.unwrap().contains("b:s02-revive-b"));

    // This successful emergency dispatch did not own a due recovery trial.
    let topo_after: Value = client
        .get(format!(
            "http://{admin_addr}/api/routes/topology?server_id=gw"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let b_after = topo_after["pools"][0]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["provider_id"] == "b")
        .unwrap();
    assert_eq!(b_after["routable"], false);
    assert_eq!(b_after["blocked_reason"], "health_blocked");
    assert!(b_after["cooldown_remaining_ms"].as_u64().unwrap() > 1_500_000);

    state.hold_a_release.notify_waiters();
    let _ = holder.await.unwrap();
    let _ = holder_c.await.unwrap();
    drop(client);
    server.shutdown_listener_ports(&[bus_port].into()).await;
    server.shutdown().await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Reopen the same listener with the real persisted episode and advance only
    // its observation clock. Expiry makes a trial possible, without clearing B.
    #[derive(Debug)]
    struct TrialClock(std::sync::atomic::AtomicU64);
    impl routecodex_v3_runtime::V3ProviderHealthObservationClock for TrialClock {
        fn now_epoch_ms(&self) -> u64 {
            self.0.load(std::sync::atomic::Ordering::SeqCst)
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let trial_clock = Arc::new(TrialClock(std::sync::atomic::AtomicU64::new(
        now + 1_800_001,
    )));
    let server = routecodex_v3_server::spawn_v3_server_aggregate_with_health_observation_clock(
        manifest,
        trial_clock.clone(),
    )
    .await
    .unwrap();
    // Hold A saturated while driving B past expired Stage 1 into Stage 2 (1h business trial).
    let c_hold2 = client.clone();
    let b_hold2 = base.clone();
    let holder2 = tokio::spawn(async move {
        c_hold2
            .post(format!("{b_hold2}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-a:s02-stage2", "stream": false}))
            .send()
            .await
            .unwrap()
    });
    assert!(
        timeout(Duration::from_secs(5), state.hold_a_entered.notified())
            .await
            .is_ok(),
        "stage 2 hold-a must enter"
    );
    {
        let mut markers = state.fail_markers.lock().await;
        for i in 0..5 {
            markers.insert(format!("b:s02-cool-b-stage2-{i}"), 500);
        }
    }
    for i in 0..5 {
        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(
                &json!({"model": "m1", "input": format!("s02-cool-b-stage2-{i}"), "stream": false}),
            )
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
    }
    state.hold_a_release.notify_waiters();
    let _ = holder2.await.unwrap();
    trial_clock.0.store(
        now + 1_800_001 + 3_600_001,
        std::sync::atomic::Ordering::SeqCst,
    );
    let pool =
        || async {
            let response = client
                .get(format!("{base}/_routecodex/health/cooldown-pool"))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            let body: Value = response.json().await.unwrap();
            body["entries"].as_array().unwrap().iter().any(|e| {
                e["provider_id"] == "b" && e["auth_alias"] == "bk1" && e["model_id"] == "m1"
            })
        };
    assert!(pool().await, "expiry alone must retain the episode");
    state
        .fail_markers
        .lock()
        .await
        .insert("a:s12-trial".into(), 502);
    let trial = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model":"m1", "input":"s12-trial", "stream":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(trial.status(), 200);
    assert!(trial.text().await.unwrap().contains("b:s12-trial"));
    assert!(
        !pool().await,
        "B's completed owned trial clears its cooldown"
    );
    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

/// Scenario 4: Active Key Held + auto-cooldown revival combination must NOT admit Held key.
#[tokio::test]
async fn s04_active_key_held_blocks_revival_and_no_false_successor_count() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M1_AK1", "ak1-secret");
    std::env::set_var("V3_M1_BK1", "bk1-secret");

    let (upstream, state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses"]
{execution}
[providers.a]
type = "responses"
base_url = "{upstream}/a/v1"
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
auth = {{ type = "api_key", entries = [{{ alias = "ak1", env = "V3_M1_AK1" }}] }}
[providers.a.models.m1]
wire_name = "m1"
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[route_groups.gw.pools.default]
selection = {{ strategy = "active_queue" }}
active_keys = {{ on_failure = "hold", members = [
  {{ provider = "a", alias = "ak1" }},
  {{ provider = "b", alias = "bk1" }}
] }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "m1", priority = 100 }},
  {{ kind = "provider_model", provider = "b", model = "m1", priority = 10 }}
]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Hold A saturated, fail B 4 times (502) -> B enters Active Key Held!
    let c_hold = client.clone();
    let b_hold = base.clone();
    let holder = tokio::spawn(async move {
        c_hold
            .post(format!("{b_hold}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-a:s04", "stream": false}))
            .send()
            .await
            .unwrap()
    });
    if timeout(Duration::from_secs(5), state.hold_a_entered.notified())
        .await
        .is_err()
    {
        panic!(
            "s01b hold-a timed out; provider_hits={:?}, holder_finished={}",
            *state.provider_hits.lock().await,
            holder.is_finished()
        );
    }

    {
        let mut markers = state.fail_markers.lock().await;
        for i in 0..4 {
            markers.insert(format!("b:s04-hold-b-{i}"), 502);
        }
    }
    for i in 0..4 {
        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({"model": "m1", "input": format!("s04-hold-b-{i}"), "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 502);
    }

    // With A saturated and B Held, B MUST NOT be selected/revived; B receives 0 hits
    // and exhaustion terminates transport detectably (no synthetic 200/502/JSON payload).
    let blocked_resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s04-must-not-hit-b", "stream": false}))
        .send()
        .await;
    match blocked_resp {
        Err(err) => {
            assert!(
                err.is_request() || err.is_body() || err.is_decode() || err.is_connect(),
                "s04: expected detectable transport termination without HTTP response, got {err:?}"
            );
        }
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            panic!(
                "s04: exhaustion without external HTTP witness must terminate transport, not return synthetic HTTP {status}: {body}"
            );
        }
    }
    assert_eq!(
        state.provider_hits.lock().await.get("b:s04-must-not-hit-b"),
        None,
        "s04: Held active key must not receive revival traffic"
    );

    state.hold_a_release.notify_waiters();
    let _ = holder.await.unwrap();
    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

/// Scenarios 7, 8 & 9:
/// - s07: Direct (/v1/responses) and Relay (/v1/chat/completions) yield identical eligibility
/// - s08: Dry-run preview does NOT advance account_rotation cursor or touch upstream
/// - s09: Admin /api/routes/topology agrees with real routing eligibility
#[test]
fn s07_s08_s09_direct_relay_parity_dry_run_zero_mutation_and_topology() {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(8 * 1024 * 1024)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
    let (_home, _guard) = TEST_LOCK.lock().await;
    let home_dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    std::env::set_var("V3_M1_AK1", "ak1-secret");
    std::env::set_var("V3_M1_AK2", "ak2-secret");
    std::env::set_var("V3_M1_BK1", "bk1-secret");

    let (upstream, state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses", "openai_chat"]
{execution}
[providers.a]
type = "responses"
base_url = "{upstream}/a/v1"
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
account_rotation = {{ members = ["ak1", "ak2"] }}
auth = {{ type = "api_key", entries = [
  {{ alias = "ak1", env = "V3_M1_AK1" }},
  {{ alias = "ak2", env = "V3_M1_AK2" }}
] }}
[providers.a.models.m1]
wire_name = "m1"
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[debug]
dry_run = true
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "m1", priority = 100 }},
  {{ kind = "provider_model", provider = "b", model = "m1", priority = 10 }}
]
"#
    );
    let config_path = home_dir.join("config.s07.toml");
    std::fs::write(&config_path, &config_toml).unwrap();
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let admin_cfg = V3AdminWebuiManifest {
        enabled: true,
        bind: "127.0.0.1".to_string(),
        port: 0,
    };
    let server = spawn_v3_server_aggregate_with_admin(manifest, Some(admin_cfg), Some(config_path))
        .await
        .unwrap();
    let base = format!(
        "http://{}",
        server
            .listeners
            .iter()
            .find(|l| l.server_id == "gw")
            .unwrap()
            .addr
    );
    let admin_addr = server
        .listeners
        .iter()
        .find(|l| l.server_id == "admin_webui")
        .unwrap()
        .addr;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // s08: Dry-run preview must NOT hit upstream or advance account_rotation from ak1 to ak2
    let dry_resp = client
        .post(format!("{base}/_routecodex/diagnostics/virtual-router/dry-run"))
        .json(&json!({"model": "m1", "input": "s08-dry-run", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(dry_resp.status(), 200);
    assert_eq!(state.provider_hits.lock().await.get("a:s08-dry-run"), None);

    // First real Direct request still uses ak1!
    let real_direct = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s07-direct-healthy", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(real_direct.status(), 200);
    assert!(real_direct.text().await.unwrap().contains("a:s07-direct-healthy"));
    assert_eq!(
        state
            .identity_hits
            .lock()
            .await
            .get("a:ak1-secret:m1:s07-direct-healthy"),
        Some(&1),
        "s08: dry-run must not advance account_rotation away from ak1"
    );

    // s07: Relay healthy also hits A
    let real_relay = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({"model": "m1", "messages": [{"role": "user", "content": "s07-relay-healthy"}], "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(real_relay.status(), 200);
    assert!(real_relay.text().await.unwrap().contains("a:s07-relay-healthy"));

    // Hold A saturated at max_in_flight=1
    let c_hold = client.clone();
    let b_hold = base.clone();
    let holder = tokio::spawn(async move {
        c_hold
            .post(format!("{b_hold}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-a:s07", "stream": false}))
            .send()
            .await
            .unwrap()
    });
    if timeout(Duration::from_secs(5), state.hold_a_entered.notified())
        .await
        .is_err()
    {
        panic!(
            "s01b hold-a timed out; provider_hits={:?}, holder_finished={}",
            *state.provider_hits.lock().await,
            holder.is_finished()
        );
    }

    // s09: Topology shows A is concurrency_saturated (routable: false) and B is routable: true
    let topo: Value = client
        .get(format!("http://{admin_addr}/api/routes/topology?server_id=gw"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let a_node = topo["pools"][0]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["provider_id"] == "a")
        .unwrap();
    let b_node = topo["pools"][0]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["provider_id"] == "b")
        .unwrap();
    assert_eq!(a_node["routable"], false);
    assert_eq!(a_node["blocked_reason"], "concurrency_saturated");
    assert_eq!(b_node["routable"], true);

    // s07: While A is saturated, BOTH Direct and Relay route to B!
    let sat_direct = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s07-direct-sat", "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(sat_direct.status(), 200);
    assert!(sat_direct.text().await.unwrap().contains("b:s07-direct-sat"));

    let sat_relay = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&json!({"model": "m1", "messages": [{"role": "user", "content": "s07-relay-sat"}], "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(sat_relay.status(), 200);
    assert!(sat_relay.text().await.unwrap().contains("b:s07-relay-sat"));

    state.hold_a_release.notify_waiters();
    let _ = holder.await.unwrap();
    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
    });
}

/// Item 1: With A saturated, B in 1h auto-cooldown (revivable), and C healthy in
/// provider health but Active Key Held, prepare_selected_dispatch must NOT treat C
/// as a recovered alternative and must NOT veto B.
#[tokio::test]
async fn s01b_auto_cooldown_revival_not_vetoed_by_held_healthy_alternative() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M1_AK1", "ak1-secret");
    std::env::set_var("V3_M1_BK1", "bk1-secret");
    std::env::set_var("V3_M1_CK1", "ck1-secret");

    let (upstream, state, stop_tx, upstream_task) = spawn_controlled_upstreams().await;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config_toml = format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses"]
{execution}
[providers.a]
type = "responses"
base_url = "{upstream}/a/v1"
default_model = "m1"
concurrency = {{ max_in_flight = 1, acquire_timeout_ms = 50, stale_lease_ms = 120000 }}
auth = {{ type = "api_key", entries = [{{ alias = "ak1", env = "V3_M1_AK1" }}] }}
[providers.a.models.m1]
wire_name = "m1"
capabilities = ["text", "thinking"]
[providers.b]
type = "responses"
base_url = "{upstream}/b/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M1_BK1" }}] }}
[providers.b.models.m1]
wire_name = "m1"
[providers.c]
type = "responses"
base_url = "{upstream}/c/v1"
default_model = "m1"
auth = {{ type = "api_key", entries = [{{ alias = "ck1", env = "V3_M1_CK1" }}] }}
[providers.c.models.m1]
wire_name = "m1"
capabilities = ["text", "thinking"]
[route_groups.gw.pools.thinking]
match = {{ precedence = 10, required_capabilities = ["thinking"] }}
selection = {{ strategy = "active_queue" }}
active_keys = {{ on_failure = "hold", members = [
  {{ provider = "a", alias = "ak1" }},
  {{ provider = "c", alias = "ck1" }}
] }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "m1", priority = 100 }},
  {{ kind = "provider_model", provider = "c", model = "m1", priority = 50 }}
]
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "b", model = "m1", priority = 10 }}
]
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&config_toml).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let dummy_reasoning = json!({"effort": "high"});

    // 1. Saturate A (`in_flight == 1`).
    let c_hold = client.clone();
    let b_hold = base.clone();
    let hold_reasoning = dummy_reasoning.clone();
    let holder = tokio::spawn(async move {
        c_hold
            .post(format!("{b_hold}/v1/responses"))
            .json(&json!({"model": "m1", "input": "hold-a:s01b", "reasoning": hold_reasoning, "stream": false}))
            .send()
            .await
            .unwrap()
    });
    if timeout(Duration::from_secs(5), state.hold_a_entered.notified())
        .await
        .is_err()
    {
        panic!(
            "s01b hold-a timed out; provider_hits={:?}, holder_finished={}",
            *state.provider_hits.lock().await,
            holder.is_finished()
        );
    }

    // 2. Put C into Active Key Held via 4x 502 (provider health stays healthy, but active key is Held).
    {
        let mut markers = state.fail_markers.lock().await;
        for i in 0..4 {
            markers.insert(format!("c:s01b-hold-c-{i}"), 502);
        }
    }
    for i in 0..4 {
        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({"model": "m1", "input": format!("s01b-hold-c-{i}"), "reasoning": dummy_reasoning, "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "s01b: 502 on C should failover to B");
    }

    // 3. Put B into 1h auto-cooldown via 10x 500 (C is Held so requests hit B).
    {
        let mut markers = state.fail_markers.lock().await;
        for i in 0..10 {
            markers.insert(format!("b:s01b-cool-b-{i}"), 500);
        }
    }
    for i in 0..10 {
        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({"model": "m1", "input": format!("s01b-cool-b-{i}"), "reasoning": dummy_reasoning, "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 500);
    }

    // 4. Now A is saturated, C is healthy in provider health but Held in Active Key,
    //    and B is in 1h auto-cooldown. B MUST be revived and NOT vetoed by C!
    let revival_resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({"model": "m1", "input": "s01b-revive-b", "reasoning": dummy_reasoning, "stream": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        revival_resp.status(),
        200,
        "s01b: Held C must not veto auto-cooldown revival of B"
    );
    let body = revival_resp.text().await.unwrap();
    assert!(body.contains("b:s01b-revive-b"), "unexpected body: {body}");
    assert_eq!(
        state.provider_hits.lock().await.get("c:s01b-revive-b"),
        None,
        "s01b: Held C must not receive traffic"
    );

    state.hold_a_release.notify_waiters();
    let _ = holder.await.unwrap();
    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}
