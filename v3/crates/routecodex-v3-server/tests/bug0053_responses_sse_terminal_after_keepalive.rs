//! Public-entry regression for canonical issue `0053`.
//!
//! The controlled upstream holds the attempt long enough for the client SSE
//! keepalive to fire, then answers HTTP 200 with a provider SSE error
//! (`event: error`, `rate_limit_error`) while no other candidate exists.
//!
//! - `bug0053_client_never_sees_a_silent_eof_after_keepalive`: with a keepalive
//!   already written, the client must observe exactly one protocol-native
//!   neutral `server_error` event and clean EOF, never a raw provider error or
//!   a truncated read. Without a committed SSE head the connection aborts
//!   without any HTTP response.
//! - `bug0053_terminal_preserves_rate_limit_category`: the single terminal row
//!   must keep the rate-limit category instead of degrading it to
//!   `network_error`, and must keep the typed upstream code.
//!
//! Command:
//! `CARGO_NET_OFFLINE=true cargo test --locked -p routecodex-v3-server
//!  --test bug0053_responses_sse_terminal_after_keepalive -- --nocapture
//!  --test-threads=1`

use axum::{body::Body, http::StatusCode, response::Response, routing::post, Router};
use routecodex_v3_config::{
    apply_v3_config_environment_overrides, compile_v3_config_05_manifest,
    parse_v3_config_02_authoring,
};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};

#[path = "support/fa22072_test_home.rs"]
mod fa22072_test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static TEST_LOCK: fa22072_test_home::ServerTestLock = fa22072_test_home::ServerTestLock::new();

const AUTH_ENV: &str = "ISSUE_BUG0053_KEY";
const CLIENT_MODEL: &str = "bug0053-client";
const WIRE_MODEL: &str = "bug0053-wire";
const KEEPALIVE_ENV: &str = "ROUTECODEX_HTTP_SSE_KEEPALIVE_MS";
const KEEPALIVE_MS: &str = "50";

struct TestEnv {
    previous_keepalive: Option<std::ffi::OsString>,
    previous_auth: Option<std::ffi::OsString>,
}

impl TestEnv {
    fn install() -> Self {
        let previous_keepalive = std::env::var_os(KEEPALIVE_ENV);
        let previous_auth = std::env::var_os(AUTH_ENV);
        std::env::set_var(KEEPALIVE_ENV, KEEPALIVE_MS);
        std::env::set_var(AUTH_ENV, "bug0053-controlled-key");
        Self {
            previous_keepalive,
            previous_auth,
        }
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        match self.previous_keepalive.take() {
            Some(value) => std::env::set_var(KEEPALIVE_ENV, value),
            None => std::env::remove_var(KEEPALIVE_ENV),
        }
        match self.previous_auth.take() {
            Some(value) => std::env::set_var(AUTH_ENV, value),
            None => std::env::remove_var(AUTH_ENV),
        }
    }
}

fn manifest(
    server_port: u16,
    upstream_port: u16,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let source = format!(
        r#"
version = 3
{declaration}
[servers.bug0053]
bind = "127.0.0.1"
port = {server_port}
routing_group = "bug0053"
endpoints = ["responses"]
{execution}
[providers.bug0053]
type = "responses"
base_url = "http://127.0.0.1:{upstream_port}/v1"
default_model = "{wire_model}"
auth = {{ type = "api_key", entries = [{{ alias = "a", env = "{auth_env}" }}] }}
health = {{ enabled = false }}
responses = {{ process = "direct", streaming = "always" }}
[providers.bug0053.models."{wire_model}"]
wire_name = "{wire_model}"
aliases = ["{client_model}"]
supports_streaming = true
capabilities = ["text"]
[route_groups.bug0053.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "bug0053", model = "{wire_model}", key = "a", priority = 1 }}]
[debug]
log_console = true
snapshots = true
"#,
        declaration = hub_v1_fixture::hub_v1_test_declaration(),
        execution = hub_v1_fixture::hub_v1_server_execution("bug0053"),
        wire_model = WIRE_MODEL,
        client_model = CLIENT_MODEL,
        auth_env = AUTH_ENV,
    );
    let mut manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    let mut admin_webui = None;
    apply_v3_config_environment_overrides(&mut manifest, &mut admin_webui).unwrap();
    manifest
}

fn request_records_path(home: &std::path::Path, port: u16) -> PathBuf {
    home.join(".rcc")
        .join("logs")
        .join(format!("server-v3-{port}.request-records.jsonl"))
}

fn read_rows_strict(path: &std::path::Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap_or_else(|error| panic!("invalid request-record line: {error}: {line}"))
        })
        .map(|line| {
            line.get("row")
                .cloned()
                .unwrap_or_else(|| panic!("request-record line has no row: {line}"))
        })
        .collect()
}

fn is_terminal(row: &Value) -> bool {
    matches!(
        row["event_type"].as_str(),
        Some("request.completed" | "request.failed" | "request.cancelled")
    )
}

