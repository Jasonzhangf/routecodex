use super::*;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response},
};

struct AccountUpgrade {
    authorization: &'static str,
    reject_status: Option<u16>,
}

impl AccountUpgrade {
    const A: Self = Self {
        authorization: "Bearer active-public-A",
        reject_status: None,
    };
    const B: Self = Self {
        authorization: "Bearer active-public-B",
        reject_status: None,
    };
}

impl Callback for AccountUpgrade {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        assert_eq!(request.headers()["authorization"], self.authorization);
        if let Some(status) = self.reject_status {
            let mut rejection = ErrorResponse::new(Some("ordinary upgrade refusal".into()));
            *rejection.status_mut() = status.try_into().unwrap();
            return Err(rejection);
        }
        Ok(response)
    }
}

const ROUTES: &str = r#"
[route_groups.active_public.pools.default]
targets = [{kind="provider_model",provider="controlled",model="wire",priority=1,weight=1}]
"#;

const FALLBACK_ROUTES: &str = r#"
[route_groups.active_public.pools.default]
targets = [
  {kind="provider_model",provider="controlled",model="wire",priority=2,weight=1},
  {kind="provider_model",provider="fallback",model="wire",priority=1,weight=1},
]
"#;

async fn start_rotation(protocol: &str, options: &str) -> Entry {
    start_rotation_with_fallback(protocol, options, false).await
}

async fn start_rotation_with_fallback(protocol: &str, options: &str, fallback: bool) -> Entry {
    Entry::start_with_protocol_and_pools_mode(
        "priority",
        0,
        "tail",
        if protocol == "openai_chat" {
            "openai_chat"
        } else {
            "responses"
        },
        &[],
        Some(if fallback { FALLBACK_ROUTES } else { ROUTES }),
        protocol == "responses_relay",
        FixtureOptions {
            provider: options,
            fallback_provider: fallback,
            ..FixtureOptions::default()
        },
    )
    .await
}

#[tokio::test]
async fn failed_provider_does_not_use_another_account_in_the_same_request() {
    let _home = LOCK.lock().await;
    for protocol in ["responses", "responses_relay", "openai_chat"] {
        let entry = start_rotation(
            protocol,
            r#"account_rotation = { members = ["A", "B", "C"] }"#,
        )
        .await;
        entry.script("A", &[Outcome::Account(403, "permission_error")]);
        let failed = entry.send("provider-failure", json!("one request")).await;
        let after_failure = entry.calls();
        let next = entry.request("independent-request").await;
        let calls = entry.calls();
        entry.stop().await;

        assert_eq!(after_failure, ["A"], "{protocol}: {failed:?}");
        assert_eq!(text(&next), "B", "{protocol}");
        assert_eq!(calls, ["A", "B"], "{protocol}");
    }
}

