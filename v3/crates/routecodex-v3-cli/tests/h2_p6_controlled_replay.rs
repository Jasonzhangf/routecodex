use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Response, StatusCode},
    routing::post,
    Router,
};
use reqwest::StatusCode as ReqwestStatusCode;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
use hub_v1_fixture::{hub_v1_server_execution, hub_v1_test_declaration};

/// Budget for a foreground CLI server to answer `/health` on a cold start.
/// Generous on purpose: managed startup (config load, hooks sidecar, aggregate
/// bind) has been measured at over 10s on a loaded host, and a slow host is not
/// a broken server.
const HEALTH_READY_TIMEOUT: Duration = Duration::from_secs(60);

const H2_SCENARIOS: &[&str] = &[
    "json_baseline",
    "sse_baseline",
    "target_local_reselection",
    "default_pool_exhaustion",
    "dry_run_no_network",
    "debug_side_channel",
];

#[derive(Debug, Clone)]
struct ProviderCapture {
    authorization: Option<String>,
    accept: Option<String>,
    body: Value,
    response: Option<(u16, String)>,
}

#[derive(Debug, Clone)]
enum ProviderMode {
    Success,
    CustomToolCall { input: String },
    Failure { label: &'static str },
    RateLimited,
    UpstreamBadGateway,
}

#[derive(Clone)]
struct ProviderState {
    mode: ProviderMode,
    captures: mpsc::UnboundedSender<ProviderCapture>,
}

struct ControlledUpstream {
    base_url: String,
    captures: mpsc::UnboundedReceiver<ProviderCapture>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl Drop for ControlledUpstream {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}

struct CliProcess {
    child: Child,
    _runtime_dir: TempDir,
}

struct H2Config {
    path: PathBuf,
    _config_dir: TempDir,
}

impl Drop for CliProcess {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[tokio::test]
async fn bug_705d624_real_http_429_never_reaches_the_client() {
    for stream in [false, true] {
        let success = start_controlled_upstream(ProviderMode::Success).await;
        let mut rate_a = start_controlled_upstream(ProviderMode::RateLimited).await;
        let mut rate_b = start_controlled_upstream(ProviderMode::RateLimited).await;
        let ports = H2Ports::allocate();
        let config = write_h2_config(&ports, &success, &rate_a, &rate_b, "");
        let client = reqwest::Client::new();
        let mut cli = start_cli_server(&config, ports.all());
        wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

        assert_final_provider_http_error(
            &client,
            ports.exhausted,
            stream,
            429,
            r#"{"error":{"type":"rate_limit_error","code":"rate_limit_error","message":"controlled rate limit"}}"#,
        )
        .await;
        next_capture(&mut rate_a.captures, "429 first upstream").await;
        next_capture(&mut rate_b.captures, "429 second upstream").await;
        drop(cli);
        wait_ports_closed(&client, &ports.all()).await;
    }
}

#[tokio::test]
async fn bug_705d624_last_provider_failure_never_reaches_the_client_and_reselection_succeeds() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let mut rate = start_controlled_upstream(ProviderMode::RateLimited).await;
    let mut no_response = start_no_response_upstream().await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &rate, &no_response, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;
    wait_for_health(&client, &mut cli, ports.reselect, "h2_reselect").await;

    // Every candidate on the exhausted lane fails: the last real 429 and the later
    // transport failure both stay in the typed Error chain, and the client boundary is a
    // transport break instead of a provider status or a provider error body.
    assert_no_front_http_headers(ports.exhausted, false).await;
    next_capture(&mut rate.captures, "429 before transport failure").await;
    next_capture(&mut no_response.captures, "transport after 429").await;

    let success_response = client
        .post(format!("http://127.0.0.1:{}/v1/responses", ports.reselect))
        .json(&h2_multimodal_request("failure then success"))
        .send()
        .await
        .unwrap();
    assert_eq!(success_response.status(), ReqwestStatusCode::OK);
    assert_eq!(
        success_response.json::<Value>().await.unwrap(),
        json!({"id":"h2_json","output_text":"ok"})
    );
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

#[tokio::test]
async fn bug_705d624_all_provider_no_response_breaks_streaming_client_transport() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let mut no_response_a = start_no_response_upstream().await;
    let mut no_response_b = start_no_response_upstream().await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &no_response_a, &no_response_b, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

    assert_no_front_http_headers(ports.exhausted, false).await;
    assert_front_sse_transport_break(ports.exhausted).await;
    next_capture(&mut no_response_a.captures, "first no-response transport").await;
    next_capture(&mut no_response_b.captures, "second no-response transport").await;
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

/// A real HTTP client (not a raw socket) must observe provider exhaustion as a
/// transport failure, not as a clean end of an empty SSE body. The raw-bytes
/// check above proves the wire keeps the incomplete chunked framing; this case
/// proves an actual consumer surfaces that incomplete body as an error and never
/// as `Ok(None)` with a `response.completed` terminal. That distinction is the
/// reported "error returned as a successful empty response" failure.
#[tokio::test]
async fn bug_705d624_no_response_reaches_a_real_consumer_as_a_transport_error() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let mut no_response_a = start_no_response_upstream().await;
    let mut no_response_b = start_no_response_upstream().await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &no_response_a, &no_response_b, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

    let (received, error, version) = read_front_response_consumer(ports.exhausted).await;
    let body = String::from_utf8_lossy(&received);
    assert!(
        error.is_some(),
        "a real consumer must observe a transport error, not a clean EOF, for provider exhaustion: {body:?}"
    );
    assert_eq!(
        version,
        reqwest::Version::HTTP_11,
        "a real plaintext-loopback client negotiates HTTP/1.1: {version:?}"
    );
    assert!(
        !body.contains("response.completed"),
        "provider exhaustion must not reach the consumer as a completed response: {body:?}"
    );
    assert!(
        !body.contains("\"error\"") && !body.contains("network_error"),
        "no provider or proxy error payload may be projected to the client: {body:?}"
    );
    next_capture(&mut no_response_a.captures, "consumer first no-response").await;
    next_capture(&mut no_response_b.captures, "consumer second no-response").await;
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

/// Positive control for the same real consumer: a healthy provider's complete
/// SSE response must still be read as a clean stream with its `response.completed`
/// terminal. Without this, a client that broke on every stream would look like a
/// fix for the no-response case.
#[tokio::test]
async fn bug_705d624_real_consumer_reads_a_healthy_sse_response_to_completion() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let no_response_a = start_no_response_upstream().await;
    let no_response_b = start_no_response_upstream().await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &no_response_a, &no_response_b, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.success, "h2_success").await;

