use futures_util::{SinkExt, StreamExt};
use routecodex_v3_config::V3ResponsesTransportKind;
use routecodex_v3_provider_responses::{
    build_v3_provider_12_responses_wire_payload,
    build_v3_transport_13_responses_request_from_v3_provider_12, ProviderResponsesTransport,
    ResponsesTransport, V3ProviderAuthHandle, V3ProviderAuthSecretHandle, V3ProviderError,
    V3ProviderResponseBodyKind, V3ProviderTransportHandoffScope, V3ProviderTransportSendPhase,
    V3ResponsesProviderTarget,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        handshake::server::{ErrorResponse, Request, Response},
        protocol::frame::{
            coding::{Data, OpCode},
            Frame,
        },
        Message,
    },
};

const RESPONSES_WEBSOCKETS_V2_BETA_HEADER_VALUE: &str = "responses_websockets=2026-02-06";

struct ControlledWebSocket {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    shutdown: oneshot::Sender<()>,
}

struct ControlledIncrementalWebSocket {
    url: String,
    release_terminal: oneshot::Sender<()>,
}

/// Independent expectation: frame bytes must equal what the single neutral
/// field encoder in routecodex-v3-sse produces for the same fields. This
/// keeps the WS adapter from ever re-implementing SSE syntax locally.
fn expected_neutral_frame(fields: &[(&str, &str)]) -> Vec<u8> {
    let frame = routecodex_v3_sse::build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(
        routecodex_v3_sse::build_v3_sse_transport_in_02_from_fields(
            fields
                .iter()
                .map(|(name, value)| routecodex_v3_sse::SseField::Named {
                    name: (*name).to_owned(),
                    value: (*value).to_owned(),
                })
                .collect(),
        )
        .unwrap(),
    )
    .unwrap();
    routecodex_v3_sse::build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&frame)
        .into_bytes()
}

/// Splits a provider SSE body into complete frames (each keeps its trailing
/// blank line) so tests can compare frame-by-frame bytes.
fn provider_frames(body: &[u8]) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index + 1 < body.len() {
        if body[index] == b'\n' && body[index + 1] == b'\n' {
            frames.push(body[start..index + 2].to_vec());
            index += 2;
            start = index;
            continue;
        }
        index += 1;
    }
    assert_eq!(
        start,
        body.len(),
        "every provider frame must end with a blank line"
    );
    frames
}

/// 空事件名是上游可能发出的非规范帧：收敛到中立编码 owner 后，
/// `event: \n` 里的分隔空格必须仍然存在，不得变成 `event:\n`。
async fn start_empty_event_name_websocket() -> ControlledIncrementalWebSocket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (release_terminal, release_terminal_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let request = socket.next().await.unwrap().unwrap();
        assert!(matches!(request, Message::Text(_) | Message::Binary(_)));
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({"type":"","delta":"blank"})).unwrap(),
            ))
            .await
            .unwrap();
        release_terminal_rx.await.unwrap();
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.completed",
                    "response":{"id":"resp_ws_blank","status":"completed","output":[]}
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
    });
    ControlledIncrementalWebSocket {
        url: format!("ws://{address}/v1/responses"),
        release_terminal,
    }
}

#[allow(clippy::result_large_err)]
fn require_websocket_auth(
    request: &Request,
    response: Response,
) -> Result<Response, ErrorResponse> {
    assert_eq!(
        request.headers().get("authorization").unwrap(),
        "Bearer websocket-secret"
    );
    assert_eq!(
        request.headers().get("openai-beta").unwrap(),
        RESPONSES_WEBSOCKETS_V2_BETA_HEADER_VALUE
    );
    Ok(response)
}

#[allow(clippy::result_large_err)]
async fn start_controlled_websocket(binary_terminal: bool) -> ControlledWebSocket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let requests_task = requests.clone();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            _ = &mut shutdown_rx => return,
        };
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let mut turn = 0usize;
        while let Some(message) = socket.next().await {
            let message = message.unwrap();
            let text = match message {
                Message::Text(text) => text.to_string(),
                Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
                Message::Close(_) => break,
                Message::Ping(bytes) => {
                    socket.send(Message::Pong(bytes)).await.unwrap();
                    continue;
                }
                Message::Pong(_) | Message::Frame(_) => continue,
            };
            let request: Value = serde_json::from_str(&text).unwrap();
            requests_task.lock().unwrap().push(request.clone());
            turn += 1;
            let response = if turn == 1 {
                json!({
                    "type":"response.completed",
                    "response":{
                        "id":"resp_ws_1",
                        "status":"completed",
                        "output":[{"type":"function_call","call_id":"call_ws_1","name":"lookup","arguments":"{}"}]
                    }
                })
            } else {
                assert_eq!(request["previous_response_id"], "resp_ws_1");
                json!({
                    "type":"response.completed",
                    "response":{
                        "id":"resp_ws_2",
                        "status":"completed",
                        "output":[{"type":"output_text","text":"done"}]
                    }
                })
            };
            let encoded = serde_json::to_vec(&response).unwrap();
            if binary_terminal {
                socket.send(Message::Binary(encoded)).await.unwrap();
            } else {
                socket
                    .send(Message::Text(String::from_utf8(encoded).unwrap()))
                    .await
                    .unwrap();
            }
        }
    });
    ControlledWebSocket {
        url: format!("ws://{address}/v1/responses"),
        requests,
        shutdown: shutdown_tx,
    }
}

async fn start_incremental_controlled_websocket() -> ControlledIncrementalWebSocket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (release_terminal, release_terminal_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let request = socket.next().await.unwrap().unwrap();
        assert!(matches!(request, Message::Text(_) | Message::Binary(_)));
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.output_text.delta",
                    "delta":"first"
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
        release_terminal_rx.await.unwrap();
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.completed",
                    "response":{
                        "id":"resp_ws_incremental",
                        "status":"completed",
                        "output":[{"type":"output_text","text":"first"}]
                    }
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
    });
    ControlledIncrementalWebSocket {
        url: format!("ws://{address}/v1/responses"),
        release_terminal,
    }
}