struct ClientCapture {
    status: Option<StatusCode>,
    bytes: Vec<u8>,
    transport_error: Option<String>,
    clean_eof: bool,
}

impl ClientCapture {
    fn body_lossy(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    fn diagnostic(&self) -> String {
        format!(
            "status={:?} bytes={} body={:?} transport_error={:?} clean_eof={}",
            self.status,
            self.bytes.len(),
            self.body_lossy(),
            self.transport_error,
            self.clean_eof
        )
    }
}

async fn replay_after_keepalive(gateway: bool) -> (StatusCode, ClientCapture, Value) {
    replay_direct(gateway, true, true, None).await
}

async fn replay_direct(
    gateway: bool,
    stream: bool,
    committed: bool,
    upstream_id: Option<&'static str>,
) -> (StatusCode, ClientCapture, Value) {
    let (home_guard, _lock) = TEST_LOCK.lock().await;
    let home = std::env::var("HOME").map(PathBuf::from).unwrap();
    let _env = TestEnv::install();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    if !committed {
        std::env::set_var(KEEPALIVE_ENV, "30000");
    }
    let app = Router::new().route(
        "/v1/responses",
        post(move || async move {
            if committed {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            let mut head = Response::builder().status(StatusCode::OK);
            if let Some(id) = upstream_id {
                head = head.header("x-request-id", id);
            }
            head.header("content-type", "text/event-stream")
                .body(Body::from(if gateway {
                    "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"code\":\"gateway_concurrency_limit\",\"message\":\"slow down\"}}\n\n"
                } else {
                    "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"slow down\"}}\n\n"
                }))
                .unwrap()
        }),
    );
    let upstream = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let server_port = test_ports::free_port();
    let handle = spawn_v3_server_aggregate(manifest(server_port, port))
        .await
        .unwrap();
    let send = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(45))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .header("x-request-id", "local-demo-53")
        .json(&json!({"model": CLIENT_MODEL, "input": "test", "stream": stream}))
        .send()
        .await;
    let (status, mut bytes, mut transport_error, mut clean_eof) = match send {
        Ok(mut response) => {
            let status = response.status();
            let mut bytes = Vec::new();
            let mut transport_error = None;
            let mut clean_eof = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
                    Ok(None) => {
                        clean_eof = true;
                        break;
                    }
                    Err(error) => {
                        transport_error = Some(error.to_string());
                        break;
                    }
                }
            }
            (Some(status), bytes, transport_error, clean_eof)
        }
        Err(error) => (None, Vec::new(), Some(error.to_string()), false),
    };
    if !stream {
        // Non-streaming model entries abort before writing any response head.
        assert!(
            status.is_none(),
            "non-streaming failure must not return an HTTP status: {}",
            ClientCapture {
                status,
                bytes: bytes.clone(),
                transport_error: transport_error.clone(),
                clean_eof,
            }
            .diagnostic()
        );
        bytes.clear();
        transport_error.get_or_insert_with(|| "connection aborted".to_string());
        clean_eof = false;
    }
    let capture = ClientCapture {
        status,
        bytes,
        transport_error,
        clean_eof,
    };
    eprintln!("[bug0053] client {}", capture.diagnostic());
    assert!(handle.shutdown().await.is_empty());
    upstream.abort();
    let rows = read_rows_strict(&request_records_path(&home, server_port));
    let terminals = rows
        .iter()
        .filter(|row| is_terminal(row))
        .collect::<Vec<_>>();
    assert_eq!(
        terminals.len(),
        1,
        "one gateway SSE error must write exactly one terminal row: {rows:#?}"
    );
    assert_eq!(
        terminals[0]["event_type"], "request.failed",
        "a gateway SSE error is a failed terminal: {rows:#?}"
    );
    let started = rows
        .iter()
        .find(|row| row["event_type"] == "request.started")
        .unwrap();
    let key = started["request_key"].as_str().unwrap();
    assert!(!key.is_empty());
    assert_eq!(terminals[0]["request_key"], key);
    eprintln!(
        "[bug0053] key={key} failed={}",
        terminals[0]["meta"]["error_category"]
    );
    let meta = terminals[0]["meta"].clone();
    let source = &meta["observed_error"];
    eprintln!("stream={stream} committed={committed} sent={upstream_id:?} provider={} status={} kind={} code={} external_status={} upstream_request_id={:?} stage={}", meta["provider_id"], meta["provider_status"], source["external_error_kind"], source["external_error_code"], source["external_error_status"], source.get("upstream_request_id"), source["source_stage"]);
    assert_ne!(key.split_once(':').unwrap().1, "up-demo-53");
    drop(home_guard);
    if stream && committed {
        assert_eq!(status, Some(StatusCode::OK));
        assert!(
            capture.clean_eof && capture.transport_error.is_none(),
            "a committed SSE terminal must end with one generic error event and clean EOF: {}",
            capture.diagnostic()
        );
        terminal_event_after_keepalive(&capture);
    } else {
        assert!(status.is_none(), "{}", capture.diagnostic());
        assert!(capture.bytes.is_empty(), "{}", capture.diagnostic());
        assert!(
            capture.transport_error.is_some(),
            "{}",
            capture.diagnostic()
        );
    }
    (status.unwrap_or(StatusCode::OK), capture, meta)
}

