use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderError, V3ProviderHttpFailure, V3ProviderResp14Raw,
    V3ProviderResponseHeader, V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_runtime::{
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health,
    materialize_v3_provider_sse_as_canonical_response,
    materialize_v3_responses_provider_sse_as_canonical_response,
    project_v3_anthropic_client_events, project_v3_anthropic_message_as_responses_response,
    project_v3_responses_json_as_anthropic_events, project_v3_responses_json_as_anthropic_message,
    V3AnthropicRelayRuntimeInput, V3HubProviderWireProtocol, V3ProviderFailureRuntimeHealth,
};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

async fn execute_v3_anthropic_relay_runtime<T: ResponsesTransport>(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
) -> Result<
    routecodex_v3_runtime::V3AnthropicRelayRuntimeOutput,
    routecodex_v3_runtime::V3AnthropicRelayRuntimeError,
> {
    pin_anthropic_relay_refill_off();
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        manifest,
        input,
        transport,
        Vec::new(),
        V3ProviderFailureRuntimeHealth::from_manifest_for_tests(manifest),
    )
    .await
}

/// This binary owns projection, routing and lifecycle parity cases. Their
/// fixtures replay one completed provider response, so the bounded Chat Process
/// continuation is pinned off; refill coverage lives in the public server entry
/// tests.
fn pin_anthropic_relay_refill_off() {
    static PIN: std::sync::Once = std::sync::Once::new();
    PIN.call_once(|| {
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    });
}

struct JsonTransport {
    captured: Mutex<Option<serde_json::Value>>,
}

#[async_trait]
impl ResponsesTransport for JsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.captured.lock().unwrap() = Some(request.body().clone());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"resp_json_1",
                "status":"completed",
                "output":[
                    {"type":"reasoning","summary":[{"type":"summary_text","text":"Need lookup"}]},
                    {"type":"function_call","call_id":"call_json_1","name":"lookup","arguments":"{\"q\":\"alpha\",\"reason\":\"查找 alpha\",\"goal_alignment_confidence\":100,\"model_id\":\"responses-wire-model\"}"}
                ]
            }))
            .unwrap(),
        ))
    }
}

struct MatrixJsonTransport {
    captured: Mutex<Option<Value>>,
    response: Value,
}

#[tokio::test]
async fn anthropic_max_tokens_is_admitted_as_incomplete_not_a_provider_failure() {
    let json_response = project_v3_anthropic_message_as_responses_response(&json!({
        "id":"msg_terminal_parity",
        "type":"message",
        "role":"assistant",
        "model":"MiniMax-M3",
        "content":[{"type":"text","text":"partial"}],
        "usage":{"input_tokens":3,"output_tokens":2},
        "stop_reason":"max_tokens",
        "stop_sequence":null
    }))
    .expect("Anthropic JSON max_tokens must use the registered terminal projection");

    let stream = futures_util::stream::iter([
        Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_terminal_parity","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null,"usage":{"input_tokens":3}}}

"#.to_vec()),
        Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
        Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}

"#.to_vec()),
        Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
        Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"max_tokens","stop_sequence":null},"usage":{"output_tokens":2}}

"#.to_vec()),
        Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
    ]);
    let materialized = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(stream.map(|item| item.map(Bytes::from))),
    )
    .await
    .expect(
        "Anthropic max_tokens is valid partial output and must be admitted, not a provider failure",
    );

    assert_eq!(json_response["status"], "incomplete");
    assert_eq!(
        json_response["incomplete_details"]["reason"],
        "max_output_tokens"
    );
    // Responses objects carry no `finish_reason`; truncation is carried by
    // `status=incomplete` + `incomplete_details.reason`.
    assert!(
        json_response.get("finish_reason").is_none(),
        "{json_response}"
    );
    assert_eq!(materialized["status"], "incomplete", "{materialized}");
    assert_eq!(
        materialized["incomplete_details"]["reason"], "max_output_tokens",
        "{materialized}"
    );
}

#[tokio::test]
async fn anthropic_refusal_provider_terminal_preserves_json_and_sse_output() {
    let json_response = project_v3_anthropic_message_as_responses_response(&json!({
        "id":"msg_refusal_terminal_parity",
        "type":"message",
        "role":"assistant",
        "model":"MiniMax-M3",
        "content":[{"type":"text","text":"partial"}],
        "usage":{"input_tokens":3,"output_tokens":2},
        "stop_reason":"refusal",
        "stop_details":{"type":"refusal","category":"policy","explanation":"refused"}
    }))
    .expect("Anthropic JSON refusal must use the registered terminal projection");

    let stream = futures_util::stream::iter([
        Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_refusal_terminal_parity","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null,"usage":{"input_tokens":3}}}

"#.to_vec()),
        Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
        Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}

"#.to_vec()),
        Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
        Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"policy","explanation":"refused"}},"usage":{"output_tokens":2}}

