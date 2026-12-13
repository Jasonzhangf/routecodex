//! Mainline 3 (Bug 0f2b05b) Public-Entry Black-Box Acceptance Suite
//! Covers all 4 LM Studio / tool-harvesting defects across real HTTP entries:
//! 1. Invalid tool arguments preserved raw (never replaced with "{}") and paired on next turn
//! 2. Normal visible text before/after harvested tool calls preserved (never wiped to null/dropped)
//! 3. Native tool_calls preserved and combined with harvested text tool calls (never overwritten)
//! 4. Partial/incomplete tool-call markup fails the whole attempt (never commits partial calls)

use axum::{body::Body, http::StatusCode, response::Response, routing::post, Json, Router};
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_server::spawn_v3_server_aggregate;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::{oneshot, Mutex};

#[path = "../../../crates/routecodex-v3-runtime/tests/support/hub_v1_fixture.rs"]
mod hub_v1_fixture;

#[path = "support/fa22072_test_home.rs"]
mod test_home;

static TEST_LOCK: test_home::ServerTestLock = test_home::ServerTestLock::new();

#[derive(Default)]
struct LmStudioMockState {
    expected_echo: Mutex<Option<(String, String, String)>>,
    next_chat_response: Mutex<Option<Value>>,
    next_chat_sse: Mutex<Option<String>>,
    next_responses_response: Mutex<Option<Value>>,
    next_responses_sse: Mutex<Option<String>>,
    next_b_chat_response: Mutex<Option<Value>>,
    next_b_chat_sse: Mutex<Option<String>>,
    recorded_requests: Mutex<Vec<Value>>,
    recorded_b_requests: Mutex<Vec<Value>>,
    returned_chat_responses: Mutex<Vec<Value>>,
}

impl LmStudioMockState {
    async fn accept_request(&self, wire: Value, direct: bool) {
        if let Some((id, arguments, echoed)) = self.expected_echo.lock().await.take() {
            if direct {
                let items = wire["input"].as_array().unwrap();
                let pair: Vec<_> = items.iter().filter(|i| i["call_id"] == id).collect();
                assert_eq!(pair.len(), 2);
                assert_eq!(pair[0]["type"], "function_call");
                assert_eq!(pair[0]["name"], "exec_command");
                assert_eq!(pair[0]["arguments"], arguments);
                assert_eq!(pair[1]["type"], "function_call_output");
                assert_eq!(pair[1]["output"], echoed);
            } else {
                let messages = wire["messages"].as_array().unwrap();
                let pair = &messages[messages.len() - 2..];
                let original = &pair[0]["tool_calls"][0];
                assert_eq!(original["id"], id);
                assert_eq!(original["function"]["name"], "exec_command");
                assert_eq!(original["function"]["arguments"], arguments);
                assert_eq!(pair[1]["tool_call_id"], id);
                assert_eq!(pair[1]["content"], echoed);
            }
        }
        self.recorded_requests.lock().await.push(wire);
    }
}

async fn spawn_lmstudio_upstream() -> (
    String,
    Arc<LmStudioMockState>,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(LmStudioMockState::default());
    let (tx, rx) = oneshot::channel::<()>();

    let app = Router::new()
        .route(
            "/lm/v1/chat/completions",
            post({
                let s = state.clone();
                move |Json(body): Json<Value>| {
                    let s = s.clone();
                    async move {
                        s.accept_request(body, false).await;
                        if let Some(sse) = s.next_chat_sse.lock().await.take() {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "text/event-stream")
                                .body(Body::from(sse))
                                .unwrap();
                        }
                        let payload = s
                            .next_chat_response
                            .lock()
                            .await
                            .clone()
                            .unwrap_or_else(|| {
                                json!({
                                    "id": "chatcmpl_fallback",
                                    "object": "chat.completion",
                                    "choices": [{
                                        "index": 0,
                                        "message": {"role": "assistant", "content": "ok"},
                                        "finish_reason": "stop"
                                    }]
                                })
                            });
                        s.returned_chat_responses.lock().await.push(payload.clone());
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Body::from(payload.to_string()))
                            .unwrap()
                    }
                }
            }),
        )
        .route(
            "/b/v1/chat/completions",
            post({
                let s = state.clone();
                move |Json(body): Json<Value>| {
                    let s = s.clone();
                    async move {
                        s.recorded_b_requests.lock().await.push(body);
                        if let Some(sse) = s.next_b_chat_sse.lock().await.take() {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "text/event-stream")
                                .body(Body::from(sse))
                                .unwrap();
                        }
                        let payload = s
                            .next_b_chat_response
                            .lock()
                            .await
                            .clone()
                            .unwrap_or_else(|| {
                                json!({
                                    "id": "chatcmpl_b_fallback",
                                    "object": "chat.completion",
                                    "choices": [{
                                        "index": 0,
                                        "message": {"role": "assistant", "content": "b-ok"},
                                        "finish_reason": "stop"
                                    }]
                                })
                            });
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Body::from(payload.to_string()))
                            .unwrap()
                    }
                }
            }),
        )
        .route(
            "/lm_resp/v1/responses",
            post({
                let s = state.clone();
                move |Json(body): Json<Value>| {
                    let s = s.clone();
                    async move {
                        s.accept_request(body, true).await;
                        if let Some(sse) = s.next_responses_sse.lock().await.take() {
                            return Response::builder()
                                .status(StatusCode::OK)
                                .header("content-type", "text/event-stream")
                                .body(Body::from(sse))
                                .unwrap();
                        }
                        let payload = s
                            .next_responses_response
                            .lock()
                            .await
                            .clone()
                            .unwrap_or_else(|| {
                                json!({
                                    "id": "resp_fallback",
                                    "object": "response",
                                    "status": "completed",
                                    "output": [{
                                        "type": "message",
                                        "id": "msg_1",
                                        "role": "assistant",
                                        "status": "completed",
                                        "content": [{"type": "output_text", "text": "ok", "annotations": []}]
                                    }]
                                })
                            });
                        Response::builder()
                            .status(StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(Body::from(payload.to_string()))
                            .unwrap()
                    }
                }
            }),
        );

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });
    (format!("http://{addr}"), state, tx, handle)
}