async fn start_asxs_shaped_function_call_websocket() -> ControlledWebSocket {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let requests_task = requests.clone();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = tokio::select! {
            accepted = listener.accept() => accepted.unwrap(),
            _ = &mut shutdown_rx => return,
        };
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let Some(Ok(message)) = socket.next().await else {
            return;
        };
        let text = match message {
            Message::Text(text) => text.to_string(),
            Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
            _ => return,
        };
        requests_task
            .lock()
            .unwrap()
            .push(serde_json::from_str(&text).unwrap());
        for event in [
            json!({"type":"response.created","response":{"id":"resp_asxs_1","status":"in_progress","output":[]}}),
            json!({"type":"response.in_progress","response":{"id":"resp_asxs_1","status":"in_progress","output":[]}}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"id":"msg_asxs_1","type":"message","status":"completed","role":"assistant","content":[{"type":"output_text","text":"answer"}]}}),
            json!({"type":"response.output_item.done","output_index":1,"item":{"id":"reasoning_asxs_1","type":"reasoning","status":"completed","summary":[{"type":"summary_text","text":"brief reasoning"}]}}),
            json!({
                "type":"response.output_item.added",
                "output_index":2,
                "item":{
                    "id":"fc_asxs_1",
                    "type":"function_call",
                    "status":"in_progress",
                    "call_id":"call_asxs_1",
                    "name":"lookup_v3_pin",
                    "arguments":""
                }
            }),
            json!({"type":"response.function_call_arguments.delta","output_index":2,"item_id":"fc_asxs_1","delta":"{\"pin\""}),
            json!({"type":"response.function_call_arguments.delta","output_index":2,"item_id":"fc_asxs_1","delta":":\"asxs\"}"}),
            json!({"type":"response.function_call_arguments.done","output_index":2,"item_id":"fc_asxs_1","arguments":"{\"pin\":\"asxs\"}"}),
            json!({
                "type":"response.output_item.done",
                "output_index":2,
                "item":{
                    "id":"fc_asxs_1",
                    "type":"function_call",
                    "status":"completed",
                    "call_id":"call_asxs_1",
                    "name":"lookup_v3_pin",
                    "arguments":"{\"pin\":\"asxs\"}"
                }
            }),
            json!({"type":"response.completed","response":{"id":"resp_asxs_1","status":"completed","output":[]}}),
        ] {
            socket
                .send(Message::Text(serde_json::to_string(&event).unwrap()))
                .await
                .unwrap();
        }
    });
    ControlledWebSocket {
        url: format!("ws://{address}/v1/responses"),
        requests,
        shutdown: shutdown_tx,
    }
}

fn target(url: &str) -> V3ResponsesProviderTarget {
    target_with_env(url, "V3_WS_KEY")
}

fn target_with_env(url: &str, env: &str) -> V3ResponsesProviderTarget {
    V3ResponsesProviderTarget {
        provider_id: format!("ws-provider-{env}-{url}"),
        provider_type: "responses".into(),
        interface_id: "default".into(),
        base_url: "https://http-endpoint.invalid/v1".into(),
        canonical_model_id: "model".into(),
        wire_model: "model".into(),
        compatibility_profile: None,
        headers: Default::default(),
        auth: V3ProviderAuthHandle {
            alias: "primary".into(),
            secret: V3ProviderAuthSecretHandle::Environment(env.into()),
        },
        responses_transport: V3ResponsesTransportKind::WebsocketV2,
        websocket_v2_url: Some(url.into()),
        provider_request_cleanup: Default::default(),
        request_timeout_ms: 300_000,
        sse_first_frame_timeout_ms: None,
        initial_concurrency_budget: 8,
        concurrency_acquire_timeout_ms: 60_000,
    }
}

#[tokio::test]
async fn websocket_v2_send_fact_distinguishes_handshake_from_business_send() {
    std::env::set_var("V3_WS_SENDFACT_KEY", "websocket-secret");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (handshake_seen_tx, handshake_seen_rx) = oneshot::channel();
    let (release_handshake_tx, release_handshake_rx) = oneshot::channel();
    let (business_seen_tx, business_seen_rx) = oneshot::channel();
    let (release_terminal_tx, release_terminal_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        // Observe real handshake bytes without consuming them or returning an upgrade.
        let mut byte = [0_u8; 1];
        assert_eq!(stream.peek(&mut byte).await.unwrap(), 1);
        handshake_seen_tx.send(()).unwrap();
        release_handshake_rx.await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let message = socket.next().await.unwrap().unwrap();
        let Message::Text(text) = message else {
            panic!("expected the first business Text send");
        };
        let event: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(event["type"], "response.create");
        business_seen_tx.send(()).unwrap();
        release_terminal_rx.await.unwrap();
        socket
            .send(completed_event("resp_ws_sendfact", "done"))
            .await
            .unwrap();
    });

    let transport = ProviderResponsesTransport::default();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-sendfact",
        target_with_env(
            &format!("ws://{address}/v1/responses"),
            "V3_WS_SENDFACT_KEY",
        ),
        json!({"model":"model","input":"send phase","stream":false}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire)
        .unwrap()
        .with_handoff_scope(V3ProviderTransportHandoffScope {
            pipeline_id: "ws-sendfact".into(),
            server_id: "ws-sendfact-server".into(),
            port: address.port(),
            session_scope: "ws-sendfact-session".into(),
            runtime_generation: 1,
        })
        .unwrap();
    let control = transport
        .begin_transport_attempt(&request)
        .unwrap()
        .unwrap();
    let initial_fact = control.send_fact().unwrap();
    assert_eq!(initial_fact.phase, V3ProviderTransportSendPhase::NotSent);
    let send = transport.send_observed(request, Some(control.clone()));
    tokio::pin!(send);

    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::select! {
            seen = handshake_seen_rx => seen.unwrap(),
            _ = &mut send => panic!("send finished before the held handshake"),
        }
        let handshake_fact = control.send_fact().unwrap();
        assert_eq!(handshake_fact.key, initial_fact.key);
        assert_eq!(handshake_fact.phase, V3ProviderTransportSendPhase::NotSent);
        release_handshake_tx.send(()).unwrap();

        tokio::select! {
            seen = business_seen_rx => seen.unwrap(),
            _ = &mut send => panic!("send finished before the held terminal"),
        }
        let business_fact = control.send_fact().unwrap();
        assert_eq!(business_fact.key, initial_fact.key);
        assert_eq!(
            business_fact.phase,
            V3ProviderTransportSendPhase::SendStarted
        );
        release_terminal_tx.send(()).unwrap();

        let response = send.await.unwrap();
        let body: Value =
            serde_json::from_slice(&response.into_body_bytes().await.unwrap()).unwrap();
        assert_eq!(body["id"], "resp_ws_sendfact");
        server.await.unwrap();
    })
    .await
    .expect("controlled WebSocket send must complete");
    std::env::remove_var("V3_WS_SENDFACT_KEY");
}