"#.to_vec()),
        Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
    ]);
    let sse_response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(stream.map(|item| item.map(Bytes::from))),
    )
    .await
    .expect("provider refusal must remain representable output");

    assert_eq!(json_response["status"], "incomplete");
    assert_eq!(
        json_response["incomplete_details"]["reason"],
        "content_filter"
    );
    // `refusal` is the model declining to answer. It is a provider terminal, so
    // the SSE and JSON paths must project the same terminal instead of the SSE
    // path being judged a provider failure.
    assert_eq!(sse_response["status"], "incomplete", "{sse_response}");
    assert_eq!(
        sse_response["incomplete_details"]["reason"], "content_filter",
        "{sse_response}"
    );
    assert!(
        sse_response.to_string().contains("partial"),
        "the provider's partial output must be preserved with its terminal: {sse_response}"
    );
}

#[tokio::test]
async fn anthropic_json_and_sse_reject_unknown_terminal_and_tolerate_contradictory_stop_sequence() {
    let json_err = project_v3_anthropic_message_as_responses_response(&json!({
        "id":"msg_unknown_terminal",
        "type":"message",
        "role":"assistant",
        "model":"MiniMax-M3",
        "content":[{"type":"text","text":"preserved text"}],
        "stop_reason":"future_terminal"
    }))
    .expect_err("unknown Anthropic JSON stop_reason must fail explicitly instead of falling back to EndTurn");
    assert!(
        json_err.to_string().contains("stop_reason")
            && json_err.to_string().contains("future_terminal"),
        "expected InvalidTerminalField stop_reason error, got: {json_err}"
    );

    let json_response = project_v3_anthropic_message_as_responses_response(&json!({
        "id":"msg_extra_stop_seq",
        "type":"message",
        "role":"assistant",
        "model":"MiniMax-M3",
        "content":[{"type":"text","text":"preserved text"}],
        "stop_reason":"end_turn",
        "stop_sequence":"extra_omitted"
    }))
    .expect("contradictory optional stop_sequence with end_turn must warn and preserve deliverable text");
    assert_eq!(json_response["status"], "completed");
    assert_eq!(
        json_response["output"][0]["content"][0]["text"],
        "preserved text"
    );

    let unknown_stream = futures_util::stream::iter([
        Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_unknown_terminal","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null}}

"#.to_vec()),
        Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
        Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"preserved sse text"}}

"#.to_vec()),
        Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
        Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"future_terminal","stop_sequence":null}}

"#.to_vec()),
        Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
    ]);
    let sse_err = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(unknown_stream.map(|item| item.map(Bytes::from))),
    )
    .await
    .expect_err("unknown Anthropic SSE stop_reason must fail explicitly");
    assert!(
        sse_err.to_string().contains("stop_reason")
            || sse_err.to_string().contains("future_terminal"),
        "expected unknown stop_reason failure in SSE, got: {sse_err}"
    );

    let stream = futures_util::stream::iter([
        Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_extra_stop_seq","type":"message","role":"assistant","model":"MiniMax-M3","content":[],"stop_reason":null}}

"#.to_vec()),
        Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

"#.to_vec()),
        Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"preserved sse text"}}

"#.to_vec()),
        Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#.to_vec()),
        Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":"extra_omitted"}}

"#.to_vec()),
        Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#.to_vec()),
    ]);
    let sse_response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(stream.map(|item| item.map(Bytes::from))),
    )
    .await
    .expect("contradictory optional stop_sequence with end_turn in SSE must warn and preserve deliverable text");
    assert_eq!(sse_response["status"], "completed");
    assert_eq!(
        sse_response["output"][0]["content"][0]["text"],
        "preserved sse text"
    );
}

#[async_trait]
impl ResponsesTransport for MatrixJsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        *self.captured.lock().unwrap() = Some(request.body().clone());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&self.response).unwrap(),
        ))
    }
}

