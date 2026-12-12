use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderError, V3ProviderResp14Raw, V3ProviderResponseHeader,
    V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_runtime::{
    execute_v3_responses_relay_runtime, execute_v3_responses_relay_runtime_with_retry_policy,
    V3ResponsesRelayClientBody, V3ResponsesRelayRetryPolicy, V3ResponsesRelayRuntimeInput,
};
use serde_json::{json, Value};
use std::sync::Mutex;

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
                "id":"msg_minimax_json",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[
                    {"type":"thinking","thinking":"basic plan"},
                    {"type":"text","text":"RCC_V3_MINIMAX_BASIC_OK"}
                ],
                "usage":{"input_tokens":7,"output_tokens":5},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn search_named_client_functions_remain_ordinary_on_anthropic_relay_wire() {
    for name in ["websearch", "web_search"] {
        let transport = AnthropicProviderJsonTransport {
            captured_url: Mutex::new(None),
            captured_body: Mutex::new(None),
        };
        let schema = json!({"type":"object","properties":{"query":{"type":"string"}}});
        let output = execute_v3_responses_relay_runtime(
            &manifest(),
            V3ResponsesRelayRuntimeInput {
                server_id: "gateway_priority_5555".into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server", "test-group", format!("retired-search:{name}"),
                ).expect("test scope"),
                request_id: format!("retired-search-{name}"),
                payload: json!({
                    "model":"MiniMax-M3", "stream":false,
                    "tools":[{"type":"function","name":name,"description":"Client tool","parameters":schema}],
                    "tool_choice":{"type":"function","name":name},
                    "input":[
                        {"type":"function_call","call_id":"client_search","name":name,"arguments":"{\"query\":\"client query\"}"},
                        {"type":"function_call_output","call_id":"client_search","output":"client result"}
                    ]
                }),
            },
            &transport,
        ).await.expect("ordinary client tool reaches provider wire");
        assert_eq!(output.status, 200);
        let wire = transport.captured_body.lock().unwrap().clone().unwrap();
        assert_eq!(wire["tools"][0]["name"], name, "{wire}");
        assert_eq!(wire["tools"][0]["input_schema"], schema, "{wire}");
        assert!(wire["tools"][0].get("type").is_none(), "{wire}");
        assert_eq!(wire["tool_choice"]["name"], name, "{wire}");
        let parts: Vec<_> = wire["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .collect();
        let call = parts
            .iter()
            .find(|part| part["type"] == "tool_use")
            .expect("client call");
        assert_eq!(call["name"], name);
        assert_eq!(call["id"], "client_search");
        assert_eq!(call["input"], json!({"query":"client query"}));
        let result = parts
            .iter()
            .find(|part| part["type"] == "tool_result")
            .expect("paired result");
        assert_eq!(result["tool_use_id"], "client_search");
        assert!(result["content"].to_string().contains("client result"));
    }
}

struct AnthropicProviderProjectionTransport {
    captured_projection: Mutex<Option<Value>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicProviderProjectionTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.captured_projection.lock().unwrap() = Some(request.provider_request_projection());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_claude_code_compat",
                "type":"message",
                "role":"assistant",
                "model":"claude-fable-5",
                "content":[{"type":"text","text":"OK"}],
                "usage":{"input_tokens":7,"output_tokens":1},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

struct AnthropicCyberRefusalThenSuccessTransport {
    attempts: Mutex<usize>,
}

#[async_trait]
impl ResponsesTransport for AnthropicCyberRefusalThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let attempt = {
            let mut attempts = self.attempts.lock().unwrap();
            *attempts += 1;
            *attempts
        };
        if attempt == 1 {
            let frames: Vec<Result<Vec<u8>, V3ProviderError>> = vec![
                Ok("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_refusal\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fable-5\",\"content\":[]}}\n\n".as_bytes().to_vec()),
                Ok("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"refusal\",\"stop_details\":{\"type\":\"refusal\",\"category\":\"cyber\",\"explanation\":\"policy\"}}}\n\n".as_bytes().to_vec()),
                Ok(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec()),
            ];
            return Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(futures_util::stream::iter(frames).map(|item| item.map(Bytes::from))),
            ));
        }
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_after_cyber_retry",
                "type":"message",
                "role":"assistant",
                "model":"claude-fable-5",
                "content":[{"type":"text","text":"OK after retry"}],
                "usage":{"input_tokens":7,"output_tokens":3},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

struct AnthropicCyberRefusalJsonTransport {
    attempts: Mutex<usize>,
}

struct AnthropicIncompleteExhaustionTransport {
    provider_ids: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for AnthropicIncompleteExhaustionTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.provider_ids
            .lock()
            .unwrap()
            .push(request.provider_id().to_string());
        let frames: Vec<Result<Vec<u8>, V3ProviderError>> = vec![
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_incomplete_exhaustion","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"usage":{"input_tokens":10}}}

