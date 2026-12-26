use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::V3ProviderTerminalDisposition;
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderError, V3ProviderRequestHeader, V3ProviderResp14Raw,
    V3ProviderResponseHeader, V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_runtime::{
    execute_v3_anthropic_relay_runtime, execute_v3_anthropic_relay_runtime_with_client_headers,
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health,
    V3AnthropicRelayClientHeader, V3AnthropicRelayRuntimeInput,
    V3ResponsesRelayProviderHealthHandle,
};
use serde_json::{json, Value};
use std::sync::Mutex;

fn ensure_isolated_provider_state_dir() {
    static INITIALIZE: std::sync::Once = std::sync::Once::new();
    INITIALIZE.call_once(|| {
        // These wire-parity fixtures replay one completed provider response and
        // count provider attempts, so the bounded Chat Process continuation is
        // pinned off; refill coverage lives in the public server entry tests.
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock must follow the Unix epoch")
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!(
            "routecodex-v3-anthropic-provider-wire-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&state_dir)
            .expect("Anthropic provider wire tests must own an isolated provider state directory");
        std::env::set_var("ROUTECODEX_V3_STATE_DIR", &state_dir);
        std::env::set_var(
            "ROUTECODEX_V3_PROVIDER_COOLDOWN_STATE",
            state_dir.join("provider-cooldowns.json"),
        );
    });
}

struct AnthropicProviderJsonTransport {
    captured_url: Mutex<Option<String>>,
    captured_body: Mutex<Option<Value>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicProviderJsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.captured_url.lock().unwrap() = Some(request.url().to_string());
        *self.captured_body.lock().unwrap() = Some(request.body().clone());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_minimax_anthropic",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[{"type":"text","text":"RCC_V3_MINIMAX_BASIC_OK"}],
                "usage":{"input_tokens":7,"output_tokens":5},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

struct AnthropicProviderProjectionTransport {
    captured_projection: Mutex<Option<Value>>,
    captured_provider_headers: Mutex<Option<Vec<V3ProviderRequestHeader>>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicProviderProjectionTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.captured_projection.lock().unwrap() = Some(request.provider_request_projection());
        *self.captured_provider_headers.lock().unwrap() = Some(request.provider_headers().to_vec());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_dynamic_relay_ok",
                "type":"message",
                "role":"assistant",
                "model":"claude-fable-5",
                "content":[{"type":"text","text":"ok"}],
                "usage":{"input_tokens":7,"output_tokens":1},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

struct AnthropicProviderSseTextTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseTextTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        assert_eq!(
            request.url(),
            "http://controlled.invalid/anthropic/v1/messages?beta=true"
        );
        let stream = futures_util::stream::iter([
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_anthropic_sse","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null,"usage":{"input_tokens":3}}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"RCC_V3_ANTHROPIC_"}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"SSE_OK"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":2}}

"#.to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
        ]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream.map(|item| item.map(Bytes::from))),
        ))
    }
}

struct AnthropicProviderSseEofBeforeStopTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseEofBeforeStopTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_anthropic_sse","type":"message","role":"assistant","model":"MiniMax-M3","content":[]}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}

"#.to_vec()),
        ]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream.map(|item| item.map(Bytes::from))),
        ))
    }
}

struct AnthropicProviderSseEofThenSuccessTransport {
    attempts: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseEofThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let provider_id = request.provider_id().to_string();
        self.attempts.lock().unwrap().push(provider_id.clone());

        if provider_id == "flaky" {
            let stream = futures_util::stream::iter([
                Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_anthropic_eof","type":"message","role":"assistant","model":"MiniMax-M3","content":[]}}

"#.to_vec()),
                Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
                Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}

"#.to_vec()),
            ]);
            return Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(stream.map(|item| item.map(Bytes::from))),
            ));
        }

        let stream = futures_util::stream::iter([
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_anthropic_reselected","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null,"usage":{"input_tokens":3}}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"reselect ok"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":2}}

"#.to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
        ]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream.map(|item| item.map(Bytes::from))),
        ))
    }
}

struct ResponsesProviderSseEofThenSuccessTransport {
    attempts: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ResponsesProviderSseEofThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let provider_id = request.provider_id().to_string();
        self.attempts.lock().unwrap().push(provider_id.clone());

