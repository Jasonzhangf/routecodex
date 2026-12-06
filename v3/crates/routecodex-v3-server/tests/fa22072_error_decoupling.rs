//! fa22072 three-source public boundary and release evidence. These cases fill
//! request/WS/release gaps; existing controlled tests cover business semantics.
use axum::{
    body::Body, extract::State, http::StatusCode, response::Response, routing::post, Json, Router,
};
use futures_util::{SinkExt, StreamExt};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::{spawn_v3_server_aggregate, V3ServerAggregateHandle};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot, Semaphore},
    time::timeout,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{client::IntoClientRequest, Message},
};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "support/fa22072_test_home.rs"]
mod test_home;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;
static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

struct Peer {
    captures: mpsc::UnboundedSender<Value>,
    final_error_gate: Option<Arc<Semaphore>>,
}
fn completed() -> Value {
    json!({"id":"resp_owned","object":"response","status":"completed","model":"wire-owned","output":[{"id":"msg_owned","type":"message","role":"assistant","status":"completed","content":[{"type":"output_text","text":"business error word survives","annotations":[]}]}]})
}
async fn upstream(State(peer): State<Arc<Peer>>, Json(body): Json<Value>) -> Response<Body> {
    peer.captures.send(body.clone()).unwrap();
    let input = body["input"].to_string();
    let (status, media, bytes) = if input.contains("provider-failure")
        && body["model"] != "wire-recover"
    {
        if let Some(gate) = &peer.final_error_gate {
            drop(gate.acquire().await);
        }
        (
                StatusCode::INTERNAL_SERVER_ERROR,
                "application/json",
                r#"{"error":{"message":"owned private provider cause","type":"server_error","opaque":{"carrier":"must-survive"}}}"#.to_owned(),
            )
    } else if input.contains("response-failure") && body["model"] != "wire-recover" {
        (
            StatusCode::OK,
            "text/event-stream",
            "data: {unparseable-json}\n\n".to_owned(),
        )
    } else {
        (
            StatusCode::OK,
            "text/event-stream",
            format!(
                "event: response.completed\ndata: {}\n\n",
                json!({"type":"response.completed","response":completed()})
            ),
        )
    };
    Response::builder()
        .status(status)
        .header("content-type", media)
        .body(Body::from(bytes))
        .unwrap()
}
struct Entry {
    handle: V3ServerAggregateHandle,
    captures: mpsc::UnboundedReceiver<Value>,
    shutdown: oneshot::Sender<()>,
    peer: tokio::task::JoinHandle<()>,
}
impl Entry {
    fn base(&self) -> String {
        format!("http://{}", self.handle.listeners[0].addr)
    }
    async fn stop(self) {
        let failures = self.cleanup().await;
        assert!(
            failures.is_empty(),
            "owned fixture cleanup failed: {failures:?}"
        );
    }
    async fn cleanup(self) -> Vec<String> {
        let report = self.handle.shutdown().await;
        let mut failures = report
            .codex_sample_persist_failures
            .into_iter()
            .map(|failure| format!("{failure:?}"))
            .collect::<Vec<_>>();
        failures.extend(
            report
                .control_cleanup_failures
                .iter()
                .map(ToString::to_string),
        );
        if self.shutdown.send(()).is_err() {
            failures.push("owned upstream shutdown receiver was already closed".to_string());
        }
        match timeout(Duration::from_secs(5), self.peer).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => failures.push(format!("owned upstream task failed: {error}")),
            Err(_) => failures.push("owned upstream task did not stop".to_string()),
        }
        std::env::remove_var("FA22072_BOUNDARY_KEY");
        failures
    }
}
async fn start(process: &str, recovery: bool) -> Entry {
    start_with_final_error_gate(process, recovery, None).await
}