"#
            .to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#
            .to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial-truncated-output"}}

"#
            .to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#
            .to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"max_tokens","stop_sequence":null},"usage":{"output_tokens":2}}

"#
            .to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#
            .to_vec()),
        ];
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(futures_util::stream::iter(frames).map(|item| item.map(Bytes::from))),
        ))
    }
}

#[async_trait]
impl ResponsesTransport for AnthropicCyberRefusalJsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.attempts.lock().unwrap() += 1;
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_cyber_refusal_json",
                "type":"message",
                "role":"assistant",
                "model":"claude-fable-5",
                "content":[{"type":"text","text":"refused"}],
                "usage":{"input_tokens":7,"output_tokens":2},
                "stop_reason":"refusal",
                "stop_details":{"type":"refusal","category":"cyber","explanation":"policy"}
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn responses_relay_selected_anthropic_provider_uses_anthropic_messages_wire() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-provider-wire".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"Return exactly: RCC_V3_MINIMAX_BASIC_OK"}]}],
                "stream":false,
                "max_output_tokens":64,
                "metadata":{"user_id":"anthropic-user-1"}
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
    assert_eq!(captured["max_tokens"], 64, "{captured}");
    assert_eq!(captured["stream"], false);
    assert_eq!(
        captured["messages"],
        json!([{"role":"user","content":[{"type":"text","text":"Return exactly: RCC_V3_MINIMAX_BASIC_OK"}]}])
    );
    assert!(captured.get("input").is_none());
    assert!(captured.get("max_output_tokens").is_none());
    assert!(captured.get("user").is_none());
    assert_eq!(captured["metadata"], json!({"user_id":"anthropic-user-1"}));

    assert_eq!(output.status, 200, "runtime output: {output:?}");
    let client = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    assert_eq!(client["id"], "msg_minimax_json");
    assert_eq!(client["status"], "completed");
    assert_eq!(client["output"][0]["type"], "reasoning");
    assert_eq!(client["output"][0]["summary"][0]["text"], "basic plan");
    assert_eq!(client["output"][1]["role"], "assistant");
    assert_eq!(
        client["output"][1]["content"][0]["text"],
        "RCC_V3_MINIMAX_BASIC_OK"
    );
    assert_eq!(client["usage"]["input_tokens"], 7);
    assert_eq!(client["usage"]["output_tokens"], 5);
    assert_eq!(client["usage"]["total_tokens"], 12);
}

#[tokio::test]
async fn responses_relay_named_unpaired_tool_output_reaches_anthropic_wire_without_fabricated_call_id(
) {
    // Live P0 shape (bug f29d7db): the standalone Codex notification output must
    // reach the selected Anthropic target as client-visible text, not as a
    // fabricated tool_result whose tool_use_id has no matching tool_use.
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-named-unpaired-output".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[
                    {
                        "type":"message",
                        "role":"user",
                        "content":[{"type":"input_text","text":"continue"}]
                    },
                    {
                        "type":"function_call_output",
                        "id":"fco_01a0c969-72fc-7530-9f23-0181a8b116e3",
                        "name":"send_message_to_thread",
                        "namespace":"codex_tui",
                        "output":"<codex_delegation>cross-thread notification</codex_delegation>"
                    }
                ],
                "stream":false,
                "max_output_tokens":64
            }),
        },
        &transport,
    )
    .await
    .expect("named unpaired tool output must not be rejected before routing");

    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    let messages = captured["messages"].as_array().expect("anthropic messages");
    let serialized = serde_json::to_string(messages).unwrap();
    assert!(
        serialized.contains("cross-thread notification"),
        "the unpaired output text must reach the Anthropic wire: {captured}"
    );
    assert!(
        !serialized.contains("fco_01a0c969-72fc-7530-9f23-0181a8b116e3"),
        "the Responses item id must never become an Anthropic tool_use_id: {captured}"
    );
    assert!(
        messages.iter().all(|message| {
            message["content"]
                .as_array()
                .is_none_or(|blocks| blocks.iter().all(|block| block["type"] != "tool_result"))
        }),
        "an unpaired output must not fabricate an Anthropic tool_result: {captured}"
    );
    assert_eq!(output.status, 200, "runtime output: {output:?}");
}

#[tokio::test]
async fn responses_relay_anthropic_json_schema_name_is_consumed_at_provider_wire_boundary() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-format-name".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"Return structured output"}]}],
                "text":{"format":{
                    "type":"json_schema",
                    "name":"contract_name",
                    "schema":{"type":"object","properties":{"answer":{"type":"string"}}},
                    "strict":true
                }},
                "stream":false,
                "max_output_tokens":64
            }),
        },
        &transport,
    )
    .await
    .expect("Responses json_schema.name must not reject Anthropic outbound");

    assert_eq!(output.status, 200, "{output:?}");
    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    assert_eq!(
        captured["output_config"]["format"],
        json!({
            "type":"json_schema",
            "schema":{"type":"object","properties":{"answer":{"type":"string"}}}
        }),
        "Anthropic wire must receive its target shape without Responses-only name: {captured}"
    );
    assert!(
        captured["output_config"]["format"].get("name").is_none(),
        "Responses-only format.name must not leak into Anthropic wire: {captured}"
    );
}