fn terminal_event_after_keepalive(capture: &ClientCapture) -> Value {
    let body = capture.body_lossy();
    assert!(
        body.starts_with(": keepalive\n\n"),
        "the committed channel must frame before the runtime outcome: {}",
        capture.diagnostic()
    );
    let remainder = body.trim_start_matches(": keepalive\n\n").to_string();
    assert_eq!(
        remainder.matches("event: error\n").count(),
        1,
        "expected exactly one generic terminal event: {}",
        capture.diagnostic()
    );
    let json_text = remainder
        .strip_prefix("event: error\ndata: ")
        .unwrap_or_else(|| panic!("generic Responses event framing: {}", capture.diagnostic()))
        .strip_suffix("\n\n")
        .unwrap_or_else(|| {
            panic!(
                "generic Responses event terminator: {}",
                capture.diagnostic()
            )
        });
    let event: Value = serde_json::from_str(json_text).unwrap();
    assert_eq!(event["type"], "error");
    assert_eq!(event["code"], Value::Null);
    assert_eq!(event["message"], "upstream response unavailable");
    assert_eq!(
        event["error"],
        json!({"type": "server_error", "message": "upstream response unavailable"})
    );
    for forbidden in [
        "slow down",
        "rate_limit_error",
        "gateway_concurrency_limit",
        "up-demo-53",
        "provider",
    ] {
        assert!(
            !body.contains(forbidden),
            "provider evidence leaked {forbidden:?}: {}",
            capture.diagnostic()
        );
    }
    event
}

#[tokio::test]
async fn bug0053_client_never_sees_a_silent_eof_after_keepalive() {
    let (_, capture, meta) = replay_after_keepalive(false).await;
    terminal_event_after_keepalive(&capture);
    assert_eq!(meta["error_category"], "rate_limit_error");
    assert_eq!(
        meta["observed_error"]["external_error_code"],
        "rate_limit_error"
    );
}

#[tokio::test]
async fn bug0053_terminal_preserves_rate_limit_category() {
    let (_status, _capture, meta) = replay_after_keepalive(false).await;
    assert_eq!(
        meta["observed_error"]["external_error_code"], "rate_limit_error",
        "the typed source must keep the upstream rate-limit code: {meta:#?}"
    );
    assert_eq!(
        meta["error_category"], "rate_limit_error",
        "the terminal category must keep the rate-limit semantics instead of degrading to network_error: {meta:#?}"
    );
}

#[tokio::test]
async fn bug0053_gateway_concurrency_limit_after_keepalive() {
    let (_, capture, meta) = replay_after_keepalive(true).await;
    assert_eq!(meta["error_category"], "rate_limit_error", "{meta:#?}");
    assert_eq!(meta["provider_status"], 200);
    let code = "gateway_concurrency_limit";
    assert_eq!(meta["observed_error"]["external_error_code"], code);
    assert_eq!(
        meta["observed_error"]["action"],
        "terminal_default_floor_exhausted"
    );
    terminal_event_after_keepalive(&capture);
}

#[tokio::test]
async fn bug0053_gateway_three_exits() {
    for (stream, committed) in [(true, false), (true, true), (false, false)] {
        for id in [None, Some("up-demo-53")] {
            let (_, capture, meta) = replay_direct(true, stream, committed, id).await;
            if stream && committed {
                terminal_event_after_keepalive(&capture);
            } else {
                assert!(capture.status.is_none());
                assert!(capture.bytes.is_empty());
                assert!(capture.transport_error.is_some());
            }
            assert_eq!(meta["provider_status"], 200);
            assert_eq!(meta["error_category"], "rate_limit_error");
            let source = &meta["observed_error"];
            assert_eq!(source["external_error_code"], "gateway_concurrency_limit");
            assert_eq!(source["action"], "terminal_default_floor_exhausted");
            assert_eq!(
                source.get("upstream_request_id"),
                Some(&json!(id)),
                "stream={stream} committed={committed} sent={id:?}: {source:#?}"
            );
        }
    }
}

#[test]
fn bug0053_gateway_console_matches_failed_request() {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "bug0053_gateway_concurrency_limit_after_keepalive",
            "--nocapture",
        ])
        .output()
        .unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    let id = log
        .lines()
        .find_map(|line| line.strip_prefix("[bug0053] key="))
        .unwrap()
        .strip_suffix(" failed=\"rate_limit_error\"")
        .unwrap()
        .split_once(':')
        .unwrap()
        .1;
    let marker = format!("req={id} event=failed ");
    let mut failed = log.lines().filter(|line| line.contains(&marker));
    assert!(
        failed
            .next()
            .unwrap()
            .contains(" subcode=rate_limit_error "),
        "{log}"
    );
    assert!(failed.next().is_none(), "{log}");
    eprintln!("[bug0053] req={id} client=200 clean_eof=true console=ledger=rate_limit_error");
}
