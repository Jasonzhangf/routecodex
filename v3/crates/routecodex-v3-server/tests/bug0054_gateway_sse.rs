//! Public-entry regression for canonical issue `0054`.
//!
//! The controlled upstream answers HTTP 200 and then reports a failure inside
//! the SSE stream (`event: error`, `rate_limit_error`). Fixed-byte replay, no
//! real gateway:
//!
//! - `bug0054_client_receives_explicit_failure`: the client must never receive
//!   raw provider error evidence. An uncommitted SSE request aborts without an
//!   HTTP response head; a committed SSE request receives exactly one neutral
//!   protocol-native `server_error` event and clean EOF.
//! - `bug0054_terminal_preserves_rate_limit`: the `request.failed` terminal must
//!   keep the rate-limit signal in `error_category` instead of degrading it to
//!   `network_error`.
//! - `bug0054_truncated_upstream_is_not_rate_limit`: a truncated upstream read
//!   keeps its typed transport cause instead of collapsing into the generic
//!   `network_error` terminal category, and never projects the provider body.

use axum::{body::Body, http::StatusCode, response::Response, routing::post, Router};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::{path::PathBuf, time::Duration};
use tokio::time::sleep;

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

const C8BC12F_AUTH_ENV: &str = "ISSUE_C8BC12F_CHAT_KEY";
const C8BC12F_CLIENT_MODEL: &str = "c8bc12f-client";
const C8BC12F_WIRE_MODEL: &str = "c8bc12f-wire";

struct C8bc12fCleanupGuard {
    provider_tasks: Vec<tokio::task::AbortHandle>,
}

impl C8bc12fCleanupGuard {
    fn new(provider_tasks: Vec<tokio::task::AbortHandle>) -> Self {
        std::env::set_var(C8BC12F_AUTH_ENV, "c8bc12f-controlled-key");
        Self { provider_tasks }
    }
}

impl Drop for C8bc12fCleanupGuard {
    fn drop(&mut self) {
        for task in &self.provider_tasks {
            task.abort();
        }
        std::env::remove_var(C8BC12F_AUTH_ENV);
    }
}

fn c8bc12f_manifest_with_provider_count(
    server_port: u16,
    provider_a_port: u16,
    _provider_b_port: u16,
    _include_provider_b: bool,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let direct_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "direct", protocol_profile_owner = "v3.entry_protocol_registry_contract", implemented = true, forbidden_reentry_behavior = "Responses endpoint must not fall through to relay or pending runtime.", runtime_owner_symbol = "execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/kernel.rs" }"#;
    let relay_binding = r#"{ entry_protocol = "responses", endpoint_patterns = ["/v1/responses", "/v1/responses/compact"], execution_mode = "relay", protocol_profile_owner = "v3.hub_relay_runtime_closeout", implemented = true, forbidden_reentry_behavior = "Responses endpoint must enter Hub Relay runtime and must not fall through to Direct/P6 or pending runtime.", runtime_owner_symbol = "execute_v3_responses_relay_runtime_with_default_transport", runtime_owner_path = "v3/crates/routecodex-v3-runtime/src/hub_v1/responses_relay_runtime.rs" }"#;
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    assert!(
        declaration.contains(direct_binding),
        "fixture must expose the expected Responses Direct binding"
    );
    let declaration = declaration.replace(direct_binding, relay_binding);
    let execution = hub_v1_fixture::hub_v1_server_execution("c8bc12f");
    let source = format!(
        r#"
version = 3
{declaration}
[servers.c8bc12f]
bind = "127.0.0.1"
port = {server_port}
routing_group = "c8bc12f"
endpoints = ["responses"]
{execution}
[providers.c8bc12f_a]
type = "openai_chat"
base_url = "http://127.0.0.1:{provider_a_port}/v1"
default_model = "{wire_model}"
auth = {{ type = "api_key", entries = [{{ alias = "a", env = "{auth_env}" }}] }}
health = {{ enabled = false }}
[providers.c8bc12f_a.models.{wire_model}]
wire_name = "{wire_model}"
aliases = ["{client_model}"]
supports_streaming = true
capabilities = ["text"]
[route_groups.c8bc12f.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "c8bc12f_a", model = "{wire_model}", key = "a", priority = 2 }}]
[debug]
log_console = true
snapshots = true
"#,
        wire_model = C8BC12F_WIRE_MODEL,
        client_model = C8BC12F_CLIENT_MODEL,
        auth_env = C8BC12F_AUTH_ENV,
    );
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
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