    let (received, error, version) = read_front_response_consumer(ports.success).await;
    let body = String::from_utf8_lossy(&received);
    assert!(
        error.is_none(),
        "a healthy provider response must reach the consumer as a clean stream: {body:?}"
    );
    assert_eq!(
        version,
        reqwest::Version::HTTP_11,
        "a real plaintext-loopback client negotiates HTTP/1.1: {version:?}"
    );
    assert!(
        body.contains("response.completed"),
        "a healthy provider response must carry its completed terminal: {body:?}"
    );
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

#[tokio::test]
async fn bug_705d624_real_upstream_http_502_is_not_forwarded_to_client() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let mut bad_gateway_a = start_controlled_upstream(ProviderMode::UpstreamBadGateway).await;
    let mut bad_gateway_b = start_controlled_upstream(ProviderMode::UpstreamBadGateway).await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &bad_gateway_a, &bad_gateway_b, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

    assert_final_provider_http_error(
        &client,
        ports.exhausted,
        false,
        502,
        r#"{"error":{"type":"upstream_gateway_error","message":"controlled upstream 502"}}"#,
    )
    .await;
    next_capture(
        &mut bad_gateway_a.captures,
        "first actual HTTP 502 upstream",
    )
    .await;
    next_capture(
        &mut bad_gateway_b.captures,
        "second actual HTTP 502 upstream",
    )
    .await;
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

#[tokio::test]
async fn bug_705d624_aborted_provider_stream_never_projects_network_error_to_client() {
    let success = start_controlled_upstream(ProviderMode::Success).await;
    let mut aborted_a = start_aborted_sse_upstream().await;
    let mut aborted_b = start_aborted_sse_upstream().await;
    let ports = H2Ports::allocate();
    let config = write_h2_config(&ports, &success, &aborted_a, &aborted_b, "");
    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config, ports.all());
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