        if provider_id == "flaky" {
            let stream = futures_util::stream::iter([
                Ok(br#"event: response.created
data: {"type":"response.created","response":{"id":"resp_flaky_eof","status":"in_progress","output":[]}}

"#.to_vec()),
                Ok(br#"event: response.output_text.delta
data: {"type":"response.output_text.delta","response_id":"resp_flaky_eof","delta":"partial"}

"#.to_vec()),
            ]);
            return Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(stream.map(|item| item.map(Bytes::from))),
            ));
        }

        let stream = futures_util::stream::iter([
            Ok(br#"event: response.created
data: {"type":"response.created","response":{"id":"resp_stable","status":"in_progress","output":[]}}

"#.to_vec()),
            Ok(br#"event: response.output_text.delta
data: {"type":"response.output_text.delta","response_id":"resp_stable","delta":"reselect ok"}

"#.to_vec()),
            Ok(br#"event: response.completed
data: {"type":"response.completed","response":{"id":"resp_stable","status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"reselect ok"}]}]}}

"#.to_vec()),
        ]);
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream.map(|item| item.map(Bytes::from))),
        ))
    }
}

struct AnthropicProviderJsonToolMissingNameTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderJsonToolMissingNameTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_minimax_missing_name",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[{
                    "type":"tool_use",
                    "id":"call_missing_name",
                    "input":{"query":"ping"}
                }],
                "stop_reason":"tool_use"
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn anthropic_relay_selected_anthropic_provider_uses_anthropic_messages_wire() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_selected";
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(server_id),
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-anthropic-provider-wire".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"Return exactly: RCC_V3_MINIMAX_BASIC_OK"}],
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(
        transport.captured_url.lock().unwrap().as_deref(),
        Some("http://controlled.invalid/anthropic/v1/messages?beta=true")
    );
    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    assert_eq!(captured["model"], "MiniMax-M3");
    assert_eq!(captured["max_tokens"], 64);
    assert_eq!(captured["stream"], false);
    assert_eq!(
        captured["messages"],
        json!([{"role":"user","content":[{"type":"text","text":"Return exactly: RCC_V3_MINIMAX_BASIC_OK"}]}])
    );
    assert!(captured.get("input").is_none());
    assert!(captured.get("max_output_tokens").is_none());

    assert_eq!(output.status, 200);
    assert_eq!(output.client_response["id"], "msg_minimax_anthropic");
    assert_eq!(output.client_response["content"][0]["type"], "text");
    assert_eq!(
        output.client_response["content"][0]["text"],
        "RCC_V3_MINIMAX_BASIC_OK"
    );
    assert_eq!(output.client_response["stop_reason"], "end_turn");
}

