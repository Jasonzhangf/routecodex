//! Manual cooldown actions on a real managed listener.
//!
//! These exercise the loopback-only `/_routecodex/health/cooldown-pool/add` and
//! `/probe` endpoints through a genuinely spawned aggregate listener rather than
//! a hand-built router, so the route table, the loopback guard and the store
//! wiring are all the production ones. Harness shape follows
//! `admin_webui_managed.rs`: temp `HOME`, compiled authoring config, real
//! listener on a free port, assertions read back over HTTP.
//!
//! Probe state is seeded through the public `/add` endpoint instead of poking
//! the store, because the aggregate handle deliberately keeps its
//! `provider_health` handle private. That is also the honest path: the operator
//! creates a manual cooldown, then asks for a probe on it.

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::post,
    Json, Router,
};
use routecodex_v3_config::V3ConfigStore;
use routecodex_v3_server::spawn_v3_server_aggregate_with_admin;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
use tokio::{
    sync::{oneshot, Mutex},
    time::{sleep, timeout, Duration},
};

static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug)]
struct ObservationClock(AtomicU64);

impl routecodex_v3_runtime::V3ProviderHealthObservationClock for ObservationClock {
    fn now_epoch_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn temp_home(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rcc-cooldown-manual-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;
use test_ports::free_port;

#[path = "support/cooldown_probe_binary_state.rs"]
mod cooldown_probe_binary_state;

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

fn config_source(server_port: u16) -> String {
    format!(
        r#"
version = 3

[servers.main]
bind = "127.0.0.1"
port = {server_port}
routing_group = "default"
endpoints = ["responses"]

[providers.test]
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_COOLDOWN_MANUAL_TEST_KEY" }}] }}

[providers.test.interfaces.default]
type = "responses"
base_url = "http://127.0.0.1:9/v1"

[providers.test.interfaces.chat]
type = "openai_chat"
base_url = "http://127.0.0.1:9/v1"

[providers.test.models.test]

[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }}]
"#
    )
}

/// A spawned aggregate listener plus the temp `HOME` it was built under.
struct Managed {
    handle: Option<routecodex_v3_server::V3ServerAggregateHandle>,
    base: String,
    listener_port: u16,
    admin_base: Option<String>,
    home: PathBuf,
    previous_home: Option<std::ffi::OsString>,
}

impl Managed {
    async fn start(label: &str) -> Self {
        Self::start_inner(label, false).await
    }

    /// Same aggregate, but with the admin WebUI listener enabled so the admin
    /// proxy can be exercised against the real listener inside one process.
    async fn start_admin(label: &str) -> Self {
        Self::start_inner(label, true).await
    }

    async fn start_inner(label: &str, with_admin: bool) -> Self {
        Self::start_source(label, with_admin, config_source).await
    }

    async fn start_source(
        label: &str,
        with_admin: bool,
        source: impl FnOnce(u16) -> String,
    ) -> Self {
        Self::start_source_with_clock(label, with_admin, source, None).await
    }

    async fn start_source_with_clock(
        label: &str,
        with_admin: bool,
        source: impl FnOnce(u16) -> String,
        observation_clock: Option<Arc<dyn routecodex_v3_runtime::V3ProviderHealthObservationClock>>,
    ) -> Self {
        std::env::set_var("V3_COOLDOWN_MANUAL_TEST_KEY", "controlled-secret");
        std::env::remove_var("ROUTECODEX_V3_ADMIN_BIND");
        // These cases count upstream attempts and health probes, so the Chat
        // Process continuation must not add an extra execution.
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
        let home = temp_home(label);
        let previous_home = env::var_os("HOME");
        env::set_var("HOME", &home);
        let config_path = home.join("config.v3.toml");
        let server_port = free_port();
        let source = if with_admin {
            format!(
                "{}\n[admin_webui]\nenabled = true\nbind = \"127.0.0.1\"\nport = {}\n",
                source(server_port),
                free_port()
            )
        } else {
            source(server_port)
        };
        fs::write(&config_path, source).unwrap();

        let snapshot = V3ConfigStore::new(&config_path)
            .load_snapshot_with_source_identity()
            .unwrap();
        let handle = if let Some(clock) = observation_clock {
            assert!(
                !with_admin,
                "the controlled observation clock is only needed by the business listener"
            );
            routecodex_v3_server::spawn_v3_server_aggregate_with_health_observation_clock(
                snapshot.manifest,
                clock,
            )
            .await
            .unwrap()
        } else {
            spawn_v3_server_aggregate_with_admin(
                snapshot.manifest,
                snapshot.admin_webui,
                Some(config_path),
            )
            .await
            .unwrap()
        };
        let listener = handle
            .listeners
            .iter()
            .find(|listener| listener.server_id == "main")
            .expect("aggregate handle exposes the configured server listener");
        let base = format!("http://{}", listener.addr);
        let listener_port = listener.addr.port();
        let admin_base = handle
            .listeners
            .iter()
            .find(|listener| listener.server_id == "admin_webui")
            .map(|listener| format!("http://{}", listener.addr));
        // Let the listeners accept before the first request.
        sleep(Duration::from_millis(50)).await;
        Self {
            handle: Some(handle),
            base,
            listener_port,
            admin_base,
            home,
            previous_home,
        }
    }