#[tokio::test]
async fn responses_dry_run_previews_a_rotated_provider_without_sending() {
    let _home = LOCK.lock().await;
    for relay in paths() {
        let entry = Entry::start_with_protocol_and_pools_mode(
            "priority",
            0,
            "tail",
            "responses",
            &[],
            Some(ROUTES),
            relay,
            FixtureOptions {
                provider: r#"account_rotation = { members = ["B", "A"] }"#,
                dry_run: true,
                ..FixtureOptions::default()
            },
        )
        .await;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let preview: Value = client
            .post(format!("{}/v1/responses", entry.base))
            .header("x-routecodex-dry-run", "provider-request")
            .json(&json!({"model":"controlled.wire","input":"preview a configured rotation"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(preview["object"], "routecodex.pipeline_dry_run");
        assert_eq!(preview["evidence"]["providerNetworkSend"], false);
        assert_eq!(preview["providerRequest"]["body"]["model"], "wire");
        assert!(entry.calls().is_empty());
        assert_eq!(
            client
                .get(format!("{}/health", entry.base))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let reply = entry.request("after-account-preview").await;
        let calls = entry.calls();
        entry.stop().await;
        assert_eq!(text(&reply), "B");
        assert_eq!(calls, ["B"]);
    }
}

#[tokio::test]
async fn failed_provider_switches_to_a_different_provider() {
    let _home = LOCK.lock().await;
    let routes = r#"
[route_groups.active_public.pools.default]
targets = [
  {kind="provider_model",provider="controlled",model="wire",priority=2,weight=1},
  {kind="provider_model",provider="fallback",model="wire",priority=1,weight=1},
]
"#;
    for relay in paths() {
        for status in [400, 403, 502] {
            let entry = Entry::start_with_protocol_and_pools_mode(
                "priority",
                0,
                "tail",
                "responses",
                &[],
                Some(routes),
                relay,
                FixtureOptions {
                    provider: r#"account_rotation = { members = ["A", "B"] }"#,
                    fallback_provider: true,
                    ..FixtureOptions::default()
                },
            )
            .await;
            entry.script("A", &[Outcome::Http(status)]);
            let result = entry.request("provider-failover").await;
            let calls = entry.calls();
            entry.stop().await;

            assert_eq!(text(&result), "C", "relay={relay} status={status}");
            assert_eq!(calls, ["A", "C"], "relay={relay} status={status}");
        }
    }
}

#[tokio::test]
async fn responses_direct_business_without_rotation_state_does_not_send() {
    use routecodex_v3_runtime::{
        build_v3_server_03_http_request_raw,
        execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug,
        register_responses_direct_hooks, V3ResponsesDirectRuntimeSharedState,
        V3ResponsesRelayProviderHealthHandle,
    };
    let _home = LOCK.lock().await;
    let entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["B", "A"] }"#,
    )
    .await;
    let port = entry.ports[0];
    let scope = routecodex_v3_error::V3ProviderFailureSessionScope::new(
        "active_public",
        "active_public",
        "missing-rotation",
    )
    .unwrap()
    .with_transport_handoff_scope("missing-rotation", port, 1)
    .unwrap();
    let mut request = build_v3_server_03_http_request_raw(
        "active_public".into(),
        scope,
        "missing-rotation".into(),
        "missing-rotation-exec".into(),
        "POST".into(),
        "/v1/responses".into(),
        json!({"model":"controlled.wire","input":"business requires rotation state"}),
    );
    request.port = Some(port);
    request.pipeline_id = Some("missing-rotation".into());
    let health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&entry.manifest);
    let result =
        execute_v3_responses_direct_runtime_kernel_with_shared_state_and_default_transport_debug(
            V3ResponsesDirectRuntimeSharedState::new(health.runtime_health()),
            &entry.manifest,
            request,
            register_responses_direct_hooks(),
            &routecodex_v3_debug::V3DebugRuntime::new(Default::default()).unwrap(),
            1_800_000_000_000,
        )
        .await;
    let calls = entry.calls();
    entry.stop().await;
    assert!(
        calls.is_empty(),
        "unexpected business provider sends: {calls:?}"
    );
    assert_ne!(result.client_payload.status, 200);
}

#[tokio::test]
async fn first_account_failure_advances_fresh_routed_and_explicit_requests() {
    let _home = LOCK.lock().await;
    for protocol in ["responses", "responses_relay", "openai_chat"] {
        let entry =
            start_rotation(protocol, r#"account_rotation = { members = ["A", "B"] }"#).await;

        let initial = entry.request("rotate-initial").await;
        entry.script("A", &[Outcome::Account(401, "invalid_api_key")]);
        let failed = entry.send("rotate-failure", json!("account failure")).await;
        let after_failure = entry.calls();
        let recovered = entry.request("rotate-independent").await;
        let preview: Value = reqwest::Client::new()
            .post(format!(
                "{}/_routecodex/diagnostics/virtual-router/dry-run",
                entry.base
            ))
            .json(&json!({"model":"client","input":"show the current account"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let (explicit_status, explicit) = entry
            .send_model("rotate-explicit", "controlled.wire", json!("explicit"))
            .await
            .expect("public explicit response");
        let calls = entry.calls();
        entry.stop().await;

        assert_eq!(failed.unwrap().0, StatusCode::UNAUTHORIZED);
        assert_eq!(after_failure, ["A", "A"]);
        assert_eq!(text(&initial), "A");
        assert_eq!(text(&recovered), "B");
        assert_eq!(preview["diagnostics"]["decision"]["selectedAuthAlias"], "B");
        assert_eq!(explicit_status, StatusCode::OK, "{explicit}");
        assert_eq!(text(&explicit), "B");
        assert_eq!(calls, ["A", "A", "B", "B"]);
    }
}

#[tokio::test]
async fn periodic_rotation_keeps_order_and_wraps_after_idle_windows() {
    let _home = LOCK.lock().await;
    let entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B", "C"], period_ms = 100 }"#,
    )
    .await;
    let mut replies = vec![text(&entry.request("rotation-a").await)];
    for session in ["rotation-b", "rotation-c", "rotation-wrap"] {
        tokio::time::sleep(Duration::from_millis(240)).await;
        replies.push(text(&entry.request(session).await));
    }
    let calls = entry.calls();
    entry.stop().await;
    assert_eq!(replies, ["A", "B", "C", "A"]);
    assert_eq!(calls, replies);
}

#[tokio::test]
async fn request_failure_keeps_the_current_account() {
    let _home = LOCK.lock().await;
    let entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    entry.script("A", &[Outcome::Http(400)]);
    let failure = entry.send("shape-error", json!("wrong shape")).await;
    let next = entry.request("new-after-shape-error").await;
    let calls = entry.calls();
    entry.stop().await;
    assert!(failure.is_err() || failure.unwrap().0 == StatusCode::BAD_REQUEST);
    assert_eq!(text(&next), "A");
    assert_eq!(calls, ["A", "A"]);
}

#[tokio::test]
async fn upstream_header_timeout_advances_the_next_independent_request() {
    let _home = LOCK.lock().await;
    let entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }
request_timeout_ms = 120
sse_first_frame_timeout_ms = 100"#,
    )
    .await;
    entry.script("A", &[Outcome::Slow]);
    let failed = entry
        .send("rotation-upstream-unreachable", json!("timeout"))
        .await;
    let after_failure = entry.calls();
    let fresh = entry.request("rotation-after-timeout").await;
    let calls = entry.calls();
    entry.stop().await;
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(after_failure, ["A"]);
    assert_eq!(text(&fresh), "B");
    assert_eq!(calls, ["A", "B"]);
}

#[tokio::test]
async fn a_late_success_cannot_return_the_current_account_to_the_previous_one() {
    let _home = LOCK.lock().await;
    let entry = Arc::new(
        start_rotation(
            "responses",
            r#"account_rotation = { members = ["A", "B", "C"] }"#,
        )
        .await,
    );
    let gate = business_recovery::GateOwner::new();
    entry.script(
        "A",
        &[Outcome::GatedOk, Outcome::Account(401, "invalid_api_key")],
    );
    let old = {
        let entry = Arc::clone(&entry);
        tokio::spawn(async move { entry.request("rotation-old-inflight").await })
    };
    gate.entered().await;
    let failed = entry
        .send("rotation-switch-while-inflight", json!("rotate account"))
        .await;
    let after_failure = entry.calls();
    let switched = entry.request("rotation-independent-while-inflight").await;
    gate.release();
    let old = old.await.unwrap();
    let fresh = entry.request("rotation-after-late-success").await;
    let calls = entry.calls();
    Arc::try_unwrap(entry)
        .ok()
        .expect("only the test owns the entry")
        .stop()
        .await;
    assert_eq!(failed.unwrap().0, StatusCode::UNAUTHORIZED);
    assert_eq!(after_failure, ["A", "A"]);
    assert_eq!(text(&old), "A");
    assert_eq!(text(&switched), "B");
    assert_eq!(text(&fresh), "B");
    assert_eq!(calls, ["A", "A", "B", "B"]);
}

#[tokio::test]
async fn an_upstream_stream_disconnect_reselects_without_committing_the_failed_attempt() {
    let _home = LOCK.lock().await;
    for protocol in ["responses", "responses_relay"] {
        let entry = start_rotation_with_fallback(
            protocol,
            r#"account_rotation = { members = ["A", "B"] }"#,
            true,
        )
        .await;
        entry.script("A", &[Outcome::SseDisconnect]);
        let response = reqwest::Client::new()
            .post(format!("{}/v1/responses", entry.base))
            .json(&json!({"model":"client","input":"rotate a disconnected stream","stream":true}))
            .send()
            .await
            .unwrap();
        let response = response.text().await;
        let calls = entry.calls();
        entry.stop().await;
        let response = response.expect("the successor completes the SSE transport");
        assert!(
            response.contains("response.completed"),
            "{protocol}: {response}"
        );
        assert!(
            !response.contains("discarded-attempt"),
            "{protocol}: {response}"
        );
        assert!(
            response.contains("\"text\":\"C\""),
            "{protocol}: {response}"
        );
        assert_eq!(calls, ["A", "C"], "{protocol}");
    }
}

#[tokio::test]
async fn account_rotation_is_shared_across_routes_and_isolated_between_listeners() {
    let _home = LOCK.lock().await;
    let mut entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    let provider = entry.manifest.providers.get_mut("controlled").unwrap();
    let mut alternate_interface = provider.interfaces["default"].clone();
    alternate_interface.id = "alternate".into();
    provider
        .interfaces
        .insert("alternate".into(), alternate_interface);
    let mut alternate_model = provider.models["wire"].clone();
    alternate_model.id = "alternate".into();
    alternate_model.wire_name = "alternate".into();
    provider.models.insert("alternate".into(), alternate_model);
    let group = entry
        .manifest
        .route_groups
        .get_mut("active_public")
        .unwrap();
    group.pools.get_mut("default").unwrap().targets[0].interface = Some("default".into());
    let mut alternate = group.pools["default"].clone();
    alternate.id = "alternate".into();
    alternate.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchManifest {
        precedence: 10,
        entry_protocol: None,
        models: Vec::new(),
        required_capabilities: vec!["thinking".into()],
        min_input_tokens: Some(1000),
        max_input_tokens: Some(10_000),
    });
    alternate.targets[0].interface = Some("alternate".into());
    alternate.targets[0].model = Some("alternate".into());
    group.pools.insert(alternate.id.clone(), alternate.clone());
    alternate.id = "restricted".into();
    alternate.match_rule.as_mut().unwrap().min_input_tokens = Some(10_001);
    alternate.match_rule.as_mut().unwrap().max_input_tokens = None;
    alternate.targets[0].key = Some("A".into());
    group.pools.insert(alternate.id.clone(), alternate);

    let mut second = entry.manifest.servers["active_public"].clone();
    second.id = "rotation_second".into();
    second.port = test_ports::free_port();
    let second_port = second.port;
    let fingerprint = entry.manifest.listener_scope_fingerprints["active_public"].clone();
    entry
        .manifest
        .listener_scope_fingerprints
        .insert(second.id.clone(), fingerprint);
    entry.manifest.servers.insert(second.id.clone(), second);
    entry.restart_fixture().await;
    entry.script("A", &[Outcome::Account(401, "invalid_api_key")]);
    let failed = entry
        .send("shared-rotation-trigger", json!("rotate account"))
        .await;
    let after_failure = entry.calls();
    let recovered = entry.request("shared-rotation-independent").await;
    let alternate = entry
        .send(
            "shared-rotation-alternate",
            json!("ordinary paragraph ".repeat(1200)),
        )
        .await
        .unwrap();
    let restricted = entry
        .send(
            "shared-rotation-restricted",
            json!("ordinary paragraph ".repeat(6500)),
        )
        .await
        .unwrap();
    let independent = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{second_port}/v1/responses"))
        .json(&json!({"model":"client","input":"independent listener"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    let calls = entry.state.script.lock().unwrap().calls.clone();
    entry.stop().await;
    wait_for_listener_close(second_port).await;
    assert_eq!(failed.unwrap().0, StatusCode::UNAUTHORIZED);
    assert_eq!(after_failure, ["A"]);
    assert_eq!(text(&recovered), "B");
    assert_eq!(text(&alternate.1), "B");
    assert_eq!(text(&restricted.1), "B");
    assert_eq!(text(&independent), "A");
    let attempts: Vec<_> = calls
        .iter()
        .map(|(alias, body)| (alias.as_str(), body["model"].as_str().unwrap()))
        .collect();
    assert_eq!(
        attempts,
        [
            ("A", "wire"),
            ("B", "wire"),
            ("B", "alternate"),
            ("B", "wire"),
            ("A", "wire")
        ]
    );
}

#[tokio::test]
async fn a_stale_websocket_selection_rebuilds_the_request_before_sending_a_frame() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::sync::oneshot;
    use tokio_tungstenite::tungstenite::Message;
    let _home = LOCK.lock().await;
    let websocket_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let websocket_addr = websocket_listener.local_addr().unwrap();
    let (old_connecting, old_observed) = oneshot::channel();
    let (release_old, allow_upgrade) = oneshot::channel();
    let upstream = tokio::spawn(async move {
        let (old_io, _) = websocket_listener.accept().await.unwrap();
        let mut handshake_byte = [0];
        assert_eq!(old_io.peek(&mut handshake_byte).await.unwrap(), 1);
        old_connecting.send(()).unwrap();
        allow_upgrade.await.unwrap();
        let mut stale = accept_hdr_async(old_io, AccountUpgrade::A).await.unwrap();
        let (new_io, _) = websocket_listener.accept().await.unwrap();
        let mut current = accept_hdr_async(new_io, AccountUpgrade::B).await.unwrap();
        let frame = current.next().await.unwrap().unwrap();
        let outbound: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert_eq!(outbound["model"], "wire");
        assert!(outbound.to_string().contains("stale-rotation-input"));
        assert!(
            tokio::time::timeout(Duration::from_millis(90), stale.next())
                .await
                .is_err()
        );
        current.send(Message::Text(json!({
            "type":"response.completed",
            "response":{
                "id":"current-rotation","object":"response","model":"wire","status":"completed",
                "output":[{"id":"current-output","type":"message","role":"assistant",
                    "status":"completed","content":[{"type":"output_text","text":"B","annotations":[]}]}]
            }
        }).to_string())).await.unwrap();
    });

    let mut entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    add_websocket_route(&mut entry, websocket_addr, None);
    entry.restart_fixture().await;
    let entry = Arc::new(entry);
    let pending = {
        let entry = Arc::clone(&entry);
        tokio::spawn(async move {
            entry
                .send("stale-websocket-choice", websocket_input())
                .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), old_observed)
        .await
        .expect("old selection reaches real WebSocket handshake")
        .unwrap();
    entry.script("A", &[Outcome::Account(401, "invalid_api_key")]);
    let switched = tokio::time::timeout(
        Duration::from_secs(5),
        entry.send("switch-over-http", json!("switch account")),
    )
    .await
    .expect("the independent HTTP request rotates the account")
    .unwrap();
    release_old.send(()).unwrap();
    let fresh = tokio::time::timeout(Duration::from_secs(5), pending)
        .await
        .expect("the old request is rebuilt and completed")
        .unwrap()
        .unwrap();
    upstream.await.unwrap();
    let http_calls = entry.calls();
    Arc::try_unwrap(entry)
        .ok()
        .expect("only the test owns the entry")
        .stop()
        .await;
    assert_eq!(switched.0, StatusCode::UNAUTHORIZED);
    assert_eq!(fresh.0, StatusCode::OK);
    assert_eq!(text(&fresh.1), "B");
    assert_eq!(
        http_calls,
        ["A"],
        "stale WebSocket attempt does not cross back to HTTP"
    );
}

fn websocket_input() -> Value {
    json!(format!(
        "stale-rotation-input {}",
        "ordinary paragraph ".repeat(1200)
    ))
}

fn add_websocket_route(entry: &mut Entry, addr: std::net::SocketAddr, key: Option<&str>) {
    let provider = entry.manifest.providers.get_mut("controlled").unwrap();
    let mut interface = provider.interfaces["default"].clone();
    interface.id = "websocket".into();
    interface.responses = Some(routecodex_v3_config::V3ProviderResponsesAuthoringConfig {
        process: "chat".into(),
        streaming: routecodex_v3_config::V3StreamingPolicy::Client,
        transport: routecodex_v3_config::V3ResponsesTransportKind::WebsocketV2,
        websocket_v2_url: Some(format!("ws://{addr}/v1/responses")),
    });
    provider.interfaces.insert(interface.id.clone(), interface);
    let group = entry
        .manifest
        .route_groups
        .get_mut("active_public")
        .unwrap();
    group.pools.get_mut("default").unwrap().targets[0].interface = Some("default".into());
    let mut pool = group.pools["default"].clone();
    pool.id = "websocket".into();
    pool.match_rule = Some(routecodex_v3_config::V3RoutePoolMatchManifest {
        precedence: 10,
        entry_protocol: None,
        models: Vec::new(),
        required_capabilities: vec!["thinking".into()],
        min_input_tokens: Some(1000),
        max_input_tokens: None,
    });
    pool.targets[0].interface = Some("websocket".into());
    pool.targets[0].key = key.map(str::to_owned);
    group.pools.insert(pool.id.clone(), pool);
}

#[tokio::test]
async fn websocket_connection_refusal_switches_provider_and_advances_fresh_requests() {
    let _home = LOCK.lock().await;
    let address = ([127, 0, 0, 1], test_ports::free_port()).into();
    let mut entry = start_rotation_with_fallback(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
        true,
    )
    .await;
    add_websocket_route(&mut entry, address, Some("A"));
    entry.restart_fixture().await;
    let recovered = entry
        .send("websocket-connection-refused", websocket_input())
        .await;
    let next = entry.request("after-websocket-connection-refused").await;
    let calls = entry.calls();
    entry.stop().await;
    let (status, body) = recovered.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(text(&body), "C");
    assert_eq!(text(&next), "B");
    assert_eq!(calls, ["C", "B"]);
}

#[tokio::test]
async fn ordinary_websocket_upgrade_rejections_leave_the_current_account_in_place() {
    let _home = LOCK.lock().await;
    for status in [400, 429] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            let (connection, _) = listener.accept().await.unwrap();
            let result = accept_hdr_async(
                connection,
                AccountUpgrade {
                    reject_status: Some(status),
                    ..AccountUpgrade::A
                },
            )
            .await;
            assert!(result.is_err());
        });
        let mut entry = start_rotation(
            "responses",
            r#"account_rotation = { members = ["A", "B"] }"#,
        )
        .await;
        add_websocket_route(&mut entry, address, Some("A"));
        entry.restart_fixture().await;
        let _outcome = entry
            .send("ordinary-upgrade-refusal", websocket_input())
            .await;
        let next = entry.request("after-ordinary-upgrade-refusal").await;
        let observed = tokio::time::timeout(Duration::from_secs(5), upstream).await;
        let calls = entry.calls();
        entry.stop().await;
        observed.expect("the upgrade reached the upstream").unwrap();
        assert_eq!(text(&next), "A", "{status}");
        assert!(
            calls.iter().all(|alias| alias == "A"),
            "{status}: {calls:?}"
        );
    }
}

#[tokio::test]
async fn incomplete_websocket_upgrade_body_cannot_rotate_or_project_a_final_http_error() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::oneshot;
    let _home = LOCK.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (send_tail, wait_for_tail) = oneshot::channel();
    let upstream = tokio::spawn(async move {
        let (mut connection, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(connection.read_u8().await.unwrap());
        }
        let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
        assert!(request.contains("authorization: bearer active-public-a\r\n"));
        let body = br#"{"error":{"code":"insufficient_quota"}}"#;
        let head = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        connection.write_all(head.as_bytes()).await.unwrap();
        wait_for_tail.await.unwrap();
        let _ = connection.write_all(body).await;
    });
    let mut entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    add_websocket_route(&mut entry, address, Some("A"));
    entry
        .manifest
        .route_groups
        .get_mut("active_public")
        .unwrap()
        .pools
        .get_mut("default")
        .unwrap()
        .targets[0]
        .key = Some("B".into());
    entry.restart_fixture().await;
    let failed = entry
        .send("incomplete-upgrade-rejection", websocket_input())
        .await;
    send_tail.send(()).unwrap();
    upstream.await.unwrap();
    let next: Value = reqwest::Client::new()
        .post(format!(
            "{}/_routecodex/diagnostics/virtual-router/dry-run",
            entry.base
        ))
        .json(&json!({"model":"controlled.wire","input":"check account"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let calls = entry.calls();
    entry.stop().await;
    assert!(failed.unwrap_err().is_request());
    assert_eq!(next["diagnostics"]["decision"]["selectedAuthAlias"], "A");
    assert!(calls.is_empty(), "{calls:?}");
}

#[tokio::test]
async fn websocket_business_io_distinguishes_a_reset_from_an_invalid_frame() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::AsyncWriteExt;
    use tokio_tungstenite::tungstenite::Message;
    let _home = LOCK.lock().await;
    for reset in [true, false] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            let (connection, _) = listener.accept().await.unwrap();
            let mut socket = accept_hdr_async(connection, AccountUpgrade::A)
                .await
                .unwrap();
            let frame = socket.next().await.unwrap().unwrap();
            assert!(frame.to_text().unwrap().contains("stale-rotation-input"));
            if reset {
                socket
                    .send(Message::Text(
                        json!({
                            "type": "response.created",
                            "response": {"id":"discarded-websocket-attempt","object":"response",
                                "model":"wire","status":"in_progress","output":[]}
                        })
                        .to_string(),
                    ))
                    .await
                    .unwrap();
                // Dropping the transport without a close frame makes Tungstenite report a reset.
            } else {
                socket.get_mut().write_all(&[0x8b, 0x00]).await.unwrap();
            }
        });
        let mut entry = start_rotation_with_fallback(
            "responses",
            r#"account_rotation = { members = ["A", "B"] }"#,
            true,
        )
        .await;
        add_websocket_route(&mut entry, address, Some("A"));
        entry.restart_fixture().await;
        let outcome = reqwest::Client::new()
            .post(format!("{}/v1/responses", entry.base))
            .json(&json!({"model":"client","input":websocket_input(),"stream":reset}))
            .send()
            .await;
        let recovered = match outcome {
            Ok(response) => response.text().await,
            Err(error) => Err(error),
        };
        upstream.await.unwrap();
        let next = entry.request("after-websocket-frame").await;
        let calls = entry.calls();
        entry.stop().await;
        let recovered = recovered.expect("the different Provider completes the request");
        if reset {
            assert!(recovered.contains("response.completed"), "{recovered}");
            assert!(recovered.contains("\"text\":\"C\""), "{recovered}");
            assert!(
                !recovered.contains("discarded-websocket-attempt"),
                "{recovered}"
            );
            assert_eq!(text(&next), "B");
            assert_eq!(calls, ["C", "B"]);
        } else {
            assert_eq!(text(&recovered), "C");
            assert_eq!(text(&next), "A");
            assert_eq!(calls, ["C", "A"]);
        }
    }
}