    // An aborted provider stream is a provider transport failure. It must stay in the
    // typed Error chain: the client must never receive HTTP 502, a `network_error`
    // code, or a `response.failed` frame.
    assert_no_front_http_headers(ports.exhausted, false).await;
    let (received, error, _) = read_front_response_consumer(ports.exhausted).await;
    let body = String::from_utf8_lossy(&received);
    assert!(
        error.is_some(),
        "truncated provider SSE must abort the client transfer: {body:?}"
    );
    assert!(
        !body.is_empty() && body.split_inclusive("\n\n").all(h2_transport_keepalive),
        "truncated provider SSE may deliver only transport comments: {body:?}"
    );
    next_capture(&mut aborted_a.captures, "first aborted provider stream").await;
    next_capture(&mut aborted_b.captures, "second aborted provider stream").await;
    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

async fn assert_no_front_http_headers(port: u16, stream: bool) {
    assert!(
        !stream,
        "only a non-streaming client is closed without HTTP response bytes"
    );
    let response = read_front_response(port, stream).await;
    assert!(
        response.is_empty(),
        "stream={stream} expected zero HTTP response bytes, got {}",
        String::from_utf8_lossy(&response)
    );
}

async fn assert_final_provider_http_error(
    client: &reqwest::Client,
    port: u16,
    stream: bool,
    expected_status: u16,
    expected_body: &str,
) -> Value {
    let response = client
        .post(format!("http://127.0.0.1:{port}/v1/responses"))
        .json(&json!({
            "model": "client-test",
            "input": "final provider error",
            "stream": stream,
        }))
        .send()
        .await
        .expect("complete final Provider HTTP error must reach the client boundary");
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = response.text().await.expect("complete client HTTP body");
    if stream && status == ReqwestStatusCode::OK {
        assert!(
            content_type.starts_with("text/event-stream"),
            "uncommitted stream must keep the SSE boundary: {content_type}"
        );
        let data = body
            .lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .collect::<Vec<_>>();
        assert_eq!(data.len(), 1, "{body}");
        let projected: Value = serde_json::from_str(data[0]).unwrap();
        let provider_body: Value = serde_json::from_str(expected_body).unwrap();
        let provider_error = &provider_body["error"];
        assert_eq!(projected["type"], "error", "{body}");
        assert_eq!(projected["sequence_number"], 0, "{body}");
        assert_eq!(projected["error"], *provider_error, "{body}");
        assert_eq!(projected["message"], provider_error["message"], "{body}");
        assert_eq!(projected["code"], provider_error["code"], "{body}");
        assert!(!body.contains("[DONE]"), "{body}");
    } else {
        assert_eq!(status.as_u16(), expected_status);
        assert_eq!(body, expected_body);
    }
    json!({"status": status.as_u16(), "content_type": content_type, "body": body})
}

/// A streaming client must observe an aborted transfer instead of a normal end of
/// stream: the response head and one SSE comment frame reach the transport, the body
/// keeps chunked framing, and the transfer never terminates with the final chunk. That
/// incomplete chunked body is the transport failure a client retries, so provider
/// exhaustion does not end the session.
async fn assert_front_sse_transport_break(port: u16) {
    let response = read_front_response(port, true).await;
    let text = String::from_utf8_lossy(&response).into_owned();
    assert!(
        text.starts_with("HTTP/1.1 200"),
        "streaming no-response must write the response head: {text:?}"
    );
    assert!(
        text.to_ascii_lowercase()
            .contains("content-type: text/event-stream"),
        "streaming no-response must keep the SSE boundary: {text:?}"
    );
    assert!(
        text.to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "streaming no-response must frame the break as an incomplete chunked body: {text:?}"
    );
    assert!(
        (text.contains(":\n\n") || text.contains(": keepalive\n\n"))
            && !text.contains("provider")
            && !text.contains("transport break"),
        "streaming no-response must flush neutral SSE framing without control facts: {text:?}"
    );
    assert!(
        !text.ends_with("0\r\n\r\n"),
        "streaming no-response must abort the transfer instead of terminating it: {text:?}"
    );
}

async fn read_front_response(port: u16, stream: bool) -> Vec<u8> {
    let payload = serde_json::to_string(
        &json!({"model":"client-test","input":"upstream no response","stream":stream}),
    )
    .unwrap();
    let mut socket = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // Keep the HTTP/1.1 default persistent connection so the response framing, not the
    // connection close, carries the transfer boundary: a close-delimited EOF would
    // otherwise be indistinguishable from an aborted transfer.
    let request = format!(
        "POST /v1/responses HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        payload.len(), payload
    );
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut received = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        match timeout(Duration::from_secs(45), socket.read(&mut buffer)).await {
            Ok(Ok(0)) | Ok(Err(_)) => break,
            Ok(Ok(count)) => received.extend_from_slice(&buffer[..count]),
            Err(_) => panic!("front connection must terminate before timeout"),
        }
    }
    received
}

/// Drive the public `/v1/responses` streaming entry through the real `reqwest`
/// consumer instead of a raw socket, and report the decoded body bytes and the
/// terminal outcome. A clean end of body is `Ok(None)`; a truncated/incomplete
/// transfer surfaces as `Err`. Returning the terminal outcome lets a test assert
/// the consumer-visible classification rather than only the wire bytes.
async fn read_front_response_consumer(
    port: u16,
) -> (Vec<u8>, Option<reqwest::Error>, reqwest::Version) {
    // A fresh client per request forces a real per-request protocol negotiation
    // instead of reusing the health-check client's pooled connection.
    let client = reqwest::Client::new();
    let response = timeout(
        Duration::from_secs(10),
        client
            .post(format!("http://127.0.0.1:{port}/v1/responses"))
            .json(&json!({"model":"client-test","input":"upstream no response","stream":true}))
            .send(),
    )
    .await
    .expect("front response head must arrive before timeout")
    .expect("front response head must be a valid HTTP response");
    assert_eq!(response.status(), ReqwestStatusCode::OK);
    assert_eq!(
        response.headers()[reqwest::header::CONTENT_TYPE],
        "text/event-stream"
    );
    let version = response.version();
    let mut response = response;
    let mut received = Vec::new();
    let mut error = None;
    loop {
        match timeout(Duration::from_secs(10), response.chunk()).await {
            Ok(Ok(Some(chunk))) => received.extend_from_slice(&chunk),
            Ok(Ok(None)) => break,
            Ok(Err(error_chunk)) => {
                error = Some(error_chunk);
                break;
            }
            Err(_) => panic!("front consumer stream must terminate before timeout"),
        }
    }
    (received, error, version)
}

fn h2_multimodal_request(prompt: &str) -> Value {
    json!({
        "model": "client-test",
        "input": [{
            "role": "user",
            "content": [
                {"type":"input_text","text":prompt},
                {"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAusB9Y9Zl1sAAAAASUVORK5CYII="}
            ]
        }]
    })
}

#[tokio::test]
async fn h2_p6_cli_controlled_upstream_replay_covers_equivalence_baseline() {
    assert_eq!(H2_SCENARIOS.len(), 6);

    let mut success = start_controlled_upstream(ProviderMode::Success).await;
    let mut failure_a =
        start_controlled_upstream(ProviderMode::Failure { label: "failure-a" }).await;
    let mut failure_b =
        start_controlled_upstream(ProviderMode::Failure { label: "failure-b" }).await;
    let ports = H2Ports::allocate();
    let config_path = write_h2_config(&ports, &success, &failure_a, &failure_b, "");

    let client = reqwest::Client::new();
    let mut cli = start_cli_server(&config_path, ports.all());
    wait_for_health(&client, &mut cli, ports.success, "h2_success").await;
    wait_for_health(&client, &mut cli, ports.reselect, "h2_reselect").await;
    wait_for_health(&client, &mut cli, ports.exhausted, "h2_exhausted").await;

    let json_request = json!({
        "model": "client-test",
        "input": "json baseline",
        "metadata": {"h2_case": "json_baseline"}
    });
    let json_response = client
        .post(format!("http://127.0.0.1:{}/v1/responses", ports.success))
        .json(&json_request)
        .send()
        .await
        .unwrap();
    assert_eq!(json_response.status(), ReqwestStatusCode::OK);
    assert_eq!(
        json_response.headers()["content-type"].to_str().unwrap(),
        "application/json"
    );
    let json_client_body_text = json_response.text().await.unwrap();
    let json_client_body: Value = serde_json::from_str(&json_client_body_text).unwrap();
    assert_eq!(json_client_body, json!({"id":"h2_json","output_text":"ok"}));
    assert!(
        !json_client_body_text.contains("V3")
            && !json_client_body_text.contains("routecodex")
            && !json_client_body_text.contains("debug"),
        "client normal JSON body must not carry debug/control state"
    );
    let json_capture = next_capture(&mut success.captures, "json success").await;
    assert_eq!(
        json_capture.authorization.as_deref(),
        Some("Bearer h2-success-secret")
    );
    assert_eq!(json_capture.accept.as_deref(), Some("application/json"));
    assert_eq!(json_capture.body["model"], "wire-success");
    // Responses -> Responses is same-protocol Direct.  ReqInbound preserves the
    // client protocol field; Chat-canonical projection belongs to Relay/provider
    // protocol conversion and must not be invented on the Direct path.
    assert_eq!(
        json_capture.body["input"],
        json!("json baseline"),
        "same-protocol Direct must preserve the Responses input field shape"
    );
    assert_eq!(json_capture.body["metadata"], json_request["metadata"]);
    assert_no_internal_wire_fields(&json_capture.body);
    let (_, json_provider_body) = json_capture.response.as_ref().unwrap();

    let sse_request = json!({
        "model": "client-test",
        "input": "sse baseline",
        "stream": true,
        "metadata": {"h2_case": "sse_baseline"}
    });
    let sse_response = client
        .post(format!("http://127.0.0.1:{}/v1/responses", ports.success))
        .json(&sse_request)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_response.status(), ReqwestStatusCode::OK);
    assert_eq!(
        sse_response.headers()["content-type"].to_str().unwrap(),
        "text/event-stream"
    );
    let sse_body = sse_response.text().await.unwrap();
    assert!(sse_body.contains(
        "event: response.created\ndata: {\"type\":\"response.created\",\"id\":\"h2_sse\"}"
    ));
    assert!(sse_body.contains(
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}"
    ));
    let events = sse_events(&sse_body);
    let [("response.created", _), ("response.output_text.delta", _), ("response.completed", completed)] =
        events.as_slice()
    else {
        panic!("expected created, text, and one completed SSE event: {events:?}");
    };
    // The terminal event carries the materialized usage counters, and JSON key
    // order is not part of the protocol, so compare the decoded payload instead
    // of a byte-exact line. output_tokens must be present: a client that cannot
    // parse it retries the stream instead of seeing a valid terminal response.
    assert_eq!(completed["type"], json!("response.completed"));
    assert_eq!(completed["response"]["id"], json!("h2_sse"));
    assert_eq!(completed["response"]["status"], json!("completed"));
    assert!(
        completed["response"]["usage"]["output_tokens"].is_u64(),
        "terminal event must materialize numeric usage: {completed}"
    );
    assert!(!sse_body.contains("data: [DONE]"), "{sse_body}");
    let sse_capture = next_capture(&mut success.captures, "sse success").await;
    assert_eq!(sse_capture.accept.as_deref(), Some("text/event-stream"));
    assert_eq!(sse_capture.body["model"], "wire-success");
    assert_eq!(sse_capture.body["stream"], true);
    assert_no_internal_wire_fields(&sse_capture.body);
    let (_, sse_provider_body) = sse_capture.response.as_ref().unwrap();

    let reselect_request = h2_multimodal_request("target local reselection");
    let reselect_response = client
        .post(format!("http://127.0.0.1:{}/v1/responses", ports.reselect))
        .json(&reselect_request)
        .send()
        .await
        .unwrap();
    assert_eq!(reselect_response.status(), ReqwestStatusCode::OK);
    let reselect_body: Value = reselect_response.json().await.unwrap();
    assert_eq!(reselect_body, json!({"id":"h2_json","output_text":"ok"}));
    let first_failure = next_capture(&mut failure_a.captures, "reselect first failure").await;
    assert_eq!(
        first_failure.authorization.as_deref(),
        Some("Bearer h2-failure-a-secret")
    );
    assert_eq!(first_failure.body["model"], "wire-failure-a");
    assert_eq!(first_failure.body["input"], reselect_request["input"]);
    let reselect_success = next_capture(&mut success.captures, "reselect success").await;
    assert_eq!(
        reselect_success.authorization.as_deref(),
        Some("Bearer h2-success-secret")
    );
    assert_eq!(reselect_success.body["model"], "wire-success");
    assert_eq!(reselect_success.body["input"], reselect_request["input"]);
    assert_no_extra_capture(&mut failure_a.captures, "reselect failed Provider");
    assert_no_extra_capture(&mut success.captures, "reselect successor");
    assert_no_extra_capture(
        &mut failure_b.captures,
        "default-pool Provider during classified reselection",
    );

    // The exhausted lane has no eligible candidate left, so the final complete
    // Provider 503 is projected with its real status and body.
    let exhausted_client_response = assert_final_provider_http_error(
        &client,
        ports.exhausted,
        false,
        503,
        r#"{"error":"controlled_failure-b"}"#,
    )
    .await;
    let exhausted_first = next_capture(&mut failure_a.captures, "exhaustion first").await;
    assert_eq!(exhausted_first.body["model"], "wire-failure-a");
    assert_eq!(exhausted_first.body["input"], "final provider error");
    let exhausted_second = next_capture(&mut failure_b.captures, "exhaustion second").await;
    assert_eq!(exhausted_second.body["model"], "wire-failure-b");
    assert_eq!(exhausted_second.body["input"], "final provider error");
    assert_no_extra_capture(&mut failure_a.captures, "exhaustion first Provider");
    assert_no_extra_capture(&mut failure_b.captures, "exhaustion final Provider");
    let (exhausted_provider_status, exhausted_provider_body) = exhausted_second.response.unwrap();

    let dry_run_response = client
        .post(format!(
            "http://127.0.0.1:{}/_routecodex/debug/dry-run",
            ports.success
        ))
        .json(&json!({
            "fixture_id": "h2-dry-run",
            "method": "POST",
            "path": "/v1/responses",
            "request_payload": {
                "model": "client-test",
                "input": "dry run",
                "authorization": "Bearer dry-run-request-secret"
            },
            "response_payload": {
                "id": "h2_dry_run",
                "output_text": "dry control",
                "api_key": "dry-run-response-secret"
            }
        }))
        .send()
        .await
        .unwrap();
    let dry_run_status = dry_run_response.status();
    let dry_run_body_text = dry_run_response.text().await.unwrap();
    assert_eq!(
        dry_run_status,
        ReqwestStatusCode::OK,
        "dry-run response body: {dry_run_body_text}"
    );
    let dry_run: Value = serde_json::from_str(&dry_run_body_text).unwrap();
    assert_eq!(dry_run["dry_run"]["terminal_effect"], "no_network_send");
    assert_eq!(dry_run["dry_run"]["provider_pipeline_executed"], true);
    assert_eq!(dry_run["dry_run"]["provider_network_send"], false);
    assert_eq!(dry_run["dry_run"]["stopped_before_network_send"], true);
    assert_eq!(dry_run["dry_run"]["stopped_before_provider_send"], true);
    let dry_nodes = dry_run["dry_run"]["node_ids"].as_array().unwrap();
    for node in [
        "V3Provider12ResponsesWirePayload",
        "V3Transport13ResponsesHttpRequest",
        "V3DryRunNoNetworkTerminalEffect",
        "V3ProviderResp14Raw",
        "V3Resp15ClientPayload",
        "V3Server16HttpFrame",
    ] {
        assert!(dry_nodes.iter().any(|value| value == node), "{node}");
    }
    let dry_run_serialized = serde_json::to_string(&dry_run).unwrap();
    assert!(dry_run_serialized.contains("dry-run-request-secret"));
    sleep(Duration::from_millis(50)).await;
    assert_no_extra_capture(&mut success.captures, "success after dry run");
    assert_no_extra_capture(&mut failure_a.captures, "failure-a after dry run");
    assert_no_extra_capture(&mut failure_b.captures, "failure-b after dry run");

    let logs: Value = client
        .get(format!(
            "http://127.0.0.1:{}/_routecodex/debug/logs",
            ports.success
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let log_text = serde_json::to_string(&logs).unwrap();
    let reselect_events: Vec<_> = logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| {
            event["server_id"] == "h2_reselect"
                && event["node_id"] == "V3Router07OpaqueTargetHitOnce"
        })
        .collect();
    let [route_hit] = reselect_events.as_slice() else {
        panic!("expected one Virtual Router hit for the reselection request: {reselect_events:?}");
    };
    let reselect_request_id = route_hit["request_id"].as_str().unwrap();
    assert_eq!(
        logs["logs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["request_id"] == reselect_request_id
                && event["node_id"] == "V3TargetLocalReselected")
            .count(),
        1,
        "request {reselect_request_id} must reselect once inside its selected target"
    );
    for node in [
        "V3Server03HttpRequestRaw",
        "V3Provider12ResponsesWirePayload",
        "V3Transport13ResponsesHttpRequest",
        "V3ProviderResp14Raw",
        "V3Resp15ClientPayload",
        "V3Server16HttpFrame",
    ] {
        assert!(log_text.contains(node), "{node}");
    }
    let snapshots: Value = client
        .get(format!(
            "http://127.0.0.1:{}/_routecodex/debug/snapshots",
            ports.success
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let live_snapshots = snapshots["snapshots"].as_array().unwrap();
    assert!(
        !live_snapshots.is_empty(),
        "snapshots=true must retain live snapshots for the controlled replay harness"
    );
    assert!(serde_json::to_string(&snapshots)
        .unwrap()
        .contains("\"live\":true"));

    let request_ids = collect_request_ids(&logs);
    let evidence = json!({
        "feature_id": "v3.responses_direct_h2_equivalence_harness",
        "command": "npm run test:v3-h2-p6-controlled-replay",
        "expected_exit_code": 0,
        "scenarios": H2_SCENARIOS,
        "config": config_path.path.display().to_string(),
        "ports": {
            "success": ports.success,
            "reselect": ports.reselect,
            "exhausted": ports.exhausted,
        },
        "controlled_upstreams": {
            "success": success.base_url,
            "failure_a": failure_a.base_url,
            "failure_b": failure_b.base_url,
        },
        "request_ids": request_ids,
        "payload_observations": {
            "json": {
                "client_request": json_request,
                "provider_wire_request": json_capture.body,
                "authorization_present": json_capture.authorization.is_some(),
                "provider_raw_response": serde_json::from_str::<Value>(json_provider_body).unwrap(),
                "client_response": json_client_body
            },
            "sse": {
                "client_request": sse_request,
                "provider_wire_request": sse_capture.body,
                "authorization_present": sse_capture.authorization.is_some(),
                "provider_raw_response": sse_provider_body,
                "client_response": sse_body
            },
            "target_local_reselection": {
                "request_id": reselect_request_id,
                "first_provider_wire_request": first_failure.body,
                "second_provider_wire_request": reselect_success.body,
                "client_response": reselect_body
            },
            "default_pool_exhaustion": {
                "first_provider_wire_request": exhausted_first.body,
                "second_provider_wire_request": exhausted_second.body,
                "final_provider_response": {
                    "status": exhausted_provider_status,
                    "body": exhausted_provider_body
                },
                "client_response": exhausted_client_response
            },
            "dry_run": dry_run
        },
        "observations": {
            "json_provider_wire_model": json_capture.body["model"],
            "sse_provider_wire_model": sse_capture.body["model"],
            "dry_run_provider_pipeline_executed": dry_run["dry_run"]["provider_pipeline_executed"],
            "dry_run_provider_network_send": dry_run["dry_run"]["provider_network_send"]
        }
    });
    let observations = &evidence["payload_observations"];
    assert_eq!(
        (
            observations["sse"]["provider_raw_response"]
                .as_str()
                .unwrap()
                .ends_with("data: [DONE]\n\n"),
            observations["sse"]["client_response"]
                .as_str()
                .unwrap()
                .contains("data: [DONE]"),
            &observations["default_pool_exhaustion"]["client_response"]["status"],
            &observations["default_pool_exhaustion"]["client_response"]["body"],
        ),
        (
            true,
            false,
            &json!(503),
            &json!(r#"{"error":"controlled_failure-b"}"#)
        ),
        "evidence must reflect the independently observed provider and client responses"
    );
    let exhaustion = &observations["default_pool_exhaustion"];
    for field in ["status", "body"] {
        assert_eq!(
            exhaustion["final_provider_response"][field], exhaustion["client_response"][field],
            "exhaustion must preserve the final provider's {field}"
        );
    }
    let evidence_path = write_evidence_artifact(evidence);
    println!(
        "H2 P6 controlled replay evidence: {}",
        evidence_path.display()
    );

    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

#[tokio::test]
async fn responses_relay_sse_preserves_json_looking_apply_patch_input() {
    // This is freeform text, even though it parses as JSON and names a field
    // used by the legacy apply_patch wrapper.
    let input = r#"{ "patch": "keep \u4e2d exactly", "input": "literal" }"#.to_string();
    let mut success = start_controlled_upstream(ProviderMode::CustomToolCall {
        input: input.clone(),
    })
    .await;
    let failure_a = start_controlled_upstream(ProviderMode::Failure { label: "failure-a" }).await;
    let failure_b = start_controlled_upstream(ProviderMode::Failure { label: "failure-b" }).await;
    let ports = H2Ports::allocate();
    let config_path = write_h2_config(
        &ports,
        &success,
        &failure_a,
        &failure_b,
        "responses = { process = \"chat\", streaming = \"client\" }",
    );
    let client = reqwest::Client::new();
    let tools = json!([{"type":"custom","name":"apply_patch","format":{"type":"text"}}]);
    let mut cli = start_cli_server(&config_path, ports.all());
    wait_for_health(&client, &mut cli, ports.success, "h2_success").await;

    let response = client
        .post(format!("http://127.0.0.1:{}/v1/responses", ports.success))
        .json(&json!({"model":"client-test", "input":"make a patch", "tools":tools, "stream":true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert_eq!(status, ReqwestStatusCode::OK, "{body}");
    let added = sse_data_payload(&body, "response.output_item.added");
    assert_eq!(
        added["item"]["input"].as_str(),
        Some(input.as_str()),
        "{body}"
    );
    let completed = sse_data_payload(&body, "response.completed");
    let item = &completed["response"]["output"][0];
    assert_eq!(item["type"], "custom_tool_call", "{body}");
    assert_eq!(item["name"], "apply_patch", "{body}");
    assert_eq!(item["call_id"], "call_patch", "{body}");
    assert_eq!(item["input"].as_str(), Some(input.as_str()), "{body}");
    let capture = next_capture(&mut success.captures, "apply_patch SSE").await;
    assert_eq!(capture.body["stream"], true);
    assert!(
        capture.body["tools"]
            .as_array()
            .is_some_and(|items| items.iter().any(|entry| { entry["name"] == "apply_patch" })),
        "provider tool declaration changed: {:?}",
        capture.body
    );

    for output in [
        "patch rejected: context mismatch in /tmp/含 空格.txt\r\nold",
        "Success. Updated /tmp/含 空格.txt\r\n",
    ] {
        let followup = client
            .post(format!("http://127.0.0.1:{}/v1/responses", ports.success))
            .json(&json!({
                "model":"client-test", "stream":false, "tools":tools,
                "input":[
                    {"role":"user","content":"make a patch"},
                    item,
                    {"type":"custom_tool_call_output","call_id":"call_patch","output":output}
                ]
            }))
            .send()
            .await
            .unwrap();
        let status = followup.status();
        let body = followup.text().await.unwrap();
        assert_eq!(status, ReqwestStatusCode::OK, "{body}");
        let followup_capture = next_capture(&mut success.captures, "apply_patch followup").await;
        assert!(
            followup_capture.body["input"]
                .as_array()
                .is_some_and(|items| items.iter().any(|entry| {
                    entry["call_id"] == "call_patch" && entry["output"] == output
                })),
            "provider-bound output changed: {:?}",
            followup_capture.body
        );
        assert!(
            followup_capture.body["input"]
                .as_array()
                .is_some_and(|items| items.iter().any(|entry| {
                    entry["type"] == "custom_tool_call"
                        && entry["name"] == "apply_patch"
                        && entry["call_id"] == "call_patch"
                        && entry["input"] == input
                })),
            "provider-bound call changed: {:?}",
            followup_capture.body
        );
    }

    drop(cli);
    wait_ports_closed(&client, &ports.all()).await;
}

async fn controlled_responses_upstream(
    State(state): State<Arc<ProviderState>>,
    headers: HeaderMap,
    body: String,
) -> Response<Body> {
    let parsed = serde_json::from_str::<Value>(&body).unwrap_or_else(|_| json!({"raw": body}));
    let response = match &state.mode {
        ProviderMode::CustomToolCall { .. }
            if parsed["input"].as_array().is_some_and(|items| items.iter().any(|entry| {
                entry["type"] == "custom_tool_call_output" && entry["call_id"] == "call_patch"
            })) =>
        {
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "application/json")
                .body(r#"{"id":"resp_patch_followup","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"done"}]},{"type":"reasoning","summary":[{"type":"summary_text","text":"patch complete"}]}]}"#.to_owned())
                .unwrap()
        }
        ProviderMode::CustomToolCall { input } => {
            let item = json!({
                "type": "custom_tool_call", "id": "item_patch", "call_id": "call_patch",
                "name": "apply_patch", "input": input
            });
            let added = json!({"type":"response.output_item.added", "output_index":0, "item":item});
            let completed = json!({
                "type":"response.completed",
                "response":{"id":"resp_patch", "status":"completed", "output":[item]}
            });
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(format!(
                    "event: response.output_item.added\ndata: {added}\n\nevent: response.completed\ndata: {completed}\n\ndata: [DONE]\n\n"
                ))
                .unwrap()
        }
        ProviderMode::Success if parsed.get("stream").and_then(Value::as_bool) == Some(true) => {
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(
                    "event: response.created\ndata: {\"type\":\"response.created\",\"id\":\"h2_sse\"}\n\nevent: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"h2_sse\",\"status\":\"completed\",\"output\":[{\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"sse complete\"}]}]}}\n\ndata: [DONE]\n\n".to_owned(),
                )
                .unwrap()
        }
        ProviderMode::Success => Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/json")
            .body(r#"{"id":"h2_json","output_text":"ok"}"#.to_owned())
            .unwrap(),
        ProviderMode::Failure { label } => Response::builder()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .header("content-type", "application/json")
            .body(format!(r#"{{"error":"controlled_{label}"}}"#))
            .unwrap(),
        ProviderMode::RateLimited => Response::builder()
            .status(StatusCode::TOO_MANY_REQUESTS)
            .header("content-type", "application/json")
            .body(r#"{"error":{"type":"rate_limit_error","code":"rate_limit_error","message":"controlled rate limit"}}"#.to_owned())
            .unwrap(),
        ProviderMode::UpstreamBadGateway => Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .header("content-type", "application/json")
            .body(r#"{"error":{"type":"upstream_gateway_error","message":"controlled upstream 502"}}"#.to_owned())
            .unwrap(),
    };
    state
        .captures
        .send(ProviderCapture {
            authorization: headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned),
            accept: headers
                .get("accept")
                .and_then(|value| value.to_str().ok())
                .map(ToOwned::to_owned),
            body: parsed,
            response: Some((response.status().as_u16(), response.body().clone())),
        })
        .unwrap();
    response.map(Body::from)
}

async fn start_controlled_upstream(mode: ProviderMode) -> ControlledUpstream {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let app = Router::new()
        .route("/v1/responses", post(controlled_responses_upstream))
        .with_state(Arc::new(ProviderState {
            mode,
            captures: captures_tx,
        }));
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
            .unwrap();
    });
    ControlledUpstream {
        base_url: format!("http://{address}/v1"),
        captures: captures_rx,
        shutdown: Some(shutdown_tx),
    }
}

async fn start_no_response_upstream() -> ControlledUpstream {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let (socket, _) = accepted.unwrap();
                    captures_tx.send(ProviderCapture {
                        authorization: None,
                        accept: None,
                        body: json!({"transport_connected": true}),
                        response: None,
                    }).unwrap();
                    drop(socket);
                }
            }
        }
    });
    ControlledUpstream {
        base_url: format!("http://{address}/v1"),
        captures: captures_rx,
        shutdown: Some(shutdown_tx),
    }
}

/// A provider that commits an SSE response head and one frame, then aborts the body.
/// The runtime reads an incomplete provider stream, which is a provider transport
/// failure and must stay provider-private.
async fn start_aborted_sse_upstream() -> ControlledUpstream {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (captures_tx, captures_rx) = mpsc::unbounded_channel();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => break,
                accepted = listener.accept() => {
                    let (mut socket, _) = accepted.unwrap();
                    captures_tx.send(ProviderCapture {
                        authorization: None,
                        accept: None,
                        body: json!({"transport_connected": true}),
                        response: None,
                    }).unwrap();
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
                    let frame = "event: response.created\ndata: {\"type\":\"response.created\",\"id\":\"h2_aborted\"}\n\n";
                    let chunk = format!("{:x}\r\n{}\r\n", frame.len(), frame);
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(chunk.as_bytes()).await;
                    // Abort the body: no terminating chunk and no `[DONE]`.
                    drop(socket);
                }
            }
        }
    });
    ControlledUpstream {
        base_url: format!("http://{address}/v1"),
        captures: captures_rx,
        shutdown: Some(shutdown_tx),
    }
}