    async fn finish(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.shutdown().await;
        }
    }

    fn pool_url(&self) -> String {
        format!("{}/_routecodex/health/cooldown-pool", self.base)
    }

    fn add_url(&self) -> String {
        format!("{}/_routecodex/health/cooldown-pool/add", self.base)
    }

    fn probe_url(&self) -> String {
        format!("{}/_routecodex/health/cooldown-pool/probe", self.base)
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        if let Some(previous) = self.previous_home.take() {
            env::set_var("HOME", previous);
        } else {
            env::remove_var("HOME");
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}

async fn post_json(client: &reqwest::Client, url: String, body: Value) -> (u16, Value) {
    let response = client.post(url).json(&body).send().await.unwrap();
    let status = response.status().as_u16();
    let value = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, value)
}

/// Admin mutating endpoints require the provisioned admin token.
async fn post_json_admin(
    client: &reqwest::Client,
    url: String,
    token: &str,
    body: Value,
) -> (u16, Value) {
    let response = client
        .post(url)
        .header("x-routecodex-admin-token", token)
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    let value = response.json::<Value>().await.unwrap_or(Value::Null);
    (status, value)
}

async fn pool_entries(client: &reqwest::Client, url: String) -> Vec<Value> {
    let response = client.get(url).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let body = response.json::<Value>().await.unwrap();
    body["entries"].as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn manual_add_is_visible_in_the_listener_cooldown_pool() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("add-visible").await;
    let client = reqwest::Client::new();

    let (status, body) = post_json(
        &client,
        managed.add_url(),
        json!({
            "provider_id": "test",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
            "duration_ms": 60_000,
        }),
    )
    .await;
    assert_eq!(status, 200, "valid manual add must succeed: {body}");
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["applied"], json!("probe"));
    assert!(
        body["until_ms"].as_u64().is_some(),
        "until_ms must be reported"
    );

    let entries = pool_entries(&client, managed.pool_url()).await;
    let entry = entries
        .iter()
        .find(|entry| entry["provider_id"] == json!("test"))
        .expect("manual add must be projected by the listener pool");
    assert_eq!(entry["kind"], json!("probe"));
    assert_eq!(entry["interface_id"], json!("default"));
    assert_eq!(entry["model_id"], json!("test"));

    managed.finish().await;
}