#[tokio::test]
async fn json_runtime_uses_one_fixed_hub_lifecycle_and_exact_provider_wire() {
    let scope = "anthropic_json_lifecycle";
    let transport = JsonTransport {
        captured: Mutex::new(None),
    };
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-json".into(),
            payload: json!({
                "model":"claude-client-alias",
                "messages":[{"role":"user","content":"Lookup alpha"}],
                "tools":[{"name":"lookup","input_schema":{"type":"object"}}],
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(
        transport.captured.lock().unwrap().as_ref().unwrap(),
        &json!({
            "model":"responses-wire-model",
            "input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"Lookup alpha"}]}],
            "tools":[{"type":"function","name":"lookup","parameters":{"type":"object"}}],
            "stream":false
        })
    );
    assert_eq!(output.status, 200);
    assert_eq!(output.node_trace.len(), 15, "trace={:?}", output.node_trace);
    assert_eq!(output.node_trace[0], "V3HubReqInbound01ClientRaw");
    assert!(output
        .node_trace
        .contains(&"ProviderReqCompat06ProviderCompat"));
    assert!(output
        .node_trace
        .contains(&"ProviderRespCompat02ProviderCompat"));
    assert_eq!(output.node_trace[14], "V3ServerRespOutbound06ClientFrame");
    assert_eq!(output.client_response["stop_reason"], "tool_use");
}

#[tokio::test]
async fn anthropic_responses_field_parity_request_matrix() {
    let scope = "anthropic_request_matrix";
    let transport = MatrixJsonTransport {
        captured: Mutex::new(None),
        response: json!({
            "id":"resp_request_matrix",
            "status":"completed",
            "output":[{"type":"output_text","text":"matrix ok"}],
            "usage":{"input_tokens":11,"output_tokens":7,"total_tokens":18}
        }),
    };
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-field-matrix".into(),
            payload: json!({
                "model":"claude-client-alias",
                "system":"system alpha\n\nsystem beta",
                "messages":[
                    {
                        "role":"user",
                        "content":[
                            {"type":"text","text":"Describe image"},
                            {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/p9sAAAAASUVORK5CYII="}}
                        ]
                    },
                    {
                        "role":"assistant",
                        "content":[
                            {"type":"tool_use","id":"call_lookup","name":"lookup","input":{"q":"alpha"}}
                        ]
                    },
                    {
                        "role":"user",
                        "content":[
                            {"type":"tool_result","tool_use_id":"call_lookup","content":[{"type":"text","text":"lookup result"}]}
                        ]
                    }
                ],
                "tools":[{
                    "name":"lookup",
                    "description":"Lookup docs",
                    "input_schema":{"type":"object","properties":{"q":{"type":"string"}},"required":["q"]}
                }],
                "tool_choice":{"type":"tool","name":"lookup"},
                "output_config":{"effort":"medium"},
                "metadata":{"user_id":"opaque-user"},
                "temperature":0.2,
                "top_p":0.9,
                "top_k":5,
                "max_tokens":123,
                "stop_sequences":["</stop>"],
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(output.status, 200, "runtime output: {output:?}");
    let observability = output
        .observability
        .as_ref()
        .expect("anthropic relay JSON success must carry typed observability");
    assert_eq!(observability.entry_protocol, "anthropic");
    assert_eq!(observability.transport, "json");
    assert_eq!(observability.response_status.as_deref(), Some("completed"));
    let usage = observability
        .usage
        .as_ref()
        .expect("anthropic JSON usage must normalize into observability");
    assert_eq!(usage.input_tokens, Some(11));
    assert_eq!(usage.output_tokens, Some(7));
    assert_eq!(usage.total_tokens, Some(18));
    let body = transport.captured.lock().unwrap().clone().unwrap();
    assert_eq!(body["model"], "responses-wire-model");
    assert!(body.get("instructions").is_none());
    assert_eq!(body["input"][0]["type"], "message");
    assert_eq!(body["input"][0]["role"], "system");
    assert_eq!(
        body["input"][0]["content"][0],
        json!({"type":"input_text","text":"system alpha\n\nsystem beta"})
    );
    assert_eq!(body["input"][1]["role"], "user");
    assert_eq!(
        body["input"][1]["content"][0],
        json!({"type":"input_text","text":"Describe image"})
    );
    assert_eq!(
        body["input"][1]["content"][1],
        json!({"type":"input_image","image_url":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/p9sAAAAASUVORK5CYII="})
    );
    assert_eq!(body["input"][2]["type"], "function_call");
    assert_eq!(body["input"][2]["call_id"], "call_lookup");
    assert_eq!(body["input"][2]["name"], "lookup");
    assert_eq!(body["input"][2]["arguments"], r#"{"q":"alpha"}"#);
    assert_eq!(body["input"][3]["type"], "function_call_output");
    assert_eq!(body["input"][3]["call_id"], "call_lookup");
    assert_eq!(body["input"][3]["output"], "lookup result");
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["name"], "lookup");
    assert_eq!(body["tools"][0]["description"], "Lookup docs");
    assert_eq!(
        body["tools"][0]["parameters"],
        json!({"type":"object","properties":{"q":{"type":"string"}},"required":["q"]})
    );
    assert_eq!(
        body["tool_choice"],
        json!({"type":"function","name":"lookup"})
    );
    assert_eq!(body["reasoning"]["effort"], "medium");
    assert_eq!(body["metadata"], json!({"user_id":"opaque-user"}));
    assert!(body.get("client_metadata").is_none(), "{body}");
    assert_eq!(body["temperature"], 0.2);
    assert_eq!(body["top_p"], 0.9);
    assert_eq!(body["top_k"], 5);
    assert_eq!(body["max_output_tokens"], 123);
    assert_eq!(body["stop"], json!(["</stop>"]));
    assert_eq!(body["stream"], false);
}

#[tokio::test]
async fn anthropic_structured_system_extension_preserves_blocks_for_responses() {
    let scope = "anthropic_structured_system_preserved";
    let transport = MatrixJsonTransport {
        captured: Mutex::new(None),
        response: json!({
            "id":"resp-structured-system", "status":"completed", "model":"responses-wire-model",
            "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ack"}]}]
        }),
    };
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-structured-system-unmapped".into(),
            payload: json!({
                "model":"claude-client-alias",
                "system":[{
                    "type":"text",
                    "text":"cache this system block",
                    "cache_control":{"type":"ephemeral"}
                }],
                "messages":[{"role":"user","content":"hello"}],
                "max_tokens":128,
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200, "runtime output: {output:?}");
    assert!(output.error_chain.is_none(), "{output:?}");
    assert_eq!(output.client_response["content"][0]["text"], "ack");
    let body = transport
        .captured
        .lock()
        .unwrap()
        .clone()
        .expect("provider request must be sent");
    assert_eq!(body["input"][0]["role"], "system");
    assert_eq!(
        body["input"][0]["content"],
        json!([{
            "type":"input_text", "text":"cache this system block"
        }])
    );
    assert_eq!(body["routecodex_chat_extension"]["anthropic_request"]["system"], json!([{
        "type":"text", "cache_control":{"type":"ephemeral"}
    }]), "mapped text belongs to governed instructions; native residuals retain their source block association");
    assert!(output
        .node_trace
        .contains(&"ProviderReqCompat06ProviderCompat"));
    assert!(!output.node_trace.contains(&"V3TargetPolicyRetriedSame"));
    assert!(output
        .node_trace
        .contains(&"V3ProviderReqOutbound09TransportRequest"));
}

#[test]
fn anthropic_responses_field_parity_response_matrix() {
    let projected = project_v3_responses_json_as_anthropic_message(&json!({
        "id":"resp_response_matrix",
        "model":"responses-wire-model",
        "status":"completed",
        "output":[
            {"type":"reasoning","summary":[
                {"type":"summary_text","text":"first thought"},
                {"type":"summary_text","text":"second thought"}
            ]},
            {"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello"}]},
            {"type":"output_text","text":" world"},
            {"type":"function_call","call_id":"call_lookup","name":"lookup","arguments":"{\"q\":\"beta\"}"},
            {"type":"custom_tool_call","call_id":"call_raw","name":"exec","input":"raw script"}
        ],
        "usage":{"input_tokens":13,"output_tokens":8,"total_tokens":21}
    }))
    .unwrap();
    assert_eq!(projected["id"], "msg_response_matrix");
    assert_eq!(projected["model"], "responses-wire-model");
    assert_eq!(projected["role"], "assistant");
    assert_eq!(projected["stop_reason"], "tool_use");
    assert_eq!(projected["usage"]["input_tokens"], 13);
    assert_eq!(projected["usage"]["output_tokens"], 8);
    // Anthropic Messages wire has no `total_tokens`; Responses-only fields must not leak.
    assert!(
        projected["usage"].get("total_tokens").is_none(),
        "unexpected total_tokens on anthropic client wire: {}",
        projected["usage"]
    );
    assert!(projected["usage"].get("input_tokens_details").is_none());
    assert_eq!(
        projected["content"],
        json!([
            {"type":"thinking","thinking":"first thought\n\nsecond thought"},
            {"type":"text","text":"hello"},
            {"type":"text","text":" world"},
            {"type":"tool_use","id":"call_lookup","name":"lookup","input":{"q":"beta"}},
            {"type":"tool_use","id":"call_raw","name":"exec","input":{"input":"raw script"},"routecodex_chat_extension":{"responses_tool_call_type":"custom_tool_call","responses_custom_input_wrapped":true}}
        ])
    );
}

#[test]
fn anthropic_responses_field_parity_rejects_malformed_function_arguments() {
    let error = project_v3_responses_json_as_anthropic_message(&json!({
        "id":"resp_bad_args",
        "status":"completed",
        "output":[
            {"type":"function_call","call_id":"call_bad","name":"lookup","arguments":"{\"q\":"}
        ]
    }))
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Anthropic tool input cannot represent provider arguments"),
        "unexpected error: {error}"
    );
}

#[test]
fn json_projection_accepts_live_responses_message_output_text_shape() {
    let projected = project_v3_responses_json_as_anthropic_message(&json!({
        "id":"resp_live_text",
        "status":"completed",
        "output":[{
            "type":"message",
            "role":"assistant",
            "content":[{
                "type":"output_text",
                "text":"V3_COMPAT_ANTHROPIC_JSON_OK"
            }]
        }]
    }))
    .unwrap();
    assert_eq!(projected["content"][0]["type"], "text");
    assert_eq!(
        projected["content"][0]["text"],
        "V3_COMPAT_ANTHROPIC_JSON_OK"
    );
}

struct ErrorTransport;

#[async_trait]
impl ResponsesTransport for ErrorTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Err(V3ProviderError::HttpStatus {
            response: Box::new(V3ProviderHttpFailure {
                request_id: request.request_id().to_string(),
                provider_id: request.provider_id().to_string(),
                status: 429,
                headers: vec![],
                body: br#"{"error":{"type":"rate_limit_error","message":"controlled rate limit"}}"#
                    .to_vec(),
                body_read_failure: None,
            }),
        })
    }
}