async fn start_with_final_error_gate(
    process: &str,
    recovery: bool,
    final_error_gate: Option<Arc<Semaphore>>,
) -> Entry {
    std::env::set_var("FA22072_BOUNDARY_KEY", "owned-fixture-key");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let (captures, rx) = mpsc::unbounded_channel();
    let (shutdown, stop) = oneshot::channel();
    let upstream_state = Arc::new(Peer {
        captures,
        final_error_gate,
    });
    let peer = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new()
                .route("/v1/responses", post(upstream))
                .with_state(upstream_state),
        )
        .with_graceful_shutdown(async {
            let _ = stop.await;
        })
        .await
        .unwrap();
    });
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("owned");
    let port = test_ports::free_port();
    let targets = if recovery {
        r#"[{kind="provider_model",provider="test",model="test",key="key",priority=2},{kind="provider_model",provider="backup",model="recover",key="key",priority=1}]"#
    } else {
        r#"[{kind="provider_model",provider="test",model="test",key="key",priority=1}]"#
    };
    let backup = if recovery {
        format!(
            r#"
[providers.backup]
type = "responses"
base_url = "http://{upstream_addr}/v1"
default_model = "recover"
auth = {{type="api_key",entries=[{{alias="key",env="FA22072_BOUNDARY_KEY"}}]}}
health = {{enabled=false,failure_threshold=1,cooldown_ms=5000}}
responses = {{process="{process}",streaming="always"}}
[providers.backup.models.recover]
wire_name = "wire-recover"
capabilities = ["text","tools"]
supports_streaming = true
"#
        )
    } else {
        String::new()
    };
    let source = format!(
        r#"
version = 3
{declaration}
[servers.owned]
bind = "127.0.0.1"
port = {port}
routing_group = "default"
endpoints = ["responses", "openai_chat", "anthropic", "gemini"]
{execution}
[providers.test]
type = "responses"
base_url = "http://{upstream_addr}/v1"
default_model = "test"
auth = {{type="api_key",entries=[{{alias="key",env="FA22072_BOUNDARY_KEY"}}]}}
health = {{enabled=false,failure_threshold=1,cooldown_ms=5000}}
responses = {{process="{process}",streaming="always"}}
[providers.test.models.test]
wire_name = "wire-owned"
capabilities = ["text","tools"]
supports_streaming = true
{backup}
[route_groups.default.pools.default]
selection = {{strategy="priority"}}
targets = {targets}
[debug]
log_console = false
snapshots = true
codex_samples = true
"#
    );
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap();
    Entry {
        handle: spawn_v3_server_aggregate(manifest).await.unwrap(),
        captures: rx,
        shutdown,
        peer,
    }
}
async fn raw(entry: &Entry, path: &str, header: &str, body: &str) -> Vec<u8> {
    let mut socket = TcpStream::connect(entry.handle.listeners[0].addr)
        .await
        .unwrap();
    socket.write_all(format!("POST {path} HTTP/1.1\r\nHost: localhost\r\nX-Session-Id: owned-failure\r\nConnection: close\r\n{header}\r\n{body}").as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    let ended = timeout(Duration::from_secs(5), socket.read_to_end(&mut bytes))
        .await
        .expect("request must terminate");
    assert!(
        ended.is_ok()
            || ended
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionReset)
    );
    eprintln!(
        "public-wire path={path} received={} bytes={}",
        bytes.len(),
        String::from_utf8_lossy(&bytes)
    );
    bytes
}
async fn drained(entry: &Entry) {
    // This public maintenance preparation waits for actual activity/admission
    // permits. It neither execs nor restarts the listener; dropping resumes it.
    let preparation = timeout(Duration::from_secs(5), entry.handle.prepare_exec_attempt())
        .await
        .expect("failed request leaked activity/lease")
        .unwrap();
    drop(preparation);
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .post(format!("{}/v1/responses", entry.base()))
        .header("x-session-id", "owned-failure")
        .json(&json!({"model":"test.test","input":"sibling success","stream":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.text().await.unwrap();
    assert!(
        bytes.contains("business error word survives") && bytes.contains("response.completed"),
        "{bytes}"
    );
    eprintln!("release-public maintenance=drained sibling=business-completed");
}

async fn internal_chain_receipt(entry: &Entry, origin: &str) {
    let logs: Value = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{}/_routecodex/debug/logs", entry.base()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let nodes = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|event| event["node_id"].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    eprintln!("internal-chain origin={origin} nodes={nodes:?}");
    let chains = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["node_id"] == "V3Error06ClientProjected")
        .map(|event| &event["details"]["error_chain"])
        .collect::<Vec<_>>();
    eprintln!("internal-chain origin={origin} chains={chains:?}");
    assert!(
        chains.iter().any(|chain| {
            chain.as_array().is_some_and(|nodes| {
                nodes.len() == 6
                    && nodes.first() == Some(&json!("V3Error01SourceRaised"))
                    && nodes.last() == Some(&json!("V3Error06ClientProjected"))
            })
        }),
        "the public diagnostic must retain the typed failure chain"
    );
}

#[tokio::test]
async fn request_sources_abort_without_bytes_and_release_activity() {
    let _guard = TEST_LOCK.lock().await;
    let mut entry = start("chat", false).await;
    for path in [
        "/v1/responses",
        "/v1/chat/completions",
        "/v1/messages",
        "/v1beta/models/wire-owned/generateContent",
    ] {
        assert!(raw(&entry, path, "Content-Length: invalid\r\n", "")
            .await
            .is_empty());
        assert!(raw(
            &entry,
            path,
            "Content-Type: application/json\r\nContent-Length: 1\r\n",
            "{"
        )
        .await
        .is_empty());
    }
    let body = json!({"model":"test.test","input":"request stage","previous_response_id":"retired_id","stream":false}).to_string();
    assert!(raw(
        &entry,
        "/v1/responses",
        &format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ),
        &body
    )
    .await
    .is_empty());
    assert!(
        entry.captures.try_recv().is_err(),
        "request failures must precede provider execution"
    );
    internal_chain_receipt(&entry, "request").await;
    drained(&entry).await;
    entry.stop().await;
}

#[tokio::test]
async fn response_decode_failure_aborts_json_and_sse_and_releases_activity() {
    let _guard = TEST_LOCK.lock().await;
    for process in ["direct", "chat"] {
        let mut entry = start(process, false).await;
        for stream in [false, true] {
            let body =
                json!({"model":"test.test","input":"response-failure","stream":stream}).to_string();
            let wire = raw(
                &entry,
                "/v1/responses",
                &format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n",
                    body.len()
                ),
                &body,
            )
            .await;
            let capture = entry.captures.try_recv().unwrap();
            assert_eq!(capture["model"], "wire-owned");
            assert!(capture["input"].to_string().contains("response-failure"));
            assert!(entry.captures.try_recv().is_err());
            if !stream {
                assert!(wire.is_empty());
            } else if !wire.is_empty() {
                let text = String::from_utf8_lossy(&wire);
                assert!(text.starts_with("HTTP/1.1 200") && text.contains("text/event-stream"));
                assert!(
                    !text.contains("data:")
                        && !text.contains("event:")
                        && !text.contains("[DONE]")
                        && !wire.ends_with(b"0\r\n\r\n")
                );
            }
            internal_chain_receipt(&entry, "response").await;
            drained(&entry).await;
            let sibling = entry.captures.recv().await.unwrap();
            assert!(sibling["input"].to_string().contains("sibling success"));
            assert!(entry.captures.try_recv().is_err());
        }
        entry.stop().await;
    }
}