fn lmstudio_config_toml(upstream: &str, bus_port: u16, use_responses_provider: bool) -> String {
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    let provider_block = if use_responses_provider {
        format!(
            r#"
[providers.lm]
type = "responses"
compatibility_profile = "responses:lmstudio"
base_url = "{upstream}/lm_resp/v1"
default_model = "qwen-lm"
auth = {{ type = "api_key", entries = [{{ alias = "k1", env = "V3_M3_LM_KEY" }}] }}
[providers.lm.models.qwen-lm]
wire_name = "qwen-lm"
"#
        )
    } else {
        format!(
            r#"
[providers.lm]
type = "openai_chat"
compatibility_profile = "chat:lmstudio"
base_url = "{upstream}/lm/v1"
default_model = "qwen-lm"
auth = {{ type = "api_key", entries = [{{ alias = "k1", env = "V3_M3_LM_KEY" }}] }}
[providers.lm.models.qwen-lm]
wire_name = "qwen-lm"
"#
        )
    };
    format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses", "openai_chat"]
{execution}
{provider_block}
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "lm", model = "qwen-lm", priority = 100 }}
]
"#
    )
}

fn test_tools() -> Value {
    json!([
        {
            "type": "function",
            "name": "exec_command",
            "description": "run command",
            "parameters": {
                "type": "object",
                "properties": { "cmd": { "type": "string" } },
                "required": ["cmd"]
            }
        },
        {
            "type": "function",
            "name": "read_file",
            "description": "read file",
            "parameters": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        }
    ])
}