struct ReselectTransport {
    provider_ids: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ReselectTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let provider_id = request.provider_id().to_string();
        self.provider_ids.lock().unwrap().push(provider_id.clone());
        if provider_id == "primary" {
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: request.request_id().to_string(),
                    provider_id,
                    status: 500,
                    headers: vec![],
                    body: br#"{"error":{"type":"server_error","message":"primary failed"}}"#
                        .to_vec(),
                    body_read_failure: None,
                }),
            });
        }
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            provider_id,
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"resp_reselect",
                "status":"completed",
                "output":[{"type":"output_text","text":"secondary success"}]
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn provider_http_failure_reselects_next_candidate_before_client_projection() {
    let scope = "anthropic_provider_reselect";
    let transport = ReselectTransport {
        provider_ids: Mutex::new(Vec::new()),
    };
    let output = tokio::time::timeout(
        Duration::from_secs(30),
        execute_v3_anthropic_relay_runtime(
            &manifest_with_two_providers(scope),
            V3AnthropicRelayRuntimeInput {
                server_id: scope.into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-provider-reselect".into(),
                payload: json!({
                    "model":"claude-client-alias",
                    "messages":[{"role":"user","content":"use the available provider"}],
                    "stream":false
                }),
            },
            &transport,
        ),
    )
    .await
    .unwrap_or_else(|_| {
        panic!(
            "provider reselect remained blocked after 30s; sends={:?}",
            transport.provider_ids.lock().unwrap().as_slice()
        )
    })
    .unwrap();

    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["primary", "secondary"]
    );
    assert_eq!(output.status, 200);
    assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
    assert!(output.error_chain.is_none());
    assert_eq!(
        output.client_response["content"][0]["text"],
        "secondary success"
    );
    assert!(
        !output
            .client_response
            .to_string()
            .contains("primary failed"),
        "failed candidate error must not be projected while another candidate succeeds"
    );
}