#[tokio::test]
async fn responses_relay_anthropic_wire_preserves_typed_tool_result_error_status() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-tool-result-status".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[
                    {
                        "type":"function_call",
                        "call_id":"call_error_status",
                        "name":"exec_command",
                        "arguments":"{\"cmd\":\"false\"}"
                    },
                    {
                        "type":"function_call_output",
                        "call_id":"call_error_status",
                        "status":"incomplete",
                        "output":"command failed"
                    }
                ],
                "stream":false,
                "max_output_tokens":64
            }),
        },
        &transport,
    )
    .await
    .expect("registered tool-result error status must reach Anthropic wire");

    assert_eq!(output.status, 200, "{output:?}");
    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    let tool_result = captured["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .find(|part| part["type"] == "tool_result" && part["tool_use_id"] == "call_error_status")
        .unwrap_or_else(|| panic!("typed tool result missing from Anthropic wire: {captured}"));
    assert_eq!(
        tool_result["is_error"], true,
        "incomplete Responses tool result must project to Anthropic is_error=true: {captured}"
    );
    assert!(
        !captured.to_string().contains("routecodex_chat_extension"),
        "Chat payload extension must be consumed at the Anthropic codec boundary: {captured}"
    );
}

#[tokio::test]
async fn responses_relay_anthropic_wire_omits_is_error_for_registered_success_statuses() {
    for (case, status) in [("absent", None), ("completed", Some("completed"))] {
        let transport = AnthropicProviderJsonTransport {
            captured_url: Mutex::new(None),
            captured_body: Mutex::new(None),
        };
        let mut tool_output = json!({
            "type":"function_call_output",
            "call_id":"call_success_status",
            "output":"ok"
        });
        if let Some(status) = status {
            tool_output["status"] = json!(status);
        }
        let output = execute_v3_responses_relay_runtime(
            &manifest(),
            V3ResponsesRelayRuntimeInput {
                server_id: "gateway_priority_5555".into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: format!("req-responses-anthropic-tool-result-{case}"),
                payload: json!({
                    "model":"MiniMax-M3",
                    "input":[
                        {
                            "type":"function_call",
                            "call_id":"call_success_status",
                            "name":"exec_command",
                            "arguments":"{\"cmd\":\"true\"}"
                        },
                        tool_output
                    ],
                    "stream":false,
                    "max_output_tokens":64
                }),
            },
            &transport,
        )
        .await
        .expect("registered successful tool-result status must reach Anthropic wire");

        assert_eq!(output.status, 200, "case={case}: {output:?}");
        let captured = transport.captured_body.lock().unwrap().clone().unwrap();
        let tool_result = captured["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .find(|part| {
                part["type"] == "tool_result" && part["tool_use_id"] == "call_success_status"
            })
            .unwrap_or_else(|| panic!("case={case}: typed tool result missing: {captured}"));
        assert!(
            tool_result.get("is_error").is_none(),
            "case={case}: successful tool result must omit is_error: {captured}"
        );
        assert!(
            !captured.to_string().contains("routecodex_chat_extension"),
            "case={case}: Chat payload extension must not reach Anthropic wire: {captured}"
        );
    }
}

#[tokio::test]
async fn responses_relay_anthropic_rejects_unregistered_tool_result_status_before_transport() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let error = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-tool-result-invalid".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[
                    {
                        "type":"function_call",
                        "call_id":"call_invalid_status",
                        "name":"exec_command",
                        "arguments":"{}"
                    },
                    {
                        "type":"function_call_output",
                        "call_id":"call_invalid_status",
                        "status":"in_progress",
                        "output":"still running"
                    }
                ],
                "stream":false,
                "max_output_tokens":64
            }),
        },
        &transport,
    )
    .await
    .expect_err("unregistered tool-result status must fail before provider transport");

    assert!(
        error.to_string().contains("function_call_output.status"),
        "{error}"
    );
    assert!(
        transport.captured_body.lock().unwrap().is_none(),
        "invalid tool-result status must not reach provider transport"
    );
}

