//! Public HTTP entry verification that repeated provider transport EOF
//! failures switch cleanly without triggering 1-hour provider cooldown in
//! either Direct (/v1/responses) or Relay (/v1/messages) mode.

use axum::{body::Body, http::StatusCode, response::Response, routing::post, Router};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{io::AsyncReadExt, sync::oneshot};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;
#[path = "../../../crates/routecodex-v3-runtime/tests/support/test_ports.rs"]
mod test_ports;

struct ScopedHome {
    previous: Option<OsString>,
    path: std::path::PathBuf,
}

impl ScopedHome {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "rcc-transport-neutral-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        let previous = std::env::var_os("HOME");
        std::env::set_var("HOME", &path);
        Self { previous, path }
    }
}

impl Drop for ScopedHome {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => std::env::set_var("HOME", value),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[tokio::test]
async fn repeated_transport_eof_switches_without_one_hour_cooldown_in_direct_and_relay() {
    let _home = ScopedHome::new("direct-relay");
    std::env::set_var("RCC_TRANSPORT_NEUTRAL_KEY", "test-key");

    let primary_hits = Arc::new(AtomicUsize::new(0));
    let backup_hits = Arc::new(AtomicUsize::new(0));

    // Primary mock: reads request bytes then drops the socket immediately without
    // writing an HTTP response, reproducing a SendRequest / EOF transport failure.
    let primary_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary_addr = primary_listener.local_addr().unwrap();
    let p_hits = primary_hits.clone();
    let (p_sd, mut p_stop) = oneshot::channel::<()>();
    let p_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut p_stop => break,
                accepted = primary_listener.accept() => {
                    let Ok((mut conn, _)) = accepted else { break; };
                    p_hits.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buf = [0_u8; 8192];
                        let _ = conn.read(&mut buf).await;
                        drop(conn);
                    });
                }
            }
        }
    });

    let backup_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backup_addr = backup_listener.local_addr().unwrap();
    let b_hits = backup_hits.clone();
    let (b_sd, b_stop) = oneshot::channel::<()>();
    let b_task = tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/responses",
            post(move || {
                let b_hits = b_hits.clone();
                async move {
                    b_hits.fetch_add(1, Ordering::SeqCst);
                    Response::builder()
                        .status(StatusCode::OK)
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({
                                "id": "resp_backup_transport_neutral",
                                "object": "response",
                                "status": "completed",
                                "model": "backup-wire",
                                "output": [{
                                    "type": "message",
                                    "role": "assistant",
                                    "content": [{"type": "output_text", "text": "backup ok"}]
                                }],
                                "usage": {"input_tokens": 2, "output_tokens": 2, "total_tokens": 4}
                            })
                            .to_string(),
                        ))
                        .unwrap()
                }
            }),
        );
        axum::serve(backup_listener, app)
            .with_graceful_shutdown(async {
                let _ = b_stop.await;
            })
            .await
            .unwrap();
    });

    let listen_port = test_ports::free_port();
    let source = format!(
        r#"
version = 3
{}

[servers.transport_neutral]
bind = "127.0.0.1"
port = {}
routing_group = "default"
endpoints = ["responses", "anthropic"]
{}

[providers.primary]
type = "responses"
base_url = "http://{primary_addr}/v1"
default_model = "primary-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "RCC_TRANSPORT_NEUTRAL_KEY" }}] }}
health = {{ enabled = true, failure_threshold = 10, cooldown_ms = 3600000 }}
[providers.primary.models."primary-wire"]
wire_name = "primary-wire"
capabilities = ["text"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000

[providers.backup]
type = "responses"
base_url = "http://{backup_addr}/v1"
default_model = "backup-wire"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "RCC_TRANSPORT_NEUTRAL_KEY" }}] }}
health = {{ enabled = true, failure_threshold = 10, cooldown_ms = 3600000 }}
[providers.backup.models."backup-wire"]
wire_name = "backup-wire"
capabilities = ["text"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000

[route_groups.default.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "primary", model = "primary-wire", key = "key1", priority = 2 }},
  {{ kind = "provider_model", provider = "backup", model = "backup-wire", key = "key1", priority = 1 }}
]
"#,
        hub_v1_fixture::hub_v1_test_declaration(),
        listen_port,
        hub_v1_fixture::hub_v1_server_execution("transport_neutral"),
    );

    let authoring = parse_v3_config_02_authoring(&source).unwrap();
    let manifest = compile_v3_config_05_manifest(authoring).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    for idx in 0..12 {
        let resp = client
            .post(format!("http://127.0.0.1:{listen_port}/v1/responses"))
            .json(&json!({"model": "primary-wire", "input": "ping", "stream": false}))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "direct request {idx} failed");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["output"][0]["content"][0]["text"], "backup ok");
    }

    for idx in 0..12 {
        let resp = client
            .post(format!("http://127.0.0.1:{listen_port}/v1/messages"))
            .header("anthropic-version", "2023-06-01")
            .json(&json!({
                "model": "primary-wire",
                "max_tokens": 64,
                "stream": false,
                "messages": [{"role": "user", "content": "ping"}]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "relay request {idx} failed");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(body["content"][0]["text"], "backup ok");
    }

    let pool: Value = client
        .get(format!(
            "http://127.0.0.1:{listen_port}/_routecodex/health/cooldown-pool"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let entries = pool["entries"].as_array().unwrap();
    assert!(
        entries.is_empty(),
        "repeated transport EOF must never place primary into cooldown-pool, got: {pool}"
    );
    assert_eq!(
        primary_hits.load(Ordering::SeqCst),
        24,
        "primary must remain routable for all 24 Direct+Relay requests"
    );
    assert_eq!(backup_hits.load(Ordering::SeqCst), 24);

    let _ = server.shutdown().await;
    let _ = p_sd.send(());
    let _ = b_sd.send(());
    let _ = p_task.await;
    let _ = b_task.await;
}