#[derive(Debug, Clone, Copy)]
struct H2Ports {
    success: u16,
    reselect: u16,
    exhausted: u16,
}

impl H2Ports {
    fn allocate() -> Self {
        Self {
            success: free_port(),
            reselect: free_port(),
            exhausted: free_port(),
        }
    }

    fn all(self) -> Vec<u16> {
        vec![self.success, self.reselect, self.exhausted]
    }
}

#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;
use test_ports::free_port;

fn h2_transport_keepalive(frame: &str) -> bool {
    matches!(frame, ":\n\n" | ": keepalive\n\n")
}

fn sse_events(body: &str) -> Vec<(&str, Value)> {
    assert!(
        !body.contains('\r'),
        "expected canonical LF SSE framing: {body:?}"
    );
    body.split_inclusive("\n\n")
        .filter(|frame| !h2_transport_keepalive(frame))
        .map(|frame| {
            assert!(
                frame.ends_with("\n\n"),
                "unterminated SSE business frame: {frame:?}"
            );
            let mut event = "";
            let mut data_lines = Vec::new();
            for line in frame.lines() {
                let (field, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "event" => event = value,
                    "data" => data_lines.push(value),
                    _ => {}
                }
            }
            let event = if event.is_empty() { "message" } else { event };
            let data = data_lines.join("\n");
            let payload = serde_json::from_str(&data)
                .unwrap_or_else(|error| panic!("event {event} data is not JSON: {error}; {data}"));
            (event, payload)
        })
        .collect()
}