#[tokio::test]
async fn a83b3ce_recover_only_positive_control_at_public_entry() {
    let _guard = TEST_LOCK.lock().await;
    for process in ["direct", "chat"] {
        let mut entry = start(process, true).await;
        let body = json!({
            "model":"backup.recover",
            "input":"response-failure",
            "stream":false
        })
        .to_string();
        let wire = raw(
            &entry,
            "/v1/responses",
            &format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ),
            &body,
        )
        .await;
        let capture = timeout(Duration::from_secs(5), entry.captures.recv())
            .await
            .expect("recover-only capture must arrive")
            .expect("recover-only candidate must receive transport");
        assert_eq!(capture["model"], "wire-recover");
        let text = String::from_utf8_lossy(&wire);
        assert!(
            text.contains("business error word survives"),
            "{process}: {text}"
        );
        assert!(
            timeout(Duration::from_millis(100), entry.captures.recv())
                .await
                .is_err(),
            "recover-only request must not start another candidate"
        );
        entry.stop().await;
    }
}

#[tokio::test]
async fn p0_error_leak_family_precommit_sse_reselect_or_transport_break() {
    let _guard = TEST_LOCK.lock().await;
    let body = json!({
        "input":"response-failure",
        "stream":true
    })
    .to_string();
    let headers = format!(
        "Content-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );

    for process in ["direct", "chat"] {
        let mut recovery = start(process, true).await;
        let wire = raw(&recovery, "/v1/responses", &headers, &body).await;
        let text = String::from_utf8_lossy(&wire);
        assert!(
            text.starts_with("HTTP/1.1 200") && text.contains("text/event-stream"),
            "{process}: recovered request must establish SSE: {text}"
        );
        assert!(
            text.contains("business error word survives") && text.contains("response.completed"),
            "{process}: declared successor must deliver business completion: {text}"
        );
        for leaked in [
            "network_error",
            "unparseable-json",
            "owned private provider cause",
            "response failed",
        ] {
            assert!(
                !text.contains(leaked),
                "{process}: recovered SSE leaked {leaked}: {text}"
            );
        }
        assert_eq!(
            recovery.captures.recv().await.unwrap()["model"],
            "wire-owned"
        );
        assert_eq!(
            recovery.captures.recv().await.unwrap()["model"],
            "wire-recover"
        );
        assert!(
            recovery.captures.try_recv().is_err(),
            "{process}: recovery must attempt exactly two candidates"
        );
        drained(&recovery).await;
        recovery.stop().await;

        let mut exhaustion = start(process, false).await;
        let wire = raw(&exhaustion, "/v1/responses", &headers, &body).await;
        assert_exhaustion_breaks_sse_transport(process, &wire);
        assert_eq!(
            exhaustion.captures.try_recv().unwrap()["model"],
            "wire-owned"
        );
        assert!(
            timeout(Duration::from_millis(100), exhaustion.captures.recv())
                .await
                .is_err(),
            "{process}: exhaustion must stop after the only Provider fails"
        );
        internal_chain_receipt(&exhaustion, "family-exhaustion").await;
        drained(&exhaustion).await;
        exhaustion.stop().await;
    }
}

/// Accepts only the two contract-legal shapes for a failed SSE request: a
/// pre-header connection close, or an accepted SSE response whose chunked body
/// ends before any legal HTTP/1.1 message terminator. A clean Content-Length
/// completion, a complete chunked terminator with optional trailers, or a
/// server error head would all be fabricated success/error, not a transport
/// break.
fn assert_exhaustion_breaks_sse_transport(process: &str, wire: &[u8]) {
    if wire.is_empty() {
        // The client SSE channel was never accepted, so nothing can be
        // completed or fabricated; the closed connection is the detectable
        // transport termination.
        return;
    }
    let text = String::from_utf8_lossy(wire);
    assert!(
        text.starts_with("HTTP/1.1 200") && text.contains("text/event-stream"),
        "{process}: exhaustion must only break an accepted SSE transport: {text}"
    );
    assert!(
        !text.contains("data:")
            && !text.contains("event:")
            && !text.contains("network_error")
            && !text.contains("unparseable-json")
            && !text.contains("[DONE]"),
        "{process}: exhaustion leaked a client error or fabricated terminal: {text}"
    );
    let (head, body) = text
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("{process}: accepted SSE response head missing: {text}"));
    let head_lower = head.to_ascii_lowercase();
    assert!(
        !head_lower.contains("content-length:"),
        "{process}: exhaustion must not complete a Content-Length response: {text}"
    );
    assert!(
        head_lower.contains("transfer-encoding: chunked"),
        "{process}: exhaustion must keep the accepted chunked SSE transport: {text}"
    );
    assert!(
        !chunked_message_is_complete(body.as_bytes()),
        "{process}: exhaustion must break before the chunked terminator or trailers: {text}"
    );
}