#[tokio::test]
async fn final_provider_error_stays_health_neutral_and_terminal() {
    let scope = "anthropic_provider_terminal";
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-error".into(),
            payload: json!({"model":"claude-client-alias","messages":[{"role":"user","content":"fail"}],"stream":false}),
        },
        &ErrorTransport,
    )
    .await
    .expect("a final eligible Provider failure must terminate after one failed attempt");
    assert_eq!(output.provider_failure_attempts.len(), 1);
    assert!(output
        .provider_failure_attempts
        .iter()
        .all(|failure| failure.cooldown_until_ms.is_none()));
    let failure = output
        .provider_failure_attempts
        .last()
        .expect("the final provider attempt must be recorded");
    assert_eq!(failure.status, 429);
    assert_eq!(failure.health_state, "last_candidate_terminal");
    assert!(failure.cooldown_until_ms.is_none());
    assert!(failure.next_provider_key.is_none());
    assert!(failure.wait_ms.is_none());
    assert!(
        matches!(
            output.terminal_disposition,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(ref witness))
                if witness.status() == 429
        ),
        "the complete final provider 429 must qualify for protocol projection"
    );
    assert!(
        output
            .error_chain
            .as_ref()
            .is_some_and(|chain| chain.contains(&"V3Error06ClientProjected")),
        "the runtime must keep the typed provider failure in the Error chain for the server boundary"
    );
}

#[tokio::test]
async fn sse_projection_accepts_live_data_only_text_delta_frames() {
    let stream = futures_util::stream::iter([
        Ok(br#"data: {"type":"response.created","response":{"id":"resp_live_sse","status":"in_progress"}}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.output_item.added","item":{"type":"message","id":"msg_live","role":"assistant","content":[]}}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.content_part.added","part":{"type":"output_text","text":""}}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.output_text.delta","delta":"V3_COMPAT_"}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.output_text.delta","delta":"ANTHROPIC_SSE_OK"}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.output_text.done","text":"V3_COMPAT_ANTHROPIC_SSE_OK"}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.content_part.done","item_id":"msg_live","output_index":0,"content_index":0,"part":{"type":"output_text","text":"V3_COMPAT_ANTHROPIC_SSE_OK"}}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"msg_live","role":"assistant","content":[{"type":"output_text","text":"V3_COMPAT_ANTHROPIC_SSE_OK"}]}}

"#
        .to_vec()),
        Ok(br#"data: {"type":"response.completed","response":{"id":"resp_live_sse","status":"completed"}}

"#
        .to_vec()),
        Ok(b"data: [DONE]\n\n".to_vec()),
    ]);
    let canonical_response = materialize_v3_responses_provider_sse_as_canonical_response(Box::pin(
        stream.map(|item| item.map(Bytes::from)),
    ))
    .await
    .unwrap();
    assert_eq!(canonical_response["output"][0]["type"], "message");
    assert_eq!(
        canonical_response["output"][0]["content"][0]["type"],
        "output_text"
    );
    assert_eq!(
        canonical_response["output"][0]["content"][0]["text"],
        "V3_COMPAT_ANTHROPIC_SSE_OK"
    );
    let client_events = project_v3_responses_json_as_anthropic_events(&canonical_response).unwrap();
    assert!(client_events.iter().any(|event| {
        event
            .pointer("/data/delta/text")
            .and_then(|value| value.as_str())
            == Some("V3_COMPAT_ANTHROPIC_SSE_OK")
    }));
    assert_eq!(client_events.last().unwrap()["event"], "message_stop");
}