#[tokio::test]
async fn guarded_websocket_upgrade_retains_http_rejections_before_the_first_business_frame() {
    use routecodex_v3_provider_responses::{
        V3ProviderTransportSendGuard, V3ProviderTransportSendGuardStage,
    };

    for status in [400, 429] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut request = String::new();
            tokio::time::timeout(Duration::from_secs(5), async {
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(socket.read_line(&mut request).await.unwrap(), 0);
                }
            })
            .await
            .expect("WebSocket upgrade request head");
            assert!(request.starts_with("GET /v1/responses HTTP/1.1\r\n"));
            assert!(request.lines().any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case("authorization")
                        && value.trim() == "Bearer websocket-secret"
                })
            }));
            let body = "controlled rejection";
            let response = format!(
                "HTTP/1.1 {status} Rejected\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            socket
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        });

        let mut target = target(&format!("ws://{address}/v1/responses"));
        target.auth.secret = V3ProviderAuthSecretHandle::ApiKey("websocket-secret".into());
        let wire = build_v3_provider_12_responses_wire_payload(
            "rotation-upgrade-rejection",
            target,
            json!({"model":"model","input":"test","stream":false}),
        )
        .unwrap();
        let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire)
            .unwrap()
            .with_handoff_scope(V3ProviderTransportHandoffScope {
                pipeline_id: "rotation-upgrade".into(),
                server_id: "rotation-upgrade".into(),
                port: address.port(),
                session_scope: "rotation-upgrade".into(),
                runtime_generation: 1,
            })
            .unwrap()
            .with_send_guard(V3ProviderTransportSendGuard::new(|stage| {
                assert_eq!(stage, V3ProviderTransportSendGuardStage::WebSocketHandshake);
                Ok(())
            }));
        let transport = ProviderResponsesTransport::default();
        let control = transport
            .begin_transport_attempt(&request)
            .unwrap()
            .unwrap();
        let result = transport
            .send_observed(request, Some(control.clone()))
            .await;
        let Err(V3ProviderError::HttpStatus { response }) = result else {
            panic!("expected actual upgrade rejection, got {result:?}");
        };
        assert_eq!(response.status, status);
        assert_eq!(response.body, b"controlled rejection");
        assert!(response.body_read_failure.is_none());
        assert_eq!(
            control.send_fact().unwrap().phase,
            V3ProviderTransportSendPhase::NotSent
        );
        upstream.await.unwrap();
    }
}

#[tokio::test]
async fn websocket_v2_reuses_one_connection_for_exact_incremental_continuation() {
    let controlled = start_controlled_websocket(false).await;
    std::env::set_var("V3_WS_KEY", "websocket-secret");
    let transport = ProviderResponsesTransport::default();

    let first_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-1",
        target(&controlled.url),
        json!({"model":"model","input":"use a tool","stream":false,"background":false}),
    )
    .unwrap();
    let first = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(first_wire).unwrap())
        .await
        .unwrap();
    assert_eq!(first.body_kind(), V3ProviderResponseBodyKind::Json);
    let first_body: Value =
        serde_json::from_slice(&first.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(first_body["id"], "resp_ws_1");

    let second_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-2",
        target(&controlled.url),
        json!({
            "model":"model",
            "previous_response_id":"resp_ws_1",
            "input":[{"type":"function_call_output","call_id":"call_ws_1","output":"ok"}],
            "stream":false
        }),
    )
    .unwrap();
    let second = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(second_wire).unwrap())
        .await
        .unwrap();
    let second_body: Value =
        serde_json::from_slice(&second.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(second_body["id"], "resp_ws_2");

    let requests = controlled.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["type"], "response.create");
    assert!(requests[0].get("stream").is_none());
    assert!(requests[0].get("background").is_none());
    assert_eq!(requests[1]["previous_response_id"], "resp_ws_1");
    assert_eq!(requests[1]["input"].as_array().unwrap().len(), 1);
    drop(requests);

    std::env::remove_var("V3_WS_KEY");
    let _ = controlled.shutdown.send(());
}

#[tokio::test]
async fn websocket_v2_binary_events_project_as_equivalent_sse_and_errors_never_fallback() {
    let controlled = start_controlled_websocket(true).await;
    std::env::set_var("V3_WS_KEY_BINARY", "websocket-secret");
    let mut selected = target(&controlled.url);
    selected.auth.secret = V3ProviderAuthSecretHandle::Environment("V3_WS_KEY_BINARY".into());
    let transport = ProviderResponsesTransport::default();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-sse",
        selected,
        json!({"model":"model","input":"hello","stream":true}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Sse);
    let body = raw.into_body_bytes().await.unwrap();
    let text = String::from_utf8(body.clone()).unwrap();
    assert!(text.contains("event: response.completed\n"));
    assert!(text.contains("data: [DONE]\n\n"));
    let completed = json!({
        "type":"response.completed",
        "response":{
            "id":"resp_ws_1",
            "status":"completed",
            "output":[{"type":"function_call","call_id":"call_ws_1","name":"lookup","arguments":"{}"}]
        }
    })
    .to_string();
    let frames = provider_frames(&body);
    assert_eq!(
        frames,
        vec![
            expected_neutral_frame(&[("event", "response.completed"), ("data", &completed)]),
            expected_neutral_frame(&[("data", "[DONE]")]),
        ],
        "WS adapter must emit exactly the neutral-encoder bytes and no extra frame"
    );
    assert_eq!(
        frames[0],
        format!("event: response.completed\ndata: {completed}\n\n").into_bytes(),
        "provider frame wire shape must stay `event: <type>\\ndata: <json>\\n\\n`"
    );
    assert_eq!(
        frames[1],
        b"data: [DONE]\n\n".to_vec(),
        "provider terminal frame wire shape must stay `data: [DONE]\\n\\n`"
    );

    let mut bad_target = V3ResponsesProviderTarget {
        websocket_v2_url: Some("ws://127.0.0.1:1/v1/responses".into()),
        ..target(&controlled.url)
    };
    bad_target.auth.secret = V3ProviderAuthSecretHandle::Environment("V3_WS_KEY_BINARY".into());
    let bad = build_v3_provider_12_responses_wire_payload(
        "req-ws-connect-error",
        bad_target,
        json!({"model":"model","input":"hello"}),
    )
    .unwrap();
    assert!(matches!(
        transport
            .send(build_v3_transport_13_responses_request_from_v3_provider_12(bad).unwrap())
            .await
            .unwrap_err(),
        V3ProviderError::WebSocketTransport { .. }
    ));

    std::env::remove_var("V3_WS_KEY_BINARY");
    let _ = controlled.shutdown.send(());
}