fn sse_data_payload(body: &str, event: &str) -> Value {
    sse_events(body)
        .into_iter()
        .find_map(|(name, payload)| (name == event).then_some(payload))
        .unwrap_or_else(|| panic!("missing SSE event {event} in {body}"))
}

fn write_h2_config(
    ports: &H2Ports,
    success: &ControlledUpstream,
    failure_a: &ControlledUpstream,
    failure_b: &ControlledUpstream,
    success_responses_config: &str,
) -> H2Config {
    let config_dir = tempfile::Builder::new()
        .prefix("routecodex-v3-h2-")
        .tempdir()
        .unwrap();
    let path = config_dir.path().join("config.h2.toml");
    let exhausted_execution = format!(
        "{}\n[servers.h2_exhausted.execution.attempt_store]\nresidence_timeout_ms = 30000\n",
        hub_v1_server_execution("h2_exhausted")
    );
    fs::write(
        &path,
        format!(
            r#"
version = 3

[features]
responses_direct = true
debug_events = true

{hub_v1_declaration}

[debug]
log_console = false
snapshots = true
dry_run = true
retention = {{ raw_requests = 32, raw_responses = 32, events = 512 }}

[error.policies.target_pool_exhausted]
action = "project_client_error"

[servers.h2_success]
bind = "127.0.0.1"
port = {success_port}
routing_group = "h2_success"
endpoints = ["responses"]

{success_execution}

[servers.h2_reselect]
bind = "127.0.0.1"
port = {reselect_port}
routing_group = "h2_reselect"
endpoints = ["responses"]

{reselect_execution}

[servers.h2_exhausted]
bind = "127.0.0.1"
port = {exhausted_port}
routing_group = "h2_exhausted"
endpoints = ["responses"]

{exhausted_execution}

[providers.success]
type = "responses"
{success_responses_config}
base_url = "{success_base}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "success", env = "ROUTECODEX_V3_H2_SUCCESS_KEY" }}] }}

[providers.success.models.test]
wire_name = "wire-success"
aliases = ["client-test"]
capabilities = ["text", "tools", "vision"]
supports_streaming = true
supports_thinking = true
thinking = "optional"
max_tokens = 4096
max_context_tokens = 128000

[providers.failure_a]
type = "responses"
base_url = "{failure_a_base}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "failure-a", env = "ROUTECODEX_V3_H2_FAILURE_A_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000, probe_interval_ms = 1800000 }}

[providers.failure_a.models.test]
wire_name = "wire-failure-a"
supports_streaming = true

[providers.failure_a_reselect]
type = "responses"
base_url = "{failure_a_base}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "failure-a", env = "ROUTECODEX_V3_H2_FAILURE_A_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000, probe_interval_ms = 1800000 }}