#[tokio::test]
async fn responses_relay_claude_anthropic_provider_uses_claude_code_prompt_and_headers() {
    let transport = AnthropicProviderProjectionTransport {
        captured_projection: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &claude_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "anthropic_v3_10000".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-claude-code-compat".into(),
            payload: json!({
                "model":"claude-fable-5",
                "input":"Reply OK only.",
                "instructions":"this request instruction must be replaced by Claude Code prompt",
                "stream":false,
                "max_output_tokens":16
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let projection = transport
        .captured_projection
        .lock()
        .unwrap()
        .clone()
        .expect("provider request projection");
    assert_eq!(
        projection["url"],
        "http://controlled.invalid/anthropic/v1/messages?beta=true"
    );
    let headers = &projection["headers"];
    assert!(headers.get("authorization").is_none());
    assert!(headers.get("x-api-key").is_none());
    assert_eq!(headers["anthropic-version"], "2023-06-01");
    assert_eq!(
        headers["user-agent"],
        "claude-cli/2.1.220 (external, sdk-cli)"
    );
    assert!(headers["anthropic-beta"]
        .as_str()
        .is_some_and(|value| value.contains("claude-code-20250219")));
    assert_eq!(headers["anthropic-dangerous-direct-browser-access"], "true");
    assert_eq!(headers["x-app"], "cli");
    assert_eq!(headers["x-stainless-lang"], "js");
    assert_eq!(headers["x-stainless-package-version"], "0.94.0");
    assert_eq!(headers["x-stainless-runtime"], "node");
    assert_eq!(headers["x-stainless-retry-count"], "0");
    assert_eq!(headers["x-stainless-timeout"], "300");

    let system = projection["body"]["system"]
        .as_array()
        .expect("Claude Code prompt system blocks");
    assert_eq!(
        system[0]["text"],
        "x-anthropic-billing-header: cc_version=2.1.220.dae; cc_entrypoint=sdk-cli;"
    );
    assert_eq!(system[1]["cache_control"], json!({"type":"ephemeral"}));
    assert_eq!(system[2]["cache_control"], json!({"type":"ephemeral"}));
    assert!(system[2]["text"].as_str().is_some_and(|text| text.contains(
        "You are an interactive agent that helps users with software engineering tasks."
    )));
    assert!(system[2]["text"]
        .as_str()
        .is_some_and(|text| text.contains("/tmp/claude-code-standard-capture-1785077403/work")));
    assert!(!system[2]["text"]
        .as_str()
        .is_some_and(|text| text.contains("claude-code-capture.kJhuye")));
    let serialized = serde_json::to_string(&projection["body"]).unwrap();
    assert!(
        !serialized.contains("this request instruction must be replaced"),
        "Claude Code system prompt must replace the request system: {projection}"
    );
}

#[tokio::test]
async fn responses_relay_anthropic_cyber_refusal_sse_preserves_business_terminal() {
    use futures_util::StreamExt;
    let transport = AnthropicCyberRefusalThenSuccessTransport {
        attempts: Mutex::new(0),
    };
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &claude_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "anthropic_v3_10000".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-cyber-refusal-retry".into(),
            payload: json!({
                "model":"claude-fable-5",
                "input":"Reply OK only.",
                "stream":true,
                "max_output_tokens":16
            }),
        },
        &transport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 1,
        },
    )
    .await
    .unwrap();

    assert_eq!(*transport.attempts.lock().unwrap(), 1);
    assert_eq!(output.status, 200);
    let observability = output.observability.as_ref().expect("observability");
    assert!(observability.provider_failure_events.is_empty());
    let V3ResponsesRelayClientBody::Sse(body) = output.client_body else {
        panic!("provider terminal must reach the requested SSE client channel")
    };
    let chunks = body.collect::<Vec<_>>().await;
    let text = String::from_utf8(chunks.into_iter().flatten().collect()).unwrap();
    assert!(text.contains("response.incomplete"), "{text}");
    assert!(text.contains("content_filter"), "{text}");
    assert!(output.error_chain.is_none());
    assert!(!output.node_trace.contains(&"V3TargetLocalReselected"));
}

#[tokio::test]
async fn responses_relay_anthropic_cyber_refusal_json_preserves_business_terminal() {
    let transport = AnthropicCyberRefusalJsonTransport {
        attempts: Mutex::new(0),
    };
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &claude_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "anthropic_v3_10000".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-cyber-refusal-json".into(),
            payload: json!({
                "model":"claude-fable-5",
                "input":"Reply OK only.",
                "stream":false,
                "max_output_tokens":16
            }),
        },
        &transport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 1,
        },
    )
    .await
    .unwrap();

    assert_eq!(*transport.attempts.lock().unwrap(), 1);
    assert_eq!(output.status, 200);
    let observability = output.observability.as_ref().expect("observability");
    assert!(observability.provider_failure_events.is_empty());
    let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
        panic!("provider terminal must reach the requested JSON client channel")
    };
    assert_eq!(body["status"], "incomplete");
    assert_eq!(body["incomplete_details"]["reason"], "content_filter");
    assert!(body.to_string().contains("refused"), "{body}");
    assert!(output.error_chain.is_none());
    assert!(!output.node_trace.contains(&"V3TargetLocalReselected"));
}