#[tokio::test]
async fn websocket_v2_json_preserves_mixed_output_items_when_terminal_output_is_empty() {
    let controlled = start_asxs_shaped_function_call_websocket().await;
    std::env::set_var("V3_WS_KEY_ASXS_SHAPE", "websocket-secret");
    let mut selected = target(&controlled.url);
    selected.auth.secret = V3ProviderAuthSecretHandle::Environment("V3_WS_KEY_ASXS_SHAPE".into());
    let transport = ProviderResponsesTransport::default();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-asxs-shape",
        selected,
        json!({
            "model":"model",
            "input":"force lookup_v3_pin",
            "stream":false,
            "tools":[{"type":"function","name":"lookup_v3_pin","parameters":{"type":"object","properties":{}}}],
            "tool_choice":{"type":"function","name":"lookup_v3_pin"}
        }),
    )
    .unwrap();

    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    assert_eq!(raw.body_kind(), V3ProviderResponseBodyKind::Json);
    let body: Value = serde_json::from_slice(&raw.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(body["id"], "resp_asxs_1");
    let output = body["output"].as_array().unwrap();
    assert_eq!(output.len(), 3);
    assert_eq!(output[0]["type"], "message");
    assert_eq!(output[0]["content"][0]["text"], "answer");
    assert_eq!(output[1]["type"], "reasoning");
    assert_eq!(output[1]["summary"][0]["text"], "brief reasoning");
    assert_eq!(output[2]["type"], "function_call");
    assert_eq!(output[2]["call_id"], "call_asxs_1");
    assert_eq!(output[2]["name"], "lookup_v3_pin");
    assert_eq!(output[2]["arguments"], "{\"pin\":\"asxs\"}");

    std::env::remove_var("V3_WS_KEY_ASXS_SHAPE");
    let _ = controlled.shutdown.send(());
}

#[tokio::test]
async fn websocket_v2_sse_returns_first_frame_before_terminal_event() {
    let controlled = start_incremental_controlled_websocket().await;
    std::env::set_var("V3_WS_KEY_INCREMENTAL", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let mut selected = target(&controlled.url);
    selected.auth.secret = V3ProviderAuthSecretHandle::Environment("V3_WS_KEY_INCREMENTAL".into());
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-incremental",
        selected,
        json!({"model":"model","input":"hello","stream":true}),
    )
    .unwrap();
    let raw = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        transport.send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap()),
    )
    .await
    .expect("SSE transport must return before the terminal provider event")
    .unwrap();
    let mut body = match raw.into_body() {
        routecodex_v3_provider_responses::V3ProviderResponseBody::Sse(body) => body,
        routecodex_v3_provider_responses::V3ProviderResponseBody::Json(_) => {
            panic!("expected incremental SSE body")
        }
    };
    let first = tokio::time::timeout(std::time::Duration::from_millis(250), body.next())
        .await
        .expect("first provider event must be projected incrementally")
        .unwrap()
        .unwrap();
    assert!(String::from_utf8(first.to_vec())
        .unwrap()
        .contains("event: response.output_text.delta"));
    assert_eq!(
        first.as_ref(),
        expected_neutral_frame(&[
            ("event", "response.output_text.delta"),
            (
                "data",
                r#"{"delta":"first","type":"response.output_text.delta"}"#
            ),
        ])
        .as_slice(),
        "incremental provider event must use the neutral-encoder bytes"
    );

    controlled.release_terminal.send(()).unwrap();
    let completed = body.next().await.unwrap().unwrap();
    assert!(String::from_utf8(completed.to_vec())
        .unwrap()
        .contains("event: response.completed"));
    assert_eq!(
        completed.as_ref(),
        expected_neutral_frame(&[
            (
                "event",
                "response.completed",
            ),
            (
                "data",
                r#"{"response":{"id":"resp_ws_incremental","output":[{"text":"first","type":"output_text"}],"status":"completed"},"type":"response.completed"}"#,
            ),
        ])
        .as_slice(),
        "terminal provider event must use the neutral-encoder bytes"
    );
    assert_eq!(
        body.next().await.unwrap().unwrap().as_ref(),
        expected_neutral_frame(&[("data", "[DONE]")]).as_slice(),
        "WS DONE terminal must be the neutral-encoder bytes"
    );
    assert!(body.next().await.is_none());
    std::env::remove_var("V3_WS_KEY_INCREMENTAL");
}