#[tokio::test]
async fn m3_s1_lmstudio_invalid_arguments_preserved_raw_not_replaced_with_empty_object() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = lmstudio_config_toml(&upstream, bus_port, false);
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Balanced braces but invalid JSON inside <|tool_call_argument_begin|>
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_invalid_args",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{cmd: invalid_unquoted}<|tool_call_end|><|tool_calls_section_end|>"
            }
        }]
    }));

    let resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": "run cmd",
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    let fc = body["output"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["type"] == "function_call")
        .unwrap_or_else(|| panic!("expected function_call in output: {body}"));
    assert_eq!(fc["name"], "exec_command");
    assert_eq!(
        fc["arguments"], "{cmd: invalid_unquoted}",
        "invalid model arguments must be preserved raw, never replaced with {{}}: {body}"
    );
    let call_id = fc["call_id"].as_str().unwrap().to_string();

    // Round-trip turn 2: client feeds back the invalid call + error result; proxy must forward both without 502.
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_corrected",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "corrected ok" }
        }]
    }));
    let turn2 = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": [
                {"type": "message", "role": "user", "content": "run cmd"},
                {"type": "function_call", "call_id": call_id, "name": "exec_command", "arguments": "{cmd: invalid_unquoted}"},
                {"type": "function_call_output", "call_id": call_id, "output": "invalid JSON arguments"}
            ],
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(turn2.status(), 200);
    let recorded = state.recorded_requests.lock().await;
    assert_eq!(recorded.len(), 2);
    let req2_msgs = recorded[1]["messages"].as_array().unwrap();
    let call_positions: Vec<usize> = req2_msgs
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m["role"] == "assistant"
                && m["tool_calls"].as_array().is_some_and(|calls| {
                    calls.iter().any(|c| {
                        c["id"] == call_id
                            && c["function"]["name"] == "exec_command"
                            && c["function"]["arguments"] == "{cmd: invalid_unquoted}"
                    })
                })
        })
        .map(|(idx, _)| idx)
        .collect();
    let result_positions: Vec<usize> = req2_msgs
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            m["role"] == "tool"
                && m["tool_call_id"] == call_id
                && m["content"]
                    .as_str()
                    .is_some_and(|s| s.contains("invalid JSON arguments"))
        })
        .map(|(idx, _)| idx)
        .collect();
    assert_eq!(
        call_positions.len(),
        1,
        "invalid tool call must appear exactly once on turn 2: {req2_msgs:?}"
    );
    assert_eq!(
        result_positions.len(),
        1,
        "matching tool error result must appear exactly once on turn 2: {req2_msgs:?}"
    );
    assert!(
        call_positions[0] < result_positions[0],
        "tool call must precede its paired result on turn 2: {req2_msgs:?}"
    );
    let turn2_body: Value = turn2.json().await.unwrap();
    let turn2_text = turn2_body["output"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "message")
        .flat_map(|i| i["content"].as_array().into_iter().flatten())
        .filter_map(|p| p["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        turn2_text.contains("corrected ok"),
        "unexpected turn2 body: {turn2_body}"
    );
    drop(recorded);

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn m3_s2_lmstudio_visible_text_preserved_with_harvested_tool_calls() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;

    // Test both chat:lmstudio (Relay to /v1/responses) and responses:lmstudio (Direct /v1/responses)
    for use_responses_provider in [false, true] {
        let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let cfg = lmstudio_config_toml(&upstream, bus_port, use_responses_provider);
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
        let server = spawn_v3_server_aggregate(manifest).await.unwrap();
        let base = format!("http://{}", server.listeners[0].addr);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let arguments = if use_responses_provider {
            r#"{"cmd":"echo <|tool_call_begin|><|tool_call_end|>"}"#
        } else {
            r#"{"cmd":"echo <|tool_call_end|><|tool_call_begin|>"}"#
        };
        let mixed = format!("Checking workspace first.\n<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{arguments}<|tool_call_end|><|tool_calls_section_end|>\nWaiting for output.");
        if use_responses_provider {
            *state.next_responses_response.lock().await = Some(json!({
                "id": "resp_mixed",
                "object": "response",
                "status": "completed",
                "output": [{
                    "type": "message",
                    "id": "msg_1",
                    "role": "assistant",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": mixed, "annotations": []}]
                }]
            }));
        } else {
            *state.next_chat_response.lock().await = Some(json!({
                "id": "chatcmpl_mixed",
                "object": "chat.completion",
                "choices": [{
                    "index": 0,
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": mixed
                    }
                }]
            }));
        }

        let resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": "check pwd",
                "tools": test_tools(),
                "stream": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value = resp.json().await.unwrap();
        let output = body["output"].as_array().unwrap();
        let all_text: String = output
            .iter()
            .filter(|item| item["type"] == "message")
            .flat_map(|item| item["content"].as_array().into_iter().flatten())
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            all_text.contains("Checking workspace first.") && all_text.contains("Waiting for output."),
            "normal visible text must be preserved (use_responses_provider={use_responses_provider}): {body}"
        );
        let mut calls = output.iter().filter(|item| item["type"] == "function_call");
        let call = calls.next().unwrap();
        assert!(calls.next().is_none());
        let id = call["call_id"].as_str().filter(|s| !s.is_empty()).unwrap();
        assert_eq!(call["name"], "exec_command");
        assert_eq!(call["arguments"], arguments);
        // Execute only the fixed echo utility. Marker bytes are literal data, never shell input.
        let args: Value = serde_json::from_str(call["arguments"].as_str().unwrap()).unwrap();
        let literal = args["cmd"].as_str().unwrap().strip_prefix("echo ").unwrap();
        let result = std::process::Command::new("echo")
            .arg(literal)
            .output()
            .unwrap();
        assert!(result.status.success());
        let echoed = String::from_utf8(result.stdout).unwrap();
        assert_eq!(echoed.trim_end(), literal);
        let receipt = json!({"type":"function_call_output", "call_id":id,"output":echoed});
        *state.expected_echo.lock().await = Some((id.into(), arguments.into(), echoed));
        state.next_chat_response.lock().await.take();
        state.next_responses_response.lock().await.take();
        let turn2 = client.post(format!("{base}/v1/responses"))
            .json(&json!({"model":"qwen-lm","input":[
                {"type":"message","role":"user","content":"check pwd"},
                {"type":"function_call","call_id":id,"name":call["name"],"arguments":call["arguments"]},
                receipt
            ],"tools":test_tools(),"stream":false}))
            .send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
        assert!(state.expected_echo.lock().await.is_none());
        assert_eq!(turn2["output"][0]["content"][0]["text"], "ok");

        server.shutdown().await;
    }

    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn m3_s3_lmstudio_native_tool_calls_not_overwritten_by_harvested_calls() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = lmstudio_config_toml(&upstream, bus_port, false);
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_native_plus_markup",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "tool_calls",
            "message": {
                "role": "assistant",
                "content": "<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\"cmd\":\"pwd\"}<|tool_call_end|><|tool_calls_section_end|>",
                "tool_calls": [{
                    "id": "call_native_1",
                    "type": "function",
                    "function": {
                        "name": "read_file",
                        "arguments": "{\"path\":\"a.txt\"}"
                    }
                }]
            }
        }]
    }));

    let resp = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": "read and exec",
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    let fcs: Vec<&Value> = body["output"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["type"] == "function_call")
        .collect();
    assert_eq!(
        fcs.len(),
        2,
        "must have exactly 2 non-duplicate calls: {body}"
    );
    let native_fc = fcs
        .iter()
        .find(|item| item["name"] == "read_file")
        .expect("native read_file missing");
    let harvested_fc = fcs
        .iter()
        .find(|item| item["name"] == "exec_command")
        .expect("harvested exec_command missing");
    assert_eq!(native_fc["call_id"], "call_native_1");
    assert_eq!(native_fc["arguments"], "{\"path\":\"a.txt\"}");
    assert_eq!(harvested_fc["arguments"], "{\"cmd\":\"pwd\"}");
    let harvested_id = harvested_fc["call_id"].as_str().unwrap().to_string();
    assert_ne!(harvested_id, "call_native_1", "call IDs must not collide");

    // Turn 2 pairs both native call_native_1 and harvested_id cleanly.
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_both_paired",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "both paired ok" }
        }]
    }));
    let turn2 = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": [
                {"type": "message", "role": "user", "content": "read and exec"},
                {"type": "function_call", "call_id": "call_native_1", "name": "read_file", "arguments": "{\"path\":\"a.txt\"}"},
                {"type": "function_call", "call_id": harvested_id, "name": "exec_command", "arguments": "{\"cmd\":\"pwd\"}"},
                {"type": "function_call_output", "call_id": "call_native_1", "output": "file contents"},
                {"type": "function_call_output", "call_id": harvested_id, "output": "/tmp"}
            ],
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(turn2.status(), 200);
    let recorded = state.recorded_requests.lock().await;
    assert_eq!(recorded.len(), 2);
    let req2_msgs = recorded[1]["messages"].as_array().unwrap();
    assert!(req2_msgs
        .iter()
        .any(|m| m["role"] == "tool" && m["tool_call_id"] == "call_native_1"));
    assert!(req2_msgs
        .iter()
        .any(|m| m["role"] == "tool" && m["tool_call_id"] == harvested_id));
    drop(recorded);

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