#[tokio::test]
async fn responses_relay_anthropic_max_tokens_commits_partial_incomplete_output() {
    let transport = AnthropicIncompleteExhaustionTransport {
        provider_ids: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &anthropic_incomplete_exhaustion_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "anthropic_incomplete_exhaustion".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-incomplete-exhaustion".into(),
            payload: json!({
                "model":"client-responses",
                "input":"all Anthropic providers incomplete",
                "stream":false,
                "max_output_tokens":16
            }),
        },
        &transport,
    )
    .await
    .expect("Anthropic max_tokens must project the partial incomplete response");

    assert_eq!(output.status, 200);
    assert!(output.error_chain.is_none());
    // The pool tries one candidate at a time; an admitted truncation is a
    // committed client response, so no further candidate may be attempted.
    let attempted_provider_ids = transport.provider_ids.lock().unwrap().clone();
    assert_eq!(
        attempted_provider_ids.len(),
        1,
        "an admitted output-cap truncation must not switch provider: {attempted_provider_ids:?}"
    );
    let observability = output.observability.as_ref().expect("observability");
    assert!(
        observability.provider_failure_events.is_empty(),
        "output-cap truncation is valid partial output, not a provider failure: {observability:?}"
    );
    let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
        panic!("expected JSON client body")
    };
    assert_eq!(body["status"], "incomplete", "{body}");
    assert_eq!(
        body["incomplete_details"]["reason"], "max_output_tokens",
        "{body}"
    );
    assert!(
        body.to_string().contains("partial-truncated-output"),
        "truncated partial output must reach the client: {body}"
    );
    assert_eq!(body["usage"]["input_tokens"], 10, "{body}");
    assert_eq!(body["usage"]["output_tokens"], 2, "{body}");
    assert_eq!(body["usage"]["total_tokens"], 12, "{body}");
}

#[tokio::test]
async fn responses_relay_anthropic_provider_restores_response_metadata_without_wire_leak() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-provider-unmappable-metadata".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"metadata"}]}],
                "stream":false,
                "metadata":{"client":"not-anthropic-wire-compatible"}
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    assert!(output.error_chain.is_none());
    let observability = output.observability.as_ref().expect("observability");
    assert!(
        observability.provider_failure_events.is_empty(),
        "{observability:?}"
    );
    let provider_body = transport
        .captured_body
        .lock()
        .unwrap()
        .clone()
        .expect("Anthropic provider request");
    assert!(provider_body.get("metadata").is_none(), "{provider_body}");
    let client = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    assert_eq!(
        client["metadata"],
        json!({"client":"not-anthropic-wire-compatible"})
    );
}

#[tokio::test]
async fn responses_relay_consumes_registered_codex_client_metadata_before_provider_wire() {
    let transport = AnthropicProviderProjectionTransport {
        captured_projection: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-codex-fields-to-anthropic".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":"hello",
                "client_metadata": {
                    "root_turn_id":"01a01a18-7c4b-7411-8d6b-07edd690529a",
                    "session_id":"session-1",
                    "thread_id":"thread-1",
                    "turn_id":"turn-1",
                    "x-codex-installation-id":"installation-1",
                    "x-codex-turn-metadata":"{\"request_kind\":\"turn\"}",
                    "x-codex-window-id":"window-1"
                },
                "store":false,
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .expect("registered Codex client metadata is local request context");

    assert_eq!(output.status, 200, "{output:?}");
    let captured = transport
        .captured_projection
        .lock()
        .unwrap()
        .clone()
        .expect("Anthropic provider projection");
    assert!(
        captured["body"].get("client_metadata").is_none(),
        "client_metadata must remain local request context, not Anthropic wire: {captured}"
    );
    assert!(
        captured["body"].get("metadata").is_none(),
        "root_turn_id has no Anthropic metadata projection and must remain absent from wire: {captured}"
    );
}

#[tokio::test]
async fn responses_tool_search_call_and_output_project_through_chat_to_anthropic_wire() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-tool-search-history-to-anthropic".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[
                    {
                        "type":"tool_search_call",
                        "call_id":"call_search",
                        "status":"completed",
                        "execution":"client",
                        "arguments":{"query":"node repl","limit":8}
                    },
                    {
                        "type":"tool_search_output",
                        "id":"tso_search",
                        "call_id":"call_search",
                        "status":"completed",
                        "execution":"client",
                        "tools":[{
                            "type":"namespace",
                            "name":"mcp__node_repl",
                            "tools":[{
                                "type":"function",
                                "name":"js",
                                "description":"Run JS",
                                "parameters":{"type":"object"}
                            }]
                        }]
                    },
                    {
                        "type":"message",
                        "role":"user",
                        "content":[{"type":"input_text","text":"continue"}]
                    }
                ],
                "tools":[{
                    "type":"function",
                    "name":"tool_search",
                    "description":"Discover tools",
                    "parameters":{"type":"object"}
                }],
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200, "{output:?}");
    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    let messages = captured["messages"].as_array().expect("Anthropic messages");
    let tool_use = messages
        .iter()
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .find(|part| part["type"] == "tool_use" && part["id"] == "call_search")
        .unwrap_or_else(|| panic!("tool_search call did not reach Anthropic tool_use: {captured}"));
    assert_eq!(tool_use["name"], "tool_search");
    assert_eq!(tool_use["input"], json!({"query":"node repl","limit":8}));
    let tool_result = messages
        .iter()
        .flat_map(|message| message["content"].as_array().into_iter().flatten())
        .find(|part| part["type"] == "tool_result" && part["tool_use_id"] == "call_search")
        .unwrap_or_else(|| {
            panic!("tool_search output did not reach Anthropic tool_result: {captured}")
        });
    assert!(tool_result["content"]
        .to_string()
        .contains("mcp__node_repl"));
    assert!(
        captured.to_string().contains("mcp__node_repl"),
        "discovered tool payload must remain in the Anthropic tool_result data plane: {captured}"
    );
    assert!(
        !captured.to_string().contains("routecodex_chat_extension")
            && !captured.to_string().contains("tool_search_output"),
        "Chat extension/source protocol shape must not cross the adjacent Anthropic codec: {captured}"
    );
}