/// Ten real recoverable failures commit the one-hour cooldown for only the
/// exact identity. A failed early probe changes cadence but does not shorten
/// the committed minimum; only a matching 2xx probe after expiry restores it.
#[tokio::test]
async fn recoverable_failure_reaches_tenth_and_business_trial_restores_it() {
    let _guard = TEST_LOCK.lock().await;
    std::env::set_var("V3_COOLDOWN_MANUAL_TEST_KEY", "controlled-secret");
    std::env::set_var(
        "V3_COOLDOWN_MANUAL_SIBLING_KEY",
        "controlled-sibling-secret",
    );

    // Controlled loopback upstream first so the config can point at it.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = listener.local_addr().unwrap().port();
    let upstream = Arc::new(ZeroUpstream::default());
    let (shutdown, stopped) = oneshot::channel::<()>();
    let app =
        Router::new()
            .route("/v1/responses", post(zero_provider))
            .route(
                "/fallback/v1/responses",
                post(|Json(body): Json<Value>| async move {
                    zero_ok(body["input"].as_str().unwrap_or(""))
                }),
            )
            .with_state(upstream.clone());
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let clock = Arc::new(ObservationClock(AtomicU64::new(now)));
    let managed = Managed::start_source_with_clock(
        "zero-score",
        false,
        |port| zero_config(port, upstream_port),
        Some(clock.clone()),
    )
    .await;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .no_proxy()
        .build()
        .unwrap();
    let base = managed.base.clone();

    for index in 0..5 {
        let marker = format!("zero:fail-{index}");
        zero_success(&client, &base, "test", &marker).await;
        zero_receipt(
            &upstream,
            &marker,
            Some("test"),
            Some("Bearer controlled-secret"),
        )
        .await;
        if index < 4 {
            assert!(
                !zero_is_cooled(&client, &base).await,
                "recoverable failure {} must remain below the fifth-failure threshold",
                index + 1
            );
        }
    }
    timeout(Duration::from_secs(4), async {
        loop {
            if zero_is_cooled(&client, &base).await {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fifth recoverable failure must commit stage 1 cooldown");
    let stage1_entries = pool_entries(&client, managed.pool_url()).await;
    let stage1_exact = stage1_entries
        .iter()
        .find(|entry| {
            entry["provider_id"] == json!("test")
                && entry["auth_alias"] == json!("key")
                && entry["model_id"] == json!("test")
        })
        .expect("stage 1 cooldown entry");
    assert_eq!(stage1_exact["until_ms"].as_u64(), Some(now + 1_800_000));

    // Expire Stage 1 and trigger five more failures to enter Stage 2 (1h exclusive business trial).
    let stage2_now = now + 1_800_000;
    clock.0.store(stage2_now, Ordering::SeqCst);
    for index in 0..5 {
        let marker = format!("zero:fail-stage2-{index}");
        zero_success(&client, &base, "test", &marker).await;
        zero_receipt(
            &upstream,
            &marker,
            Some("test"),
            Some("Bearer controlled-secret"),
        )
        .await;
    }
    timeout(Duration::from_secs(4), async {
        loop {
            let entries = pool_entries(&client, managed.pool_url()).await;
            if entries.iter().any(|entry| {
                entry["provider_id"] == json!("test")
                    && entry["until_ms"]
                        .as_u64()
                        .is_some_and(|u| u > now + 1_800_000)
            }) {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the fifth stage-2 recoverable failure must commit its one-hour cooldown");
    assert!(
        zero_is_cooled(&client, &base).await,
        "five stage-2 503 responses must cool the exact identity while fallback succeeds"
    );
    let entries = pool_entries(&client, managed.pool_url()).await;
    let exact = entries
        .iter()
        .find(|entry| {
            entry["provider_id"] == json!("test")
                && entry["auth_alias"] == json!("key")
                && entry["model_id"] == json!("test")
        })
        .expect("the exact identity must be represented in the cooldown pool");
    let initial_deadline = exact["until_ms"]
        .as_u64()
        .expect("the committed cooldown must have a deadline");
    assert_eq!(initial_deadline, stage2_now + 3_600_000);

    // The cooldown is bound to the exact identity; siblings stay out of the pool.
    let entries = pool_entries(&client, format!("{base}/_routecodex/health/cooldown-pool")).await;
    let exact = entries
        .iter()
        .find(|entry| {
            entry["provider_id"] == json!("test")
                && entry["auth_alias"] == json!("key")
                && entry["model_id"] == json!("test")
        })
        .unwrap_or_else(|| {
            panic!("the exact provider/key/model identity must be cooled: {entries:?}")
        });
    let interface_id = exact["interface_id"]
        .as_str()
        .unwrap_or("default")
        .to_string();
    assert!(
        !entries
            .iter()
            .any(|entry| entry["model_id"] == json!("sibling")),
        "the sibling model must not be cooled: {entries:?}"
    );
    assert!(
        !entries
            .iter()
            .any(|entry| entry["provider_id"] == json!("independent")),
        "the sibling provider must not be cooled: {entries:?}"
    );
    assert!(
        !entries.iter().any(|entry| entry["auth_alias"] == "sibling"),
        "the untried sibling key must not be cooled: {entries:?}"
    );

    // The cooled identity receives no further business attempt.
    let blocked = "zero:blocked";
    zero_success(&client, &base, "test", blocked).await;
    assert!(
        !upstream.business.lock().await.contains_key(blocked),
        "the cooled identity must not receive another business attempt"
    );

    // Siblings still answer while the exact identity is cooled.
    zero_success(&client, &base, "test.sibling", "zero:sibling-model").await;
    zero_receipt(&upstream, "zero:sibling-model", Some("sibling"), None).await;
    zero_success(&client, &base, "independent.test", "zero:sibling-provider").await;
    zero_receipt(
        &upstream,
        "zero:sibling-provider",
        Some("independent-wire"),
        Some("Bearer controlled-secret"),
    )
    .await;
    zero_success_with_tools(&client, &base, "zero:sibling-key").await;
    zero_receipt(
        &upstream,
        "zero:sibling-key",
        Some("test"),
        Some("Bearer controlled-sibling-secret"),
    )
    .await;

    let entries = pool_entries(&client, format!("{base}/_routecodex/health/cooldown-pool")).await;
    assert_eq!(
        entries.len(),
        1,
        "successful siblings must not add cooldowns"
    );
    assert_eq!(entries[0]["model_id"], json!("test"));
    assert_eq!(entries[0]["auth_alias"], json!("key"));

    // Scheduling the next trial never sends an upstream request or overrides the minimum.
    let probes_before = *upstream.probes.lock().await;
    let (status, body) = post_json(
        &client,
        managed.probe_url(),
        json!({
            "provider_id": "test",
            "interface_id": interface_id,
            "auth_alias": "key",
            "model_id": "test",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "operator trial action must be accepted: {body}"
    );
    assert_eq!(
        body["scheduled"],
        json!(true),
        "the committed cooldown must accept a trial action: {body}"
    );

    clock.0.store(stage2_now + 60_000, Ordering::SeqCst);
    zero_success(&client, &base, "test", "zero:before-minimum").await;
    assert!(!upstream
        .business
        .lock()
        .await
        .contains_key("zero:before-minimum"));
    assert_eq!(*upstream.probes.lock().await, probes_before);
    assert!(
        zero_is_cooled(&client, &base).await,
        "an early trial action must preserve the committed cooldown"
    );
    assert_eq!(
        pool_entries(&client, managed.pool_url())
            .await
            .iter()
            .find(|entry| entry["provider_id"] == json!("test"))
            .and_then(|entry| entry["until_ms"].as_u64()),
        Some(initial_deadline),
        "a trial action must not shorten the committed deadline"
    );

    // The first real request after the minimum verifies recovery.
    clock.0.store(initial_deadline + 1, Ordering::SeqCst);
    zero_success(&client, &base, "test", "zero:recovered").await;
    zero_receipt(
        &upstream,
        "zero:recovered",
        Some("test"),
        Some("Bearer controlled-secret"),
    )
    .await;
    assert!(!zero_is_cooled(&client, &base).await);
    assert_eq!(*upstream.probes.lock().await, probes_before);
    zero_success(&client, &base, "test.sibling", "zero:alive-after-recovery").await;
    zero_receipt(
        &upstream,
        "zero:alive-after-recovery",
        Some("sibling"),
        None,
    )
    .await;

    managed.finish().await;
    shutdown.send(()).unwrap();
    upstream_task.await.unwrap();
    std::env::remove_var("V3_COOLDOWN_MANUAL_TEST_KEY");
    std::env::remove_var("V3_COOLDOWN_MANUAL_SIBLING_KEY");
}

/// Controlled loopback upstream: probe traffic and business traffic are recorded
/// separately. A matching recovery probe must actually succeed before the
/// primary can return to routing; rescue probes cannot restore it early.
#[derive(Default)]
struct ZeroUpstream {
    business: Mutex<BTreeMap<String, ZeroBusinessReceipt>>,
    probes: Mutex<usize>,
    probe_ready: std::sync::atomic::AtomicBool,
    probe_delay_ms: AtomicU64,
    probe_requests: Mutex<Vec<(String, Value)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ZeroBusinessReceipt {
    authorizations: Vec<String>,
    model: Option<String>,
}

async fn zero_provider(
    State(state): State<Arc<ZeroUpstream>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response<Body> {
    // Only the fixed probe text identifies a recovery probe. Ordinary business
    // requests may also carry structured current-turn tool input.
    let probe = body.to_string().contains("ping; reply pong");
    if probe {
        *state.probes.lock().await += 1;
        state.probe_requests.lock().await.push((
            headers
                .get(axum::http::header::AUTHORIZATION)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string(),
            body,
        ));
        sleep(Duration::from_millis(
            state.probe_delay_ms.load(Ordering::SeqCst),
        ))
        .await;
        return if state.probe_ready.load(std::sync::atomic::Ordering::SeqCst) {
            zero_ok("pong")
        } else {
            zero_rejection()
        };
    }
    let marker = zero_business_marker(&body);
    let mut business = state.business.lock().await;
    let receipt = business
        .entry(marker.clone())
        .or_insert_with(|| ZeroBusinessReceipt {
            authorizations: Vec::new(),
            model: body
                .get("model")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    receipt.authorizations.push(
        headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string(),
    );
    if marker.starts_with("zero:fail-") {
        return zero_rejection();
    }
    zero_ok(&marker)
}

fn zero_business_marker(body: &Value) -> String {
    if let Some(marker) = body["input"].as_str() {
        return marker.to_string();
    }
    body["input"]
        .as_array()
        .and_then(|items| {
            items.iter().rev().find_map(|item| {
                item.get("content")?
                    .as_array()?
                    .iter()
                    .rev()
                    .find_map(|part| {
                        part.get("text")
                            .and_then(Value::as_str)
                            .filter(|text| text.starts_with("zero:"))
                            .map(str::to_string)
                    })
            })
        })
        .unwrap_or_default()
}

fn zero_rejection() -> Response<Body> {
    Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"error":{"type":"server_error","code":"server_error","message":"controlled 503"}})
                    .to_string(),
            ))
            .unwrap()
}

fn zero_ok(text: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"id":"resp-zero","object":"response","status":"completed",
            "output":[{"type":"message","id":"msg-zero","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":text,"annotations":[]}]}]})
            .to_string(),
        ))
        .unwrap()
}

async fn zero_success(client: &reqwest::Client, base: &str, model: &str, marker: &str) {
    let response = timeout(
        Duration::from_secs(5),
        client
            .post(format!("{base}/v1/responses"))
            .json(&json!({"model":model,"input":marker,"stream":false}))
            .send(),
    )
    .await
    .expect("a healthy provider must answer promptly")
    .expect("a healthy provider must actually answer the next request");
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(
        body.contains(marker),
        "must return the real successful provider payload: {body}"
    );
    assert!(
        !body.contains("\"error\""),
        "the client must not receive an error envelope: {body}"
    );
}

async fn zero_success_with_tools(client: &reqwest::Client, base: &str, marker: &str) {
    // Keep this name outside the classifier's search/thinking/coding keywords.
    // Only an "other" tool continuation selects the declared tools pool.
    let input = json!([
        {
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": marker}]
        },
        {
            "type": "function_call",
            "name": "controlled_tool",
            "call_id": "call-zero-sibling-key",
            "arguments": "{}"
        },
        {
            "type": "function_call_output",
            "call_id": "call-zero-sibling-key",
            "output": "ok"
        }
    ]);
    let response = timeout(
        Duration::from_secs(5),
        client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "test",
                "input": input,
                "tools": [{
                    "type": "function",
                    "name": "controlled_tool",
                    "parameters": {"type": "object"}
                }],
                "stream": false
            }))
            .send(),
    )
    .await
    .expect("the sibling key must answer promptly")
    .expect("the sibling key must actually answer");
    assert_eq!(response.status(), 200);
    let body = response.text().await.unwrap();
    assert!(
        body.contains(marker),
        "must return the real successful provider payload: {body}"
    );
}

async fn zero_receipt(
    upstream: &Arc<ZeroUpstream>,
    marker: &str,
    expected_model: Option<&str>,
    expected_authorization: Option<&str>,
) {
    let receipt = upstream.business.lock().await.get(marker).cloned();
    let receipt = receipt.unwrap_or(ZeroBusinessReceipt {
        authorizations: Vec::new(),
        model: None,
    });
    assert_eq!(
        receipt.authorizations.len(),
        1,
        "{marker}: must reach the controlled upstream exactly once: {receipt:?}"
    );
    if let Some(expected_model) = expected_model {
        assert_eq!(
            receipt.model.as_deref(),
            Some(expected_model),
            "{marker}: wrong provider wire model"
        );
    }
    if let Some(expected_authorization) = expected_authorization {
        assert_eq!(
            receipt
                .authorizations
                .iter()
                .filter(|authorization| authorization.as_str() == expected_authorization)
                .count(),
            1,
            "{marker}: wrong provider auth key"
        );
    }
}

async fn zero_is_cooled(client: &reqwest::Client, base: &str) -> bool {
    pool_entries(client, format!("{base}/_routecodex/health/cooldown-pool"))
        .await
        .iter()
        .any(|entry| {
            entry["provider_id"] == json!("test")
                && entry["auth_alias"] == json!("key")
                && entry["model_id"] == json!("test")
        })
}

fn zero_config(server_port: u16, upstream_port: u16) -> String {
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("main");
    format!(
        r#"
version = 3

[error]
provider_error_default_path = [
  {{ step = "wait_retry", retry_mode = "reselect_before_client_projection", max_attempts = 1, backoff_ms = 0 }},
  {{ step = "cooldown", scope = "provider_model", duration_ms = 5000, provider_global_failure = false }},
  {{ step = "project", reason_code = "provider_failure" }},
]

[servers.main]
bind = "127.0.0.1"
port = {server_port}
routing_group = "default"
endpoints = ["responses"]

[providers.test]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_COOLDOWN_MANUAL_TEST_KEY" }}, {{ alias = "sibling", env = "V3_COOLDOWN_MANUAL_SIBLING_KEY" }}] }}
[providers.test.models.test]
[providers.test.models.sibling]

[providers.independent]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_COOLDOWN_MANUAL_TEST_KEY" }}] }}
[providers.independent.models.test]
wire_name = "independent-wire"

[providers.fallback]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/fallback/v1"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "key", env = "V3_COOLDOWN_MANUAL_TEST_KEY" }}] }}
[providers.fallback.models.test]

[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 100 }},
  {{ kind = "provider_model", provider = "fallback", model = "test", key = "key", priority = 99 }}
]
[route_groups.default.pools.tools]
match = {{ entry_protocol = "responses", required_capabilities = ["tools"], precedence = 10 }}
targets = [{{ kind = "provider_model", provider = "test", model = "test", key = "sibling", priority = 100 }}]

{declaration}
{execution}
"#
    )
}

