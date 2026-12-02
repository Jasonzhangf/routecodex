use crate::*;
use bytes::Bytes;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

fn capture() -> FlightRecordCapture {
    FlightRecordCapture {
        request_id: "ws3-request".into(),
        listener: "test".into(),
        port: 19876,
        entry_protocol: "responses".into(),
        method: "POST".into(),
        endpoint: "/v1/responses".into(),
        client_headers: BTreeMap::new(),
        client_request: Arc::new(Bytes::from_static(
            br#"{"messages":[{"content":"keep me"}]}"#,
        )),
        attempts: vec![],
        triggers: BTreeSet::new(),
    }
}

#[test]
fn p5_ws3_triggers_and_shared_handles() {
    let mut c = capture();
    let bytes = Arc::clone(&c.client_request);
    assert!(Arc::ptr_eq(&bytes, &c.client_request));
    assert!(c
        .clone()
        .finish(FlightRecordOutcome::BusinessSuccess)
        .is_none());
    c.record_attempt(AttemptTraceRecord {
        upstream_status: Some(400),
        ..Default::default()
    });
    c.record_attempt(AttemptTraceRecord {
        upstream_status: Some(200),
        ..Default::default()
    });
    c.trigger(FlightRecordTrigger::CompatSelfHeal);
    c.trigger(FlightRecordTrigger::CompatSelfHeal);
    let bundle = c.finish(FlightRecordOutcome::BusinessSuccess).unwrap();
    assert_eq!(bundle.capture.triggers.len(), 2);
    let mut headers = BTreeMap::from([("X-RouteCodex-Debug".into(), " 1".into())]);
    assert!(!FlightRecordCapture::take_debug_header(&mut headers));
    assert!(headers.is_empty());
    let mut c = capture();
    c.client_headers
        .insert("x-routecodex-debug".into(), "1".into());
    assert!(c
        .finish(FlightRecordOutcome::BusinessSuccess)
        .unwrap()
        .capture
        .triggers
        .contains(&FlightRecordTrigger::ExplicitDebug));
    assert!(capture()
        .finish(FlightRecordOutcome::TransportFailure)
        .is_some());
}

#[test]
fn p5_ws3_sanitization_and_fail_closed() {
    let mut sanitizer = flight_record_sanitize::FlightRecordSanitizer::default();
    let input = json!({"Authorization":"Bearer secret123", "Proxy-Authorization":"Basic proxy123", "X-API-Key":"key123", "Cookie":"session=cookie123", "Set-Cookie":"session=set123", "access_token":"access123", "refresh-token":"refresh123", "url":"https://user:pass@host/path?api_key=query123&ok=yes", "api key":"spaced123", "x-access-token":"headeraccess123", "uri":"https://example.test?key=generickey&signature=sign123", "error":"echo secret123 and access123 and API key: textkey123", "tools":[{"name":"test", "arguments":{"value":7, "key":"business-key"}, "call_id":"id1"}]});
    let result = String::from_utf8(
        sanitizer
            .json(&serde_json::to_vec(&input).unwrap())
            .unwrap(),
    )
    .unwrap();
    for secret in [
        "secret123",
        "proxy123",
        "key123",
        "cookie123",
        "set123",
        "access123",
        "refresh123",
        "user:pass",
        "query123",
    ] {
        assert!(!result.contains(secret), "{secret}: {result}");
    }
    assert!(result.contains("call_id"));
    assert!(!result.contains("business-key"));
    assert!(result.contains("ok=yes"));
    assert!(sanitizer.json(b"not json secret123").is_err());
    assert!(sanitizer.sse(b"data: not-json\n\n").is_err());
}

#[tokio::test]
async fn p5_ws3_bundle_write_read_permissions_and_queue() {
    let root = std::env::temp_dir().join(format!("p5-ws3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let samples = Arc::new(V3CodexSampleStore::new(false, 100, true));
    let store = FlightRecordStore::new(Arc::clone(&samples), root.clone());
    let mut c = capture();
    c.trigger(FlightRecordTrigger::ExplicitDebug);
    let rejected = store
        .enqueue(
            c.clone()
                .finish(FlightRecordOutcome::BusinessSuccess)
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.failure, Some(FlightRecordFailure::QueueRejected));
    samples.persist_failures();
    let mut worker = samples.start_persist_worker().unwrap();
    c.record_attempt(AttemptTraceRecord {
        ordinal: 1,
        upstream_status: Some(500),
        provider_request: Some(Arc::new(Bytes::from_static(
            br#"{"access_token":"hidden"}"#,
        ))),
        provider_response: vec![Arc::new(Bytes::from_static(
            b"data: {\"error\":\"hidden\"}\n\ndata: [DONE]\n\n",
        ))],
        response_format: FlightRecordResponseFormat::Sse,
        ..Default::default()
    });
    let receipt = store
        .enqueue(c.finish(FlightRecordOutcome::BusinessSuccess).unwrap())
        .await
        .unwrap();
    assert!(receipt.failure.is_none(), "{receipt:?}");
    worker.wait_until_idle().await.unwrap();
    let dir = receipt.directory.unwrap();
    let read = FlightRecordStore::read(&dir).unwrap();
    assert!(read.manifest.replay_complete);
    assert!(read
        .artifacts
        .contains_key("attempts/1/provider-response.sse"));
    for (name, bytes) in read.artifacts {
        assert!(!String::from_utf8_lossy(&bytes).contains("hidden"));
        let expected = if name == "replay.sh" { 0o700 } else { 0o600 };
        assert_eq!(
            std::fs::metadata(dir.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            expected
        );
    }
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let mut c = capture();
    c.request_id = "incomplete".into();
    c.client_request = Arc::new(Bytes::from_static(b"bad-secret-json"));
    c.trigger(FlightRecordTrigger::ExplicitDebug);
    let receipt = store
        .enqueue(c.finish(FlightRecordOutcome::BusinessSuccess).unwrap())
        .await
        .unwrap();
    assert_eq!(
        receipt.failure,
        Some(FlightRecordFailure::SanitizationFailed)
    );
    let read = FlightRecordStore::read(&receipt.directory.unwrap()).unwrap();
    assert!(!read.manifest.replay_complete);
    assert!(!read.artifacts.contains_key("client-request.json"));
    assert!(String::from_utf8_lossy(&read.artifacts["replay.sh"]).contains("replay refused"));
    assert!(worker.shutdown().await.is_empty());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn p5_ws3_replay_shell_quoting() {
    let script = generate_flight_record_replay("POST", "/v1/a'$(touch /tmp/never-execute)", true);
    assert!(script.contains("'\"'\"'"));
    assert!(script.contains("printenv \"$credential_env\""));
    assert!(!script.contains("eval"));
    let mut child = std::process::Command::new("sh")
        .args(["-n"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}