#[tokio::test]
async fn websocket_account_errors_rotate_on_quota_exhaustion_but_not_rate_limiting() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let _home = LOCK.lock().await;
    for code in ["insufficient_quota", "rate_limit_exceeded"] {
        for stream in [false, true] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let upstream = tokio::spawn(async move {
                let (connection, _) = listener.accept().await.unwrap();
                let mut socket = accept_hdr_async(connection, AccountUpgrade::A)
                    .await
                    .unwrap();
                let frame = socket.next().await.unwrap().unwrap();
                assert!(frame.to_text().unwrap().contains("stale-rotation-input"));
                socket
                    .send(Message::Text(
                        json!({
                            "type":"error", "status":429, "error":{"code":code,"message":code}
                        })
                        .to_string(),
                    ))
                    .await
                    .unwrap();
            });
            let mut entry = start_rotation_with_fallback(
                "responses",
                r#"account_rotation = { members = ["A", "B"] }"#,
                true,
            )
            .await;
            add_websocket_route(&mut entry, address, Some("A"));
            entry.restart_fixture().await;
            let outcome = reqwest::Client::new()
                .post(format!("{}/v1/responses", entry.base))
                .json(&json!({"model":"client","input":websocket_input(),"stream":stream}))
                .send()
                .await;
            let body = match outcome {
                Ok(response) => response.text().await,
                Err(error) => Err(error),
            };
            upstream.await.unwrap();
            let next = entry.request("after-websocket-account-event").await;
            let calls = entry.calls();
            entry.stop().await;
            let body = body.expect("the different Provider completes the original request");
            if stream {
                assert!(body.contains("response.completed"), "{body}");
                assert!(body.contains("\"text\":\"C\""), "{body}");
            } else {
                assert_eq!(text(&body), "C");
            }
            if code == "insufficient_quota" {
                assert_eq!(calls, ["C", "B"]);
                assert_eq!(text(&next), "B");
            } else {
                assert_eq!(calls, ["C", "A"]);
                assert_eq!(text(&next), "A");
            }
        }
    }
}