#[tokio::test]
async fn manual_actions_keep_named_interface_identity_isolated() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("interface-isolation").await;
    let client = reqwest::Client::new();

    for interface_id in ["chat", "default"] {
        let (status, body) = post_json(
            &client,
            managed.add_url(),
            json!({
                "provider_id": "test",
                "interface_id": interface_id,
                "auth_alias": "key",
                "model_id": "test",
                "kind": "probe",
                "duration_ms": 60_000,
            }),
        )
        .await;
        assert_eq!(status, 200, "manual add must succeed: {body}");
    }

    let entries = pool_entries(&client, managed.pool_url()).await;
    for interface_id in ["chat", "default"] {
        assert!(
            entries.iter().any(|entry| {
                entry["provider_id"] == json!("test")
                    && entry["interface_id"] == json!(interface_id)
                    && entry["kind"] == json!("probe")
            }),
            "the pool must preserve the {interface_id} interface identity: {entries:?}"
        );
    }

    let (status, body) = post_json(
        &client,
        managed.probe_url(),
        json!({
            "provider_id": "test",
            "interface_id": "chat",
            "auth_alias": "key",
            "model_id": "test",
        }),
    )
    .await;
    assert_eq!(status, 200, "named-interface probe must succeed: {body}");
    assert_eq!(body["scheduled"], json!(true));

    let (status, body) = post_json(
        &client,
        managed.pool_url(),
        json!({
            "provider_id": "test",
            "interface_id": "chat",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
        }),
    )
    .await;
    assert_eq!(status, 200, "named-interface removal must succeed: {body}");
    assert_eq!(body["removed"], json!(true));

    let entries = pool_entries(&client, managed.pool_url()).await;
    assert!(
        entries
            .iter()
            .all(|entry| entry["interface_id"] != json!("chat")),
        "removing chat must not leave a chat entry: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["interface_id"] == json!("default")),
        "removing chat must not affect the default sibling: {entries:?}"
    );

    managed.finish().await;
}