[providers.failure_a_reselect.models.test]
wire_name = "wire-failure-a"
capabilities = ["text", "vision"]
supports_streaming = true

[providers.failure_b]
type = "responses"
base_url = "{failure_b_base}"
default_model = "test"
auth = {{ type = "api_key", entries = [{{ alias = "failure-b", env = "ROUTECODEX_V3_H2_FAILURE_B_KEY" }}] }}
health = {{ enabled = false, failure_threshold = 1, cooldown_ms = 5000, probe_interval_ms = 1800000 }}

[providers.failure_b.models.test]
wire_name = "wire-failure-b"
supports_streaming = true

[forwarders.h2_success]
model = "test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "success", model = "test", key = "success", priority = 1 }}
]

[forwarders.h2_reselect]
model = "test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "failure_a_reselect", model = "test", key = "failure-a", priority = 2 }},
  {{ kind = "provider_model", provider = "success", model = "test", key = "success", priority = 1 }}
]

[forwarders.h2_exhausted]
model = "test"
aliases = ["client-test"]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "failure_a", model = "test", key = "failure-a", priority = 2 }},
  {{ kind = "provider_model", provider = "failure_b", model = "test", key = "failure-b", priority = 1 }}
]

[route_groups.h2_success.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "h2_success", priority = 1 }}]