fn chunked_message_is_complete(body: &[u8]) -> bool {
    let mut rest = body;
    loop {
        let Some(line_end) = find_crlf(rest) else {
            return false;
        };
        let size_line = &rest[..line_end];
        let size_text = size_line.split(|byte| *byte == b';').next().unwrap_or(&[]);
        let Ok(size_text) = std::str::from_utf8(size_text) else {
            return false;
        };
        let Ok(size) = usize::from_str_radix(size_text.trim(), 16) else {
            return false;
        };
        let after_size = &rest[line_end + 2..];
        if size == 0 {
            let mut trailers = after_size;
            loop {
                let Some(trailer_end) = find_crlf(trailers) else {
                    return false;
                };
                let (trailer, next) = trailers.split_at(trailer_end);
                if trailer.is_empty() {
                    return true;
                }
                trailers = &next[2..];
            }
        }
        if after_size.len() < size + 2 || &after_size[size..size + 2] != b"\r\n" {
            return false;
        }
        rest = &after_size[size + 2..];
    }
}

fn find_crlf(bytes: &[u8]) -> Option<usize> {
    bytes.windows(2).position(|window| window == b"\r\n")
}

fn request_dirs(samples_root: &Path, marker: &str) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(samples_root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    std::fs::read_to_string(path.join("request.json"))
                        .is_ok_and(|request| request.contains(marker))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn completed_terminal(content_type: &str, body: &str) -> bool {
    if content_type.starts_with("application/json") {
        return serde_json::from_str::<Value>(body).is_ok_and(|value| {
            value["status"] == "completed" || value["response"]["status"] == "completed"
        });
    }
    if !content_type.starts_with("text/event-stream") {
        return false;
    }
    body.split("\n\n").any(|event| {
        let data = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join("\n");
        serde_json::from_str::<Value>(&data).is_ok_and(|value| {
            value["type"] == "response.completed" && value["response"]["status"] == "completed"
        })
    })
}

async fn collect_a83b3ce_local_response_decode_failure_recovery(
    process: &str,
    home: &test_home::TestHomeGuard,
) -> Vec<String> {
    let mut controls = Vec::new();
    let mut entry = start(process, true).await;
    let samples_root = home.codex_samples_root(entry.handle.listeners[0].addr.port());
    let marker = format!(
        "response-failure-{process}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let body = json!({
        "input":marker,
        "stream":false
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .post(format!("{}/v1/responses", entry.base()))
        .header("x-session-id", "owned-failure")
        .json(&body)
        .send()
        .await;
    let (status, content_type, text) = match response {
        Ok(response) => {
            let status = response.status();
            let content_type = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string();
            match response.text().await {
                Ok(text) => (Some(status), content_type, text),
                Err(error) => {
                    controls.push(format!("{process}: response body read failed: {error}"));
                    (Some(status), content_type, String::new())
                }
            }
        }
        Err(error) => {
            controls.push(format!("{process}: public request failed: {error}"));
            (None, String::new(), String::new())
        }
    };
    let first = timeout(Duration::from_secs(5), entry.captures.recv()).await;
    let second = timeout(Duration::from_secs(5), entry.captures.recv()).await;
    let third = timeout(Duration::from_millis(100), entry.captures.recv()).await;
    eprintln!(
        "a83b3ce process={process} status={status:?} content_type={content_type} first={first:?} second={second:?} wire={text}",
        first = first,
        second = second,
    );
    match first {
        Ok(Some(ref capture)) if capture["model"] == "wire-owned" => {}
        other => controls.push(format!(
            "{process}: first provider capture was not wire-owned: {other:?}"
        )),
    }
    match second {
        Ok(Some(ref capture)) if capture["model"] == "wire-recover" => {}
        other => controls.push(format!(
            "{process}: second provider capture was not wire-recover: {other:?}"
        )),
    }
    if third.is_ok() {
        controls.push(format!(
            "{process}: unexpected third provider capture: {third:?}"
        ));
    }

    if status != Some(StatusCode::OK) {
        controls.push(format!(
            "{process}: recovered response status must be 200, got {status:?}"
        ));
    }
    let expected_content_type = if process == "direct" {
        "text/event-stream"
    } else {
        "application/json"
    };
    if !content_type.starts_with(expected_content_type) {
        controls.push(format!(
            "{process}: expected content-type {expected_content_type}, got {content_type}"
        ));
    }
    if !completed_terminal(&content_type, &text) {
        controls.push(format!(
            "{process}: response lacked a completed terminal: {text}"
        ));
    }
    if !text.contains("business error word survives") {
        controls.push(format!("{process}: business content missing: {text}"));
    }
    for leaked in [
        "network_error",
        "unparseable-json",
        "owned private provider cause",
        "response failed",
    ] {
        if text.contains(leaked) {
            controls.push(format!("{process}: leaked {leaked}: {text}"));
        }
    }

    match entry.handle.wait_for_codex_sample_persistence().await {
        Ok(()) => {}
        Err(error) => controls.push(format!(
            "{process}: codex sample persistence did not drain: {error}"
        )),
    }
    let dirs = request_dirs(&samples_root, &marker);
    if dirs.len() != 1 {
        controls.push(format!(
            "{process}: exact request sample missing or duplicated: {dirs:?}"
        ));
    } else {
        let request_id = dirs[0].file_name().unwrap().to_string_lossy();
        let logs = client
            .get(format!("{}/_routecodex/debug/logs", entry.base()))
            .send()
            .await;
        let logs = match logs {
            Ok(response) => response.json::<Value>().await.ok(),
            Err(_) => None,
        };
        let nodes: Vec<&str> = logs
            .as_ref()
            .and_then(|logs| logs["logs"].as_array())
            .into_iter()
            .flatten()
            .filter(|event| event["request_id"].as_str() == Some(request_id.as_ref()))
            .filter_map(|event| event["node_id"].as_str())
            .collect();
        if !nodes.contains(&"V3TargetLocalReselected") {
            controls.push(format!(
                "{process}: request {request_id} lacks typed reselection: {nodes:?}"
            ));
        }
        let expected_chain = [
            "V3Error01SourceRaised",
            "V3Error02Classified",
            "V3Error03TargetLocalAction",
            "V3Error04TargetExhaustionDecision",
            "V3Error05ExecutionDecision",
            "V3TargetLocalReselected",
        ];
        if process == "direct"
            && !nodes
                .windows(expected_chain.len())
                .any(|window| window == expected_chain)
        {
            controls.push(format!(
                "{process}: request {request_id} lacks ordered recovery chain: {nodes:?}"
            ));
        }
        let artifact_path = dirs[0].join("provider-failed-attempts.json");
        let artifact = std::fs::read_to_string(&artifact_path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        match artifact {
            Some(artifact) => {
                let request_id = dirs[0]
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                if artifact["object"] != "routecodex.v3.provider_failed_attempt_evidence"
                    || artifact["request_id"] != request_id
                {
                    controls.push(format!(
                        "{process}: failure artifact is not bound to request {request_id}: {artifact}"
                    ));
                }
                let attempts = artifact["attempts"].as_array();
                if attempts.is_none_or(|attempts| attempts.len() != 1) {
                    controls.push(format!(
                        "{process}: expected one failed attempt in artifact: {artifact}"
                    ));
                } else if let Some(attempt) = attempts.and_then(|attempts| attempts.first()) {
                    let expected_stage = if process == "direct" {
                        "V3ProviderResp14Raw"
                    } else {
                        "V3ProviderRespInbound01Raw"
                    };
                    let expected_code = if process == "direct" {
                        "provider_response_sse_event_invalid"
                    } else {
                        "provider_response_event_codec_failure"
                    };
                    if attempt["provider_id"] != "test"
                        || attempt["model_id"] != "test"
                        || attempt["auth_alias"] != "key"
                        || attempt["diagnostic_source"]["source_kind"] != "provider_failure"
                        || attempt["diagnostic_source"]["source_stage"] != expected_stage
                        || attempt["diagnostic_source"]["code"] != expected_code
                        || attempt["error_type"] != expected_code
                        || attempt["action"] != "switch_provider"
                        || attempt["next_provider_key"] != "backup:default:key:recover"
                    {
                        controls.push(format!(
                            "{process}: failed attempt witness does not bind identity, decode classification, and successor: {attempt}"
                        ));
                    }
                }
            }
            None => controls.push(format!(
                "{process}: provider-failed-attempts.json missing or invalid at {artifact_path:?}"
            )),
        }
    }

    let cleanup_failures = entry.cleanup().await;
    controls.extend(cleanup_failures);
    controls
}

#[tokio::test]
async fn a83b3ce_direct_local_response_decode_failure_tries_next_eligible_candidate_at_public_entry(
) {
    let (home, _lock) = TEST_LOCK.lock().await;
    let controls = collect_a83b3ce_local_response_decode_failure_recovery("direct", &home).await;
    drop(home);
    assert!(
        controls.is_empty(),
        "Direct recovery controls failed: {controls:?}"
    );
}

#[tokio::test]
async fn a83b3ce_relay_local_response_decode_failure_tries_next_eligible_candidate_at_public_entry()
{
    let (home, _lock) = TEST_LOCK.lock().await;
    let controls = collect_a83b3ce_local_response_decode_failure_recovery("chat", &home).await;
    drop(home);
    assert!(
        controls.is_empty(),
        "Relay recovery controls failed: {controls:?}"
    );
}

#[tokio::test]
async fn websocket_three_sources_close_without_business_or_error_frames_and_release() {
    let _guard = TEST_LOCK.lock().await;
    for process in ["direct", "chat"] {
        let mut entry = start(process, false).await;
        for input in ["malformed-request", "response-failure", "provider-failure"] {
            let mut request = format!("ws://{}/v1/responses", entry.handle.listeners[0].addr)
                .into_client_request()
                .unwrap();
            request.headers_mut().insert(
                "openai-beta",
                "responses_websockets=2026-02-06".parse().unwrap(),
            );
            request
                .headers_mut()
                .insert("x-session-id", "owned-failure".parse().unwrap());
            let (mut socket, _) = connect_async(request).await.unwrap();
            let event = if input == "malformed-request" {
                "{".to_owned()
            } else {
                json!({"type":"response.create","model":"test.test","input":input,"stream":true})
                    .to_string()
            };
            socket.send(Message::Text(event)).await.unwrap();
            let terminal = timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("WS failure must terminate");
            if input == "provider-failure" {
                let Some(Ok(Message::Text(ref text))) = terminal else {
                    panic!(
                        "final complete provider HTTP error must project a WS error: {terminal:?}"
                    );
                };
                let projected: Value = serde_json::from_str(text).unwrap();
                assert_eq!(projected["type"], "error");
                assert_eq!(projected["status"], 500);
                assert_eq!(
                    projected["error"]["message"],
                    "owned private provider cause"
                );
                assert_eq!(projected["error"]["opaque"]["carrier"], "must-survive");
            } else {
                assert!(
                    matches!(terminal, None | Some(Err(_)) | Some(Ok(Message::Close(_)))),
                    "WS local failure must close without projecting error frame: {terminal:?}"
                );
            }
            eprintln!("public-ws process={process} source={input} terminal={terminal:?}");
            if input == "malformed-request" {
                assert!(entry.captures.try_recv().is_err());
            } else {
                assert_eq!(entry.captures.try_recv().unwrap()["model"], "wire-owned");
                assert!(entry.captures.try_recv().is_err());
            }
            drop(socket);
            drained(&entry).await;
            entry.captures.recv().await.unwrap();
        }
        entry.stop().await;
    }
}

#[tokio::test]
async fn provider_http_failure_recovers_before_client_business_commit() {
    let _guard = TEST_LOCK.lock().await;
    for process in ["direct", "chat"] {
        provider_http_recovery_runs_error_decision_slice(process).await;
    }
}

async fn provider_http_recovery_runs_error_decision_slice(process: &str) {
    let mut entry = start(process, true).await;
    // TEST_LOCK excludes this binary's other public fixtures. The runtime hook
    // counts only SDK journal NodeCompleted events, not diagnostic node labels.
    let before = routecodex_v3_runtime::operation_runner::v3_test_error_operator_executions();
    let response = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .post(format!("{}/v1/responses", entry.base()))
        .json(&json!({"input":"provider-failure","stream":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.text().await.unwrap();
    assert!(
        bytes.contains("business error word survives")
            && !bytes.contains("owned private provider cause")
    );
    assert_eq!(entry.captures.recv().await.unwrap()["model"], "wire-owned");
    assert_eq!(
        entry.captures.recv().await.unwrap()["model"],
        "wire-recover"
    );
    assert!(entry.captures.try_recv().is_err());
    eprintln!("public-recovery attempts=2 client={bytes}");
    let after = routecodex_v3_runtime::operation_runner::v3_test_error_operator_executions();
    let executed: [u64; 6] = std::array::from_fn(|index| after[index] - before[index]);
    drained(&entry).await;
    entry.stop().await;
    eprintln!("public-recovery process={process} SDK NodeCompleted Err01..06={executed:?}");
    assert!(
        executed[..5].iter().all(|count| *count > 0),
        "{process} public recovery must execute Err01–05 through the SDK: {executed:?}"
    );
    assert_eq!(
        executed[5], 0,
        "recovered business success must not execute terminal Err06: {executed:?}"
    );
}

#[tokio::test]
async fn final_provider_error_projects_native_responses_sse_error_event() {
    let _guard = TEST_LOCK.lock().await;
    for process in ["direct", "chat"] {
        final_provider_error_runs_error_terminal_slice(process).await;
    }
}

async fn final_provider_error_runs_error_terminal_slice(process: &str) {
    let gate = Arc::new(Semaphore::new(0));
    let mut entry = start_with_final_error_gate(process, false, Some(gate.clone())).await;
    let before = routecodex_v3_runtime::operation_runner::v3_test_error_operator_executions();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    let response = client
        .post(format!("{}/v1/responses", entry.base()))
        .json(&json!({"input":"provider-failure","stream":true}))
        .send()
        .await;
    // The client received the SSE head before the Provider can return its error.
    gate.add_permits(1);
    let response = response.expect("the SSE head must arrive while the Provider is held");
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream")),
        "the committed client channel must remain SSE"
    );
    let body = response.text().await.unwrap();
    let projected = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .filter_map(|data| serde_json::from_str::<Value>(data.trim()).ok())
        .find(|event| event["type"] == "error")
        .expect("complete final HTTP error must project a native SSE error event");
    assert_eq!(
        projected["error"]["message"],
        "owned private provider cause"
    );
    assert_eq!(projected["error"]["opaque"]["carrier"], "must-survive");
    assert!(
        !body.contains("response.completed") && !body.contains("[DONE]"),
        "{body}"
    );
    assert_eq!(entry.captures.try_recv().unwrap()["model"], "wire-owned");
    assert!(entry.captures.try_recv().is_err());
    let after = routecodex_v3_runtime::operation_runner::v3_test_error_operator_executions();
    let executed: [u64; 6] = std::array::from_fn(|index| after[index] - before[index]);
    drained(&entry).await;
    entry.stop().await;
    eprintln!("public-exhaustion process={process} SDK NodeCompleted Err01..06={executed:?}");
    assert!(
        executed.iter().all(|count| *count > 0),
        "{process} exhausted real HTTP witness must execute Err01–06 through the SDK: {executed:?}"
    );
}

#[tokio::test]
async fn three_failed_requests_do_not_block_concurrent_or_same_identity_followup() {
    let _guard = TEST_LOCK.lock().await;
    for origin in ["request", "response-failure", "provider-failure"] {
        let mut entry = start("chat", false).await;
        let mut failed = json!({"model":"test.test","input":origin,"stream":false});
        if origin == "request" {
            failed["previous_response_id"] = json!("retired_id");
        }
        let failed = failed.to_string();
        let headers = format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            failed.len()
        );
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let sibling = async {
            let response = client
                .post(format!("{}/v1/responses", entry.base()))
                .header("x-session-id", "owned-sibling")
                .json(&json!({"model":"test.test","input":"concurrent sibling","stream":true}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.text().await.unwrap();
            assert!(
                body.contains("business error word survives")
                    && body.contains("response.completed")
            );
        };
        let (wire, ()) = tokio::join!(raw(&entry, "/v1/responses", &headers, &failed), sibling);
        let wire_text = String::from_utf8_lossy(&wire);
        if origin == "provider-failure" {
            assert!(wire_text.starts_with("HTTP/1.1 500 "), "{wire_text}");
            assert!(
                wire_text.contains("owned private provider cause"),
                "{wire_text}"
            );
            assert!(wire_text.contains("must-survive"), "{wire_text}");
        } else {
            assert!(
                wire.is_empty(),
                "local failure must close before any HTTP head: {wire_text}"
            );
        }
        let expected_attempts = if origin == "request" { 1 } else { 2 };
        for _ in 0..expected_attempts {
            entry.captures.try_recv().unwrap();
        }
        assert!(entry.captures.try_recv().is_err());
        drained(&entry).await;
        eprintln!("isolation-public origin={origin} concurrent=completed same-identity-followup=completed");
        entry.stop().await;
    }
}