#[tokio::test]
async fn websocket_v2_empty_event_name_keeps_the_legacy_separator_space() {
    let controlled = start_empty_event_name_websocket().await;
    std::env::set_var("V3_WS_KEY_BLANK_EVENT", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let mut selected = target(&controlled.url);
    selected.auth.secret = V3ProviderAuthSecretHandle::Environment("V3_WS_KEY_BLANK_EVENT".into());
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-blank-event",
        selected,
        json!({"model":"model","input":"hello","stream":true}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    let mut body = match raw.into_body() {
        routecodex_v3_provider_responses::V3ProviderResponseBody::Sse(body) => body,
        routecodex_v3_provider_responses::V3ProviderResponseBody::Json(_) => {
            panic!("expected incremental SSE body")
        }
    };
    let blank = body.next().await.unwrap().unwrap();
    assert_eq!(
        blank.as_ref(),
        b"event: \ndata: {\"delta\":\"blank\",\"type\":\"\"}\n\n",
        "an empty provider event name must keep the legacy `event: ` separator space"
    );

    controlled.release_terminal.send(()).unwrap();
    let completed = body.next().await.unwrap().unwrap();
    assert_eq!(
        completed.as_ref(),
        expected_neutral_frame(&[
            ("event", "response.completed"),
            (
                "data",
                r#"{"response":{"id":"resp_ws_blank","output":[],"status":"completed"},"type":"response.completed"}"#,
            ),
        ])
        .as_slice()
    );
    assert_eq!(
        body.next().await.unwrap().unwrap().as_ref(),
        b"data: [DONE]\n\n"
    );
    assert!(body.next().await.is_none());
    std::env::remove_var("V3_WS_KEY_BLANK_EVENT");
}

#[derive(Clone)]
struct WebSocketMatrixServer {
    url: String,
    connection_count: Arc<Mutex<usize>>,
    requests: Arc<Mutex<Vec<Value>>>,
}

fn completed_event(id: &str, text: &str) -> Message {
    Message::Text(
        serde_json::to_string(&json!({
            "type":"response.completed",
            "response":{
                "id": id,
                "status":"completed",
                "output":[{"type":"output_text","text": text}]
            }
        }))
        .unwrap(),
    )
}

async fn start_early_drop_server() -> WebSocketMatrixServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connection_count = Arc::new(Mutex::new(0usize));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let connection_count_task = connection_count.clone();
    let requests_task = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let turn = {
                let mut count = connection_count_task.lock().unwrap();
                *count += 1;
                *count
            };
            let requests_task = requests_task.clone();
            tokio::spawn(async move {
                let mut socket = accept_hdr_async(stream, require_websocket_auth)
                    .await
                    .unwrap();
                let Some(Ok(message)) = socket.next().await else {
                    return;
                };
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
                    _ => return,
                };
                requests_task
                    .lock()
                    .unwrap()
                    .push(serde_json::from_str(&text).unwrap());
                if turn == 1 {
                    socket
                        .send(Message::Text(
                            serde_json::to_string(&json!({
                                "type":"response.output_text.delta",
                                "delta":"early"
                            }))
                            .unwrap(),
                        ))
                        .await
                        .unwrap();
                    tokio::time::sleep(Duration::from_secs(10)).await;
                } else {
                    socket
                        .send(completed_event("resp_after_drop", "fresh"))
                        .await
                        .unwrap();
                }
            });
        }
    });
    WebSocketMatrixServer {
        url: format!("ws://{address}/v1/responses"),
        connection_count,
        requests,
    }
}

async fn start_bad_then_good_server(bad_message: Message) -> WebSocketMatrixServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connection_count = Arc::new(Mutex::new(0usize));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let connection_count_task = connection_count.clone();
    let requests_task = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let turn = {
                let mut count = connection_count_task.lock().unwrap();
                *count += 1;
                *count
            };
            let requests_task = requests_task.clone();
            let bad_message = bad_message.clone();
            tokio::spawn(async move {
                let mut socket = accept_hdr_async(stream, require_websocket_auth)
                    .await
                    .unwrap();
                let Some(Ok(message)) = socket.next().await else {
                    return;
                };
                let text = match message {
                    Message::Text(text) => text.to_string(),
                    Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
                    _ => return,
                };
                requests_task
                    .lock()
                    .unwrap()
                    .push(serde_json::from_str(&text).unwrap());
                if turn == 1 {
                    let _ = socket.send(bad_message).await;
                } else {
                    socket
                        .send(completed_event("resp_after_error", "fresh"))
                        .await
                        .unwrap();
                }
            });
        }
    });
    WebSocketMatrixServer {
        url: format!("ws://{address}/v1/responses"),
        connection_count,
        requests,
    }
}

async fn start_retry_after_error_server() -> WebSocketMatrixServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connection_count = Arc::new(Mutex::new(0usize));
    let requests = Arc::new(Mutex::new(Vec::new()));
    let connection_count_task = connection_count.clone();
    let requests_task = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let turn = {
                let mut count = connection_count_task.lock().unwrap();
                *count += 1;
                *count
            };
            let requests_task = requests_task.clone();
            tokio::spawn(async move {
                let mut socket = accept_hdr_async(stream, require_websocket_auth)
                    .await
                    .unwrap();
                if turn == 1 {
                    for response in [
                        completed_event("resp_anchor", "anchor"),
                        Message::Text(
                            serde_json::to_string(&json!({
                                "type":"error",
                                "status_code":400,
                                "error":{
                                    "type":"invalid_request_error",
                                    "message":"stale websocket connection"
                                },
                                "headers":{
                                    "x-request-id":"req_ws_error"
                                }
                            }))
                            .unwrap(),
                        ),
                    ] {
                        let Some(Ok(message)) = socket.next().await else {
                            return;
                        };
                        let text = match message {
                            Message::Text(text) => text.to_string(),
                            Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
                            _ => return,
                        };
                        requests_task
                            .lock()
                            .unwrap()
                            .push(serde_json::from_str(&text).unwrap());
                        socket.send(response).await.unwrap();
                    }
                } else {
                    let Some(Ok(message)) = socket.next().await else {
                        return;
                    };
                    let text = match message {
                        Message::Text(text) => text.to_string(),
                        Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
                        _ => return,
                    };
                    let request: Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(request["previous_response_id"], "resp_anchor");
                    requests_task.lock().unwrap().push(request);
                    socket
                        .send(completed_event("resp_retry_after_error", "fresh"))
                        .await
                        .unwrap();
                }
            });
        }
    });
    WebSocketMatrixServer {
        url: format!("ws://{address}/v1/responses"),
        connection_count,
        requests,
    }
}