[route_groups.h2_success.pools.client_test]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "responses", models = ["client-test"] }}
targets = [{{ kind = "forwarder", id = "h2_success", priority = 1 }}]

[route_groups.h2_reselect.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "provider_model", provider = "failure_b", model = "test", key = "failure-b", priority = 1 }}]

[route_groups.h2_reselect.pools.multimodal]
selection = {{ strategy = "priority" }}
match = {{ precedence = 10, entry_protocol = "responses" }}
targets = [{{ kind = "forwarder", id = "h2_reselect", priority = 1 }}]

[route_groups.h2_exhausted.pools.default]
selection = {{ strategy = "priority" }}
targets = [{{ kind = "forwarder", id = "h2_exhausted", priority = 1 }}]

"#,
            success_port = ports.success,
            reselect_port = ports.reselect,
            exhausted_port = ports.exhausted,
            success_base = success.base_url,
            success_responses_config = success_responses_config,
            failure_a_base = failure_a.base_url,
            failure_b_base = failure_b.base_url,
            hub_v1_declaration = hub_v1_test_declaration(),
            success_execution = hub_v1_server_execution("h2_success"),
            reselect_execution = hub_v1_server_execution("h2_reselect"),
            // This fixture tests terminal transport privacy, including permanent
            // 429. Declare a finite recovery budget rather than relying on the
            // retired immediate-exhaustion behavior. Six seconds permits the
            // declared five-second cross-provider action gate to reach B once.
            exhausted_execution = exhausted_execution,
        ),
    )
    .unwrap();
    H2Config {
        path,
        _config_dir: config_dir,
    }
}