#[tokio::test]
async fn anthropic_relay_dynamic_claude_code_packet_reaches_anthropic_provider_request() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_dynamic_packet";
    let dynamic_system = json!([
        {
            "type":"text",
            "text":"x-anthropic-billing-header: cc_version=2.1.220.297; cc_entrypoint=sdk-cli;"
        },
        {
            "type":"text",
            "text":"You are a Claude agent, built on Anthropic's Claude Agent SDK.",
            "cache_control":{"type":"ephemeral"}
        },
        {
            "type":"text",
            "text":"DYNAMIC_CLAUDE_CODE_SYSTEM_BLOCK_3",
            "cache_control":{"type":"ephemeral"}
        }
    ]);
    let context_management = json!({
        "edits":[{"type":"clear_thinking_20251015","keep":"all"}]
    });
    let output_config = json!({"effort":"high"});
    let thinking = json!({"type":"adaptive","display":"omitted"});
    let transport = AnthropicProviderProjectionTransport {
        captured_projection: Mutex::new(None),
        captured_provider_headers: Mutex::new(None),
    };

    let output = execute_v3_anthropic_relay_runtime_with_client_headers(
        &manifest(server_id),
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-dynamic-claude-code".into(),
            payload: json!({
                "model":"claude-fable-5",
                "max_tokens":32,
                "stream":true,
                "system":dynamic_system,
                "messages":[{
                    "role":"user",
                    "content":[{"type":"text","text":"Reply with exactly: ok"}]
                }],
                "metadata":{
                    "user_id":"{\"device_id\":\"test-device\",\"account_uuid\":\"\",\"session_id\":\"test-session\"}"
                },
                "thinking":thinking,
                "context_management":context_management,
                "output_config":output_config,
                "tools":[]
            }),
        },
        &transport,
        vec![
            V3AnthropicRelayClientHeader::provider_protocol(
                "user-agent",
                "claude-cli/2.1.220 (external, sdk-cli)",
            )
            .unwrap(),
            V3AnthropicRelayClientHeader::provider_protocol("anthropic-version", "2023-06-01")
                .unwrap(),
            V3AnthropicRelayClientHeader::provider_protocol(
                "anthropic-beta",
                "claude-code-20250219,interleaved-thinking-2025-05-14,thinking-token-count-2026-05-13,context-management-2025-06-27,prompt-caching-scope-2026-01-05,mid-conversation-system-2026-04-07,advisor-tool-2026-03-01,effort-2025-11-24,fallback-credit-2026-06-01",
            )
            .unwrap(),
            V3AnthropicRelayClientHeader::provider_protocol(
                "anthropic-dangerous-direct-browser-access",
                "true",
            )
            .unwrap(),
            V3AnthropicRelayClientHeader::provider_protocol("x-app", "cli").unwrap(),
            V3AnthropicRelayClientHeader::provider_protocol("x-stainless-timeout", "600")
                .unwrap(),
        ],
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let projection = transport
        .captured_projection
        .lock()
        .unwrap()
        .clone()
        .expect("provider projection must be captured");
    assert_eq!(
        projection["url"],
        "http://controlled.invalid/anthropic/v1/messages?beta=true"
    );
    assert_eq!(projection["body"]["system"], dynamic_system);
    assert_eq!(projection["body"]["thinking"], thinking);
    assert_eq!(projection["body"]["context_management"], context_management);
    assert_eq!(projection["body"]["output_config"], output_config);
    assert_eq!(projection["body"]["max_tokens"], 32);
    assert_eq!(projection["body"]["stream"], true);
    assert_eq!(
        projection["body"]["messages"],
        json!([{"role":"user","content":[{"type":"text","text":"Reply with exactly: ok"}]}])
    );
    let headers = transport
        .captured_provider_headers
        .lock()
        .unwrap()
        .clone()
        .expect("typed transport headers must be captured independently of debug projection");
    let timeouts: Vec<_> = headers
        .iter()
        .filter(|header| header.name() == "x-stainless-timeout")
        .map(|header| header.value())
        .collect();
    assert_eq!(timeouts, vec!["600"]);
    let betas: Vec<_> = headers
        .iter()
        .filter(|header| header.name() == "anthropic-beta")
        .map(|header| header.value())
        .collect();
    assert_eq!(betas.len(), 1);
    assert!(betas[0].contains("advisor-tool-2026-03-01"));
    for header in &headers {
        assert_eq!(
            projection["headers"][header.name()],
            "[REDACTED]",
            "debug projection must redact the supplied header {}",
            header.name()
        );
    }
    let serialized = serde_json::to_string(&projection).unwrap();
    assert!(
        !serialized.contains("cc_version=2.1.220.dae"),
        "dynamic Anthropic entry relay must not be overwritten by static Claude Code compat prompt: {projection}"
    );
}

#[tokio::test]
async fn anthropic_relay_stream_request_projects_json_provider_body_as_sse_events() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_stream_projection";
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(server_id),
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-json-body-client-sse".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"Return exactly: RCC_V3_MINIMAX_BASIC_OK"}],
                "stream":true
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let events = output.client_response["events"]
        .as_array()
        .expect("stream=true Anthropic client projection must contain SSE events");
    assert_eq!(events.first().unwrap()["event"], "message_start");
    assert!(events.iter().any(
        |event| event.pointer("/data/delta/text").and_then(Value::as_str)
            == Some("RCC_V3_MINIMAX_BASIC_OK")
    ));
    assert_eq!(events.last().unwrap()["event"], "message_stop");
}

#[tokio::test]
async fn anthropic_relay_anthropic_provider_sse_reaches_client_sse_events() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_sse_success";
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(server_id),
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-provider-sse".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"Return exactly: RCC_V3_ANTHROPIC_SSE_OK"}],
                "stream":true
            }),
        },
        &AnthropicProviderSseTextTransport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    assert_eq!(output.node_trace.len(), 15, "trace={:?}", output.node_trace);
    let events = output.client_response["events"]
        .as_array()
        .expect("Anthropic provider SSE must project to Anthropic client SSE events");
    assert_eq!(events.first().unwrap()["event"], "message_start");
    assert!(events.iter().any(
        |event| event.pointer("/data/delta/text").and_then(Value::as_str)
            == Some("RCC_V3_ANTHROPIC_SSE_OK")
    ));
    assert_eq!(events.last().unwrap()["event"], "message_stop");
}