#[tokio::test]
async fn structured_sse_contract_preserves_reasoning_tool_and_terminal_order() {
    let stream = futures_util::stream::iter([
        Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n".to_vec()),
        Ok(b"event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"delta\":\"Need\"}\n\n".to_vec()),
        Ok(b"event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"delta\":\" beta\"}\n\n".to_vec()),
        Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"output_index\":1,\"item\":{\"id\":\"fc_1\",\"type\":\"function_call\",\"call_id\":\"call_sse_1\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n".to_vec()),
        Ok(b"event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":1,\"item_id\":\"fc_1\",\"delta\":\"{\\\"q\\\":\\\"beta\\\"}\"}\n\n".to_vec()),
        Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_sse_1\",\"status\":\"completed\"}}\n\n".to_vec()),
    ]);
    let canonical_response = materialize_v3_responses_provider_sse_as_canonical_response(Box::pin(
        stream.map(|item| item.map(Bytes::from)),
    ))
    .await
    .unwrap();
    assert_eq!(canonical_response["output"].as_array().unwrap().len(), 2);
    let client_events = project_v3_responses_json_as_anthropic_events(&canonical_response).unwrap();
    let client = project_v3_anthropic_client_events(client_events);
    let events = client["events"].as_array().unwrap();
    let reasoning_starts = events
        .iter()
        .filter(|event| {
            event["event"] == "content_block_start"
                && event["data"]["content_block"]["type"] == "thinking"
        })
        .collect::<Vec<_>>();
    let reasoning_deltas = events
        .iter()
        .filter(|event| event["data"]["delta"]["type"] == "thinking_delta")
        .collect::<Vec<_>>();
    let reasoning_stops = events
        .iter()
        .filter(|event| {
            event["event"] == "content_block_stop" && event["data"]["index"] == json!(0)
        })
        .collect::<Vec<_>>();
    assert_eq!(reasoning_starts.len(), 1);
    assert_eq!(reasoning_deltas.len(), 1);
    assert!(reasoning_deltas
        .iter()
        .all(|event| event["data"]["index"] == json!(0)));
    assert_eq!(
        reasoning_deltas[0]["data"]["delta"]["thinking"],
        "Need beta"
    );
    assert_eq!(reasoning_stops.len(), 1);
    assert_eq!(events.last().unwrap()["event"], "message_stop");
}

struct ResponsesThinkingSseTransport;

#[async_trait]
impl ResponsesTransport for ResponsesThinkingSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([
            Ok(br#"event: response.created
data: {"type":"response.created","response":{"id":"resp_thinking_sse","status":"in_progress","output":[]}}

"#
            .to_vec()),
            Ok(br#"event: response.reasoning_summary_text.delta
data: {"type":"response.reasoning_summary_text.delta","output_index":0,"item_id":"rs_thinking","summary_index":0,"delta":"signed thought"}

"#
            .to_vec()),
            Ok(br#"event: response.completed
data: {"type":"response.completed","response":{"id":"resp_thinking_sse","status":"completed","output":[{"type":"reasoning","id":"rs_thinking","summary":[{"type":"summary_text","text":"signed thought"}],"encrypted_content":"resp04-signature"},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Visible answer"}]}],"usage":{"input_tokens":13,"output_tokens":8,"total_tokens":21}}}

"#
            .to_vec()),
            Ok(b"data: [DONE]\n\n".to_vec()),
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

struct CipherOnlyReasoningTransport {
    stream: bool,
    answer: bool,
}

#[async_trait]
impl ResponsesTransport for CipherOnlyReasoningTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let mut items = vec![json!({
            "type":"reasoning","id":"rs_test","content":[],"summary":[],
            "encrypted_content":"synthetic-private-field"
        })];
        if self.answer {
            items.push(json!({
                "type":"message","id":"msg_test","role":"assistant","status":"completed",
                "content":[{"type":"output_text","text":"visible answer","annotations":[]}]
            }));
        }
        let response =
            json!({"id":"resp_test","object":"response","status":"completed","output":items});
        if !self.stream {
            return MatrixJsonTransport {
                captured: Mutex::new(None),
                response,
            }
            .send(request)
            .await;
        }
        let mut frames = vec![
            json!({"type":"response.created","response":{"id":"resp_test","status":"in_progress","output":[]}}),
        ];
        for (index, item) in items.into_iter().enumerate() {
            for kind in ["response.output_item.added", "response.output_item.done"] {
                frames.push(json!({"type":kind,"output_index":index,"item":item}));
            }
        }
        frames.push(json!({"type":"response.completed","response":response}));
        let stream = futures_util::stream::iter(frames.into_iter().map(|event| {
            Ok(Bytes::from(format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )))
        }));
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".into(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(stream),
        ))
    }
}

async fn check_cipher_only_reasoning(scope: &str, stream: bool, answer: bool) {
    let result = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                scope,
            )
            .unwrap(),
            request_id: scope.into(),
            payload: json!({
                "model":"claude-client-alias",
                "messages":[{"role":"user","content":"sample"}],
                "stream":stream
            }),
        },
        &CipherOnlyReasoningTransport { stream, answer },
    )
    .await;
    let output = result.expect("relay must reach its typed terminal outcome");
    if !answer {
        assert_eq!(output.status, 502);
        assert_eq!(
            output.diagnostic_source.unwrap().code,
            "provider_response_empty"
        );
        assert!(output.error_chain.is_some());
        return;
    }
    assert_eq!(output.status, 200, "{:?}", output.diagnostic_source);
    assert!(output.provider_failure_attempts.is_empty());
    let client = output.client_response;
    assert!(!client.to_string().contains("synthetic-private-field"));
    if stream {
        let events = client["events"].as_array().unwrap();
        let text: String = events
            .iter()
            .filter_map(|e| e["data"]["delta"]["text"].as_str())
            .collect();
        assert_eq!(text, "visible answer");
        assert_eq!(events.last().unwrap()["data"]["type"], "message_stop");
    } else {
        assert_eq!(
            client["content"],
            json!([{"type":"text","text":"visible answer"}])
        );
    }
}