async fn send_json(
    transport: &ProviderResponsesTransport,
    request_id: &str,
    url: &str,
    env: &str,
) -> Result<Value, V3ProviderError> {
    let wire = build_v3_provider_12_responses_wire_payload(
        request_id,
        target_with_env(url, env),
        json!({"model":"model","input":"hello","stream":false}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await?;
    serde_json::from_slice(&raw.into_body_bytes().await?).map_err(|error| {
        V3ProviderError::WebSocketProtocol {
            request_id: request_id.to_string(),
            provider_id: "ws-provider".to_string(),
            reason: error.to_string(),
        }
    })
}

async fn send_json_body(
    transport: &ProviderResponsesTransport,
    request_id: &str,
    url: &str,
    env: &str,
    body: Value,
) -> Result<Value, V3ProviderError> {
    let wire =
        build_v3_provider_12_responses_wire_payload(request_id, target_with_env(url, env), body)
            .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await?;
    serde_json::from_slice(&raw.into_body_bytes().await?).map_err(|error| {
        V3ProviderError::WebSocketProtocol {
            request_id: request_id.to_string(),
            provider_id: "ws-provider".to_string(),
            reason: error.to_string(),
        }
    })
}

#[tokio::test]
async fn websocket_v2_early_sse_drop_discards_connection_before_next_turn() {
    let controlled = start_early_drop_server().await;
    std::env::set_var("V3_WS_KEY_EARLY_DROP", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-early-drop",
        target_with_env(&controlled.url, "V3_WS_KEY_EARLY_DROP"),
        json!({"model":"model","input":"hello","stream":true}),
    )
    .unwrap();
    let raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(wire).unwrap())
        .await
        .unwrap();
    let mut body = match raw.into_body() {
        routecodex_v3_provider_responses::V3ProviderResponseBody::Sse(body) => body,
        routecodex_v3_provider_responses::V3ProviderResponseBody::Json(_) => {
            panic!("expected SSE body")
        }
    };
    let first = body.next().await.unwrap().unwrap();
    assert!(String::from_utf8(first.to_vec()).unwrap().contains("early"));
    drop(body);

    let second = send_json(
        &transport,
        "req-ws-after-early-drop",
        &controlled.url,
        "V3_WS_KEY_EARLY_DROP",
    )
    .await
    .unwrap();
    assert_eq!(second["id"], "resp_after_drop");
    assert_eq!(*controlled.connection_count.lock().unwrap(), 2);
    assert_eq!(controlled.requests.lock().unwrap().len(), 2);
    std::env::remove_var("V3_WS_KEY_EARLY_DROP");
}

#[tokio::test]
async fn websocket_v2_provider_and_protocol_errors_discard_connection_before_reuse() {
    let cases = vec![
        (
            "V3_WS_KEY_ERROR_EVENT",
            Message::Text(
                serde_json::to_string(&json!({
                    "type":"error",
                    "status":429,
                    "error":{"code":"rate_limit","message":"limited"}
                }))
                .unwrap(),
            ),
            "event",
        ),
        (
            "V3_WS_KEY_FAILED_EVENT",
            Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.failed",
                    "response":{"error":{"message":"failed"}}
                }))
                .unwrap(),
            ),
            "failed",
        ),
        (
            "V3_WS_KEY_MISSING_TYPE",
            Message::Text(serde_json::to_string(&json!({"response":{}})).unwrap()),
            "missing-type",
        ),
        (
            "V3_WS_KEY_MALFORMED_JSON",
            Message::Text("{".to_string()),
            "malformed",
        ),
        (
            "V3_WS_KEY_CLOSE_BEFORE_TERMINAL",
            Message::Close(None),
            "close",
        ),
    ];

    for (env, bad_message, label) in cases {
        let controlled = start_bad_then_good_server(bad_message).await;
        std::env::set_var(env, "websocket-secret");
        let transport = ProviderResponsesTransport::default();
        let first = send_json(
            &transport,
            &format!("req-ws-bad-{label}"),
            &controlled.url,
            env,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(
                first,
                V3ProviderError::WebSocketProviderEvent { .. }
                    | V3ProviderError::WebSocketProtocol { .. }
                    | V3ProviderError::WebSocketTransport { .. }
            ),
            "{label}: unexpected error {first:?}"
        );
        let second = send_json(
            &transport,
            &format!("req-ws-good-after-{label}"),
            &controlled.url,
            env,
        )
        .await
        .unwrap();
        assert_eq!(second["id"], "resp_after_error");
        assert_eq!(
            *controlled.connection_count.lock().unwrap(),
            2,
            "{label}: failed connection must be discarded before reuse"
        );
        std::env::remove_var(env);
    }
}

#[tokio::test]
async fn websocket_v2_codex_error_event_discards_connection_and_allows_client_retry_with_previous_response_id(
) {
    let controlled = start_retry_after_error_server().await;
    std::env::set_var("V3_WS_KEY_RETRY_AFTER_ERROR", "websocket-secret");
    let transport = ProviderResponsesTransport::default();

    let first = send_json(
        &transport,
        "req-ws-anchor-before-error",
        &controlled.url,
        "V3_WS_KEY_RETRY_AFTER_ERROR",
    )
    .await
    .unwrap();
    assert_eq!(first["id"], "resp_anchor");

    let second_error = send_json_body(
        &transport,
        "req-ws-error-with-previous",
        &controlled.url,
        "V3_WS_KEY_RETRY_AFTER_ERROR",
        json!({
            "model":"model",
            "previous_response_id":"resp_anchor",
            "input":[{"type":"function_call_output","call_id":"call_ws_anchor","output":"retry"}],
            "stream":false
        }),
    )
    .await
    .unwrap_err();
    let V3ProviderError::WebSocketProviderEvent {
        status,
        code,
        message,
        ..
    } = second_error
    else {
        panic!("expected typed WebSocket provider event, got {second_error:?}");
    };
    assert_eq!(status, Some(400));
    assert_eq!(code.as_deref(), Some("invalid_request_error"));
    assert_eq!(message, "stale websocket connection");

    let retried = send_json_body(
        &transport,
        "req-ws-retry-after-error",
        &controlled.url,
        "V3_WS_KEY_RETRY_AFTER_ERROR",
        json!({
            "model":"model",
            "previous_response_id":"resp_anchor",
            "input":[{"type":"function_call_output","call_id":"call_ws_anchor","output":"retry"}],
            "stream":false
        }),
    )
    .await
    .unwrap();
    assert_eq!(retried["id"], "resp_retry_after_error");
    assert_eq!(*controlled.connection_count.lock().unwrap(), 2);
    let requests = controlled.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1]["previous_response_id"], "resp_anchor");
    assert_eq!(requests[2]["previous_response_id"], "resp_anchor");
    drop(requests);
    std::env::remove_var("V3_WS_KEY_RETRY_AFTER_ERROR");
}