async fn bug0054_replay_gateway_sse_error(
    truncated: bool,
) -> (Option<StatusCode>, String, Option<String>, Value) {
    let (home_guard, _lock) = TEST_LOCK.lock().await;
    let home = std::env::var("HOME").map(PathBuf::from).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            if truncated {
                // Flush the 200 head before breaking the declared-length body.
                let chunks = futures_util::StreamExt::chain(
                    futures_util::stream::once(async { Ok(": ping\n\n") }),
                    futures_util::stream::once(async {
                        sleep(Duration::from_millis(250)).await;
                        Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof))
                    }),
                );
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .header("content-length", "512")
                    .body(Body::from_stream(chunks))
                    .unwrap();
            }
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from(
                    "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\",\"message\":\"slow down\"}}\n\n",
                ))
                .unwrap()
        }),
    );
    let upstream = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let _cleanup = C8bc12fCleanupGuard::new(vec![upstream.abort_handle()]);
    let server_port = test_ports::free_port();
    let handle = spawn_v3_server_aggregate(c8bc12f_manifest_with_provider_count(
        server_port,
        port,
        0,
        false,
    ))
    .await
    .unwrap();
    let send = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(45))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model": C8BC12F_CLIENT_MODEL, "input": "test", "stream": true}))
        .send()
        .await;
    let (status, wire, transport_error, clean_eof) = match send {
        Ok(mut response) => {
            let status = response.status();
            let mut wire = Vec::new();
            let transport_error = loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => wire.extend_from_slice(&chunk),
                    Ok(None) => break None,
                    Err(error) => break Some(error.to_string()),
                }
            };
            let wire = String::from_utf8(wire).unwrap();
            let clean_eof = transport_error.is_none();
            (Some(status), wire, transport_error, clean_eof)
        }
        Err(error) => (None, String::new(), Some(error.to_string()), false),
    };
    match (&status, &transport_error, clean_eof) {
        (None, Some(_), false) => {
            assert!(wire.is_empty(), "an aborted connection carries no body: {wire:?}");
        }
        (Some(status), None, true) => {
            assert_eq!(*status, StatusCode::OK);
            assert!(
                wire.starts_with(": keepalive\n\n"),
                "a committed SSE outcome must frame with a keepalive: {wire:?}"
            );
            let remainder = wire.trim_start_matches(": keepalive\n\n");
            assert!(
                remainder.starts_with("event: error\ndata: "),
                "one neutral Responses server_error event is required: {wire:?}"
            );
            let json_text = remainder
                .strip_prefix("event: error\ndata: ")
                .and_then(|text| text.strip_suffix("\n\n"))
                .unwrap_or_else(|| panic!("malformed generic terminal: {wire:?}"));
            let event: Value = serde_json::from_str(json_text).unwrap();
            assert_eq!(event["type"], "error");
            assert_eq!(event["message"], "upstream response unavailable");
            assert_eq!(
                event["error"],
                json!({"type": "server_error", "message": "upstream response unavailable"})
            );
            assert!(!wire.contains("response.completed"), "{wire:?}");
        }
        other => panic!(
            "unexpected client transport outcome status={:?} transport_error={:?} clean_eof={clean_eof} wire={wire:?}",
            other.0, other.1
        ),
    }
    for forbidden in [
        "slow down",
        "rate_limit_error",
        "gateway_concurrency_limit",
        "upstream response body",
        "up-demo",
    ] {
        assert!(
            !wire.contains(forbidden),
            "provider evidence leaked {forbidden:?}: {wire:?}"
        );
    }
    eprintln!("[bug0054] status={status:?} wire={wire:?}");
    assert!(handle.shutdown().await.is_empty());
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
    assert_eq!(terminals[0]["result"], "error");
    if truncated {
        let attempt = rows
            .iter()
            .find(|row| {
                row["request_key"] == key && row["event_type"] == "request.provider_attempt_failed"
            })
            .unwrap();
        assert_eq!(
            attempt["meta"]["error_category"],
            "provider_transport_error"
        );
        assert_eq!(
            attempt["meta"]["observed_error"]["external_error_code"],
            "provider_transport_error"
        );
    }
    eprintln!(
        "[bug0054] key={key} failed={}",
        terminals[0]["meta"]["error_category"]
    );
    let meta = terminals[0]["meta"].clone();
    drop(home_guard);
    (status, wire, transport_error, meta)
}