#[tokio::test]
async fn cipher_only_reasoning_preserves_anthropic_json_answer() {
    check_cipher_only_reasoning("cipher_json", false, true).await;
}

#[tokio::test]
async fn cipher_only_reasoning_preserves_anthropic_sse_answer() {
    check_cipher_only_reasoning("cipher_sse", true, true).await;
}

#[tokio::test]
async fn cipher_only_reasoning_without_answer_stays_empty() {
    check_cipher_only_reasoning("cipher_empty", true, false).await;
}

struct ResponsesThinkingSseWithoutTerminalTransport;

#[async_trait]
impl ResponsesTransport for ResponsesThinkingSseWithoutTerminalTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([
            Ok(br#"event: response.created
data: {"type":"response.created","response":{"id":"resp_thinking_no_terminal","status":"in_progress","output":[]}}

"#
            .to_vec()),
            Ok(br#"event: response.reasoning_summary_text.delta
data: {"type":"response.reasoning_summary_text.delta","output_index":0,"item_id":"rs_thinking","summary_index":0,"delta":"must not become success"}

"#
            .to_vec()),
            Ok(b"data: [DONE]\n\n".to_vec()),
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

struct ContinuousNonTerminalAnthropicSseTransport;

#[async_trait]
impl ResponsesTransport for ContinuousNonTerminalAnthropicSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter([Ok(
            br#"event: response.created
data: {"type":"response.created","response":{"id":"resp_anthropic_hang","status":"in_progress","output":[]}}

"#
            .to_vec(),
        )])
        .chain(futures_util::stream::unfold((), |_| async {
            Some((
                Ok::<Vec<u8>, V3ProviderError>(
                    br#"event: response.output_text.delta
data: {"type":"response.output_text.delta","delta":"progress"}

"#
                    .to_vec(),
                ),
                (),
            ))
        }));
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
async fn responses_sse_strips_untyped_signature_from_anthropic_client_governance() {
    let scope = "anthropic_thinking_sse";
    let output = execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-thinking-sse".into(),
            payload: json!({
                "model":"claude-client-alias",
                "messages":[{"role":"user","content":"think"}],
                "stream":true
            }),
        },
        &ResponsesThinkingSseTransport,
    )
    .await
    .expect("Responses SSE thinking must close through response governance");

    let events = output.client_response["events"]
        .as_array()
        .expect("Anthropic SSE events");
    assert!(
        events.iter().all(|event| {
            event["data"]["delta"]["type"] != "signature_delta"
                || event["data"]["delta"]["signature"] != "resp04-signature"
        }),
        "a Responses provider must not become a typed Anthropic signature source"
    );
    assert!(events.iter().any(|event| {
        event["data"]["delta"]["type"] == "thinking_delta"
            && event["data"]["delta"]["thinking"] == "signed thought"
    }));
    let observability = output
        .observability
        .as_ref()
        .expect("anthropic relay SSE success must carry typed observability");
    let usage = observability
        .usage
        .as_ref()
        .expect("anthropic SSE usage must normalize into observability");
    assert_eq!(usage.input_tokens, Some(13));
    assert_eq!(usage.output_tokens, Some(8));
    assert_eq!(usage.total_tokens, Some(21));
    assert_eq!(
        output.node_trace.last(),
        Some(&"V3ServerRespOutbound06ClientFrame")
    );
}

#[tokio::test]
async fn responses_sse_without_terminal_fails_before_anthropic_success_projection() {
    let scope = "anthropic_terminal_missing";
    let manifest = manifest(scope);
    let output = execute_v3_anthropic_relay_runtime(
        &manifest,
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-thinking-no-terminal".into(),
            payload: json!({
                "model":"claude-client-alias",
                "messages":[{"role":"user","content":"think"}],
                "stream":true
            }),
        },
        &ResponsesThinkingSseWithoutTerminalTransport,
    )
    .await
    .expect("EOF without a semantic terminal must use the typed Error chain");

    assert_eq!(output.status, 502);
    assert_eq!(output.client_response["error"]["code"], "network_error");
    assert_eq!(output.client_response["error"]["message"], "network error");
    assert_eq!(
        output.error_chain.as_deref(),
        Some(
            &[
                "V3Error01SourceRaised",
                "V3Error02Classified",
                "V3Error03TargetLocalAction",
                "V3Error04TargetExhaustionDecision",
                "V3Error05ExecutionDecision",
                "V3Error06ClientProjected",
            ][..]
        )
    );
    assert!(
        output
            .terminal_disposition
            .as_ref()
            .is_some_and(|disposition| {
                matches!(
                    disposition,
                    routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(_)
                )
            }),
        "a terminal-less provider stream must break the client transport without error semantics: {output:?}"
    );
}