#[tokio::test]
async fn anthropic_relay_anthropic_provider_sse_eof_before_message_stop_fails() {
    let server_id = "anthropic_wire_sse_eof_failure";
    let mut manifest = manifest(server_id);
    manifest
        .servers
        .get_mut(server_id)
        .expect("anthropic provider wire test server")
        .execution
        .as_mut()
        .expect("execution policy")
        .attempt_store
        .residence_timeout_ms = 500;
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let output = execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-provider-sse-eof".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"partial stream"}],
                "stream":true
            }),
        },
        &AnthropicProviderSseEofBeforeStopTransport,
        Vec::new(),
        provider_health.runtime_health(),
    )
    .await
    .expect("incomplete SSE must terminate as a typed failure");
    assert!(matches!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness)) if witness.status() == 200
    ));
    assert_eq!(output.provider_failure_attempts.len(), 1);
    assert_eq!(
        output.diagnostic_source.unwrap().code,
        "provider_response_event_codec_failure"
    );
}

#[tokio::test]
async fn anthropic_relay_anthropic_provider_sse_eof_reselects_next_candidate() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_sse_eof_reselect";
    let manifest = anthropic_reselect_manifest(server_id);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let transport = AnthropicProviderSseEofThenSuccessTransport {
        attempts: Mutex::new(Vec::new()),
    };
    let output = execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-provider-sse-eof-reselect".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"partial stream"}],
                "stream":true
            }),
        },
        &transport,
        Vec::new(),
        provider_health.runtime_health(),
    )
    .await
    .unwrap();

    assert_eq!(
        output.status, 200,
        "node_trace={:?} response={}",
        output.node_trace, output.client_response
    );
    assert!(output.error_chain.is_none());
    assert!(
        output.node_trace.contains(&"V3TargetLocalReselected"),
        "node_trace={:?} attempts={:?}",
        output.node_trace,
        transport.attempts.lock().unwrap()
    );
    assert!(
        !output.node_trace.contains(&"V3TargetPolicyRetriedSame"),
        "truncated Anthropic provider SSE must switch candidates: {:?}",
        output.node_trace
    );
    let events = output.client_response["events"]
        .as_array()
        .expect("reselect success must project Anthropic SSE events");
    assert!(events.iter().any(
        |event| event.pointer("/data/delta/text").and_then(Value::as_str) == Some("reselect ok")
    ));
    assert_eq!(events.last().unwrap()["event"], "message_stop");
    assert_eq!(
        transport.attempts.lock().unwrap().as_slice(),
        ["flaky", "stable"]
    );
}

#[tokio::test]
async fn anthropic_relay_responses_provider_sse_eof_reselects_next_candidate() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_responses_sse_eof_reselect";
    let manifest = responses_reselect_manifest(server_id);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let transport = ResponsesProviderSseEofThenSuccessTransport {
        attempts: Mutex::new(Vec::new()),
    };
    let output = execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-responses-provider-sse-eof-reselect".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"partial stream"}],
                "stream":true
            }),
        },
        &transport,
        Vec::new(),
        provider_health.runtime_health(),
    )
    .await
    .unwrap();

    assert_eq!(
        output.status, 200,
        "node_trace={:?} response={}",
        output.node_trace, output.client_response
    );
    assert!(output.error_chain.is_none());
    assert!(
        output.node_trace.contains(&"V3TargetLocalReselected"),
        "node_trace={:?} attempts={:?}",
        output.node_trace,
        transport.attempts.lock().unwrap()
    );
    assert!(
        !output.node_trace.contains(&"V3TargetPolicyRetriedSame"),
        "truncated Responses provider SSE must switch candidates: {:?}",
        output.node_trace
    );
    let events = output.client_response["events"]
        .as_array()
        .expect("reselect success must project Anthropic SSE events");
    assert!(events.iter().any(
        |event| event.pointer("/data/delta/text").and_then(Value::as_str) == Some("reselect ok")
    ));
    assert_eq!(events.last().unwrap()["event"], "message_stop");
    assert_eq!(
        transport.attempts.lock().unwrap().as_slice(),
        ["flaky", "stable"]
    );
}