fn start_cli_server(config_path: &H2Config, _ports: Vec<u16>) -> CliProcess {
    let runtime_dir = tempfile::Builder::new()
        .prefix("h2-")
        .tempdir_in("/tmp")
        .expect("H2 lifecycle temp directory must be available");
    let temp_dir = runtime_dir.path();
    let state_root = temp_dir.join("state");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rccv3"))
        .args(["server", "start", "--foreground", "--config"])
        .arg(&config_path.path)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("ROUTECODEX_V3_H2_SUCCESS_KEY", "h2-success-secret")
        .env("ROUTECODEX_V3_H2_FAILURE_A_KEY", "h2-failure-a-secret")
        .env("ROUTECODEX_V3_H2_FAILURE_B_KEY", "h2-failure-b-secret")
        // Keep the debug sample writer inside the test-owned temp dir. The
        // sandbox denies the real `$HOME/.rcc/codex-samples` retention lock, and
        // a scoped child must not touch shared user state.
        .env("HOME", temp_dir)
        .env("TMPDIR", temp_dir)
        .env("TMP", temp_dir)
        .env("TEMP", temp_dir)
        .env("ROUTECODEX_V3_STATE_DIR", &state_root)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    eprintln!(
        "H2 CLI pid={} binary={} config={}",
        child.id(),
        env!("CARGO_BIN_EXE_rccv3"),
        config_path.path.display()
    );
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "rccv3 CLI server exited during startup"
    );
    CliProcess {
        child,
        _runtime_dir: runtime_dir,
    }
}

async fn wait_for_health(
    client: &reqwest::Client,
    cli: &mut CliProcess,
    port: u16,
    server_id: &str,
) {
    // A fixed iteration count made this a wall-clock budget under 8s, which a
    // loaded machine exceeds: startup has been measured at 10.46s while the
    // server is healthy throughout. Wait on a deadline instead so slow hosts
    // are not reported as broken servers.
    let mut last_observation;
    let deadline = Instant::now() + HEALTH_READY_TIMEOUT;
    loop {
        if let Some(status) = cli.child.try_wait().unwrap() {
            panic!("rccv3 CLI exited before health on {port}: {status}");
        }
        match client
            .get(format!("http://127.0.0.1:{port}/health"))
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                let body: Value = response.json().await.unwrap();
                assert_eq!(body["server_id"], server_id);
                assert_eq!(body["port"], port);
                return;
            }
            Ok(response) => {
                last_observation = format!("HTTP {}", response.status());
            }
            Err(error) => {
                last_observation = error.to_string();
            }
        }
        if Instant::now() >= deadline {
            panic!(
                "rccv3 CLI health did not become ready on {port} within {:?}; pid={}; last={last_observation}",
                HEALTH_READY_TIMEOUT,
                cli.child.id()
            );
        }
        sleep(Duration::from_millis(100)).await;
    }
}

async fn next_capture(
    captures: &mut mpsc::UnboundedReceiver<ProviderCapture>,
    label: &str,
) -> ProviderCapture {
    timeout(Duration::from_secs(2), captures.recv())
        .await
        .unwrap_or_else(|_| panic!("{label}: timed out waiting for controlled upstream capture"))
        .unwrap_or_else(|| panic!("{label}: controlled upstream capture channel closed"))
}

fn assert_no_extra_capture(captures: &mut mpsc::UnboundedReceiver<ProviderCapture>, label: &str) {
    match captures.try_recv() {
        Err(mpsc::error::TryRecvError::Empty) => {}
        other => panic!("{label}: expected no controlled upstream capture, got {other:?}"),
    }
}

fn assert_no_internal_wire_fields(body: &Value) {
    let serialized = serde_json::to_string(body).unwrap();
    for forbidden in [
        "routecodex",
        "V3",
        "node_trace",
        "error_chain",
        "debug_node",
        "provider_pipeline_executed",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "provider wire payload leaked internal field marker {forbidden}: {serialized}"
        );
    }
}

fn collect_request_ids(logs: &Value) -> Vec<String> {
    logs["logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["request_id"].as_str())
        .map(ToOwned::to_owned)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn write_evidence_artifact(value: Value) -> std::path::PathBuf {
    let dir =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/h2-p6-controlled-replay");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("latest-evidence.json");
    fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    path.canonicalize().unwrap()
}

async fn wait_ports_closed(client: &reqwest::Client, ports: &[u16]) {
    for port in ports {
        for _ in 0..40 {
            if client
                .get(format!("http://127.0.0.1:{port}/health"))
                .send()
                .await
                .is_err()
            {
                break;
            }
            sleep(Duration::from_millis(50)).await;
        }
        assert!(
            client
                .get(format!("http://127.0.0.1:{port}/health"))
                .send()
                .await
                .is_err(),
            "rccv3 CLI port {port} should close after scoped child termination"
        );
    }
}