#[tokio::test]
async fn anthropic_relay_continuous_sse_obeys_attempt_frame_limit() {
    let scope = "anthropic_continuous_non_terminal";
    let mut manifest = manifest(scope);
    manifest
        .servers
        .get_mut(scope)
        .expect("anthropic relay test server")
        .execution
        .as_mut()
        .expect("execution policy")
        .attempt_store
        .attempt_max_frames = 8;

    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        execute_v3_anthropic_relay_runtime(
            &manifest,
            V3AnthropicRelayRuntimeInput {
                server_id: scope.into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    scope,
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-anthropic-continuous-non-terminal".into(),
                payload: json!({
                    "model":"claude-client-alias",
                    "messages":[{"role":"user","content":"continuous non-terminal"}],
                    "stream":true
                }),
            },
            &ContinuousNonTerminalAnthropicSseTransport,
        ),
    )
    .await
    .expect("continuous Anthropic stream must obey its attempt-store limit")
    .expect_err("exceeding the frame limit is a local response failure");

    assert!(matches!(
        &outcome,
        routecodex_v3_runtime::V3AnthropicRelayRuntimeError::ExecutionControlResponse(message)
            if message.contains("frame limit (8)")
    ));
    let projected = routecodex_v3_runtime::project_v3_anthropic_relay_runtime_failure(outcome);
    assert_eq!(projected.status, 599);
    assert_eq!(projected.error_chain.as_ref().map(Vec::len), Some(6));
    assert!(projected.provider_failure_attempts.is_empty());
}

fn manifest(scope: &str) -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            &r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 1
routing_group = "__SCOPE__"
endpoints = ["anthropic"]
[providers.controlled]
type = "responses"
base_url = "http://controlled.invalid/v1"
default_model = "responses-wire-model"
auth = { type = "api_key", entries = [{ alias = "controlled", env = "CONTROLLED_KEY" }] }
[providers.controlled.models.responses-wire-model]
wire_name = "responses-wire-model"
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "tool_outputs", "reasoning", "vision", "web_search"]
[route_groups.__SCOPE__.pools.claude_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "anthropic", models = ["claude-client-alias"] }
targets = [{ kind = "provider_model", provider = "controlled", model = "responses-wire-model", key = "controlled", priority = 1 }]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "controlled", model = "responses-wire-model", key = "controlled", priority = 1 }]
"#
            .replace("__SCOPE__", scope),
        )
        .unwrap(),
    )
    .unwrap()
}

fn manifest_with_two_providers(scope: &str) -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            &r#"
version = 3
[pipelines.hub_v1]
skeleton = "hub_v1"
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 1
routing_group = "__SCOPE__"
endpoints = ["anthropic"]
[providers.primary]
type = "responses"
base_url = "http://primary.invalid/v1"
default_model = "responses-wire-model"
auth = { type = "api_key", entries = [{ alias = "primary", env = "V3_ANTHROPIC_PRIMARY_KEY" }] }
[providers.primary.models.responses-wire-model]
wire_name = "responses-wire-model"
aliases = ["claude-client-alias"]
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "tool_outputs", "reasoning", "vision"]
[providers.secondary]
type = "responses"
base_url = "http://secondary.invalid/v1"
default_model = "responses-wire-model"
auth = { type = "api_key", entries = [{ alias = "secondary", env = "V3_ANTHROPIC_SECONDARY_KEY" }] }
[providers.secondary.models.responses-wire-model]
wire_name = "responses-wire-model"
aliases = ["claude-client-alias"]
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "tool_outputs", "reasoning", "vision"]
[route_groups.__SCOPE__.pools.claude_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "anthropic", models = ["claude-client-alias"] }
targets = [
  { kind = "provider_model", provider = "primary", model = "responses-wire-model", key = "primary", priority = 2 },
  { kind = "provider_model", provider = "secondary", model = "responses-wire-model", key = "secondary", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "primary", model = "responses-wire-model", key = "primary", priority = 2 },
  { kind = "provider_model", provider = "secondary", model = "responses-wire-model", key = "secondary", priority = 1 }
]
"#
            .replace("__SCOPE__", scope),
        )
        .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn anthropic_unknown_direct_provider_model_falls_back_to_default_pool() {
    let scope = "anthropic_404";
    let transport = JsonTransport {
        captured: Mutex::new(None),
    };
    execute_v3_anthropic_relay_runtime(
        &manifest(scope),
        V3AnthropicRelayRuntimeInput {
            server_id: scope.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                "session-anthropic-404",
            )
            .expect("test provider failure session scope"),
            request_id: "req-anthropic-404".into(),
            payload: json!({
                "model":"controlled.unknown-model",
                "messages":[{"role":"user","content":"ping"}],
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    let body = transport.captured.lock().unwrap().clone().unwrap();
    assert_eq!(
        body["model"], "responses-wire-model",
        "an enabled provider that declares no such model must fall back to normal pool routing"
    );
}