#[tokio::test]
async fn m3_s4_lmstudio_partial_tool_call_fails_attempt_never_commits_partial_calls() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = lmstudio_config_toml(&upstream, bus_port, false);
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // First call is complete, second call is truncated mid-argument!
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_partial",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\"cmd\":\"pwd\"}<|tool_call_end|><|tool_call_begin|>functions.read_file:1<|tool_call_argument_begin|>{\"path\":\"/tmp"
            }
        }]
    }));

    let result = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": "run and read",
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await;
    match result {
        Err(err) => {
            assert!(
                !err.is_timeout() && !err.is_connect(),
                "expected controlled transport termination rather than timeout/connect error: {err:?}"
            );
            // Confirm upstream actually received and returned the expected partial payload.
            assert_eq!(
                state.recorded_requests.lock().await.len(),
                1,
                "upstream must have received the request"
            );
            let returned = state.returned_chat_responses.lock().await;
            assert_eq!(
                returned.len(),
                1,
                "upstream must have returned exactly 1 JSON response"
            );
            let returned_content = returned[0]["choices"][0]["message"]["content"]
                .as_str()
                .expect("upstream returned message content");
            assert!(
                returned_content.contains("<|tool_call_begin|>functions.read_file:1"),
                "upstream must have returned the partial second call fixture: {returned_content}"
            );
        }
        Ok(resp) => {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            panic!(
                "partial/truncated tool call must NOT commit partial calls or return synthetic HTTP response (got {status}: {text})"
            );
        }
    }

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

fn dual_lmstudio_config_toml(upstream: &str, bus_port: u16) -> String {
    let declaration = hub_v1_fixture::hub_v1_test_declaration();
    let execution = hub_v1_fixture::hub_v1_server_execution("gw");
    format!(
        r#"
version = 3
{declaration}
[servers.gw]
bind = "127.0.0.1"
port = {bus_port}
routing_group = "gw"
endpoints = ["responses"]
{execution}
[providers.a]
type = "openai_chat"
compatibility_profile = "chat:lmstudio"
base_url = "{upstream}/lm/v1"
default_model = "qwen-lm"
auth = {{ type = "api_key", entries = [
  {{ alias = "ak1", env = "V3_M3_LM_KEY" }},
  {{ alias = "ak2", env = "V3_M3_LM_KEY" }}
] }}
[providers.a.models.qwen-lm]
wire_name = "qwen-lm"
[providers.b]
type = "openai_chat"
compatibility_profile = "chat:lmstudio"
base_url = "{upstream}/b/v1"
default_model = "qwen-lm"
auth = {{ type = "api_key", entries = [{{ alias = "bk1", env = "V3_M3_LM_KEY" }}] }}
[providers.b.models.qwen-lm]
wire_name = "qwen-lm"
[route_groups.gw.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "a", model = "qwen-lm", priority = 100 }},
  {{ kind = "provider_model", provider = "b", model = "qwen-lm", priority = 50 }}
]
"#
    )
}