#[tokio::test]
async fn a_reselected_websocket_account_reconnects_after_a_failed_reused_send() {
    use futures_util::{SinkExt, StreamExt};
    use tokio::sync::oneshot;
    use tokio_tungstenite::tungstenite::Message;
    let _home = LOCK.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (abort_old, await_abort) = oneshot::channel();
    let (old_dropped, await_drop) = oneshot::channel();
    let upstream = tokio::spawn(async move {
        let (connection, _) = listener.accept().await.unwrap();
        let mut original = accept_hdr_async(connection, AccountUpgrade::A)
            .await
            .unwrap();
        let first = original.next().await.unwrap().unwrap();
        assert!(first
            .to_text()
            .unwrap()
            .contains("establish-original-socket"));
        original
            .send(Message::Text(websocket_completed("original")))
            .await
            .unwrap();
        await_abort.await.unwrap();
        original.get_mut().set_zero_linger().unwrap();
        drop(original);
        old_dropped.send(()).unwrap();

        let (connection, _) = listener.accept().await.unwrap();
        let mut replacement = accept_hdr_async(connection, AccountUpgrade::A)
            .await
            .unwrap();
        let frame = replacement.next().await.unwrap().unwrap();
        assert!(frame.to_text().unwrap().contains("use-recovered-socket"));
        replacement
            .send(Message::Text(websocket_completed("replacement")))
            .await
            .unwrap();
    });
    let mut entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    add_websocket_route(&mut entry, address, Some("A"));
    entry.restart_fixture().await;
    let long_input = |marker| json!(format!("{marker} {}", "ordinary paragraph ".repeat(1200)));
    let first = entry
        .send(
            "first-websocket-use",
            long_input("establish-original-socket"),
        )
        .await;
    abort_old.send(()).unwrap();
    await_drop.await.unwrap();
    let recovered = entry
        .send("reused-websocket-reset", long_input("hit-reset-socket"))
        .await;
    let after_failure = entry.calls();
    let independent = entry.request("independent-after-reused-reset").await;
    entry.script("B", &[Outcome::Account(401, "invalid_api_key")]);
    let failed_b = entry
        .send("rotate-back-after-b-failure", json!("rotate back"))
        .await;
    let before_reconnect = entry.calls();
    let wrapped = entry
        .send(
            "rotate-back-to-websocket",
            long_input("use-recovered-socket"),
        )
        .await;
    let calls = entry.calls();
    entry.stop().await;
    let observed = tokio::time::timeout(Duration::from_secs(5), upstream).await;
    assert_eq!(text(&first.unwrap().1), "A");
    assert!(recovered.is_err(), "{recovered:?}");
    assert!(after_failure.is_empty(), "{after_failure:?}");
    assert_eq!(text(&independent), "B");
    assert_eq!(failed_b.unwrap().0, StatusCode::UNAUTHORIZED);
    assert_eq!(before_reconnect, ["B", "B"]);
    assert_eq!(text(&wrapped.unwrap().1), "A");
    observed
        .expect("A made a fresh WebSocket connection")
        .unwrap();
    assert_eq!(calls, ["B", "B"]);
}