#[tokio::test]
async fn responses_relay_reasoning_effort_projects_minimax_adaptive_thinking() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-reasoning-to-anthropic-effort".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"Use reasoning before answer"}]}],
                "reasoning":{"effort":"medium"},
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let captured = transport.captured_body.lock().unwrap().clone().unwrap();
    assert_eq!(captured["thinking"]["type"], json!("adaptive"));
    assert!(
        captured["thinking"].get("budget_tokens").is_none(),
        "MiniMax Anthropic request must not synthesize thinking budget from Responses effort: {captured}"
    );
    assert!(
        captured.get("reasoning").is_none(),
        "Anthropic provider request must not leak Responses reasoning object: {captured}"
    );
    assert!(
        captured.get("output_config").is_none(),
        "MiniMax Anthropic wire must omit unsupported output_config.effort: {captured}"
    );
    assert!(!captured
        .to_string()
        .contains("routecodex_reasoning_request"));
}

#[tokio::test]
async fn responses_relay_reasoning_summary_policy_is_consumed_before_anthropic_wire() {
    let transport = AnthropicProviderJsonTransport {
        captured_url: Mutex::new(None),
        captured_body: Mutex::new(None),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-reasoning-summary-consumed".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":"Use reasoning before answering this string-input request",
                "reasoning":{"summary":"detailed"},
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .expect("Responses reasoning summary policy is a local response-shaping hint");

    assert_eq!(output.status, 200, "{output:?}");
    let captured = transport
        .captured_body
        .lock()
        .unwrap()
        .clone()
        .expect("Anthropic provider request");
    assert!(
        captured.get("reasoning_summary_policy").is_none(),
        "request summary policy must not leak to Anthropic wire: {captured}"
    );
    assert!(captured.get("reasoning").is_none(), "{captured}");
}

struct AnthropicProviderJsonReasoningTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderJsonReasoningTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        assert_eq!(
            request.url(),
            "http://controlled.invalid/anthropic/v1/messages?beta=true"
        );
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"msg_minimax_json_reasoning",
                "type":"message",
                "role":"assistant",
                "model":"MiniMax-M3",
                "content":[
                    {"type":"thinking","thinking":"plan before answer","signature":"sig-json-1"},
                    {"type":"text","text":"answer"}
                ],
                "usage":{"input_tokens":7,"output_tokens":5},
                "stop_reason":"end_turn"
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn responses_relay_anthropic_provider_json_preserves_thinking_to_responses_reasoning() {
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-json-reasoning".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"reason"}]}],
                "stream":false
            }),
        },
        &AnthropicProviderJsonReasoningTransport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let client = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    assert_eq!(client["output"][0]["type"], "reasoning");
    assert_eq!(
        client["output"][0]["summary"][0]["text"],
        "plan before answer"
    );
    assert_eq!(client["output"][0]["encrypted_content"], "sig-json-1");
    assert_eq!(client["output"][1]["content"][0]["text"], "answer");
}

struct AnthropicProviderSseReasoningTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseReasoningTransport {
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
data: {"type":"message_start","message":{"id":"msg_sse_reasoning","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"usage":{"input_tokens":3,"output_tokens":4}}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"redacted_thinking","data":"redacted-sse-1"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":"plan "}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"step"}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"thinking-sse-sig"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":1}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"text","text":"done"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":2}