#[tokio::test]
async fn anthropic_relay_anthropic_provider_tool_use_missing_name_fails_without_inference() {
    let server_id = "anthropic_wire_tool_missing_name_failure";
    let mut manifest = manifest(server_id);
    manifest
        .servers
        .get_mut(server_id)
        .expect("anthropic provider wire test server")
        .execution
        .as_mut()
        .expect("execution policy")
        .attempt_store
        .residence_timeout_ms = 500;
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let output = execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-provider-tool-missing-name".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"Use lookup_test with query=\"ping\"."}],
                "tools":[{
                    "name":"lookup_test",
                    "description":"Return test lookup result",
                    "input_schema":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}
                }],
                "tool_choice":{"type":"tool","name":"lookup_test"},
                "stream":false
            }),
        },
        &AnthropicProviderJsonToolMissingNameTransport,
        Vec::new(),
        provider_health.runtime_health(),
    )
    .await
    .expect("an incomplete tool identity must terminate as a typed failure");
    assert!(matches!(
        output.terminal_disposition,
        Some(V3ProviderTerminalDisposition::ExternalHttp(witness)) if witness.status() == 200
    ));
    assert_eq!(output.provider_failure_attempts.len(), 1);
    let source = output.diagnostic_source.unwrap();
    assert_eq!(source.code, "provider_response_error");
    assert!(source.message.contains("malformed tool_use.name"));
}

/// A successful provider cyber refusal is representable business output.
/// Preserve its terminal details without selecting the available backup.
struct AnthropicCyberRefusalJsonTransport {
    attempts: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicCyberRefusalJsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let provider_id = request.provider_id().to_string();
        self.attempts.lock().unwrap().push(provider_id.clone());
        let body = if provider_id == "flaky" {
            json!({
                "id":"msg_cyber_refusal",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[],
                "stop_reason":"refusal",
                "stop_details":{"type":"refusal","category":"cyber","explanation":"policy"},
                "usage":{"input_tokens":7,"output_tokens":0}
            })
        } else {
            json!({
                "id":"msg_after_cyber",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[{"type":"text","text":"cyber reselect ok"}],
                "stop_reason":"end_turn",
                "usage":{"input_tokens":7,"output_tokens":3}
            })
        };
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&body).unwrap(),
        ))
    }
}

#[tokio::test]
async fn anthropic_relay_cyber_refusal_json_preserves_output_without_reselection() {
    ensure_isolated_provider_state_dir();
    let server_id = "anthropic_wire_cyber_refusal_json";
    let manifest = anthropic_reselect_manifest(server_id);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let transport = AnthropicCyberRefusalJsonTransport {
        attempts: Mutex::new(Vec::new()),
    };
    let output = execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-cyber-refusal-json-preserved".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "max_tokens":64,
                "messages":[{"role":"user","content":"Reply OK only."}],
                "stream":false
            }),
        },
        &transport,
        Vec::new(),
        provider_health.runtime_health(),
    )
    .await
    .unwrap();

    let attempts = transport.attempts.lock().unwrap().clone();
    assert_eq!(
        attempts,
        ["flaky"],
        "successful refusal must not trigger another provider attempt"
    );
    assert_eq!(output.status, 200);
    assert!(
        !output.node_trace.contains(&"V3TargetLocalReselected"),
        "node_trace={:?}",
        output.node_trace
    );
    assert_eq!(
        output.client_response,
        json!({
            "id":"msg_cyber_refusal",
            "type":"message",
            "role":"assistant",
            "model":"MiniMax-M3",
            "content":[],
            "stop_reason":"refusal",
            "stop_details":{"type":"refusal","category":"cyber","explanation":"policy"},
            "usage":{"input_tokens":7,"output_tokens":0}
        })
    );
}

fn manifest(server_id: &str) -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            &format!(r#"
version = 3

[servers.{server_id}]
bind = "127.0.0.1"
port = 5555
routing_group = "{server_id}"
endpoints = ["responses", "anthropic"]

[servers.{server_id}.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[providers.minimax]
type = "anthropic"
base_url = "http://controlled.invalid/anthropic"
default_model = "MiniMax-M3"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "MINIMAX_TEST_KEY" }}] }}

[providers.minimax.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning", "vision", "longcontext"]

[providers.minimax.models.claude-fable-5]
wire_name = "claude-fable-5"
supports_streaming = true
capabilities = ["text", "tools", "reasoning", "vision", "longcontext"]

[route_groups.{server_id}.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }},
  {{ kind = "provider_model", provider = "minimax", model = "claude-fable-5", key = "key1", priority = 1 }},
]
"#),
        )
        .unwrap(),
    )
    .unwrap()
}