fn websocket_completed(id: &str) -> String {
    json!({
        "type":"response.completed",
        "response":{
            "id":id,"object":"response","model":"wire","status":"completed",
            "output":[{"id":"result","type":"message","role":"assistant","status":"completed",
                "content":[{"type":"output_text","text":"A","annotations":[]}]}]
        }
    })
    .to_string()
}

#[tokio::test]
async fn a_failed_provider_skips_its_websocket_interface_and_preserves_the_http_failure() {
    let _home = LOCK.lock().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut entry = start_rotation(
        "responses",
        r#"account_rotation = { members = ["A", "B"] }"#,
    )
    .await;
    add_websocket_route(&mut entry, addr, Some("B"));
    let group = entry
        .manifest
        .route_groups
        .get_mut("active_public")
        .unwrap();
    let mut first = group.pools["default"].targets[0].clone();
    first.key = Some("A".into());
    first.priority = Some(0);
    group
        .pools
        .get_mut("websocket")
        .unwrap()
        .targets
        .push(first);
    entry.restart_fixture().await;
    entry.script("A", &[Outcome::Http(503)]);
    let terminal = entry
        .send("http-failure-before-websocket", websocket_input())
        .await;
    let sibling_handshake =
        tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    let after_failure = entry.calls();
    let independent = entry.request("independent-after-http-failure").await;
    let calls = entry.calls();
    entry.stop().await;
    assert!(
        sibling_handshake.is_err(),
        "the failed Provider must not be retried over WebSocket"
    );
    assert_eq!(after_failure, ["A"]);
    let (status, body) = terminal.expect("the actual HTTP failure remains projectable");
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("alias=A status=503"), "{body}");
    assert_eq!(text(&independent), "B");
    assert_eq!(calls, ["A", "B"]);
}