#[tokio::test]
async fn m3_s4b_partial_tool_call_switches_provider_excludes_a_and_keeps_next_request_clean() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;
    let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = dual_lmstudio_config_toml(&upstream, bus_port);
    let manifest =
        compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
    let server = spawn_v3_server_aggregate(manifest).await.unwrap();
    let base = format!("http://{}", server.listeners[0].addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    // Request 1: Provider A returns visible prose + complete call 1 + truncated call 2; Provider B returns clean business response.
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_a_partial",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": {
                "role": "assistant",
                "content": "A-leaked-prose\n<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\"cmd\":\"pwd\"}<|tool_call_end|><|tool_call_begin|>functions.read_file:1<|tool_call_argument_begin|>{\"path\":\"/tmp"
            }
        }]
    }));
    *state.next_b_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_b_ok",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "B-complete-result" }
        }]
    }));

    let resp1 = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": "req-1",
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp1.status(), 200);
    let body1 = resp1.text().await.unwrap();
    assert!(
        body1.contains("B-complete-result"),
        "expected B result: {body1}"
    );
    assert!(
        !body1.contains("A-leaked-prose"),
        "A prose must not leak: {body1}"
    );
    assert!(
        !body1.contains("exec_command"),
        "A partial call must not leak: {body1}"
    );
    assert_eq!(
        state.recorded_requests.lock().await.len(),
        1,
        "A must be dispatched only once (all keys of A excluded for request 1)"
    );
    assert_eq!(state.recorded_b_requests.lock().await.len(), 1);

    // Request 2: Independent new request must NOT inherit A exclusion from Request 1.
    *state.next_chat_response.lock().await = Some(json!({
        "id": "chatcmpl_a_fresh",
        "object": "chat.completion",
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "A-fresh-result" }
        }]
    }));
    let resp2 = client
        .post(format!("{base}/v1/responses"))
        .json(&json!({
            "model": "qwen-lm",
            "input": "req-2",
            "tools": test_tools(),
            "stream": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp2.status(), 200);
    let body2 = resp2.text().await.unwrap();
    assert!(
        body2.contains("A-fresh-result"),
        "req 2 must reach A cleanly: {body2}"
    );
    assert_eq!(state.recorded_requests.lock().await.len(), 2);

    server.shutdown().await;
    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}

fn parse_responses_sse_events(body: &str) -> Vec<(String, Value)> {
    let mut events = Vec::new();
    for block in body.split("\n\n") {
        let mut event_name: Option<String> = None;
        let mut data_lines: Vec<&str> = Vec::new();
        for line in block.lines() {
            if let Some(ev) = line.strip_prefix("event:") {
                event_name = Some(ev.trim().to_string());
            } else if let Some(data) = line.strip_prefix("data:") {
                data_lines.push(data.trim_start());
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let data_joined = data_lines.join("\n");
        if data_joined == "[DONE]" {
            continue;
        }
        let parsed: Value = serde_json::from_str(&data_joined)
            .unwrap_or_else(|err| panic!("invalid SSE JSON `{data_joined}`: {err}"));
        let resolved_event =
            event_name.unwrap_or_else(|| parsed["type"].as_str().unwrap_or("unknown").to_string());
        events.push((resolved_event, parsed));
    }
    events
}

fn parse_chat_sse_chunks(body: &str) -> Vec<Value> {
    let mut chunks = Vec::new();
    for block in body.split("\n\n") {
        let mut data_lines = Vec::new();
        for line in block.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                data_lines.push(data.trim_start());
            }
        }
        if data_lines.is_empty() {
            continue;
        }
        let joined = data_lines.join("\n");
        if joined == "[DONE]" {
            continue;
        }
        let parsed: Value = serde_json::from_str(&joined)
            .unwrap_or_else(|err| panic!("invalid Chat SSE chunk `{joined}`: {err}"));
        chunks.push(parsed);
    }
    chunks
}

fn assert_no_qwen_markup(text: &str, context: &str) {
    for tag in [
        "<|tool_calls_section_begin|>",
        "<|tool_call_begin|>",
        "<|tool_call_argument_begin|>",
        "<|tool_call_end|>",
        "<|tool_calls_section_end|>",
    ] {
        assert!(
            !text.contains(tag),
            "{context} leaked harvested Qwen markup `{tag}` in `{text}`"
        );
    }
}

fn assert_responses_sse_harvest_contract(
    events: &[(String, Value)],
    expected_prose_fragments: &[&str],
    expected_calls: &[(&str, &str)],
) -> Vec<(String, String, String)> {
    let mut delta_prose = String::new();
    let mut done_prose = String::new();
    let mut completed_idx: Option<usize> = None;

    #[derive(Default)]
    struct CallTrace {
        added_idx: Option<usize>,
        name: String,
        call_id: String,
        delta_indices: Vec<usize>,
        delta_args: String,
        args_done_idx: Option<usize>,
        args_done_val: Option<String>,
        item_done_idx: Option<usize>,
        item_done_args: Option<String>,
        item_done_name: Option<String>,
        item_done_call_id: Option<String>,
    }

    let mut traces: std::collections::BTreeMap<String, CallTrace> =
        std::collections::BTreeMap::new();
    let mut order_keys: Vec<String> = Vec::new();
    let mut item_key_by_output_index: std::collections::BTreeMap<u64, String> =
        std::collections::BTreeMap::new();
    let mut item_key_by_call_id: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();

    for (idx, (ev, data)) in events.iter().enumerate() {
        match ev.as_str() {
            "response.output_text.delta" => {
                if let Some(delta) = data["delta"].as_str() {
                    assert_no_qwen_markup(delta, "output_text.delta");
                    delta_prose.push_str(delta);
                }
            }
            "response.output_text.done" => {
                if let Some(text) = data["text"].as_str() {
                    assert_no_qwen_markup(text, "output_text.done");
                    done_prose.push_str(text);
                }
            }
            "response.output_item.added" => {
                if data["item"]["type"] == "function_call" {
                    let call_id = data["item"]["call_id"]
                        .as_str()
                        .expect("function_call added must have call_id")
                        .to_string();
                    assert!(!call_id.is_empty(), "added call_id must be non-empty");
                    let item_id = data["item"]["id"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| call_id.clone());
                    let name = data["item"]["name"]
                        .as_str()
                        .expect("function_call added must have name")
                        .to_string();
                    if let Some(out_idx) = data["output_index"].as_u64() {
                        item_key_by_output_index.insert(out_idx, item_id.clone());
                    }
                    item_key_by_call_id.insert(call_id.clone(), item_id.clone());
                    let entry = traces.entry(item_id.clone()).or_default();
                    assert!(entry.added_idx.is_none(), "duplicate added for {item_id}");
                    entry.added_idx = Some(idx);
                    entry.name = name;
                    entry.call_id = call_id;
                    order_keys.push(item_id);
                }
            }
            "response.function_call_arguments.delta" => {
                let item_id = data["item_id"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| {
                        data["call_id"]
                            .as_str()
                            .and_then(|cid| item_key_by_call_id.get(cid).cloned())
                    })
                    .or_else(|| {
                        data["output_index"]
                            .as_u64()
                            .and_then(|oi| item_key_by_output_index.get(&oi).cloned())
                    })
                    .unwrap_or_else(|| {
                        panic!("arguments.delta missing item_id/call_id/output_index: {data}")
                    });
                let delta = data["delta"]
                    .as_str()
                    .expect("arguments.delta must have delta");
                let entry = traces.entry(item_id).or_default();
                entry.delta_indices.push(idx);
                entry.delta_args.push_str(delta);
            }
            "response.function_call_arguments.done" => {
                let item_id = data["item_id"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| {
                        data["call_id"]
                            .as_str()
                            .and_then(|cid| item_key_by_call_id.get(cid).cloned())
                    })
                    .or_else(|| {
                        data["output_index"]
                            .as_u64()
                            .and_then(|oi| item_key_by_output_index.get(&oi).cloned())
                    })
                    .unwrap_or_else(|| {
                        panic!("arguments.done missing item_id/call_id/output_index: {data}")
                    });
                let args = data["arguments"]
                    .as_str()
                    .expect("arguments.done must have arguments")
                    .to_string();
                let entry = traces.entry(item_id).or_default();
                entry.args_done_idx = Some(idx);
                entry.args_done_val = Some(args);
            }
            "response.output_item.done" => {
                if data["item"]["type"] == "function_call" {
                    let item_id = data["item"]["id"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| {
                            data["item"]["call_id"]
                                .as_str()
                                .and_then(|cid| item_key_by_call_id.get(cid).cloned())
                        })
                        .or_else(|| {
                            data["output_index"]
                                .as_u64()
                                .and_then(|oi| item_key_by_output_index.get(&oi).cloned())
                        })
                        .expect("function_call done must have id/call_id/output_index");
                    let entry = traces.entry(item_id.clone()).or_default();
                    assert!(
                        entry.item_done_idx.is_none(),
                        "tool call {item_id} committed more than once"
                    );
                    entry.item_done_idx = Some(idx);
                    entry.item_done_name = data["item"]["name"].as_str().map(str::to_string);
                    entry.item_done_call_id = data["item"]["call_id"].as_str().map(str::to_string);
                    entry.item_done_args = data["item"]["arguments"].as_str().map(str::to_string);
                } else if data["item"]["type"] == "message" {
                    if let Some(content) = data["item"]["content"].as_array() {
                        for part in content {
                            if let Some(t) = part["text"].as_str() {
                                assert_no_qwen_markup(t, "output_item.done message");
                            }
                        }
                    }
                }
            }
            "response.completed" => {
                completed_idx = Some(idx);
            }
            _ => {}
        }
    }

    let completed_idx = completed_idx.expect("SSE stream must emit response.completed");
    let completed_output = events[completed_idx].1["response"]["output"]
        .as_array()
        .expect("response.completed must include output array");
    let mut completed_prose = String::new();
    for item in completed_output.iter().filter(|i| i["type"] == "message") {
        if let Some(parts) = item["content"].as_array() {
            for part in parts {
                if let Some(t) = part["text"].as_str() {
                    assert_no_qwen_markup(t, "response.completed message");
                    completed_prose.push_str(t);
                }
            }
        }
    }
    let effective_prose = if !delta_prose.is_empty() {
        &delta_prose
    } else if !done_prose.is_empty() {
        &done_prose
    } else {
        &completed_prose
    };
    for frag in expected_prose_fragments {
        assert!(
            effective_prose.contains(frag),
            "expected prose fragment `{frag}` in streamed output_text `{effective_prose}`"
        );
        assert!(
            completed_prose.contains(frag),
            "expected prose fragment `{frag}` in response.completed message `{completed_prose}`"
        );
    }

    assert_eq!(
        order_keys.len(),
        expected_calls.len(),
        "expected {} committed function_call items, got {}",
        expected_calls.len(),
        order_keys.len()
    );

    let mut unique_call_ids = std::collections::BTreeSet::new();
    let mut committed = Vec::new();
    for (item_id, (exp_name, exp_args)) in order_keys.iter().zip(expected_calls.iter()) {
        let trace = traces.get(item_id).unwrap();
        let added = trace.added_idx.expect("missing output_item.added");
        let args_done = trace.args_done_idx.expect("missing arguments.done");
        let item_done = trace.item_done_idx.expect("missing output_item.done");
        assert!(added < args_done && args_done < item_done && item_done < completed_idx);
        for d_idx in &trace.delta_indices {
            assert!(
                added < *d_idx && *d_idx < args_done,
                "arguments.delta out of order for {item_id}"
            );
        }
        assert_eq!(trace.name, *exp_name);
        assert_eq!(trace.item_done_name.as_deref(), Some(*exp_name));
        assert_eq!(
            trace.item_done_call_id.as_deref(),
            Some(trace.call_id.as_str())
        );
        assert!(!trace.call_id.is_empty());
        assert!(
            unique_call_ids.insert(trace.call_id.clone()),
            "duplicate call_id {}",
            trace.call_id
        );
        if !trace.delta_indices.is_empty() {
            assert_eq!(
                trace.delta_args, *exp_args,
                "concatenated delta args mismatch"
            );
        }
        assert_eq!(trace.args_done_val.as_deref(), Some(*exp_args));
        assert_eq!(trace.item_done_args.as_deref(), Some(*exp_args));
        committed.push((
            trace.call_id.clone(),
            trace.name.clone(),
            exp_args.to_string(),
        ));
    }

    // Also verify response.completed output carries the committed calls without Qwen markup.
    let completed_output = events[completed_idx].1["response"]["output"]
        .as_array()
        .expect("response.completed must include output array");
    let completed_calls: Vec<&Value> = completed_output
        .iter()
        .filter(|item| item["type"] == "function_call")
        .collect();
    assert_eq!(completed_calls.len(), expected_calls.len());
    for (item, (cid, name, args)) in completed_calls.iter().zip(committed.iter()) {
        assert_eq!(item["call_id"].as_str(), Some(cid.as_str()));
        assert_eq!(item["name"].as_str(), Some(name.as_str()));
        assert_eq!(item["arguments"].as_str(), Some(args.as_str()));
    }
    for item in completed_output.iter().filter(|i| i["type"] == "message") {
        if let Some(parts) = item["content"].as_array() {
            for part in parts {
                if let Some(t) = part["text"].as_str() {
                    assert_no_qwen_markup(t, "response.completed message");
                }
            }
        }
    }

    committed
}

#[tokio::test]
async fn m3_s5_sse_qwen_fragmented_across_events_and_dual_provider_zero_leak() {
    let (_home, _guard) = TEST_LOCK.lock().await;
    std::env::set_var("V3_M3_LM_KEY", "lm-secret");
    let (upstream, state, stop_tx, upstream_task) = spawn_lmstudio_upstream().await;

    // 1. Responses SSE <- Chat SSE Relay: fragmented Qwen markup + visible prose + native tool_calls delta.
    // 2. Upstream JSON -> Client SSE projection.
    // 3. Dual-provider SSE failover on truncated call 2 (zero A frames leaked).
    {
        let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let cfg = dual_lmstudio_config_toml(&upstream, bus_port);
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
        let server = spawn_v3_server_aggregate(manifest).await.unwrap();
        let base = format!("http://{}", server.listeners[0].addr);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let chat_sse = [
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Before \",\"tool_calls\":[{\"index\":0,\"id\":\"call_native_sse\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}]}}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"command:0<|tool_call_argument_begin|>{\\\"cmd\\\":\\\"echo <|tool_call_end|><|tool_\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"call_begin|>\\\"}<|tool_call_end|><|tool_calls_section_end|> After\"}}]}\n\n",
            "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ]
        .concat();
        *state.next_chat_sse.lock().await = Some(chat_sse);

        let resp_sse = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": "sse fragmented",
                "tools": test_tools(),
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp_sse.status(), 200);
        let sse_body = resp_sse.text().await.unwrap();
        let sse_events = parse_responses_sse_events(&sse_body);
        let committed = assert_responses_sse_harvest_contract(
            &sse_events,
            &["Before ", " After"],
            &[
                (
                    "exec_command",
                    r#"{"cmd":"echo <|tool_call_end|><|tool_call_begin|>"}"#,
                ),
                ("read_file", "{\"path\":\"a.txt\"}"),
            ],
        );

        // Turn 2: derive function_call_output directly from Turn 1's parsed SSE output and verify upstream pairing.
        *state.next_chat_response.lock().await = Some(json!({
            "id": "chatcmpl_sse_turn2",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {"role": "assistant", "content": "Turn2 SSE followup ok"}
            }]
        }));
        let mut turn2_input = vec![json!({
            "type": "message",
            "role": "user",
            "content": "sse fragmented"
        })];
        for (cid, name, args) in &committed {
            turn2_input.push(json!({
                "type": "function_call",
                "call_id": cid,
                "name": name,
                "arguments": args
            }));
            turn2_input.push(json!({
                "type": "function_call_output",
                "call_id": cid,
                "output": format!("{{\"error\":\"tool {name} failed\"}}")
            }));
        }
        let turn2_resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": turn2_input,
                "tools": test_tools(),
                "stream": false
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(turn2_resp.status(), 200);
        let turn2_json: Value = turn2_resp.json().await.unwrap();
        assert_eq!(
            turn2_json["output"][0]["content"][0]["text"],
            "Turn2 SSE followup ok"
        );
        let recorded = state.recorded_requests.lock().await;
        let turn2_upstream = recorded.last().unwrap();
        let msgs = turn2_upstream["messages"].as_array().unwrap();
        let mut seen_calls = Vec::new();
        let mut seen_tool_results = Vec::new();
        for msg in msgs {
            if msg["role"] == "assistant" {
                if let Some(tcs) = msg["tool_calls"].as_array() {
                    for tc in tcs {
                        seen_calls.push((
                            tc["id"].as_str().unwrap_or_default().to_string(),
                            tc["function"]["name"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            tc["function"]["arguments"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        ));
                    }
                }
            } else if msg["role"] == "tool" {
                seen_tool_results
                    .push(msg["tool_call_id"].as_str().unwrap_or_default().to_string());
            }
        }
        assert_eq!(
            seen_calls, committed,
            "Turn 2 upstream must receive exact Turn 1 calls in order"
        );
        let expected_ids: Vec<String> = committed.iter().map(|(cid, _, _)| cid.clone()).collect();
        assert_eq!(
            seen_tool_results, expected_ids,
            "Turn 2 upstream must receive matching tool results in order"
        );
        drop(recorded);

        // Upstream JSON -> Client SSE projection.
        *state.next_chat_response.lock().await = Some(json!({
            "id": "chatcmpl_json_to_sse",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": "JsonBefore\n<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\"cmd\":\"ls\"}<|tool_call_end|><|tool_calls_section_end|>\nJsonAfter"
                }
            }]
        }));
        let json_to_sse = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": "json to sse",
                "tools": test_tools(),
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(json_to_sse.status(), 200);
        let json_to_sse_body = json_to_sse.text().await.unwrap();
        let json_to_sse_events = parse_responses_sse_events(&json_to_sse_body);
        assert_responses_sse_harvest_contract(
            &json_to_sse_events,
            &["JsonBefore", "JsonAfter"],
            &[("exec_command", "{\"cmd\":\"ls\"}")],
        );

        // Dual-provider SSE failover: A sends SSE prose + complete call 1 + truncated call 2; B sends clean SSE.
        let a_partial_sse = [
            "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"A-sse-leaked <|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\\\"cmd\\\":\\\"pwd\\\"}<|tool_call_end|>\"}}]}\n\n",
            "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<|tool_call_begin|>functions.read_file:1<|tool_call_argument_begin|>{\\\"path\\\":\\\"/tmp\"}}]}\n\n",
            "data: {\"id\":\"c2\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ]
        .concat();
        let b_clean_sse = [
            "data: {\"id\":\"cb\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"B-sse-clean\"}}]}\n\n",
            "data: {\"id\":\"cb\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ]
        .concat();
        *state.next_chat_sse.lock().await = Some(a_partial_sse);
        *state.next_b_chat_sse.lock().await = Some(b_clean_sse);

        let failover_sse = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": "sse failover",
                "tools": test_tools(),
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(failover_sse.status(), 200);
        let failover_body = failover_sse.text().await.unwrap();
        let failover_events = parse_responses_sse_events(&failover_body);
        assert_responses_sse_harvest_contract(&failover_events, &["B-sse-clean"], &[]);
        assert!(
            !failover_body.contains("A-sse-leaked"),
            "A SSE frame must not leak: {failover_body}"
        );
        assert!(
            !failover_body.contains("exec_command"),
            "A partial call must not leak: {failover_body}"
        );

        server.shutdown().await;
    }

    // 4. Responses SSE -> Responses SSE Direct: fragmented Qwen markup + visible prose.
    {
        let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let cfg = lmstudio_config_toml(&upstream, bus_port, true);
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
        let server = spawn_v3_server_aggregate(manifest).await.unwrap();
        let base = format!("http://{}", server.listeners[0].addr);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let direct_sse = [
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_d1\",\"object\":\"response\",\"status\":\"in_progress\",\"output\":[]}}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"msg_d1\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"in_progress\",\"content\":[]}}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"DirectBefore \"}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\\\"cmd\\\":\\\"id\\\"}\"}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"output_index\":0,\"content_index\":0,\"delta\":\"<|tool_call_end|><|tool_calls_section_end|> DirectAfter\"}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_d1\",\"object\":\"response\",\"status\":\"completed\",\"output\":[{\"id\":\"msg_d1\",\"type\":\"message\",\"role\":\"assistant\",\"status\":\"completed\",\"content\":[{\"type\":\"output_text\",\"text\":\"DirectBefore <|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\\\"cmd\\\":\\\"id\\\"}<|tool_call_end|><|tool_calls_section_end|> DirectAfter\",\"annotations\":[]}]}]}}\n\n",
        ]
        .concat();
        *state.next_responses_sse.lock().await = Some(direct_sse);

        let direct_resp = client
            .post(format!("{base}/v1/responses"))
            .json(&json!({
                "model": "qwen-lm",
                "input": "direct sse",
                "tools": test_tools(),
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(direct_resp.status(), 200);
        let direct_body = direct_resp.text().await.unwrap();
        let direct_events = parse_responses_sse_events(&direct_body);
        assert_responses_sse_harvest_contract(
            &direct_events,
            &["DirectBefore ", " DirectAfter"],
            &[("exec_command", "{\"cmd\":\"id\"}")],
        );

        server.shutdown().await;
    }

    // 5. Chat SSE -> Chat SSE Direct: fragmented Qwen markup + visible prose.
    {
        let bus_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let cfg = lmstudio_config_toml(&upstream, bus_port, false);
        let manifest =
            compile_v3_config_05_manifest(parse_v3_config_02_authoring(&cfg).unwrap()).unwrap();
        let server = spawn_v3_server_aggregate(manifest).await.unwrap();
        let base = format!("http://{}", server.listeners[0].addr);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let chat_direct_sse = [
            "data: {\"id\":\"cd1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"ChatBefore \"}}]}\n\n",
            "data: {\"id\":\"cd1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<|tool_calls_section_begin|><|tool_call_begin|>functions.exec_command:0<|tool_call_argument_begin|>{\\\"cmd\\\":\\\"una\"}}]}\n\n",
            "data: {\"id\":\"cd1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"me\\\"}<|tool_call_end|><|tool_calls_section_end|> ChatAfter\"}}]}\n\n",
            "data: {\"id\":\"cd1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ]
        .concat();
        *state.next_chat_sse.lock().await = Some(chat_direct_sse);

        let chat_tools: Vec<Value> = test_tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t["name"],
                        "description": t["description"],
                        "parameters": t["parameters"]
                    }
                })
            })
            .collect();
        let chat_resp = client
            .post(format!("{base}/v1/chat/completions"))
            .json(&json!({
                "model": "qwen-lm",
                "messages": [{"role": "user", "content": "chat direct sse"}],
                "tools": chat_tools,
                "stream": true
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(chat_resp.status(), 200);
        let chat_body = chat_resp.text().await.unwrap();
        let chunks = parse_chat_sse_chunks(&chat_body);
        let mut prose = String::new();
        let mut tool_calls_by_idx: std::collections::BTreeMap<u64, (String, String, String)> =
            std::collections::BTreeMap::new();
        for chunk in &chunks {
            let delta = &chunk["choices"][0]["delta"];
            if let Some(c) = delta["content"].as_str() {
                assert_no_qwen_markup(c, "chat direct delta.content");
                prose.push_str(c);
            }
            if let Some(tcs) = delta["tool_calls"].as_array() {
                for tc in tcs {
                    let index = tc["index"].as_u64().unwrap_or(0);
                    let entry = tool_calls_by_idx.entry(index).or_default();
                    if let Some(id) = tc["id"].as_str() {
                        if !id.is_empty() {
                            entry.0 = id.to_string();
                        }
                    }
                    if let Some(name) = tc["function"]["name"].as_str() {
                        entry.1.push_str(name);
                    }
                    if let Some(args) = tc["function"]["arguments"].as_str() {
                        entry.2.push_str(args);
                    }
                }
            }
        }
        assert!(
            prose.contains("ChatBefore "),
            "missing ChatBefore in `{prose}`"
        );
        assert!(
            prose.contains(" ChatAfter"),
            "missing ChatAfter in `{prose}`"
        );
        assert_eq!(
            tool_calls_by_idx.len(),
            1,
            "expected 1 Chat SSE harvested call"
        );
        let (cid, name, args) = tool_calls_by_idx.get(&0).unwrap();
        assert!(!cid.is_empty(), "Chat SSE tool call id must be non-empty");
        assert_eq!(name, "exec_command");
        assert_eq!(args, "{\"cmd\":\"uname\"}");

        server.shutdown().await;
    }

    let _ = stop_tx.send(());
    upstream_task.await.unwrap();
}