#[test]
fn bug0054_console_matches_gateway_request() {
    assert_gateway_console("bug0054_client_receives_explicit_failure", 200);
}

#[test]
fn bug0054_console_matches_transport_failure() {
    assert_gateway_console("bug0054_truncated_upstream_is_not_rate_limit", 200);
}

fn assert_gateway_console(case: &str, client_status: u16) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", case, "--nocapture"])
        .output()
        .unwrap();
    let log = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{log}");
    let (key, category) = log
        .lines()
        .find_map(|line| line.strip_prefix("[bug0054] key="))
        .unwrap()
        .split_once(" failed=")
        .unwrap();
    let (_, id) = key.split_once(':').unwrap();
    let category: String = serde_json::from_str(category).unwrap();
    let failed = log
        .lines()
        .filter(|line| line.contains(&format!("req={id} event=failed ")))
        .collect::<Vec<_>>();
    assert_eq!(failed.len(), 1, "{log}");
    assert!(
        failed[0].contains(" event=failed status=502 ")
            && failed[0].contains(&format!(" subcode={category} ")),
        "{log}"
    );
    eprintln!("[bug0054] req={id} upstream=200 client={client_status} console=ledger={category}");
}

#[tokio::test]
async fn bug0054_client_receives_explicit_failure() {
    let (status, _wire, _transport_error, meta) = bug0054_replay_gateway_sse_error(false).await;
    assert_eq!(meta["provider_status"], 200);
    assert!(status.is_none() || status == Some(StatusCode::OK));
    assert_eq!(meta["error_category"], "rate_limit_error");
    assert_eq!(
        meta["observed_error"]["external_error_code"],
        "rate_limit_error"
    );
}

#[tokio::test]
async fn bug0054_truncated_upstream_is_not_rate_limit() {
    let (status, _wire, _transport_error, meta) = bug0054_replay_gateway_sse_error(true).await;
    assert!(status.is_none() || status == Some(StatusCode::OK));
    assert_eq!(meta["provider_status"], 200);
    assert_eq!(meta["error_category"], "provider_transport_error");
    assert_eq!(
        meta["observed_error"]["terminal_cause"],
        "upstream_interrupted"
    );
    assert_eq!(
        meta["observed_error"]["source_stage"],
        "V3ProviderReqOutbound09TransportRequest"
    );
    assert_eq!(
        meta["observed_error"]["external_error_code"],
        "provider_transport_error"
    );
}

#[tokio::test]
async fn bug0054_terminal_preserves_rate_limit() {
    let (_status, _wire, _transport_error, meta) = bug0054_replay_gateway_sse_error(false).await;
    assert_eq!(
        meta["observed_error"]["external_error_code"], "rate_limit_error",
        "the typed source must keep the upstream rate-limit code: {meta:#?}"
    );
    assert_eq!(
        meta["error_category"], "rate_limit_error",
        "the terminal error category must keep the rate-limit semantics instead of degrading to network_error: {meta:#?}"
    );
    assert_eq!(
        meta["observed_error"]["terminal_cause"],
        "upstream_rate_limited"
    );
}