fn anthropic_reselect_manifest(
    server_id: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            &format!(r#"
version = 3

[servers.{server_id}]
bind = "127.0.0.1"
port = 5555
routing_group = "{server_id}"
endpoints = ["anthropic"]

[servers.{server_id}.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]

[providers.flaky]
type = "anthropic"
base_url = "http://flaky.invalid/anthropic"
default_model = "MiniMax-M3"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "FLAKY_TEST_KEY" }}] }}

[providers.flaky.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[providers.stable]
type = "anthropic"
base_url = "http://stable.invalid/anthropic"
default_model = "MiniMax-M3"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "STABLE_TEST_KEY" }}] }}

[providers.stable.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[route_groups.{server_id}.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "flaky", model = "MiniMax-M3", key = "key1", priority = 2 }},
  {{ kind = "provider_model", provider = "stable", model = "MiniMax-M3", key = "key1", priority = 1 }},
]
"#),
        )
        .unwrap(),
    )
    .unwrap()
}

fn responses_reselect_manifest(
    server_id: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            &format!(r#"
version = 3

[servers.{server_id}]
bind = "127.0.0.1"
port = 5555
routing_group = "{server_id}"
endpoints = ["anthropic"]

[servers.{server_id}.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]

[providers.flaky]
type = "responses"
base_url = "http://flaky.invalid/v1"
default_model = "MiniMax-M3"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "FLAKY_TEST_KEY" }}] }}

[providers.flaky.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[providers.stable]
type = "responses"
base_url = "http://stable.invalid/v1"
default_model = "MiniMax-M3"
auth = {{ type = "api_key", entries = [{{ alias = "key1", env = "STABLE_TEST_KEY" }}] }}

[providers.stable.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[route_groups.{server_id}.pools.default]
selection = {{ strategy = "priority" }}
targets = [
  {{ kind = "provider_model", provider = "flaky", model = "MiniMax-M3", key = "key1", priority = 2 }},
  {{ kind = "provider_model", provider = "stable", model = "MiniMax-M3", key = "key1", priority = 1 }},
]
"#),
        )
        .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn anthropic_relay_sse_body_generation_time_counts_as_external_not_internal() {
    ensure_isolated_provider_state_dir();
    struct DelayedAnthropicSseTransport;

    #[async_trait]
    impl ResponsesTransport for DelayedAnthropicSseTransport {
        async fn send(
            &self,
            request: V3Transport13ResponsesHttpRequest,
        ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
            let stream = futures_util::stream::unfold(0u8, |step| async move {
                match step {
                    0 => {
                        let chunk = Bytes::from_static(
                            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_delay\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[]}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                        );
                        Some((Ok(chunk), 1))
                    }
                    1 => {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        let chunk = Bytes::from_static(
                            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"delayed ok\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
                        );
                        Some((Ok(chunk), 2))
                    }
                    _ => None,
                }
            });
            Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(stream),
            ))
        }
    }

    let manifest = compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3

[servers.srv_delay_timing]
bind = "127.0.0.1"
port = 5555
routing_group = "srv_delay_timing"
endpoints = ["anthropic"]

[servers.srv_delay_timing.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client"]
allowed_transports = ["json", "sse"]

[providers.stable]
type = "anthropic"
base_url = "http://stable.invalid/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "STABLE_TEST_KEY" }] }

[providers.stable.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[route_groups.srv_delay_timing.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "stable", model = "MiniMax-M3", key = "key1", priority = 1 },
]
"#,
        )
        .unwrap(),
    )
    .unwrap();

    let output = execute_v3_anthropic_relay_runtime(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: "srv_delay_timing".to_string(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "srv_delay_timing",
                "srv_delay_timing",
                "sess-delay-timing",
            )
            .unwrap(),
            request_id: "req-delay-timing".to_string(),
            payload: json!({
                "model": "MiniMax-M3",
                "stream": true,
                "max_tokens": 32,
                "messages": [{"role": "user", "content": "hi"}]
            }),
        },
        &DelayedAnthropicSseTransport,
    )
    .await
    .expect("delayed SSE relay should succeed");
    let timing = output
        .observability
        .expect("observability present")
        .timing
        .expect("timing summary present");
    assert!(
        timing.external >= std::time::Duration::from_millis(200),
        "expected SSE body generation time in external, got {timing:?}"
    );
    assert!(
        timing.internal < timing.external,
        "expected internal < external, got {timing:?}"
    );
}