#[tokio::test]
async fn websocket_v2_read_cancellation_discards_connection_before_reuse() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connection_count = Arc::new(Mutex::new(0usize));
    let requests = Arc::new(Mutex::new(0usize));
    let (first_request_seen_tx, first_request_seen_rx) = oneshot::channel();
    let first_request_seen = Arc::new(Mutex::new(Some(first_request_seen_tx)));
    let connection_count_task = connection_count.clone();
    let requests_task = requests.clone();
    let first_request_seen_task = first_request_seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let turn = {
                let mut count = connection_count_task.lock().unwrap();
                *count += 1;
                *count
            };
            let requests_task = requests_task.clone();
            let first_request_seen_task = first_request_seen_task.clone();
            tokio::spawn(async move {
                let mut socket = accept_hdr_async(stream, require_websocket_auth)
                    .await
                    .unwrap();
                let Some(Ok(_message)) = socket.next().await else {
                    return;
                };
                *requests_task.lock().unwrap() += 1;
                if turn == 1 {
                    if let Some(sender) = first_request_seen_task.lock().unwrap().take() {
                        let _ = sender.send(());
                    }
                    tokio::time::sleep(Duration::from_secs(10)).await;
                } else {
                    socket
                        .send(completed_event("resp_after_cancel", "fresh"))
                        .await
                        .unwrap();
                }
            });
        }
    });
    let url = format!("ws://{address}/v1/responses");
    std::env::set_var("V3_WS_KEY_READ_CANCEL", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let cancellation = routecodex_v3_provider_responses::V3ProviderCancellation::new();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-read-cancel",
        target_with_env(&url, "V3_WS_KEY_READ_CANCEL"),
        json!({"model":"model","input":"hello","stream":false}),
    )
    .unwrap();
    let request = build_v3_transport_13_responses_request_from_v3_provider_12(wire)
        .unwrap()
        .with_cancellation(cancellation.clone());
    let first_send = tokio::spawn({
        let transport = transport.clone();
        async move { transport.send(request).await }
    });
    first_request_seen_rx.await.unwrap();
    cancellation.cancel();
    assert!(matches!(
        first_send.await.unwrap().unwrap_err(),
        V3ProviderError::ClientDisconnect { .. }
    ));
    let second = send_json(
        &transport,
        "req-ws-after-read-cancel",
        &url,
        "V3_WS_KEY_READ_CANCEL",
    )
    .await
    .unwrap();
    assert_eq!(second["id"], "resp_after_cancel");
    assert_eq!(*connection_count.lock().unwrap(), 2);
    assert_eq!(*requests.lock().unwrap(), 2);
    std::env::remove_var("V3_WS_KEY_READ_CANCEL");
}

#[tokio::test]
async fn websocket_v2_concurrent_streams_are_serialized_without_cross_frame_leakage() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let requests_task = requests.clone();
    let (release_first_tx, mut release_first_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        let first = socket.next().await.unwrap().unwrap();
        let first_text = match first {
            Message::Text(text) => text.to_string(),
            Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
            _ => panic!("unexpected first message"),
        };
        requests_task
            .lock()
            .unwrap()
            .push(serde_json::from_str::<Value>(&first_text).unwrap());
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.output_text.delta",
                    "delta":"first-stream"
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
        tokio::select! {
            _ = &mut release_first_rx => {}
            _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("first stream not released"),
        }
        socket
            .send(completed_event("resp_first_stream", "first"))
            .await
            .unwrap();
        let second = socket.next().await.unwrap().unwrap();
        let second_text = match second {
            Message::Text(text) => text.to_string(),
            Message::Binary(bytes) => String::from_utf8(bytes.to_vec()).unwrap(),
            _ => panic!("unexpected second message"),
        };
        requests_task
            .lock()
            .unwrap()
            .push(serde_json::from_str::<Value>(&second_text).unwrap());
        socket
            .send(completed_event("resp_second_stream", "second"))
            .await
            .unwrap();
    });
    let url = format!("ws://{address}/v1/responses");
    std::env::set_var("V3_WS_KEY_CONCURRENT", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let first_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-concurrent-1",
        target_with_env(&url, "V3_WS_KEY_CONCURRENT"),
        json!({"model":"model","input":"first","stream":true}),
    )
    .unwrap();
    let first_raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(first_wire).unwrap())
        .await
        .unwrap();
    let mut first_body = match first_raw.into_body() {
        routecodex_v3_provider_responses::V3ProviderResponseBody::Sse(body) => body,
        routecodex_v3_provider_responses::V3ProviderResponseBody::Json(_) => {
            panic!("expected SSE body")
        }
    };
    assert!(
        String::from_utf8(first_body.next().await.unwrap().unwrap().to_vec())
            .unwrap()
            .contains("first-stream")
    );

    let second_send = tokio::spawn({
        let transport = transport.clone();
        let url = url.clone();
        async move {
            send_json(
                &transport,
                "req-ws-concurrent-2",
                &url,
                "V3_WS_KEY_CONCURRENT",
            )
            .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        requests.lock().unwrap().len(),
        1,
        "second request must wait until first SSE stream terminal drain"
    );
    release_first_tx.send(()).unwrap();
    while first_body.next().await.is_some() {}
    let second = second_send.await.unwrap().unwrap();
    assert_eq!(second["id"], "resp_second_stream");
    let captured = requests.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0]["input"], "first");
    assert_eq!(captured[1]["input"], "hello");
    drop(captured);
    std::env::remove_var("V3_WS_KEY_CONCURRENT");
}