"#.to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}

"#.to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
            Ok(b"data: [DONE]

".to_vec()),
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

#[tokio::test]
async fn responses_relay_anthropic_provider_sse_preserves_reasoning_encrypted_content_to_responses_client(
) {
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-sse-reasoning".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"reason"}]}],
                "stream":true,
                "max_output_tokens":64
            }),
        },
        &AnthropicProviderSseReasoningTransport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    match output.client_body {
        V3ResponsesRelayClientBody::Sse(mut stream) => {
            use futures_util::StreamExt;
            let mut forwarded = Vec::new();
            while let Some(chunk) = stream.next().await {
                forwarded.extend(chunk);
            }
            let text = String::from_utf8(forwarded).unwrap();
            assert!(
                text.contains("\"type\":\"reasoning\""),
                "Responses SSE must contain reasoning output items: {text}"
            );
            assert!(
                text.contains("redacted-sse-1"),
                "redacted_thinking.data must become Responses reasoning.encrypted_content: {text}"
            );
            assert!(text.contains("thinking-sse-sig"), "thinking signature_delta must become Responses reasoning.encrypted_content: {text}");
            assert!(
                text.contains("plan step"),
                "thinking text must remain Responses reasoning.summary text: {text}"
            );
            assert!(text.contains("event: response.completed"));
            // Responses 客户端帧只由协议终态收口；不得追加 response.done 或
            // Chat Completions 的 [DONE] 终止符。
            assert!(!text.contains("event: response.done"));
            assert!(!text.contains("data: [DONE]"));
            assert!(
                !text.contains("redacted_thinking"),
                "provider-wire redacted_thinking must not leak to Responses client payload: {text}"
            );
        }
        V3ResponsesRelayClientBody::Json(_) => panic!("stream request must project SSE body"),
    }
}

// Controlled Anthropic provider fixture (not a live provider sample). A
// provider `thinking` block may carry provider extension fields such as
// `cache_control` (an Anthropic prompt-cache breakpoint). The transparent
// proxy contract requires a compatible provider response to survive
// projection, so the native reasoning payload and the extension must both
// reach the client.
struct AnthropicProviderSseReasoningCacheControlTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseReasoningCacheControlTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_sse_cache","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"usage":{"input_tokens":3,"output_tokens":4}}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"plan ","cache_control":{"type":"ephemeral"}}}

"#.to_vec()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"step"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":"answer"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":1}

"#.to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}

"#.to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
            Ok(b"data: [DONE]

".to_vec()),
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

#[tokio::test]
async fn responses_relay_anthropic_provider_sse_preserves_thinking_cache_control_extension() {
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-sse-cache-control".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"reason"}]}],
                "stream":false
            }),
        },
        &AnthropicProviderSseReasoningCacheControlTransport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200, "runtime output: {output:?}");
    let client = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    let reasoning = &client["output"][0];
    assert_eq!(reasoning["type"], "reasoning");
    assert_eq!(reasoning["summary"][0]["text"], "plan step");
    assert_eq!(
        reasoning["routecodex_chat_extension"]["anthropic_reasoning"]["cache_control"],
        json!({"type":"ephemeral"}),
        "a representable provider reasoning extension must survive projection: {client}"
    );
    assert_eq!(client["output"][1]["content"][0]["text"], "answer");
    assert_eq!(client["status"], "completed");
}

// Controlled Anthropic provider fixture (not a live provider sample). A
// reasoning block that omits its own native payload is a real malformed
// business response: the runtime must surface a typed internal error and
// must not fabricate a client payload for it.
struct AnthropicProviderSseMalformedReasoningTransport;

#[async_trait]
impl ResponsesTransport for AnthropicProviderSseMalformedReasoningTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_sse_bad","type":"message","role":"assistant","model":"MiniMax-M3","content":[]}}

"#.to_vec()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","text":"alias without native payload"}}

"#.to_vec()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"}}

