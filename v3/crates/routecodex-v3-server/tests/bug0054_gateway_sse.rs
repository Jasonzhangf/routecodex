//! Public-entry regression for canonical issue `0054`.
//!
//! The controlled upstream answers HTTP 200 and then reports a failure inside
//! the SSE stream (`event: error`, `rate_limit_error`). Fixed-byte replay, no
//! real gateway:
//!
//! - `bug0054_client_receives_explicit_failure`: the client must never be left
//!   with an HTTP 200 head and no terminal event. It must observe a non-200
//!   status or an explicit terminal/error frame.
//! - `bug0054_terminal_preserves_rate_limit`: the `request.failed` terminal must
//!   keep the rate-limit signal in `error_category` instead of degrading it to
//!   `network_error`.

use super::*;

async fn bug0054_replay_gateway_sse_error(truncated: bool) -> (StatusCode, String, Value) {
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
    let mut response = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(45))
        .build()
        .unwrap()
        .post(format!("http://{}/v1/responses", handle.listeners[0].addr))
        .json(&json!({"model": C8BC12F_CLIENT_MODEL, "input": "test", "stream": true}))
        .send()
        .await
        .unwrap();
    let status = response.status();
    let mut wire = Vec::new();
    let end = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => wire.extend_from_slice(&chunk),
            result => break result,
        }
    };
    if truncated {
        let error = end.expect_err("transport break must not reach clean EOF");
        assert!(
            !error.is_timeout() && (error.is_body() || error.is_decode()),
            "{error:?}"
        );
    } else {
        assert!(end.expect("client must reach clean EOF").is_none());
    }
    let wire = String::from_utf8(wire).unwrap();
    eprintln!("[bug0054] status={status} wire={wire:?}");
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
    (status, wire, meta)
}

#[test]
fn bug0054_console_matches_gateway_request() {
    assert_gateway_console("bug0054_client_receives_explicit_failure", 502);
}

#[test]
fn bug0054_console_matches_transport_failure() {
    assert_gateway_console("bug0054_truncated_upstream_is_not_rate_limit", 200);
}

fn assert_gateway_console(case: &str, client_status: u16) {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([case, "--nocapture"])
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
    let (status, wire, meta) = bug0054_replay_gateway_sse_error(false).await;
    assert_eq!(meta["provider_status"], 200);
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let event: Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(event["type"], "error");
    assert_eq!(
        event["error"],
        json!({"type":"rate_limit_error","message":"slow down"})
    );
    assert_eq!(meta["error_category"], "rate_limit_error");
    assert_eq!(
        meta["observed_error"]["external_error_code"],
        "rate_limit_error"
    );
}

#[tokio::test]
async fn bug0054_truncated_upstream_is_not_rate_limit() {
    let (status, wire, meta) = bug0054_replay_gateway_sse_error(true).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!wire.contains("response.completed"));
    assert!(!wire.contains("rate_limit_error"));
    assert_eq!(meta["provider_status"], 200);
    assert_eq!(meta["error_category"], "network_error");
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
    let (_status, _wire, meta) = bug0054_replay_gateway_sse_error(false).await;
    assert_eq!(
        meta["observed_error"]["external_error_code"], "rate_limit_error",
        "the typed source must keep the upstream rate-limit code: {meta:#?}"
    );
    assert_eq!(
        meta["error_category"], "rate_limit_error",
        "the terminal error category must keep the rate-limit semantics instead of degrading to network_error: {meta:#?}"
    );
}