#[tokio::test]
async fn manual_add_rejects_session_kind_and_out_of_range_duration() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("add-rejects").await;
    let client = reqwest::Client::new();

    let (status, body) = post_json(
        &client,
        managed.add_url(),
        json!({
            "provider_id": "test",
            "auth_alias": "key",
            "kind": "session",
            "duration_ms": 60_000,
        }),
    )
    .await;
    assert_eq!(status, 400, "session is not a manual kind: {body}");

    for duration_ms in [0_u64, 24 * 60 * 60 * 1000 + 1] {
        let (status, body) = post_json(
            &client,
            managed.add_url(),
            json!({
                "provider_id": "test",
                "auth_alias": "key",
                "model_id": "test",
                "kind": "probe",
                "duration_ms": duration_ms,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "duration {duration_ms} must be rejected: {body}"
        );
    }

    // A rejected add must not have written anything.
    let entries = pool_entries(&client, managed.pool_url()).await;
    assert!(
        entries
            .iter()
            .all(|entry| entry["provider_id"] != json!("test")),
        "rejected manual adds must not create entries: {entries:?}"
    );

    managed.finish().await;
}

#[tokio::test]
async fn manual_probe_reports_scheduled_false_without_probe_state() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("probe-noop").await;
    let client = reqwest::Client::new();

    let (status, body) = post_json(
        &client,
        managed.probe_url(),
        json!({ "provider_id": "test", "auth_alias": "key", "model_id": "test" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "an identity without probe state is a no-op: {body}"
    );
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["scheduled"], json!(false));

    managed.finish().await;
}

#[tokio::test]
async fn manual_probe_schedules_an_existing_probe() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("probe-scheduled").await;
    let client = reqwest::Client::new();

    // Seed real probe state through the public add endpoint.
    let (status, body) = post_json(
        &client,
        managed.add_url(),
        json!({
            "provider_id": "test",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
            "duration_ms": 600_000,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "seeding manual probe state must succeed: {body}"
    );

    let (status, body) = post_json(
        &client,
        managed.probe_url(),
        json!({ "provider_id": "test", "auth_alias": "key", "model_id": "test" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "probing an existing entry must succeed: {body}"
    );
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["scheduled"], json!(true));

    managed.finish().await;
}

#[tokio::test]
async fn manual_probe_rejects_blank_provider() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start("probe-blank").await;
    let client = reqwest::Client::new();

    let (status, body) = post_json(
        &client,
        managed.probe_url(),
        json!({ "provider_id": "   " }),
    )
    .await;
    assert_eq!(status, 400, "blank provider_id is a bad request: {body}");

    managed.finish().await;
}

/// Real cross-crate forward: admin proxy -> loopback listener -> store.
///
/// This is the only test that proves the browser-facing admin routes actually
/// reach a listener. It asserts the listener body comes back through the proxy
/// and that the listener's own pool reflects the admin-injected state, then
/// proves the pre-existing release route end-to-end on the same entry.
#[tokio::test]
async fn admin_proxy_forwards_manual_cooldown_actions_to_the_listener() {
    let _guard = TEST_LOCK.lock().await;
    let managed = Managed::start_admin("admin-forward").await;
    let client = reqwest::Client::new();
    let admin_base = managed
        .admin_base
        .clone()
        .expect("admin listener must be enabled for this test");
    let port = managed.listener_port;
    let token = fs::read_to_string(managed.home.join("state").join("admin-token"))
        .expect("admin token is provisioned under <config_dir>/state/admin-token")
        .trim()
        .to_string();

    // 1. Manual add through the admin proxy.
    let (status, body) = post_json_admin(
        &client,
        format!("{admin_base}/api/observability/cooldown-pool/add"),
        &token,
        json!({
            "port": port,
            "provider_id": "test",
            "interface_id": "chat",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
            "duration_ms": 600_000,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "admin add must forward to the listener: {body}"
    );
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["applied"], json!("probe"));
    assert!(
        body["until_ms"].as_u64().is_some(),
        "the listener's until_ms must survive the proxy: {body}"
    );

    // The listener really holds it.
    let entries = pool_entries(&client, managed.pool_url()).await;
    assert!(
        entries.iter().any(|entry| {
            entry["provider_id"] == json!("test")
                && entry["interface_id"] == json!("chat")
                && entry["kind"] == json!("probe")
        }),
        "listener must hold the admin-injected cooldown: {entries:?}"
    );

    // 2. Manual probe through the admin proxy.
    let (status, body) = post_json_admin(
        &client,
        format!("{admin_base}/api/observability/cooldown-pool/probe"),
        &token,
        json!({
            "port": port,
            "provider_id": "test",
            "interface_id": "chat",
            "auth_alias": "key",
            "model_id": "test",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "admin probe must forward to the listener: {body}"
    );
    assert_eq!(body["scheduled"], json!(true));

    // 3. Manual release through the admin proxy (pre-existing route, now proven end-to-end).
    let (status, body) = post_json_admin(
        &client,
        format!("{admin_base}/api/observability/cooldown-pool"),
        &token,
        json!({
            "port": port,
            "provider_id": "test",
            "interface_id": "chat",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "admin release must forward to the listener: {body}"
    );
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["removed"], json!(true));

    let entries = pool_entries(&client, managed.pool_url()).await;
    assert!(
        entries
            .iter()
            .all(|entry| entry["provider_id"] != json!("test")),
        "released entry must disappear from the listener: {entries:?}"
    );

    // 4. Admin still refuses an invalid request before any forward.
    let (status, _) = post_json_admin(
        &client,
        format!("{admin_base}/api/observability/cooldown-pool/add"),
        &token,
        json!({
            "port": port,
            "provider_id": "test",
            "kind": "session",
            "duration_ms": 1_000,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "session kind must be refused by the admin proxy"
    );

    // 5. The 24 h bound is owned by the listener, so the admin does not restate
    // it. The listener's 400 must therefore survive the proxy as a 400: if the
    // proxy relabelled it BAD_GATEWAY it would report the operator's own input
    // mistake as a listener fault.
    let (status, body) = post_json_admin(
        &client,
        format!("{admin_base}/api/observability/cooldown-pool/add"),
        &token,
        json!({
            "port": port,
            "provider_id": "test",
            "auth_alias": "key",
            "model_id": "test",
            "kind": "probe",
            "duration_ms": 24 * 60 * 60 * 1000 + 1,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "the listener's out-of-range 400 must pass through the proxy, not become 502: {body}"
    );

    managed.finish().await;
}

#[tokio::test]
async fn admin_paid_diagnostic_preserves_consent_identity_observation_and_cadence() {
    let _guard = TEST_LOCK.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = listener.local_addr().unwrap().port();
    let upstream = Arc::new(ZeroUpstream::default());
    let app = Router::new()
        .route("/v1/responses", post(zero_provider))
        .with_state(upstream.clone());
    let (shutdown, stopped) = oneshot::channel::<()>();
    let upstream_task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
            .unwrap();
    });
    let sibling_port = free_port();
    let managed = Managed::start_source("admin-diagnostic", true, |port| {
        format!(
            "{}\n[servers.sibling]\nbind = \"127.0.0.1\"\nport = {sibling_port}\nrouting_group = \"default\"\nendpoints = [\"responses\"]\n",
            config_source(port).replace("http://127.0.0.1:9/v1", &format!("http://127.0.0.1:{upstream_port}/v1"))
        )
    }).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let admin_base = managed.admin_base.as_ref().unwrap();
    let token = fs::read_to_string(managed.home.join("state/admin-token")).unwrap();
    let probe_url = format!("{admin_base}/api/observability/cooldown-pool/probe");
    let identity = json!({"port": managed.listener_port, "provider_id": "test", "interface_id": "default", "auth_alias": "key", "model_id": "test"});
    for port in [managed.listener_port, sibling_port] {
        let mut add = identity.clone();
        add["port"] = json!(port);
        add["kind"] = json!("probe");
        add["duration_ms"] = json!(600_000);
        let (status, body) = post_json_admin(
            &client,
            format!("{admin_base}/api/observability/cooldown-pool/add"),
            token.trim(),
            add,
        )
        .await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, body) =
        post_json_admin(&client, probe_url.clone(), token.trim(), identity.clone()).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["scheduled"], true);
    assert_eq!(
        *upstream.probes.lock().await,
        0,
        "free action sends nothing"
    );
    let snapshot = |mut entries: Vec<Value>| {
        for entry in &mut entries {
            entry.as_object_mut().unwrap().remove("remaining_ms");
        }
        entries
    };
    let before = snapshot(pool_entries(&client, managed.pool_url()).await);
    let sibling_url = format!("http://127.0.0.1:{sibling_port}/_routecodex/health/cooldown-pool");
    let sibling_before = snapshot(pool_entries(&client, sibling_url.clone()).await);
    let mut paid = identity.clone();
    paid["allow_paid_diagnostic"] = json!(true);
    let mut unconfigured = paid.clone();
    unconfigured["port"] = json!(upstream_port);
    let (status, _) = post_json_admin(&client, probe_url.clone(), token.trim(), unconfigured).await;
    assert_eq!(
        status, 400,
        "an unconfigured listener cannot receive a paid action"
    );
    assert_eq!(*upstream.probes.lock().await, 0);
    for (ready, expected) in [(true, "succeeded"), (false, "failed")] {
        upstream.probe_ready.store(ready, Ordering::SeqCst);
        // A listener-owned diagnostic may legitimately outlast the Admin's
        // ordinary two-second action timeout. Preserve its actual outcome.
        upstream
            .probe_delay_ms
            .store(if ready { 2_100 } else { 0 }, Ordering::SeqCst);
        let sends = *upstream.probes.lock().await;
        let (status, body) =
            post_json_admin(&client, probe_url.clone(), token.trim(), paid.clone()).await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(
            body["diagnostic"]["status"], expected,
            "Admin must preserve the observed result: {body}"
        );
        assert_eq!(body["scheduled"], false);
        if !ready {
            assert_eq!(body["diagnostic"]["http_status"], 503);
        }
        for field in ["provider_id", "interface_id", "auth_alias", "model_id"] {
            assert_eq!(body[field], identity[field]);
        }
        assert_eq!(*upstream.probes.lock().await, sends + 1);
        assert_eq!(
            snapshot(pool_entries(&client, managed.pool_url()).await),
            before,
            "diagnostic cannot change the owning listener cadence"
        );
        assert_eq!(
            snapshot(pool_entries(&client, sibling_url.clone()).await),
            sibling_before,
            "diagnostic cannot change another listener"
        );
    }
    assert!(upstream.business.lock().await.is_empty());
    let receipts = upstream.probe_requests.lock().await;
    assert_eq!(receipts.len(), 2);
    for (authorization, wire) in receipts.iter() {
        assert_eq!(authorization, "Bearer controlled-secret");
        assert_eq!(wire["model"], "test");
    }
    drop(receipts);
    let owned_ports = [
        managed.listener_port,
        sibling_port,
        managed
            .handle
            .as_ref()
            .unwrap()
            .listeners
            .iter()
            .find(|listener| listener.server_id == "admin_webui")
            .unwrap()
            .addr
            .port(),
    ];
    managed.finish().await;
    shutdown.send(()).unwrap();
    upstream_task.await.unwrap();
    for port in owned_ports.into_iter().chain([upstream_port]) {
        assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_ok());
    }
}