"#.to_vec()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
            Ok(b"data: [DONE]

".to_vec()),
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

#[tokio::test]
async fn responses_relay_anthropic_provider_sse_malformed_reasoning_is_internal_typed_error() {
    let mut manifest = manifest();
    // The single failed identity cannot be retried and cannot close the
    // request before its original declared recovery budget.
    manifest
        .servers
        .get_mut("gateway_priority_5555")
        .unwrap()
        .execution
        .as_mut()
        .unwrap()
        .attempt_store
        .residence_timeout_ms = 5_000;
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: "gateway_priority_5555".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-anthropic-sse-malformed-reasoning".into(),
            payload: json!({
                "model":"MiniMax-M3",
                "input":[{"role":"user","content":[{"type":"input_text","text":"reason"}]}],
                "stream":false
            }),
        },
        &AnthropicProviderSseMalformedReasoningTransport,
    )
    .await
    .unwrap();

    // The runtime keeps the failure in the typed internal Error chain; the
    // server turns a populated error chain into a no-response transport break,
    // so no provider error payload reaches the client.
    assert!(
        output.error_chain.is_some(),
        "a reasoning block missing its native payload must stay a typed internal error: {output:?}"
    );
    assert_eq!(output.status, 502);
    assert_eq!(
        output
            .diagnostic_source
            .as_ref()
            .map(|source| source.source_kind.clone()),
        Some(routecodex_v3_error::V3ErrorSourceKind::ProviderFailure)
    );
    assert_eq!(
        output
            .diagnostic_source
            .as_ref()
            .map(|source| source.source_stage),
        Some("V3ProviderResp14Raw")
    );
    let observability = output.observability.as_ref().expect("observability");
    assert_eq!(observability.provider_status, Some(200));
    let failure = observability
        .provider_failure_events
        .first()
        .unwrap_or_else(|| panic!("provider failure event missing: {output:?}"));
    assert_eq!(failure.status, 502);
    assert!(
        failure
            .message
            .contains("Anthropic codec malformed thinking"),
        "the typed diagnostic must stay distinct: {failure:?}"
    );
    assert_eq!(
        failure.error_type.as_deref(),
        Some("provider_response_event_codec_failure")
    );
    assert!(
        matches!(
            output.terminal_disposition,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(ref w)) if w.status() == 200
        ),
        "HTTP 200 codec failure must retain ExternalHttp(200) witness without projecting to client: {:?}",
        output.terminal_disposition
    );
}

fn manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3

[servers.gateway_priority_5555]
bind = "127.0.0.1"
port = 5555
routing_group = "gateway_priority_5555"
endpoints = ["responses", "anthropic"]

[servers.gateway_priority_5555.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[providers.minimax]
type = "anthropic"
base_url = "http://controlled.invalid/anthropic"
default_model = "MiniMax-M3"
compatibility_profile = "chat:minimax"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MINIMAX_TEST_KEY" }] }
# This suite checks Anthropic wire projection; keep parallel tests outside the
# provider admission path they are not intended to exercise.
concurrency = { max_in_flight = 32, acquire_timeout_ms = 5000, stale_lease_ms = 300000 }

[providers.minimax.models.MiniMax-M3]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning", "vision", "longcontext"]

[route_groups.gateway_priority_5555.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}

fn anthropic_incomplete_exhaustion_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3

[servers.anthropic_incomplete_exhaustion]
bind = "127.0.0.1"
port = 5555
routing_group = "anthropic_incomplete_exhaustion"
endpoints = ["responses"]

[servers.anthropic_incomplete_exhaustion.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[providers.anthropic_incomplete_primary]
type = "anthropic"
base_url = "http://anthropic-incomplete-primary.invalid/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "ANTHROPIC_INCOMPLETE_PRIMARY_KEY" }] }

[providers.anthropic_incomplete_primary.models."MiniMax-M3"]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[providers.anthropic_incomplete_secondary]
type = "anthropic"
base_url = "http://anthropic-incomplete-secondary.invalid/anthropic"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "ANTHROPIC_INCOMPLETE_SECONDARY_KEY" }] }

[providers.anthropic_incomplete_secondary.models."MiniMax-M3"]
wire_name = "MiniMax-M3"
supports_streaming = true
capabilities = ["text", "tools", "reasoning"]

[route_groups.anthropic_incomplete_exhaustion.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "anthropic_incomplete_primary", model = "MiniMax-M3", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "anthropic_incomplete_secondary", model = "MiniMax-M3", key = "key1", priority = 2 }
]

[route_groups.anthropic_incomplete_exhaustion.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "anthropic_incomplete_primary", model = "MiniMax-M3", key = "key1", priority = 1 },
  { kind = "provider_model", provider = "anthropic_incomplete_secondary", model = "MiniMax-M3", key = "key1", priority = 2 }
]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}

fn claude_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3

[servers.anthropic_v3_10000]
bind = "127.0.0.1"
port = 10000
routing_group = "anthropic_v3_10000"
endpoints = ["responses"]

[servers.anthropic_v3_10000.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]

[providers.modrouter_anthropic]
type = "anthropic"
base_url = "http://controlled.invalid/anthropic"
default_model = "claude-fable-5"
compatibility_profile = "anthropic:claude-cli"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MODROUTER_ANTHROPIC_TEST_KEY" }] }
health = { enabled = false, failure_threshold = 3, cooldown_ms = 30000 }

[providers.modrouter_anthropic.models."claude-fable-5"]
wire_name = "claude-fable-5"
supports_streaming = true
capabilities = ["text", "tools", "web_search", "longcontext", "multimodal", "vision"]

[route_groups.anthropic_v3_10000.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "modrouter_anthropic", model = "claude-fable-5", key = "key1", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}