#[tokio::test]
async fn websocket_v2_second_business_request_is_not_gated_by_max_in_flight() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (release_first_tx, mut release_first_rx) = oneshot::channel();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            Message::Text(_) | Message::Binary(_)
        ));
        socket
            .send(Message::Text(
                serde_json::to_string(&json!({
                    "type":"response.output_text.delta",
                    "delta":"held"
                }))
                .unwrap(),
            ))
            .await
            .unwrap();
        tokio::select! {
            _ = &mut release_first_rx => {}
            _ = tokio::time::sleep(Duration::from_secs(10)) => panic!("first stream not released"),
        }
        socket
            .send(completed_event("resp_ws_budget_first", "first"))
            .await
            .unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            Message::Text(_) | Message::Binary(_)
        ));
        socket
            .send(completed_event("resp_ws_budget_second", "second"))
            .await
            .unwrap();
    });

    let url = format!("ws://{address}/v1/responses");
    std::env::set_var("V3_WS_KEY_BUDGET_ONE", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let mut selected = target_with_env(&url, "V3_WS_KEY_BUDGET_ONE");
    selected.initial_concurrency_budget = 1;

    let first_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-budget-1",
        selected.clone(),
        json!({"model":"model","input":"first","stream":true}),
    )
    .unwrap();
    let first_raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(first_wire).unwrap())
        .await
        .unwrap();
    let mut first_body = match first_raw.into_body() {
        routecodex_v3_provider_responses::V3ProviderResponseBody::Sse(body) => body,
        routecodex_v3_provider_responses::V3ProviderResponseBody::Json(_) => {
            panic!("expected SSE body")
        }
    };
    assert!(
        String::from_utf8(first_body.next().await.unwrap().unwrap().to_vec())
            .unwrap()
            .contains("held")
    );

    let second_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-budget-2",
        selected,
        json!({"model":"model","input":"second","stream":false}),
    )
    .unwrap();
    let second_send = tokio::spawn({
        let transport = transport.clone();
        async move {
            transport
                .send(
                    build_v3_transport_13_responses_request_from_v3_provider_12(second_wire)
                        .unwrap(),
                )
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !second_send.is_finished(),
        "a second WebSocket business request must wait on the shared connection instead of being rejected by a business concurrency gate"
    );

    release_first_tx.send(()).unwrap();
    while first_body.next().await.is_some() {}
    let second_raw = second_send.await.unwrap().expect(
        "second WebSocket business request must complete once the shared connection is free",
    );
    let second =
        serde_json::from_slice::<Value>(&second_raw.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(second["id"], "resp_ws_budget_second");
    std::env::remove_var("V3_WS_KEY_BUDGET_ONE");
}

#[tokio::test]
async fn websocket_v2_ping_pong_and_split_utf8_frames_preserve_one_terminal_event() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = accept_hdr_async(stream, require_websocket_auth)
            .await
            .unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            Message::Text(_) | Message::Binary(_)
        ));
        socket
            .send(Message::Ping(b"health".as_slice().into()))
            .await
            .unwrap();
        assert_eq!(
            socket.next().await.unwrap().unwrap(),
            Message::Pong(b"health".as_slice().into())
        );
        let encoded = serde_json::to_vec(&json!({
            "type":"response.completed",
            "response":{
                "id":"resp_split_utf8",
                "status":"completed",
                "output":[{"type":"output_text","text":"你好"}]
            }
        }))
        .unwrap();
        let split = encoded
            .windows(3)
            .position(|window| window == "你".as_bytes())
            .unwrap()
            + 1;
        socket
            .send(Message::Frame(Frame::message(
                encoded[..split].to_vec(),
                OpCode::Data(Data::Text),
                false,
            )))
            .await
            .unwrap();
        socket
            .send(Message::Frame(Frame::message(
                encoded[split..].to_vec(),
                OpCode::Data(Data::Continue),
                true,
            )))
            .await
            .unwrap();
    });
    let url = format!("ws://{address}/v1/responses");
    std::env::set_var("V3_WS_KEY_SPLIT_UTF8", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let response = send_json(
        &transport,
        "req-ws-split-utf8",
        &url,
        "V3_WS_KEY_SPLIT_UTF8",
    )
    .await
    .unwrap();
    assert_eq!(response["id"], "resp_split_utf8");
    assert_eq!(response["output"][0]["text"], "你好");
    std::env::remove_var("V3_WS_KEY_SPLIT_UTF8");
}

#[tokio::test]
async fn websocket_v2_cancellation_before_connect_or_reused_send_is_client_disconnect() {
    std::env::set_var("V3_WS_KEY_CANCEL_BEFORE_CONNECT", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let cancelled_before_connect = routecodex_v3_provider_responses::V3ProviderCancellation::new();
    cancelled_before_connect.cancel();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-cancel-before-connect",
        target_with_env(
            "ws://127.0.0.1:1/v1/responses",
            "V3_WS_KEY_CANCEL_BEFORE_CONNECT",
        ),
        json!({"model":"model","input":"hello","stream":false}),
    )
    .unwrap();
    let error = transport
        .send(
            build_v3_transport_13_responses_request_from_v3_provider_12(wire)
                .unwrap()
                .with_cancellation(cancelled_before_connect),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, V3ProviderError::ClientDisconnect { .. }));
    std::env::remove_var("V3_WS_KEY_CANCEL_BEFORE_CONNECT");

    let controlled = start_controlled_websocket(false).await;
    std::env::set_var("V3_WS_KEY_CANCEL_BEFORE_SEND", "websocket-secret");
    let transport = ProviderResponsesTransport::default();
    let first = send_json(
        &transport,
        "req-ws-before-send-prime",
        &controlled.url,
        "V3_WS_KEY_CANCEL_BEFORE_SEND",
    )
    .await
    .unwrap();
    assert_eq!(first["id"], "resp_ws_1");

    let cancelled_before_send = routecodex_v3_provider_responses::V3ProviderCancellation::new();
    cancelled_before_send.cancel();
    let wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-cancel-before-send",
        target_with_env(&controlled.url, "V3_WS_KEY_CANCEL_BEFORE_SEND"),
        json!({"model":"model","input":"must not send","stream":false}),
    )
    .unwrap();
    let error = transport
        .send(
            build_v3_transport_13_responses_request_from_v3_provider_12(wire)
                .unwrap()
                .with_cancellation(cancelled_before_send),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, V3ProviderError::ClientDisconnect { .. }));

    let second_wire = build_v3_provider_12_responses_wire_payload(
        "req-ws-after-cancel-before-send",
        target_with_env(&controlled.url, "V3_WS_KEY_CANCEL_BEFORE_SEND"),
        json!({
            "model":"model",
            "previous_response_id":"resp_ws_1",
            "input":[{"type":"function_call_output","call_id":"call_ws_1","output":"ok"}],
            "stream":false
        }),
    )
    .unwrap();
    let second_raw = transport
        .send(build_v3_transport_13_responses_request_from_v3_provider_12(second_wire).unwrap())
        .await
        .unwrap();
    let second: Value =
        serde_json::from_slice(&second_raw.into_body_bytes().await.unwrap()).unwrap();
    assert_eq!(second["id"], "resp_ws_2");
    assert_eq!(controlled.requests.lock().unwrap().len(), 2);
    std::env::remove_var("V3_WS_KEY_CANCEL_BEFORE_SEND");
    let _ = controlled.shutdown.send(());
}
