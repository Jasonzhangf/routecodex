use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};
use routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS;
use routecodex_v3_provider_responses::{
    ResponsesTransport, V3ProviderAvailabilityReader, V3ProviderError, V3ProviderHealthStore,
    V3ProviderHttpFailure, V3ProviderResp14Raw, V3ProviderResponseHeader,
    V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_runtime::{
    execute_v3_anthropic_relay_runtime,
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health,
    execute_v3_responses_relay_runtime,
    execute_v3_responses_relay_runtime_with_health_and_retry_policy,
    execute_v3_responses_relay_runtime_with_retry_policy, V3AnthropicRelayRuntimeInput,
    V3ResponsesRelayClientBody, V3ResponsesRelayProviderHealthHandle, V3ResponsesRelayRetryPolicy,
    V3ResponsesRelayRuntimeInput,
};
use serde_json::{json, Value};

#[test]
fn issue0e129d0_source_terminal_survives_completed_observation() {
    let observation = routecodex_v3_runtime::V3RuntimeStreamObservation::default();
    observation
        .record_provider_event_json(
            &json!({"type":"message_delta","delta":{"stop_reason":"tool_use"}}),
        )
        .unwrap();
    observation.record_provider_event_json(&json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","call_id":"call_exact","name":"lookup","arguments":"{}"}]}})).unwrap();
    assert_eq!(
        observation.snapshot().unwrap().finish_reason.as_deref(),
        Some("tool_use")
    );
    let absent = routecodex_v3_runtime::V3RuntimeStreamObservation::default();
    absent
        .record_provider_event_json(
            &json!({"type":"response.completed","response":{"status":"completed"}}),
        )
        .unwrap();
    assert_eq!(absent.snapshot().unwrap().finish_reason, None);
}
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

const EXPECTED_RELAY_TRACE: [&str; 15] = [
    "V3HubReqInbound01ClientRaw",
    "V3HubReqInbound02Normalized",
    "V3HubReqChatProcess04Governed",
    "V3HubReqExecution05Planned",
    "V3HubReqTarget06Resolved",
    "V3HubReqOutbound07ProviderSemantic",
    "ProviderReqCompat06ProviderCompat",
    "V3ProviderReqOutbound08WirePayload",
    "V3ProviderReqOutbound09TransportRequest",
    "V3ProviderRespInbound01Raw",
    "ProviderRespCompat02ProviderCompat",
    "V3HubRespInbound02Normalized",
    "V3HubRespChatProcess03Governed",
    "V3HubRespOutbound05ClientSemantic",
    "V3ServerRespOutbound06ClientFrame",
];

fn assert_relay_trace(trace: &[&'static str]) {
    let semantic_trace = trace
        .iter()
        .copied()
        .filter(|node| *node != "V3ProviderActionGateAdmission")
        .collect::<Vec<_>>();
    assert_eq!(semantic_trace, EXPECTED_RELAY_TRACE);
}

struct JsonThenSseTransport {
    captures: Mutex<Vec<Value>>,
    turn: AtomicUsize,
}

#[async_trait]
impl ResponsesTransport for JsonThenSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.captures.lock().unwrap().push(request.body().clone());
        if self.turn.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(V3ProviderResp14Raw::from_json(
                request.request_id(),
                request.provider_id(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"application/json".to_vec(),
                }],
                serde_json::to_vec(&json!({
                    "id":"resp_closeout_json",
                    "status":"completed",
                    "output":[{"type":"output_text","text":"json ok"}],
                    "usage":{
                        "input_tokens":11,
                        "input_tokens_details":{"cached_tokens":3},
                        "output_tokens":5,
                        "total_tokens":16
                    }
                }))
                .unwrap(),
            ));
        }
        let stream = futures_util::stream::iter([
            Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call_closeout_sse\",\"name\":\"lookup\",\"arguments\":\"\"}}\n\n".to_vec()),
            Ok(b"event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\\\"q\\\":\\\"closeout\\\"}\"}\n\n".to_vec()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_closeout_sse\",\"status\":\"requires_action\",\"usage\":{\"input_tokens\":13,\"input_tokens_details\":{\"cached_tokens\":4},\"output_tokens\":7,\"total_tokens\":20}},\"required_action\":{\"type\":\"submit_tool_outputs\"}}\n\n".to_vec()),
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

struct SingleJsonCaptureTransport {
    captures: Mutex<Vec<Value>>,
    response: Value,
}

#[async_trait]
impl ResponsesTransport for SingleJsonCaptureTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.captures.lock().unwrap().push(request.body().clone());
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

/// A Chat-wire provider that reports its own `content_filter` terminal with no
/// visible model output at all. `content_filter` is the provider's own filter
/// having done its job, so the terminal is business data: the Responses relay
/// must forward it as `incomplete` instead of judging an empty-visible-output
/// provider failure and switching away.
struct OpenAiChatContentFilterTransport {
    provider_ids: Mutex<Vec<String>>,
    stream: bool,
}

#[async_trait]
impl ResponsesTransport for OpenAiChatContentFilterTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let provider_id = request.provider_id().to_string();
        self.provider_ids.lock().unwrap().push(provider_id.clone());
        if self.stream {
            let stream = futures_util::stream::iter([
                Ok(b"data: {\"id\":\"chatcmpl_content_filter\",\"object\":\"chat.completion.chunk\",\"model\":\"chat-wire-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\"},\"finish_reason\":null}]}\n\n".to_vec()),
                Ok(b"data: {\"id\":\"chatcmpl_content_filter\",\"object\":\"chat.completion.chunk\",\"model\":\"chat-wire-model\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\n".to_vec()),
                Ok(b"data: [DONE]\n\n".to_vec()),
            ]);
            return Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                provider_id,
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(stream.map(|item| item.map(Bytes::from))),
            ));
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
                "id":"chatcmpl_content_filter",
                "object":"chat.completion",
                "model":"chat-wire-model",
                "choices":[{
                    "index":0,
                    "message":{"role":"assistant","content":""},
                    "finish_reason":"content_filter"
                }],
                "usage":{"prompt_tokens":10,"completion_tokens":0,"total_tokens":10}
            }))
            .unwrap(),
        ))
    }
}

#[tokio::test]
async fn controlled_json_and_sse_e2e_use_fixed_topology_and_one_response_exit() {
    let transport = JsonThenSseTransport {
        captures: Mutex::new(Vec::new()),
        turn: AtomicUsize::new(0),
    };

    let json_output = execute_v3_anthropic_relay_runtime(
        &manifest(),
        request(
            "req-closeout-json",
            json!([{"role":"user","content":"json"}]),
            false,
        ),
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(json_output.status, 200);
    assert_relay_trace(&json_output.node_trace);
    assert_eq!(
        json_output
            .node_trace
            .iter()
            .filter(|node| **node == "V3ServerRespOutbound06ClientFrame")
            .count(),
        1
    );
    assert_eq!(json_output.client_response["stop_reason"], "end_turn");

    let sse_output = execute_v3_anthropic_relay_runtime(
        &manifest(),
        request(
            "req-closeout-sse",
            json!([{"role":"user","content":"sse"}]),
            true,
        ),
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(sse_output.status, 200);
    assert_relay_trace(&sse_output.node_trace);
    assert_eq!(
        sse_output.client_response["events"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["event"],
        "message_stop"
    );

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0]["stream"], false);
    assert_eq!(captures[1]["stream"], true);
}

#[tokio::test]
async fn responses_relay_json_and_sse_enter_fixed_topology_without_p6_direct_nodes() {
    let transport = JsonThenSseTransport {
        captures: Mutex::new(Vec::new()),
        turn: AtomicUsize::new(0),
    };

    let json_output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-relay-json".into(),
            payload: json!({
                "model":"client-responses",
                "input":"json",
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(json_output.status, 200);
    assert_relay_trace(&json_output.node_trace);
    assert!(!json_output
        .node_trace
        .contains(&"V3Req04StandardizedResponses"));
    let direct_policy_node = format!("{}{}{}", "V3Responses", "Direct", "11Policy");
    assert!(!json_output
        .node_trace
        .iter()
        .any(|node| *node == direct_policy_node));
    assert!(!json_output.node_trace.contains(&"V3TargetLocalReselected"));
    let json_observability = json_output
        .observability
        .as_ref()
        .expect("Responses Relay JSON output must carry console observability");
    assert_eq!(
        json_observability.routing_group_id.as_deref(),
        Some("controlled")
    );
    // An ordinary non-provider.model request uses the required default pool.
    // A match.models declaration does not create a second model-driven route.
    assert_eq!(json_observability.pool_id.as_deref(), Some("default"));
    assert_eq!(
        json_observability.provider_id.as_deref(),
        Some("controlled")
    );
    assert_eq!(
        json_observability.provider_key.as_deref(),
        Some("controlled:default:controlled:responses-wire-model")
    );
    assert_eq!(
        json_observability.model_id.as_deref(),
        Some("responses-wire-model")
    );
    assert_eq!(
        json_observability.wire_model.as_deref(),
        Some("responses-wire-model")
    );
    assert_eq!(json_observability.provider_status, Some(200));
    assert_eq!(
        json_observability.response_status.as_deref(),
        Some("completed")
    );
    assert_eq!(
        json_observability.finish_reason.as_deref(),
        None,
        "completed lifecycle must not fabricate an unreported finish reason"
    );
    let json_timing = json_observability
        .timing
        .expect("Responses Relay JSON success must publish Runtime timing");
    assert_eq!(
        json_timing.internal.checked_add(json_timing.external),
        Some(json_timing.runtime_total)
    );
    assert_eq!(
        json_observability
            .usage
            .as_ref()
            .and_then(|usage| usage.input_tokens),
        Some(11)
    );
    assert_eq!(
        json_observability
            .usage
            .as_ref()
            .and_then(|usage| usage.output_tokens),
        Some(5)
    );
    assert_eq!(
        json_observability
            .usage
            .as_ref()
            .and_then(|usage| usage.cached_tokens),
        Some(3)
    );
    match json_output.client_body {
        V3ResponsesRelayClientBody::Json(body) => {
            assert_eq!(body["id"], "resp_closeout_json");
            assert_eq!(body["status"], "completed");
        }
        V3ResponsesRelayClientBody::Sse(_) => panic!("JSON request must project JSON body"),
    }

    let sse_output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-relay-sse".into(),
            payload: json!({
                "model":"client-responses",
                "input":"sse",
                "stream":true
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(sse_output.status, 200);
    assert_relay_trace(&sse_output.node_trace);
    let sse_observability = sse_output
        .observability
        .as_ref()
        .expect("Responses Relay SSE output must carry console observability");
    assert_eq!(sse_observability.transport, "sse");
    assert_eq!(
        sse_observability.response_status.as_deref(),
        Some("requires_action"),
        "Hub response hooks must finalize tool-call SSE semantics before client SSE framing"
    );
    assert_eq!(
        sse_observability.finish_reason.as_deref(),
        Some("tool_calls"),
        "Responses Relay must keep SSE as transport-only: Responses event payload codec builds Hub semantic, hooks run in Hub, and client event payload codec encodes finalized frames"
    );
    assert_eq!(sse_observability.provider_status, Some(200));
    let sse_timing = sse_observability
        .timing
        .expect("materialized Responses Relay SSE must publish Runtime timing");
    assert_eq!(
        sse_timing.internal.checked_add(sse_timing.external),
        Some(sse_timing.runtime_total)
    );
    let stream_observation = sse_output
        .stream_observation
        .clone()
        .expect("Responses Relay SSE output must expose stream observability");
    assert_eq!(
        stream_observation.snapshot().unwrap().timing,
        Some(sse_timing)
    );
    match sse_output.client_body {
        V3ResponsesRelayClientBody::Sse(mut stream) => {
            let mut forwarded = Vec::new();
            while let Some(chunk) = stream.next().await {
                forwarded.extend(chunk);
            }
            let text = String::from_utf8(forwarded).unwrap();
            assert!(text.contains("event: response.output_item.added"));
            assert!(text.contains("event: response.function_call_arguments.done"));
            assert!(text.contains("event: response.output_item.done"));
            assert!(text.contains("event: response.completed"));
            // Responses 客户端帧序列与上游 provider/Direct 路径一致：协议没有
            // `response.done` 事件，终态只能由 response.completed 承载。
            assert!(!text.contains("event: response.done"));
            assert!(!text.contains("event: response.requires_action"));
            assert!(text.contains("\"status\":\"requires_action\""));
            assert!(
                text.find("event: response.output_item.added").unwrap()
                    < text
                        .find("event: response.function_call_arguments.done")
                        .unwrap()
                    && text
                        .find("event: response.function_call_arguments.done")
                        .unwrap()
                        < text.find("event: response.output_item.done").unwrap()
                    && text.find("event: response.output_item.done").unwrap()
                        < text.find("event: response.completed").unwrap(),
                "Responses Relay client tool-call SSE ordering must be output_item.added -> function_call_arguments.done -> output_item.done -> response.completed: {text}"
            );
            assert!(text.contains("\"input_tokens\":13"));
            assert!(
                !text.contains("event: response.function_call_arguments.delta"),
                "Responses Relay client SSE transport must not raw-pass provider argument event payloads around Hub: {text}"
            );
        }
        V3ResponsesRelayClientBody::Json(_) => panic!("SSE request must project SSE stream"),
    }
    let stream_snapshot = stream_observation
        .snapshot()
        .expect("SSE usage observation state must stay readable");
    assert_eq!(
        stream_snapshot.response_status.as_deref(),
        Some("requires_action")
    );
    assert_eq!(
        stream_snapshot.finish_reason.as_deref(),
        Some("tool_calls"),
        "stream observation used by closeout must preserve local tool-call finish reason"
    );
    assert_eq!(
        stream_snapshot
            .usage
            .as_ref()
            .and_then(|usage| usage.input_tokens),
        Some(13)
    );
    assert_eq!(
        stream_snapshot
            .usage
            .as_ref()
            .and_then(|usage| usage.output_tokens),
        Some(7)
    );
    assert_eq!(
        stream_snapshot
            .usage
            .as_ref()
            .and_then(|usage| usage.cached_tokens),
        Some(4)
    );
    assert_eq!(
        stream_snapshot
            .usage
            .as_ref()
            .and_then(|usage| usage.total_tokens),
        Some(20)
    );

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0]["model"], "responses-wire-model");
    assert!(captures[0].get("instructions").is_none());
    assert_eq!(captures[0]["input"][0]["content"][0]["text"], "json");
    assert!(!captures[0].to_string().contains("当前轮推进准则"));
    assert_eq!(captures[1]["model"], "responses-wire-model");
    assert_eq!(captures[1]["stream"], true);
    assert!(captures[1].get("instructions").is_none());
    assert_eq!(captures[1]["input"][0]["content"][0]["text"], "sse");
    assert!(!captures[1].to_string().contains("当前轮推进准则"));
}

#[tokio::test]
async fn responses_relay_client_sse_request_projects_sse_even_when_provider_returns_json() {
    let transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"resp_sse_request_json_provider",
            "status":"completed",
            "output":[{"type":"output_text","text":"json upstream"}],
            "usage":{"input_tokens":8,"output_tokens":2,"total_tokens":10}
        }),
    };

    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-relay-client-sse-provider-json".into(),
            payload: json!({
                "model":"client-responses",
                "input":"provider may return json",
                "stream":true
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    assert_relay_trace(&output.node_trace);
    let observability = output
        .observability
        .as_ref()
        .expect("client SSE projection must keep console observability");
    assert_eq!(
        observability.transport, "sse",
        "transport observability must describe the client response projection, not downgrade to provider JSON"
    );
    assert_eq!(observability.response_status.as_deref(), Some("completed"));
    match output.client_body {
        V3ResponsesRelayClientBody::Sse(mut stream) => {
            let mut forwarded = Vec::new();
            while let Some(chunk) = stream.next().await {
                forwarded.extend(chunk);
            }
            let text = String::from_utf8(forwarded).unwrap();
            assert!(text.contains("event: response.created"));
            assert!(text.contains("event: response.output_item.done"));
            assert!(text.contains("event: response.completed"));
            // Responses 客户端帧只由协议终态收口；不得追加 response.done 或
            // Chat Completions 的 [DONE] 终止符。
            assert!(!text.contains("event: response.done"));
            assert!(!text.contains("data: [DONE]"));
            assert!(text.contains("json upstream"));
        }
        V3ResponsesRelayClientBody::Json(_) => {
            panic!("client stream=true must not be downgraded to JSON when provider returned JSON")
        }
    }

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 1);
    assert_eq!(
        captures[0]["stream"], true,
        "provider request side must still ask upstream for stream/SSE"
    );
}

#[tokio::test]
async fn responses_relay_responses_target_builds_responses_standard_payload_from_chat_canonical() {
    let transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"resp_responses_standard_payload",
            "status":"completed",
            "output":[{"type":"output_text","text":"ok"}],
            "usage":{"input_tokens":10,"output_tokens":1,"total_tokens":11}
        }),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-standard-payload".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":false,
                "tools":[
                    {
                        "type":"tool_search",
                        "execution":"client",
                        "description":"Search deferred tools",
                        "parameters":{
                            "type":"object",
                            "properties":{"query":{"type":"string"},"limit":{"type":"number"}},
                            "required":["query"],
                            "additionalProperties":false
                        }
                    },
                    {"type":"web_search","external_web_access":true}
                ],
                "input":[{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text","text":"search docs"}]
                }]
            }),
        },
        &transport,
    )
    .await
    .unwrap();
    assert_eq!(output.status, 200);

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 1);
    let body = &captures[0];
    assert!(
        body.get("input").and_then(Value::as_array).is_some(),
        "Responses target must receive OpenAI Responses standard input built from Chat canonical: {body}"
    );
    assert!(
        body.get("messages").is_none(),
        "Responses target must not receive Chat canonical messages directly: {body}"
    );
    assert!(body.get("instructions").is_none());
    assert_eq!(body["input"][0]["type"], "message");
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(body["input"][0]["content"][0]["text"], "search docs");
    assert_eq!(body["input"].as_array().map(Vec::len), Some(1));
    assert!(!body.to_string().contains("当前轮推进准则"));
    assert_eq!(body["tools"][0]["type"], "tool_search");
    let serialized = serde_json::to_string(body).unwrap();
    assert!(!serialized.contains("\"name\":\"exec\""));
    assert!(!serialized.contains("\"name\":\"script\""));
}

#[tokio::test]
async fn responses_relay_openai_chat_target_omits_search_without_losing_functions() {
    let transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"chatcmpl_tool_search",
            "object":"chat.completion",
            "model":"chat-wire-model",
            "choices":[{
                "index":0,
                "message":{"role":"assistant","content":"ok"},
                "finish_reason":"stop"
            }],
            "usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}
        }),
    };
    let output = execute_v3_responses_relay_runtime(
        &openai_chat_target_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-openai-chat-tool-search".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":false,
                "tools":[
                    {
                        "type":"function",
                        "name":"lookup",
                        "description":"Look up a document",
                        "parameters":{
                            "type":"object",
                            "properties":{"query":{"type":"string"},"limit":{"type":"number"}},
                            "required":["query"],
                            "additionalProperties":false
                        }
                    },
                    {"type":"web_search","external_web_access":true}
                ],
                "input":[{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text","text":"search docs"}]
                }]
            }),
        },
        &transport,
    )
    .await
    .expect("the mapped request must reach the provider");

    assert_eq!(output.status, 200);
    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 1);
    let wire = &captures[0];
    assert!(wire.get("web_search_options").is_none());
    assert_eq!(wire["tools"].as_array().map(Vec::len), Some(1));
    assert_eq!(wire["tools"][0]["type"], "function");
    assert_eq!(wire["tools"][0]["function"]["name"], "lookup");
    assert_eq!(
        wire["tools"][0]["function"]["parameters"]["properties"]["query"]["type"],
        "string"
    );
}

#[tokio::test]
async fn responses_relay_openai_chat_target_passes_through_redacted_tool_schema_placeholders() {
    let transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"chatcmpl_redacted_schema",
            "object":"chat.completion",
            "model":"chat-wire-model",
            "choices":[{
                "index":0,
                "message":{"role":"assistant","content":"ok"},
                "finish_reason":"stop"
            }],
            "usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}
        }),
    };
    let output = execute_v3_responses_relay_runtime(
        &openai_chat_target_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-openai-chat-redacted-tool-schema".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":false,
                "tools":[{
                    "type":"function",
                    "name":"exec_command",
                    "description":"Runs a command.",
                    "parameters":{
                        "type":"object",
                        "properties":{
                            "cmd":{"type":"string"},
                            "max_output_tokens":"[REDACTED]",
                            "token_budget":"[REDACTED]"
                        },
                        "required":["cmd"],
                        "additionalProperties":false
                    },
                    "strict":false
                }],
                "input":[{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text","text":"continue"}]
                }]
            }),
        },
        &transport,
    )
    .await
    .expect("redacted schema placeholders must pass through to provider wire");

    assert_eq!(output.status, 200);
    let captures = transport.captures.lock().unwrap();
    assert_eq!(
        captures.len(),
        1,
        "redacted schema placeholders must reach provider wire"
    );
    let wire_text = serde_json::to_string(&captures[0]).expect("wire serializable");
    assert!(
        wire_text.contains("[REDACTED]"),
        "client [REDACTED] schema placeholders must be passed through, got {wire_text}"
    );
}

#[tokio::test]
async fn responses_relay_openai_chat_target_keeps_tool_result_immediately_after_tool_call() {
    let transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"chatcmpl_tool_pair_order",
            "object":"chat.completion",
            "model":"chat-wire-model",
            "choices":[{
                "index":0,
                "message":{"role":"assistant","content":"ok"},
                "finish_reason":"stop"
            }],
            "usage":{"prompt_tokens":10,"completion_tokens":1,"total_tokens":11}
        }),
    };
    let output = execute_v3_responses_relay_runtime(
        &openai_chat_target_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-openai-chat-tool-pair-order".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":false,
                "tools":[{
                    "type":"function",
                    "name":"exec_command",
                    "description":"run command",
                    "parameters":{"type":"object","properties":{"cmd":{"type":"string"}}}
                }],
                "input":[
                    {
                        "type":"message",
                        "role":"user",
                        "content":[{"type":"input_text","text":"start"}]
                    },
                    {
                        "type":"function_call",
                        "id":"fc_call_order",
                        "call_id":"call_order",
                        "name":"exec_command",
                        "arguments":"{\"cmd\":\"pwd\"}"
                    },
                    {
                        "type":"message",
                        "role":"assistant",
                        "content":[{"type":"output_text","text":"I will inspect the result next."}]
                    },
                    {
                        "type":"function_call_output",
                        "id":"fc_call_order",
                        "call_id":"call_order",
                        "output":"ok"
                    },
                    {
                        "type":"message",
                        "role":"user",
                        "content":[{"type":"input_text","text":"continue"}]
                    }
                ]
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    let captures = transport.captures.lock().unwrap();
    let body = captures.first().expect("provider request body");
    let messages = body["messages"]
        .as_array()
        .expect("OpenAI Chat provider messages");
    let tool_call_index = messages
        .iter()
        .position(|message| {
            message["tool_calls"].as_array().is_some_and(|tool_calls| {
                tool_calls
                    .iter()
                    .any(|call| call["id"].as_str() == Some("call_order"))
            })
        })
        .expect("assistant tool call message");
    assert_eq!(
        messages[tool_call_index]["content"],
        json!([{"type":"text","text":"I will inspect the result next."}]),
        "assistant text between Responses function_call and function_call_output must stay on the same Chat assistant tool-call turn"
    );
    let tool_result = messages
        .get(tool_call_index + 1)
        .expect("tool result must immediately follow assistant tool call");
    assert_eq!(tool_result["role"], "tool");
    assert_eq!(tool_result["tool_call_id"], "call_order");
    assert_eq!(tool_result["content"], "ok");
    let next_user = messages
        .get(tool_call_index + 2)
        .expect("user turn must remain after the tool result");
    assert_eq!(next_user["role"], "user");
    assert_eq!(
        next_user["content"],
        json!([{"type":"text","text":"continue"}])
    );
}

struct CompletedTextSseTransport;

#[async_trait]
impl ResponsesTransport for CompletedTextSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let completed = json!({
            "type":"response.completed",
            "response":{
                "id":"resp_completed_text_sse",
                "status":"completed",
                "output":[{"type":"output_text","text":"done"}],
                "usage":{
                    "input_tokens":17,
                    "input_tokens_details":{"cached_tokens":5},
                    "output_tokens":3,
                    "total_tokens":20
                }
            }
        });
        let stream = futures_util::stream::iter([
            Ok(format!("event: response.completed\ndata: {completed}\n\n").into_bytes()),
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

struct ContinuousNonTerminalSseTransport;

#[async_trait]
impl ResponsesTransport for ContinuousNonTerminalSseTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let stream = futures_util::stream::iter(vec![Ok(
            b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_hang\",\"status\":\"in_progress\"}}\n\n".to_vec(),
        )])
        .chain(futures_util::stream::unfold((), |_| async {
            Some((
                Ok::<Vec<u8>, V3ProviderError>(
                    b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"progress\"}\n\n".to_vec(),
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
async fn responses_relay_continuous_sse_obeys_attempt_frame_limit() {
    let mut manifest = manifest();
    manifest
        .servers
        .get_mut("controlled")
        .expect("controlled server")
        .execution
        .as_mut()
        .expect("execution policy")
        .attempt_store
        .attempt_max_frames = 8;

    let error = tokio::time::timeout(
        Duration::from_secs(2),
        execute_v3_responses_relay_runtime(
            &manifest,
            V3ResponsesRelayRuntimeInput {
                server_id: "controlled".into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-responses-relay-continuous-non-terminal".into(),
                payload: json!({
                    "model":"client-responses",
                    "input":"continuous non-terminal",
                    "stream":true
                }),
            },
            &ContinuousNonTerminalSseTransport,
        ),
    )
    .await
    .expect("continuous Responses stream must obey its attempt-store limit")
    .expect_err("exceeding the frame limit is a local response failure");

    assert!(matches!(
        error,
        routecodex_v3_runtime::V3ResponsesRelayRuntimeError::ExecutionControlResponse(message)
            if message.contains("frame limit (8)")
    ));
}

#[tokio::test]
async fn responses_relay_sse_completed_without_provider_finish_reason_keeps_absence() {
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-relay-sse-stop-observability".into(),
            payload: json!({
                "model":"client-responses",
                "input":"sse text",
                "stream":true
            }),
        },
        &CompletedTextSseTransport,
    )
    .await
    .unwrap();
    let observability = output
        .observability
        .as_ref()
        .expect("Responses Relay SSE text output must carry console observability");
    assert_eq!(observability.response_status.as_deref(), Some("completed"));
    assert_eq!(observability.finish_reason.as_deref(), None);
    assert_eq!(
        observability
            .usage
            .as_ref()
            .and_then(|usage| usage.cached_tokens),
        Some(5)
    );
    let stream_observation = output
        .stream_observation
        .clone()
        .expect("Responses Relay SSE text output must expose stream observability");
    match output.client_body {
        V3ResponsesRelayClientBody::Sse(mut stream) => {
            let mut forwarded = Vec::new();
            while let Some(chunk) = stream.next().await {
                forwarded.extend(chunk);
            }
            let text = String::from_utf8(forwarded).unwrap();
            assert!(text.contains("event: response.output_item.done"));
            assert!(text.contains("event: response.completed"));
            // Responses 客户端帧只由协议终态收口；不得追加 Chat Completions 的
            // [DONE] 终止符。
            assert!(!text.contains("data: [DONE]"));
            assert!(
                !text.contains("event: response.output_text.delta"),
                "Responses Relay client SSE transport must not raw-pass provider text event payloads around Hub: {text}"
            );
        }
        V3ResponsesRelayClientBody::Json(_) => panic!("SSE request must project SSE stream"),
    }
    let snapshot = stream_observation
        .snapshot()
        .expect("SSE text observation state must stay readable");
    assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
    assert_eq!(snapshot.finish_reason.as_deref(), None);
    assert_eq!(
        snapshot.usage.as_ref().and_then(|usage| usage.total_tokens),
        Some(20)
    );
}

#[tokio::test]
async fn responses_relay_client_json_request_projects_json_even_when_provider_returns_sse() {
    let output = execute_v3_responses_relay_runtime(
        &manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-relay-client-json-provider-sse".into(),
            payload: json!({
                "model":"client-responses",
                "input":"provider may stream",
                "stream":false
            }),
        },
        &CompletedTextSseTransport,
    )
    .await
    .unwrap();
    let observability = output
        .observability
        .as_ref()
        .expect("client JSON projection must keep console observability");
    assert_eq!(
        observability.transport, "json",
        "client stream=false must not be upgraded to SSE just because provider returned SSE"
    );
    assert!(
        output.stream_observation.is_none(),
        "client JSON projection must not leave a server-side SSE closeout finalizer pending"
    );
    match output.client_body {
        V3ResponsesRelayClientBody::Json(body) => {
            assert_eq!(body["id"], "resp_completed_text_sse");
            assert_eq!(body["status"], "completed");
            assert_eq!(
                body["output"],
                json!([{
                    "type":"message",
                    "role":"assistant",
                    "content":[{"type":"output_text","text":"done"}]
                }])
            );
        }
        V3ResponsesRelayClientBody::Sse(_) => {
            panic!("client stream=false must not be upgraded to SSE when provider returned SSE")
        }
    }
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
                body: br#"{"error":{"type":"rate_limit_error","message":"controlled"}}"#.to_vec(),
                body_read_failure: None,
            }),
        })
    }
}

struct ResponsesContextErrorThenSuccessTransport {
    captures: Mutex<Vec<(String, Value)>>,
}

struct ResponsesCompatStormTransport {
    sends: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ResponsesCompatStormTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.sends
            .lock()
            .unwrap()
            .push(request.provider_id().to_owned());
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"resp_compat_storm_retry",
                "status":"completed",
                "output":[{"type":"output_text","text":"serialized"}]
            }))
            .unwrap(),
        ))
    }
}

#[async_trait]
impl ResponsesTransport for ResponsesContextErrorThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.captures
            .lock()
            .unwrap()
            .push((request.provider_id().to_string(), request.body().clone()));
        if request.provider_id() == "limited" {
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: request.request_id().to_string(),
                    provider_id: request.provider_id().to_string(),
                    status: 400,
                    headers: vec![],
                    body: br#"{"error":{"code":"bad_response_status_code","type":"bad_response_status_code","message":"This model's maximum context length is 202752 tokens. However, your messages resulted in 206624 tokens. Please reduce the length of the messages."}}"#.to_vec(),
                    body_read_failure: None,
                }),
            });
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
                "id":"resp_context_retry",
                "status":"completed",
                "output":[{"type":"output_text","text":"retried"}],
                "usage":{
                    "input_tokens":206624,
                    "input_tokens_details":{"cached_tokens":205000},
                    "output_tokens":4,
                    "total_tokens":206628
                }
            }))
            .unwrap(),
        ))
    }
}

struct ResponsesMalformedJsonThenSuccessTransport {
    captures: Mutex<Vec<(String, Value)>>,
}

struct ResponsesIncompleteExhaustionTransport {
    provider_ids: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ResponsesMalformedJsonThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.captures
            .lock()
            .unwrap()
            .push((request.provider_id().to_string(), request.body().clone()));
        if request.provider_id() == "limited" {
            return Ok(V3ProviderResp14Raw::from_json(
                request.request_id(),
                request.provider_id(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"application/json".to_vec(),
                }],
                b"{\"id\":\"broken\"".to_vec(),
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
                "id":"resp_malformed_retry",
                "status":"completed",
                "output":[{"type":"output_text","text":"retried after malformed provider JSON"}],
                "usage":{"input_tokens":12,"output_tokens":3,"total_tokens":15}
            }))
            .unwrap(),
        ))
    }
}

#[async_trait]
impl ResponsesTransport for ResponsesIncompleteExhaustionTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.provider_ids
            .lock()
            .unwrap()
            .push(request.provider_id().to_string());
        let frames = vec![
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial-must-not-commit\"}\n\n".to_vec(),
            ),
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.incomplete\ndata: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_incomplete_exhaustion\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"content_filter\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"total_tokens\":12}}}\n\n".to_vec(),
            ),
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

struct ResponsesOutputCapTransport {
    provider_ids: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ResponsesOutputCapTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.provider_ids
            .lock()
            .unwrap()
            .push(request.provider_id().to_string());
        // A Responses-wire provider that stopped at its own output cap while
        // carrying real partial text. This is valid partial output, so the
        // attempt must be admitted instead of reselected.
        let frames = vec![
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"capped-partial-output\"}\n\n".to_vec(),
            ),
            Ok::<Vec<u8>, V3ProviderError>(
                b"event: response.incomplete\ndata: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_incomplete_cap\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"capped-partial-output\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":2,\"total_tokens\":12}}}\n\n".to_vec(),
            ),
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

struct ResponsesJsonIncompleteTransport {
    provider_ids: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for ResponsesJsonIncompleteTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.provider_ids
            .lock()
            .unwrap()
            .push(request.provider_id().to_string());
        // A Responses-wire provider that reports its own truncation in a JSON
        // body while the client asked for SSE. The semantic status lives in the
        // provider body, so client framing must not replace it before the
        // closeout reads lifecycle observability.
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"application/json".to_vec(),
            }],
            serde_json::to_vec(&json!({
                "id":"resp_json_incomplete",
                "status":"incomplete",
                "incomplete_details":{"reason":"max_output_tokens"},
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"capped-partial-output"}]}],
                "usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12}
            }))
            .unwrap(),
        ))
    }
}

struct ResponsesDuplicateToolIdentityThenSuccessTransport {
    captures: Mutex<Vec<(String, Value)>>,
    stream_response: bool,
    custom_tool: bool,
}

fn responses_duplicate_tool_identity_output(custom_tool: bool) -> Value {
    let (kind, argument_field, arguments) = if custom_tool {
        (
            "custom_tool_call",
            "input",
            ["first\ncomplete input", "second\ncomplete input"],
        )
    } else {
        (
            "function_call",
            "arguments",
            [
                "{\"query\":\"first\",\"items\":[1,2]}",
                "{\"query\":\"second\",\"items\":[3,4]}",
            ],
        )
    };
    let mut output = json!([
        {"type":kind,"id":"fc_duplicate_a","call_id":"call_duplicate","name":"lookup"},
        {"type":kind,"id":"fc_duplicate_b","call_id":"call_duplicate","name":"lookup_again"}
    ]);
    output[0][argument_field] = json!(arguments[0]);
    output[1][argument_field] = json!(arguments[1]);
    output
}

#[async_trait]
impl ResponsesTransport for ResponsesDuplicateToolIdentityThenSuccessTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.captures
            .lock()
            .unwrap()
            .push((request.provider_id().to_string(), request.body().clone()));
        let response = if request.provider_id() == "limited" {
            json!({
                "id":"resp_duplicate_tool_identity",
                "status":"completed",
                "output":responses_duplicate_tool_identity_output(self.custom_tool)
            })
        } else {
            json!({
                "id":"resp_after_duplicate_tool_identity",
                "status":"completed",
                "output":[
                    {
                        "type":"function_call",
                        "id":"fc_distinct_a",
                        "call_id":"call_distinct_a",
                        "name":"lookup",
                        "arguments":"{\"query\":\"first\"}"
                    },
                    {
                        "type":"function_call",
                        "id":"fc_distinct_b",
                        "call_id":"call_distinct_b",
                        "name":"lookup_again",
                        "arguments":"{\"query\":\"second\"}"
                    }
                ],
                "usage":{"input_tokens":12,"output_tokens":3,"total_tokens":15}
            })
        };
        let headers = vec![V3ProviderResponseHeader {
            name: "content-type".to_string(),
            value: if self.stream_response {
                b"text/event-stream".to_vec()
            } else {
                b"application/json".to_vec()
            },
        }];
        if self.stream_response {
            let frame = format!(
                "event: response.completed\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"type":"response.completed","response":response})
            );
            return Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                headers,
                Box::pin(futures_util::stream::iter([Ok(Bytes::from(frame))])),
            ));
        }
        Ok(V3ProviderResp14Raw::from_json(
            request.request_id(),
            request.provider_id(),
            200,
            headers,
            serde_json::to_vec(&response).unwrap(),
        ))
    }
}

struct ResponsesDefaultFloorFailsThenSucceedsTransport {
    captures: Mutex<Vec<(String, Value)>>,
    fail_count: usize,
}

#[async_trait]
impl ResponsesTransport for ResponsesDefaultFloorFailsThenSucceedsTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        let mut captures = self.captures.lock().unwrap();
        captures.push((request.provider_id().to_string(), request.body().clone()));
        if captures.len() <= self.fail_count {
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: request.request_id().to_string(),
                    provider_id: request.provider_id().to_string(),
                    status: 429,
                    headers: vec![],
                    body: br#"{"error":{"type":"rate_limit_error","message":"controlled default floor backoff"}}"#.to_vec(),
                    body_read_failure: None,
                }),
            });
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
                "id":"resp_default_floor_retry",
                "status":"completed",
                "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],
                "usage":{"input_tokens":10,"output_tokens":1,"total_tokens":11}
            }))
            .unwrap(),
        ))
    }
}

struct GroupPolicyFailureTransport {
    response_failure: bool,
    providers: Mutex<Vec<String>>,
}

#[async_trait]
impl ResponsesTransport for GroupPolicyFailureTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        self.providers
            .lock()
            .unwrap()
            .push(request.provider_id().into());
        if request.provider_id() == "limited" {
            if self.response_failure {
                return ResponsesSseBodyReadErrorTransport.send(request).await;
            }
            return Err(V3ProviderError::HttpStatus {
                response: Box::new(V3ProviderHttpFailure {
                    request_id: request.request_id().into(),
                    provider_id: request.provider_id().into(),
                    status: 503,
                    headers: vec![],
                    body: br#"{"error":{"type":"upstream_unavailable","message":"controlled outage"}}"#.to_vec(),
                    body_read_failure: None,
                }),
            });
        }
        ResponsesContextErrorThenSuccessTransport {
            captures: Mutex::new(Vec::new()),
        }
        .send(request)
        .await
    }
}

async fn assert_issue720eb7f_group_isolation(response_failure: bool) {
    for scoped in [true, false] {
        for group in ["group_a", "group_b"] {
            let status = if response_failure { 502 } else { 503 };
            let policy = |id: &str, scope: &str, delay: u64| {
                format!(
                    r#"
[[error.provider_error_action_policy]]
policy_id = "{id}"
scope = {{ provider_id = "limited"{scope} }}
match = {{ http_status = {status} }}
path = [
  {{ step = "wait_retry", retry_mode = "reselect_before_client_projection", max_attempts = 1, backoff_ms = {delay} }},
  {{ step = "cooldown", scope = "auth_key", duration_ms = 5000 }},
  {{ step = "project", reason_code = "controlled_outage" }}
]
"#
                )
            };
            let mut policies = String::new();
            if scoped {
                policies.push_str(&policy("a_only", ", routing_group = \"group_a\"", 7000));
            }
            policies.push_str(&policy("global", "", 11000));
            let manifest = responses_reselect_manifest_with_policies(group, &policies);
            let health =
                V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
            let transport = GroupPolicyFailureTransport {
                response_failure,
                providers: Mutex::new(Vec::new()),
            };
            // Declared delay and auth-wide cooldown steps must not intercept
            // the request. Real non-final HTTP errors are observed against
            // the exact identity while incomplete response failures are held.
            {
                let output = execute_v3_responses_relay_runtime_with_health_and_retry_policy(
                    &manifest,
                    V3ResponsesRelayRuntimeInput {
                        server_id: group.into(),
                        failure_session_scope:
                            routecodex_v3_error::V3ProviderFailureSessionScope::new(
                                group,
                                group,
                                format!("issue720eb7f-{scoped}-{response_failure}-{group}"),
                            )
                            .unwrap(),
                        request_id: "issue720eb7f".into(),
                        payload: json!({"model":"client-responses","input":"hello","stream":false}),
                    },
                    &transport,
                    &health,
                    V3ResponsesRelayRetryPolicy {
                        same_candidate_retries: 0,
                    },
                )
                .await
                .unwrap();
                let events = &output
                    .observability
                    .as_ref()
                    .unwrap()
                    .provider_failure_events;
                assert_eq!(events.len(), 1);
                let event = &events[0];
                assert_eq!(event.provider_key, "limited:default:key1:gpt-5.5");
                assert_eq!(
                    event.wait_ms, None,
                    "a declared provider policy may not wait the request: scoped={scoped}, group={group}, response={response_failure}"
                );
                assert_eq!(
                    event.failure_count, 1,
                    "the actual provider failure counts once: scoped={scoped}, group={group}, response={response_failure}"
                );
                assert_eq!(
                    event.health_state, "provider_failure_observed",
                    "retain the exact observation owner: scoped={scoped}, group={group}, response={response_failure}"
                );
                assert!(
                    event.cooldown_until_ms.is_none(),
                    "a request-path failure must not create a cooldown: scoped={scoped}, group={group}, response={response_failure}"
                );
                assert_eq!(event.action, "switch_provider");
                assert_eq!(
                    event.next_provider_key.as_deref(),
                    Some("minimax:default:key1:MiniMax-M3")
                );
                assert_eq!(output.status, 200);
                let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
                    panic!("expected business JSON")
                };
                assert_eq!(body["id"], "resp_context_retry");
                assert_eq!(body["output"][0]["content"][0]["text"], "retried", "{body}");
                assert!(body.get("error").is_none());
            }
            assert_eq!(*transport.providers.lock().unwrap(), ["limited", "minimax"]);
            for (provider, key, model) in [
                ("limited", "key1", "gpt-5.5"),
                ("limited", "key2", "gpt-5.5"),
                ("limited", "key1", "other-model"),
                ("minimax", "key1", "MiniMax-M3"),
            ] {
                assert!(
                    health
                        .store()
                        .availability(provider, Some(key), Some(model), u64::MAX)
                        .available,
                    "untried identity was cooled: {provider}.{model}.{key}"
                );
            }
        }
    }
}

#[tokio::test]
async fn issue720eb7f_source_policy_group_isolation() {
    assert_issue720eb7f_group_isolation(false).await;
}

#[tokio::test]
async fn issue720eb7f_response_failure_policy_group_isolation() {
    assert_issue720eb7f_group_isolation(true).await;
}

struct ResponsesSseBodyReadErrorTransport;

#[async_trait]
impl ResponsesTransport for ResponsesSseBodyReadErrorTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(futures_util::stream::iter([Err(
                V3ProviderError::ResponseBody {
                    request_id: request.request_id().to_string(),
                    provider_id: request.provider_id().to_string(),
                    reason: "controlled response body read failure".to_string(),
                },
            )])),
        ))
    }
}

struct ResponsesSseUnterminatedFramingTransport;

#[async_trait]
impl ResponsesTransport for ResponsesSseUnterminatedFramingTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            // JSON 感知分帧：未闭合 JSON（缺 `}`）时空行不结束帧，流结束
            // 后仍是 UnterminatedFrame——transport 层 framing 错误。
            Box::pin(futures_util::stream::iter([Ok(Bytes::from_static(
                b"data: {\"delta\":\"partial\"\n\n",
            ))])),
        ))
    }
}

struct ResponsesSseMalformedEventJsonTransport;

#[async_trait]
impl ResponsesTransport for ResponsesSseMalformedEventJsonTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(futures_util::stream::iter([Ok(Bytes::from_static(
                b"event: response.output_item.added\ndata: {\"item\":}\n\n",
            ))])),
        ))
    }
}

struct ResponsesSseTerminalMissingTransport;

#[async_trait]
impl ResponsesTransport for ResponsesSseTerminalMissingTransport {
    async fn send(
        &self,
        request: V3Transport13ResponsesHttpRequest,
    ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
        Ok(V3ProviderResp14Raw::from_sse(
            request.request_id().to_string(),
            request.provider_id().to_string(),
            200,
            vec![V3ProviderResponseHeader {
                name: "content-type".to_string(),
                value: b"text/event-stream".to_vec(),
            }],
            Box::pin(futures_util::stream::iter([Ok(concat!(
                "event: response.output_text.delta\n",
                "data: {\"type\":\"response.output_text.delta\",\"response_id\":\"resp_missing_terminal\",\"delta\":\"partial\"}\n\n",
                "data: [DONE]\n\n",
            )
            .as_bytes()
            .to_vec().into())])),
        ))
    }
}

#[tokio::test]
async fn responses_relay_provider_context_error_reselects_next_candidate_before_projection() {
    let server_id = "responses_context_reselect";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let transport = ResponsesContextErrorThenSuccessTransport {
        captures: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-context-reselect".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same large payload",
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    assert!(output.error_chain.is_none());
    assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
    let observability = output
        .observability
        .as_ref()
        .expect("successful retry must keep console observability");
    assert_eq!(observability.provider_id.as_deref(), Some("minimax"));
    assert_eq!(
        observability.provider_key.as_deref(),
        Some("minimax:default:key1:MiniMax-M3")
    );
    assert_eq!(observability.provider_status, Some(200));
    assert_eq!(observability.attempts, Some(3));
    let timing = observability
        .timing
        .expect("successful retry must publish accumulated Runtime timing");
    assert_eq!(
        timing.internal.checked_add(timing.external),
        Some(timing.runtime_total)
    );
    assert_eq!(
        observability.unavailable_candidates,
        ["limited:default:key1:gpt-5.5:active_key_excluded"]
    );
    assert_eq!(
        observability
            .usage
            .as_ref()
            .and_then(|usage| usage.input_tokens),
        Some(206624)
    );
    assert_eq!(observability.provider_failure_events.len(), 1);
    let provider_event = &observability.provider_failure_events[0];
    assert_eq!(provider_event.provider_key, "limited:default:key1:gpt-5.5");
    assert_eq!(provider_event.status, 400);
    assert_eq!(provider_event.action, "switch_provider");

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].0, "limited");
    assert_eq!(captures[0].1["model"], "gpt-5.5");
    assert_eq!(captures[1].0, "minimax");
    assert_eq!(captures[1].1["model"], "MiniMax-M3");
    assert_ne!(
        captures[0].1["model"], captures[1].1["model"],
        "target-local reselection must bind each attempt from its own selected target"
    );
    assert_ne!(
        captures[1].1["model"], "client-responses",
        "the client route model must not leak into the reselected provider attempt"
    );
}

#[tokio::test]
async fn responses_relay_provider_response_decode_error_reselects_next_candidate_before_projection()
{
    let server_id = "responses_decode_reselect";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let transport = ResponsesMalformedJsonThenSuccessTransport {
        captures: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-malformed-provider-json-reselect".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same large payload",
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .unwrap();

    assert_eq!(output.status, 200);
    assert!(output.error_chain.is_none());
    assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
    let observability = output
        .observability
        .as_ref()
        .expect("successful retry must keep console observability");
    assert_eq!(observability.provider_id.as_deref(), Some("minimax"));
    assert_eq!(observability.provider_status, Some(200));
    assert_eq!(observability.attempts, Some(3));
    assert_eq!(
        observability.unavailable_candidates,
        ["limited:default:key1:gpt-5.5:active_key_excluded"]
    );
    assert_eq!(observability.provider_failure_events.len(), 1);
    let provider_event = &observability.provider_failure_events[0];
    assert_eq!(provider_event.provider_key, "limited:default:key1:gpt-5.5");
    assert_eq!(provider_event.status, 502);
    assert_eq!(provider_event.action, "switch_provider");
    assert_eq!(
        provider_event.next_provider_key.as_deref(),
        Some("minimax:default:key1:MiniMax-M3")
    );
    assert_eq!(provider_event.wait_ms, None);
    assert_eq!(
        provider_event.failure_count, 1,
        "a malformed provider body counts once below the cooldown threshold: {provider_event:#?}"
    );
    assert_eq!(
        provider_event.health_state, "provider_failure_observed",
        "a decode failure must not create a cooldown below threshold: {provider_event:#?}"
    );
    assert!(provider_event.cooldown_until_ms.is_none());

    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].0, "limited");
    assert_eq!(captures[1].0, "minimax");
}

#[tokio::test]
async fn responses_relay_content_filter_incomplete_preserves_output_without_reselect() {
    let server_id = "responses_incomplete_exhaustion";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let transport = ResponsesIncompleteExhaustionTransport {
        provider_ids: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-content-filter".into(),
            payload: json!({
                "model":"client-responses",
                "input":"provider content filter terminal",
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .expect("representable incomplete output must reach client projection");

    assert_eq!(output.status, 200);
    assert_eq!(
        output
            .observability
            .as_ref()
            .and_then(|observability| observability.response_status.as_deref()),
        Some("incomplete"),
        "JSON closeout observability must retain the provider's semantic status"
    );
    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["limited"]
    );
    let body = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON provider output"),
    };
    assert_eq!(body["status"], "incomplete", "{body}");
    assert_eq!(
        body["incomplete_details"]["reason"], "content_filter",
        "{body}"
    );
    assert!(
        body.to_string().contains("partial-must-not-commit"),
        "{body}"
    );
    assert_eq!(body["usage"]["input_tokens"], 10, "{body}");
    assert_eq!(body["usage"]["output_tokens"], 2, "{body}");
    assert_eq!(body["usage"]["total_tokens"], 12, "{body}");
    assert!(output.error_chain.is_none());
}

#[tokio::test]
async fn responses_relay_output_cap_incomplete_commits_partial_output_without_reselect() {
    let server_id = "responses_output_cap";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let transport = ResponsesOutputCapTransport {
        provider_ids: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-output-cap".into(),
            payload: json!({
                "model":"client-responses",
                "input":"cap the output",
                "stream":false
            }),
        },
        &transport,
    )
    .await
    .expect("an output-cap response.incomplete is valid partial output");

    // The admission owner is entry-independent: the Responses-wire
    // `response.incomplete` + `max_output_tokens` terminal is admitted here just
    // as it is through the Chat entry, so exactly one candidate is attempted.
    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["limited"],
        "an admitted output-cap truncation must not reselect"
    );
    assert_eq!(output.status, 200, "{output:?}");
    assert!(output.error_chain.is_none(), "{output:?}");
    let body = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    assert_eq!(body["status"], "incomplete", "{body}");
    assert_eq!(
        body["incomplete_details"]["reason"], "max_output_tokens",
        "{body}"
    );
    assert!(
        body.to_string().contains("capped-partial-output"),
        "truncated partial output must reach the client: {body}"
    );
}

#[tokio::test]
async fn responses_relay_openai_chat_empty_content_filter_json_terminal_is_forwarded_without_reselect(
) {
    let transport = OpenAiChatContentFilterTransport {
        provider_ids: Mutex::new(Vec::new()),
        stream: false,
    };
    let output = execute_v3_responses_relay_runtime(
        &openai_chat_target_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-openai-chat-empty-content-filter-json".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":false,
                "input":[{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text","text":"provider content filter terminal"}]
                }]
            }),
        },
        &transport,
    )
    .await
    .expect("a content_filter terminal without visible output is legal provider business data");

    // The provider's own content filter produced an empty terminal on purpose.
    // RouteCodex must not judge that empty visible output as a provider failure:
    // exactly one candidate is attempted and the terminal is forwarded.
    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["chat"],
        "an admitted empty-content content_filter terminal must not reselect"
    );
    assert_eq!(output.status, 200, "{output:?}");
    assert!(output.error_chain.is_none(), "{output:?}");
    assert!(
        !output.node_trace.contains(&"V3TargetLocalReselected"),
        "content_filter terminal must not reselect: {:?}",
        output.node_trace
    );
    let body = match output.client_body {
        V3ResponsesRelayClientBody::Json(value) => value,
        V3ResponsesRelayClientBody::Sse(_) => panic!("expected JSON client body"),
    };
    assert_eq!(body["status"], "incomplete", "{body}");
    assert_eq!(
        body["incomplete_details"]["reason"], "content_filter",
        "{body}"
    );
    assert_eq!(
        body["output"].as_array().map(Vec::len),
        Some(0),
        "the provider's empty output is forwarded as-is: {body}"
    );
}

#[tokio::test]
async fn responses_relay_openai_chat_empty_content_filter_sse_terminal_is_forwarded_without_reselect(
) {
    let transport = OpenAiChatContentFilterTransport {
        provider_ids: Mutex::new(Vec::new()),
        stream: true,
    };
    let output = execute_v3_responses_relay_runtime(
        &openai_chat_target_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-openai-chat-empty-content-filter-sse".into(),
            payload: json!({
                "model":"gpt-5.5",
                "stream":true,
                "input":[{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text","text":"provider content filter terminal"}]
                }]
            }),
        },
        &transport,
    )
    .await
    .expect("a streamed content_filter terminal without visible output is legal business data");

    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["chat"],
        "an admitted empty-content content_filter stream must not reselect"
    );
    assert_eq!(output.status, 200, "{output:?}");
    assert!(output.error_chain.is_none(), "{output:?}");
    assert!(
        !output.node_trace.contains(&"V3TargetLocalReselected"),
        "content_filter terminal must not reselect: {:?}",
        output.node_trace
    );
    assert_eq!(
        output
            .observability
            .as_ref()
            .and_then(|observability| observability.response_status.as_deref()),
        Some("incomplete"),
        "buffered SSE observability must retain the provider's semantic status"
    );
    let V3ResponsesRelayClientBody::Sse(mut stream) = output.client_body else {
        panic!("expected Responses SSE client body");
    };
    let mut forwarded = Vec::new();
    while let Some(chunk) = stream.next().await {
        forwarded.extend(chunk);
    }
    let text = String::from_utf8(forwarded).unwrap();
    assert!(text.contains("event: response.incomplete"), "{text}");
    assert!(text.contains("\"reason\":\"content_filter\""), "{text}");
    assert!(!text.contains("provider_empty_visible_output"), "{text}");
}

#[tokio::test]
async fn responses_relay_json_incomplete_keeps_semantic_status_for_sse_client() {
    let server_id = "responses_json_incomplete";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let transport = ResponsesJsonIncompleteTransport {
        provider_ids: Mutex::new(Vec::new()),
    };
    let output = execute_v3_responses_relay_runtime(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-json-incomplete-sse-client".into(),
            payload: json!({
                "model":"client-responses",
                "input":"provider reports its own truncation in JSON",
                "stream":true
            }),
        },
        &transport,
    )
    .await
    .expect("a JSON incomplete response is representable for an SSE client");

    assert_eq!(output.status, 200, "{output:?}");
    assert!(output.error_chain.is_none(), "{output:?}");
    assert_eq!(
        transport.provider_ids.lock().unwrap().as_slice(),
        ["limited"],
        "an admitted JSON incomplete response must not reselect"
    );
    let observability = output
        .observability
        .as_ref()
        .expect("successful closeout must keep console observability");
    assert_eq!(observability.transport, "sse");
    assert_eq!(
        observability.response_status.as_deref(),
        Some("incomplete"),
        "client SSE framing must not replace the provider's semantic status"
    );
    assert_eq!(
        observability
            .usage
            .as_ref()
            .and_then(|usage| usage.output_tokens),
        Some(2),
        "usage must be read from the semantic body, not the framed client body"
    );
    let V3ResponsesRelayClientBody::Sse(mut stream) = output.client_body else {
        panic!("expected Responses SSE client body");
    };
    let mut forwarded = Vec::new();
    while let Some(chunk) = stream.next().await {
        forwarded.extend(chunk);
    }
    let text = String::from_utf8(forwarded).unwrap();
    assert!(text.contains("event: response.incomplete"), "{text}");
    assert!(text.contains("\"reason\":\"max_output_tokens\""), "{text}");
}

#[tokio::test]
async fn responses_relay_provider_duplicate_tool_identity_preserves_first_attempt_for_json_and_sse()
{
    for (suffix, stream_response, custom_tool) in [
        ("function_json", false, false),
        ("custom_json", false, true),
        ("function_sse", true, false),
        ("custom_sse", true, true),
    ] {
        let server_id = format!("responses_duplicate_tool_identity_{suffix}");
        let manifest = responses_reselect_manifest_for_scope(&server_id);
        let transport = ResponsesDuplicateToolIdentityThenSuccessTransport {
            captures: Mutex::new(Vec::new()),
            stream_response,
            custom_tool,
        };
        let output = execute_v3_responses_relay_runtime(
            &manifest,
            V3ResponsesRelayRuntimeInput {
                server_id,
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: format!("req-responses-duplicate-tool-identity-{suffix}"),
                payload: json!({
                    "model":"client-responses",
                    "input":"preserve both duplicate provider tool identities",
                    "stream":stream_response
                }),
            },
            &transport,
        )
        .await
        .expect(
            "representable duplicate tool identities must preserve the first provider response",
        );

        assert_eq!(output.status, 200);
        assert!(output.error_chain.is_none());
        assert!(!output.node_trace.contains(&"V3TargetLocalReselected"));
        let observability = output
            .observability
            .as_ref()
            .expect("successful first attempt must keep console observability");
        assert_eq!(observability.provider_id.as_deref(), Some("limited"));
        assert_eq!(observability.provider_status, Some(200));
        assert_eq!(observability.attempts, Some(1));
        assert!(observability.provider_failure_events.is_empty());

        let body = match output.client_body {
            V3ResponsesRelayClientBody::Json(body) => {
                assert!(!stream_response);
                body
            }
            V3ResponsesRelayClientBody::Sse(mut stream) => {
                assert!(stream_response);
                let mut forwarded = Vec::new();
                while let Some(chunk) = stream.next().await {
                    forwarded.extend(chunk);
                }
                let text = String::from_utf8(forwarded).unwrap();
                let events: Vec<Value> = text
                    .lines()
                    .filter_map(|line| line.strip_prefix("data: "))
                    .filter(|data| *data != "[DONE]")
                    .map(|data| serde_json::from_str(data).expect("client SSE event JSON"))
                    .collect();
                assert!(!events.iter().any(|event| matches!(
                    event["type"].as_str(),
                    Some("error" | "response.failed")
                )));
                events
                    .iter()
                    .find(|event| event["type"] == "response.completed")
                    .expect("completed provider response must reach the client")["response"]
                    .clone()
            }
        };
        assert_eq!(body["id"], "resp_duplicate_tool_identity");
        assert_eq!(body["status"], "completed");
        assert!(body.get("error").is_none());
        assert_eq!(
            body["output"],
            responses_duplicate_tool_identity_output(custom_tool)
        );

        let captures = transport.captures.lock().unwrap();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].0, "limited");
    }
}

#[tokio::test]
async fn responses_relay_provider_duplicate_tool_identity_preserves_single_candidate_response() {
    for (suffix, custom_tool) in [("function", false), ("custom", true)] {
        let server_id = format!("responses_duplicate_tool_identity_single_{suffix}");
        let transport = ResponsesDuplicateToolIdentityThenSuccessTransport {
            captures: Mutex::new(Vec::new()),
            stream_response: false,
            custom_tool,
        };
        let output = execute_v3_responses_relay_runtime_with_retry_policy(
            &responses_single_limited_manifest_for_scope(&server_id),
            V3ResponsesRelayRuntimeInput {
                server_id,
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: format!("req-responses-duplicate-tool-identity-single-{suffix}"),
                payload: json!({
                    "model":"client-responses",
                    "input":"preserve duplicate provider tool identities without a backup target",
                    "stream":false
                }),
            },
            &transport,
            V3ResponsesRelayRetryPolicy {
                same_candidate_retries: 0,
            },
        )
        .await
        .expect("one candidate is enough to return representable duplicate tool identities");

        assert_eq!(output.status, 200);
        assert!(output.error_chain.is_none());
        assert!(!output.node_trace.contains(&"V3TargetLocalReselected"));
        let observability = output.observability.as_ref().unwrap();
        assert_eq!(observability.provider_id.as_deref(), Some("limited"));
        assert_eq!(observability.provider_status, Some(200));
        assert_eq!(observability.attempts, Some(1));
        assert!(observability.provider_failure_events.is_empty());
        let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
            panic!("completed provider response must project Responses JSON");
        };
        assert_eq!(body["id"], "resp_duplicate_tool_identity");
        assert_eq!(body["status"], "completed");
        assert!(body.get("error").is_none());
        assert_eq!(
            body["output"],
            responses_duplicate_tool_identity_output(custom_tool)
        );
        let captures = transport.captures.lock().unwrap();
        assert_eq!(captures.len(), 1);
        assert_eq!(captures[0].0, "limited");
    }
}

#[tokio::test]
async fn responses_relay_shared_health_keeps_subthreshold_provider_routable() {
    let server_id = "responses_shared_health";
    let manifest = responses_reselect_manifest_for_scope(server_id);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let transport = ResponsesContextErrorThenSuccessTransport {
        captures: Mutex::new(Vec::new()),
    };
    let failure_session_scope = routecodex_v3_error::V3ProviderFailureSessionScope::new(
        "test-server",
        "test-group",
        "responses-shared-health-session",
    )
    .expect("test provider failure session scope");

    let output = execute_v3_responses_relay_runtime_with_health_and_retry_policy(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: failure_session_scope.clone(),
            request_id: "req-responses-context-reselect-first".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same large payload",
                "stream":false
            }),
        },
        &transport,
        &provider_health,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 3,
        },
    )
    .await
    .unwrap();
    assert_eq!(output.status, 200);
    assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
    let observability = output
        .observability
        .as_ref()
        .expect("successful reroute must keep provider failure observability");
    assert_eq!(
        observability.provider_key.as_deref(),
        Some("minimax:default:key1:MiniMax-M3")
    );
    assert_eq!(observability.provider_failure_events.len(), 1);
    let first_event = &observability.provider_failure_events[0];
    assert_eq!(first_event.wait_ms, None);
    assert_eq!(
        first_event.failure_count, 1,
        "the non-final Provider HTTP error must count exactly once: {first_event:#?}"
    );
    assert!(
        provider_health
            .store()
            .availability("limited", Some("key1"), Some("gpt-5.5"), u64::MAX)
            .available,
        "the first recoverable failure must leave the exact identity routable"
    );
    assert_eq!(first_event.health_state, "provider_failure_observed");
    assert!(first_event.cooldown_until_ms.is_none());

    let observation = provider_health
        .store()
        .acquire_provider_precool_probe_for_interface(
            "limited",
            "default",
            Some("key1"),
            Some("gpt-5.5"),
        )
        .unwrap()
        .expect("a routable identity can have a background reachability probe");
    provider_health
        .store()
        .complete_provider_precool_observation_with_permit(&observation)
        .unwrap();

    for turn in 1..=3 {
        let output = execute_v3_responses_relay_runtime_with_health_and_retry_policy(
            &manifest,
            V3ResponsesRelayRuntimeInput {
                server_id: server_id.into(),
                failure_session_scope: failure_session_scope.clone(),
                request_id: format!("req-responses-context-reselect-cooled-{turn}"),
                payload: json!({
                    "model":"client-responses",
                    "input":"same large payload",
                    "stream":false
                }),
            },
            &transport,
            &provider_health,
            V3ResponsesRelayRetryPolicy {
                same_candidate_retries: 3,
            },
        )
        .await
        .unwrap();
        assert_eq!(output.status, 200);
        let observability = output
            .observability
            .as_ref()
            .expect("later request run must keep route observability");
        assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
        assert_eq!(
            observability.provider_key.as_deref(),
            Some("minimax:default:key1:MiniMax-M3")
        );
        let events = &observability.provider_failure_events;
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0].failure_count,
            turn + 1,
            "reachability alone must preserve the business failure streak"
        );
        assert_eq!(events[0].wait_ms, None);
        assert!(events[0].cooldown_until_ms.is_none());
    }

    let captures = transport.captures.lock().unwrap();
    let provider_sequence: Vec<&str> = captures
        .iter()
        .map(|(provider_id, _)| provider_id.as_str())
        .collect();
    assert_eq!(provider_sequence, ["limited", "minimax"].repeat(4));
}

#[tokio::test]
async fn responses_relay_default_floor_projects_error_after_one_provider_failure() {
    let server_id = "responses_default_floor_success";
    let transport = ResponsesDefaultFloorFailsThenSucceedsTransport {
        captures: Mutex::new(Vec::new()),
        fail_count: usize::MAX,
    };
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &responses_single_limited_manifest_for_scope(server_id),
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-context-exhausted".into(),
            payload: json!({
                "model":"gpt-5.5",
                "input":"same large payload",
                "stream":false
            }),
        },
        &transport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .unwrap();

    assert_eq!(output.status, 502);
    assert_eq!(
        output.error_chain.as_ref().unwrap(),
        &V3_ERROR_CHAIN_NODE_IDS
    );
    let observability = output
        .observability
        .as_ref()
        .expect("default floor terminal must keep console observability");
    assert_eq!(observability.provider_id.as_deref(), Some("limited"));
    assert_eq!(observability.provider_status, Some(429));
    assert_eq!(observability.response_status.as_deref(), Some("error"));
    assert_eq!(observability.attempts, Some(1));
    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 1);
    assert!(captures
        .iter()
        .all(|(provider_id, _)| provider_id == "limited"));
}

#[tokio::test]
async fn responses_relay_default_floor_exhausts_without_in_provider_recovery() {
    let server_id = "responses_default_floor_terminal";
    let started = std::time::Instant::now();
    let transport = ResponsesDefaultFloorFailsThenSucceedsTransport {
        captures: Mutex::new(Vec::new()),
        fail_count: 1,
    };
    let output = tokio::time::timeout(
        Duration::from_secs(14),
        execute_v3_responses_relay_runtime_with_retry_policy(
            &responses_single_limited_manifest_for_scope(server_id),
            V3ResponsesRelayRuntimeInput {
                server_id: server_id.into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-responses-default-floor-cap".into(),
                payload: json!({
                    "model":"gpt-5.5",
                    "input":"same large payload",
                    "stream":false
                }),
            },
            &transport,
            V3ResponsesRelayRetryPolicy {
                same_candidate_retries: 0,
            },
        ),
    )
    .await
    .expect("the only failed Provider must exhaust the request")
    .unwrap();

    assert_eq!(output.status, 502);
    assert_eq!(
        output.error_chain.as_ref().unwrap(),
        &V3_ERROR_CHAIN_NODE_IDS
    );
    assert!(!output.node_trace.contains(&"V3ProviderRespInbound01Raw"));
    assert_eq!(output.node_trace.last(), Some(&"V3Error06ClientProjected"));
    let observability = output
        .observability
        .as_ref()
        .expect("default floor capped error must keep console observability");
    assert_eq!(observability.provider_id.as_deref(), Some("limited"));
    assert_eq!(observability.provider_status, Some(429));
    assert_eq!(observability.response_status.as_deref(), Some("error"));
    assert_eq!(observability.attempts, Some(1));
    let captures = transport.captures.lock().unwrap();
    assert_eq!(captures.len(), 1);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the request has no other Provider and must complete without retry backoff"
    );
    assert!(captures
        .iter()
        .all(|(provider_id, _)| provider_id == "limited"));
}

#[tokio::test]
async fn responses_relay_provider_request_compat_failure_reselects_without_sending_failed_candidate(
) {
    let transport = ResponsesContextErrorThenSuccessTransport {
        captures: Mutex::new(Vec::new()),
    };
    let started = Instant::now();
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &responses_request_compat_reselect_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "compat_reselect".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-provider-compat-reselect".into(),
            payload: json!({
                "model":"client-responses",
                "input":[
                    {"type":"reasoning","summary":[{"type":"summary_text","text":"prior thought"}],"encrypted_content":{"opaque":true}},
                    {"role":"user","content":"provider compat must reselect"}
                ],
                "stream":false
            }),
        },
        &transport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .expect("request projection failure must use the error chain");

    assert_eq!(output.status, 200);
    assert!(output.error_chain.is_none());
    assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
    let observability = output
        .observability
        .as_ref()
        .expect("recovered attempt evidence");
    assert_eq!(observability.provider_id.as_deref(), Some("minimax"));
    assert_eq!(observability.provider_status, Some(200));
    assert_eq!(observability.provider_failure_events.len(), 1);
    let failure = &observability.provider_failure_events[0];
    assert_eq!(failure.provider_key, "limited:default:key1:claude-fable-5");
    assert_eq!(failure.status, 598);
    assert_eq!(failure.action, "switch_provider");
    assert_eq!(
        serde_json::to_value(&failure.diagnostic_source).unwrap()["code"],
        "provider_request_payload_invalid"
    );
    assert!(failure.external_error_status.is_none());
    assert!(failure.cooldown_until_ms.is_none());
    let V3ResponsesRelayClientBody::Json(body) = &output.client_body else {
        panic!("expected the backup provider's JSON business response");
    };
    assert_eq!(body["id"], "resp_context_retry");
    assert_eq!(body["status"], "completed");
    assert!(
        started.elapsed() < Duration::from_millis(1_000),
        "request projection failure must not consume provider action gate delay"
    );
    let captures = transport.captures.lock().unwrap();
    assert!(
        captures.len() == 1 && captures[0].0 == "minimax",
        "only the eligible backup may receive a transport attempt: {captures:?}"
    );
}

#[tokio::test]
async fn concurrent_provider_request_compat_failures_reselect_with_private_causes() {
    let manifest = responses_request_compat_storm_manifest();
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let transport = ResponsesCompatStormTransport {
        sends: Mutex::new(Vec::new()),
    };
    let run = |request_id: &'static str| {
        execute_v3_responses_relay_runtime_with_health_and_retry_policy(
            &manifest,
            V3ResponsesRelayRuntimeInput {
                server_id: "compat_storm".into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: request_id.into(),
                payload: json!({
                    "model":"client-responses",
                    "input":[
                        {"type":"reasoning","summary":[{"type":"summary_text","text":"prior thought"}],"encrypted_content":{"opaque":true}},
                        {"role":"user","content":request_id}
                    ],
                    "stream":false
                }),
            },
            &transport,
            &provider_health,
            V3ResponsesRelayRetryPolicy {
                same_candidate_retries: 0,
            },
        )
    };

    let started = Instant::now();
    let (first, second) = tokio::join!(run("req-compat-storm-a"), run("req-compat-storm-b"));
    let first = first.expect("first compat failure must reach the error chain");
    let second = second.expect("second compat failure must reach the error chain");
    for output in [first, second] {
        assert_eq!(output.status, 200);
        assert!(output.error_chain.is_none());
        assert!(output.node_trace.contains(&"V3TargetLocalReselected"));
        let observability = output
            .observability
            .as_ref()
            .expect("recovered attempt evidence");
        assert_eq!(
            observability.provider_id.as_deref(),
            Some("compat_storm_responses")
        );
        assert_eq!(observability.provider_status, Some(200));
        assert_eq!(observability.provider_failure_events.len(), 1);
        let failure = &observability.provider_failure_events[0];
        assert_eq!(
            failure.provider_key,
            "compat_storm_anthropic:default:key1:claude-fable-5"
        );
        assert_eq!(failure.status, 598);
        assert_eq!(failure.action, "switch_provider");
        assert_eq!(
            serde_json::to_value(&failure.diagnostic_source).unwrap()["code"],
            "provider_request_payload_invalid"
        );
        assert!(failure.external_error_status.is_none());
        assert!(failure.cooldown_until_ms.is_none());
        let V3ResponsesRelayClientBody::Json(body) = &output.client_body else {
            panic!("expected the backup provider's JSON business response");
        };
        assert_eq!(body["id"], "resp_compat_storm_retry");
        assert_eq!(body["status"], "completed");
    }
    assert_eq!(
        transport.sends.lock().unwrap().as_slice(),
        ["compat_storm_responses", "compat_storm_responses"]
    );
    assert!(
        started.elapsed() < Duration::from_millis(1_000),
        "request-local projection failures must not enter provider action waits"
    );
}

#[tokio::test]
async fn responses_relay_sse_body_read_error_is_not_projected_as_transport_malformed_sse() {
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &responses_single_limited_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-sse-body-read-error".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same payload",
                "stream":true
            }),
        },
        &ResponsesSseBodyReadErrorTransport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .unwrap();

    assert_eq!(output.status, 502);
    let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
        panic!("provider failure must project a JSON error body")
    };
    let message = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .expect("projected provider error message");
    assert!(
        !message.contains("malformed SSE"),
        "SSE transport must not own provider response body/event codec failures: {message}"
    );
    assert_eq!(body["error"]["code"], "network_error");
    assert_eq!(message, "network error");
}

#[tokio::test]
async fn responses_relay_terminal_missing_fails_explicitly_but_fresh_request_bypasses_recovery() {
    let server_id = "responses_terminal_missing_fresh_isolation";
    let manifest = responses_single_limited_manifest_for_scope(server_id);
    let failed = execute_v3_responses_relay_runtime_with_retry_policy(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: server_id.into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-terminal-missing".into(),
            payload: json!({
                "model":"client-responses",
                "input":"truncated stream",
                "stream":true
            }),
        },
        &ResponsesSseTerminalMissingTransport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .unwrap();

    assert_eq!(failed.status, 502);
    let V3ResponsesRelayClientBody::Json(error_body) = failed.client_body else {
        panic!("terminal-missing provider stream must project an explicit JSON error")
    };
    assert_eq!(
        error_body,
        json!({"error":{"code":"network_error","message":"network error"}})
    );

    let success_transport = SingleJsonCaptureTransport {
        captures: Mutex::new(Vec::new()),
        response: json!({
            "id":"resp_after_terminal_missing",
            "status":"completed",
            "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"fresh request succeeded"}]}]
        }),
    };
    let fresh = tokio::time::timeout(
        Duration::from_millis(500),
        execute_v3_responses_relay_runtime_with_retry_policy(
            &manifest,
            V3ResponsesRelayRuntimeInput {
                server_id: server_id.into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-responses-after-terminal-missing".into(),
                payload: json!({
                    "model":"client-responses",
                    "input":"fresh request",
                    "stream":false
                }),
            },
            &success_transport,
            V3ResponsesRelayRetryPolicy {
                same_candidate_retries: 0,
            },
        ),
    )
    .await
    .expect("fresh Responses request consumed the prior terminal-missing recovery lane")
    .unwrap();
    assert_eq!(fresh.status, 200);
    assert_eq!(success_transport.captures.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn responses_relay_invalid_sse_framing_stays_transport_malformed_sse() {
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &responses_single_limited_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-sse-invalid-utf8".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same payload",
                "stream":true
            }),
        },
        &ResponsesSseUnterminatedFramingTransport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .unwrap();

    assert_eq!(output.status, 502);
    let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
        panic!("provider failure must project a JSON error body")
    };
    let message = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .expect("projected provider error message");
    assert!(
        output
            .observability
            .as_ref()
            .unwrap()
            .provider_failure_events
            .iter()
            .any(|event| event
                .message
                .contains("provider response event codec failed")),
        "frame/UTF-8 diagnostics must remain in the provider failure observation"
    );
    assert!(
        !message.contains("provider SSE transport failed"),
        "provider event decode failures must not be mislabeled as SSE transport failures: {message}"
    );
}

#[tokio::test]
async fn responses_relay_event_payload_json_error_is_not_transport_malformed_sse() {
    let output = execute_v3_responses_relay_runtime_with_retry_policy(
        &responses_single_limited_manifest(),
        V3ResponsesRelayRuntimeInput {
            server_id: "controlled".into(),
            failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                "test-server",
                "test-group",
                concat!(module_path!(), ":", line!()),
            )
            .expect("test provider failure session scope"),
            request_id: "req-responses-sse-malformed-event-json".into(),
            payload: json!({
                "model":"client-responses",
                "input":"same payload",
                "stream":true
            }),
        },
        &ResponsesSseMalformedEventJsonTransport,
        V3ResponsesRelayRetryPolicy {
            same_candidate_retries: 0,
        },
    )
    .await
    .unwrap();

    assert_eq!(output.status, 502);
    let V3ResponsesRelayClientBody::Json(body) = output.client_body else {
        panic!("provider failure must project a JSON error body")
    };
    let message = body
        .pointer("/error/message")
        .and_then(Value::as_str)
        .expect("projected provider error message");
    assert!(
        !message.contains("malformed SSE"),
        "provider event payload JSON/schema failures are codec-owned, not SSE transport-owned: {message}"
    );
    assert!(
        output
            .observability
            .as_ref()
            .unwrap()
            .provider_failure_events
            .iter()
            .any(|event| event
                .message
                .contains("provider response event codec failed")),
        "JSON/schema diagnostics must remain in the provider failure observation"
    );
}

#[test]
fn provider_key_failure_uses_aggressive_probe_ladder_and_recovers() {
    let store = V3ProviderHealthStore::from_manifest_without_persistence(
        &responses_single_limited_manifest(),
    );
    let failure_session_scope = routecodex_v3_error::V3ProviderFailureSessionScope::new(
        "test-server",
        "test-group",
        "provider-key-cooldown",
    )
    .expect("test provider failure session scope");

    store
        .record_provider_stream_failure_in_provider_scope(
            "limited",
            Some("key1"),
            Some("gpt-5.5"),
            "controlled failure",
            1_000,
        )
        .unwrap();
    assert!(
        !store
            .availability_for_session(
                &failure_session_scope,
                "limited",
                Some("key1"),
                Some("gpt-5.5"),
                5_999,
            )
            .available
    );
    assert!(
        store
            .availability("limited", Some("key1"), Some("other-model"), 5_999)
            .available
    );

    let exact_key = (
        "limited".to_string(),
        Some("key1".to_string()),
        Some("gpt-5.5".to_string()),
    );
    assert!(store
        .provider_cooldown_probe_keys_due(6_000)
        .unwrap()
        .contains(&exact_key));
    let permit = store
        .acquire_provider_cooldown_probe("limited", Some("key1"), Some("gpt-5.5"))
        .unwrap()
        .unwrap();
    store
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 6_000)
        .unwrap();
    assert!(store
        .provider_cooldown_probe_keys_due(15_999)
        .unwrap()
        .is_empty());
    assert!(store
        .provider_cooldown_probe_keys_due(16_000)
        .unwrap()
        .contains(&exact_key));

    let permit = store
        .acquire_provider_cooldown_probe("limited", Some("key1"), Some("gpt-5.5"))
        .unwrap()
        .unwrap();
    store
        .complete_provider_cooldown_probe_failure_with_permit(&permit, 16_000)
        .unwrap();
    assert!(store
        .provider_cooldown_probe_keys_due(45_999)
        .unwrap()
        .is_empty());
    assert!(store
        .provider_cooldown_probe_keys_due(46_000)
        .unwrap()
        .contains(&exact_key));

    let permit = store
        .acquire_provider_cooldown_probe("limited", Some("key1"), Some("gpt-5.5"))
        .unwrap()
        .unwrap();
    store
        .complete_provider_cooldown_probe_success_with_permit(&permit, 46_000)
        .unwrap();
    assert!(
        store
            .availability_for_session(
                &failure_session_scope,
                "limited",
                Some("key1"),
                Some("gpt-5.5"),
                46_001,
            )
            .available
    );

    store
        .record_provider_stream_failure_in_provider_scope(
            "limited",
            Some("key1"),
            Some("gpt-5.5"),
            "fast recovery failed again",
            50_000,
        )
        .unwrap();
    assert!(store
        .provider_cooldown_probe_keys_due(55_000)
        .unwrap()
        .contains(&exact_key));
}

#[tokio::test]
async fn provider_error_closeout_returns_terminal_exhaustion_instead_of_hanging() {
    let server_id = "provider_error_terminal_closeout";
    let manifest = manifest_for_scope(server_id);
    let provider_health =
        V3ResponsesRelayProviderHealthHandle::from_manifest_without_persistence(&manifest);
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
            &manifest,
            V3AnthropicRelayRuntimeInput {
                server_id: server_id.into(),
                failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
                    "test-server",
                    "test-group",
                    concat!(module_path!(), ":", line!()),
                )
                .expect("test provider failure session scope"),
                request_id: "req-closeout-error".into(),
                payload: json!({
                    "model":"claude-client-alias",
                    "messages":[{"role":"user","content":"fail"}],
                    "tools":[{"name":"servertool.exec","input_schema":{"type":"object"}}],
                    "stream":false
                }),
            },
            &ErrorTransport,
            Vec::new(),
            provider_health.runtime_health(),
        ),
    )
    .await;
    let result = outcome.expect(
        "pool exhaustion must return a terminal failure instead of holding the client \
         indefinitely waiting for a cooldown probe",
    );
    let output = result.expect("pool exhaustion must project a client-visible terminal error");
    assert_eq!(output.status, 502);
    assert_eq!(
        output.client_response["error"]["code"], "network_error",
        "pool exhaustion must project an explicit network error instead of hanging, got {output:?}"
    );
}

fn responses_reselect_manifest_for_scope(
    scope: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_reselect_manifest_with_policies(scope, "")
}

fn responses_reselect_manifest_with_policies(
    scope: &str,
    policies: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
[servers.__SCOPE__.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.limited]
type = "responses"
base_url = "http://limited.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key1", env = "LIMITED_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.limited.models."gpt-5.5"]
wire_name = "gpt-5.5"
supports_streaming = true
supports_thinking = true
max_context_tokens = 200000
capabilities = ["text", "tools", "reasoning"]
[providers.minimax]
type = "responses"
base_url = "http://minimax.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MINIMAX_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.minimax.models."MiniMax-M3"]
wire_name = "MiniMax-M3"
supports_streaming = true
supports_thinking = true
max_context_tokens = 1000000
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "limited", model = "gpt-5.5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "limited", model = "gpt-5.5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }
]
"#;
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(&(source.replace("__SCOPE__", scope) + policies)).unwrap(),
    )
    .unwrap()
}

fn responses_request_compat_reselect_manifest() -> routecodex_v3_config::V3Config05ManifestPublished
{
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.compat_reselect]
bind = "127.0.0.1"
port = 5555
routing_group = "compat_reselect"
endpoints = ["responses"]
[servers.compat_reselect.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.limited]
type = "anthropic"
base_url = "http://limited.invalid/v1"
default_model = "claude-fable-5"
auth = { type = "api_key", entries = [{ alias = "key1", env = "LIMITED_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.limited.models."claude-fable-5"]
wire_name = "claude-fable-5"
supports_streaming = true
supports_thinking = true
max_context_tokens = 200000
capabilities = ["text", "tools", "reasoning", "web_search"]
[providers.minimax]
type = "responses"
base_url = "http://minimax.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "MINIMAX_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.minimax.models."MiniMax-M3"]
wire_name = "MiniMax-M3"
supports_streaming = true
supports_thinking = true
max_context_tokens = 1000000
capabilities = ["text", "tools", "reasoning", "web_search"]
[route_groups.compat_reselect.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "limited", model = "claude-fable-5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }
]
[route_groups.compat_reselect.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "limited", model = "claude-fable-5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "minimax", model = "MiniMax-M3", key = "key1", priority = 1 }
]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}

fn responses_request_compat_storm_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.compat_storm]
bind = "127.0.0.1"
port = 5555
routing_group = "compat_storm"
endpoints = ["responses"]
[servers.compat_storm.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.compat_storm_anthropic]
type = "anthropic"
base_url = "http://compat-storm-anthropic.invalid/v1"
default_model = "claude-fable-5"
auth = { type = "api_key", entries = [{ alias = "key1", env = "COMPAT_STORM_ANTHROPIC_KEY" }] }
[providers.compat_storm_anthropic.models."claude-fable-5"]
wire_name = "claude-fable-5"
supports_streaming = true
supports_thinking = true
max_context_tokens = 200000
capabilities = ["text", "tools", "reasoning", "web_search"]
[providers.compat_storm_responses]
type = "responses"
base_url = "http://compat-storm-responses.invalid/v1"
default_model = "MiniMax-M3"
auth = { type = "api_key", entries = [{ alias = "key1", env = "COMPAT_STORM_RESPONSES_KEY" }] }
[providers.compat_storm_responses.models."MiniMax-M3"]
wire_name = "MiniMax-M3"
supports_streaming = true
supports_thinking = true
max_context_tokens = 1000000
capabilities = ["text", "tools", "reasoning", "web_search"]
[route_groups.compat_storm.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "compat_storm_anthropic", model = "claude-fable-5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "compat_storm_responses", model = "MiniMax-M3", key = "key1", priority = 1 }
]
[route_groups.compat_storm.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "compat_storm_anthropic", model = "claude-fable-5", key = "key1", priority = 2 },
  { kind = "provider_model", provider = "compat_storm_responses", model = "MiniMax-M3", key = "key1", priority = 1 }
]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}

fn responses_single_limited_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    responses_single_limited_manifest_for_scope("controlled")
}

fn responses_single_limited_manifest_for_scope(
    scope: &str,
) -> routecodex_v3_config::V3Config05ManifestPublished {
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["responses"]
[servers.__SCOPE__.execution]
allowed_modes = ["relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.limited]
type = "responses"
base_url = "http://limited.invalid/v1"
default_model = "gpt-5.5"
auth = { type = "api_key", entries = [{ alias = "key1", env = "LIMITED_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.limited.models."gpt-5.5"]
wire_name = "gpt-5.5"
supports_streaming = true
supports_thinking = true
max_context_tokens = 200000
capabilities = ["text", "tools", "reasoning"]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [
  { kind = "provider_model", provider = "limited", model = "gpt-5.5", key = "key1", priority = 1 }
]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "limited", model = "gpt-5.5", key = "key1", priority = 1 }
]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn request(request_id: &str, messages: Value, stream: bool) -> V3AnthropicRelayRuntimeInput {
    V3AnthropicRelayRuntimeInput {
        server_id: "controlled".into(),
        failure_session_scope: routecodex_v3_error::V3ProviderFailureSessionScope::new(
            "test-server",
            "test-group",
            concat!(module_path!(), ":", line!()),
        )
        .expect("test provider failure session scope"),
        request_id: request_id.into(),
        payload: json!({
            "model":"claude-client-alias",
            "messages":messages,
            "tools":[{"name":"servertool.exec","input_schema":{"type":"object"}}],
            "stream":stream
        }),
    }
}

fn manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    manifest_for_scope("controlled")
}

fn manifest_for_scope(scope: &str) -> routecodex_v3_config::V3Config05ManifestPublished {
    // Every case here pins one captured provider response as the whole client
    // answer, so the bounded Chat Process continuation is pinned off; refill
    // coverage lives in the public server entry tests.
    static PIN: std::sync::Once = std::sync::Once::new();
    PIN.call_once(|| {
        routecodex_v3_config::internal::v3_test_only_set_chat_process_refill_max_override(Some(0));
    });
    let source = r#"
version = 3
[servers.__SCOPE__]
bind = "127.0.0.1"
port = 5555
routing_group = "__SCOPE__"
endpoints = ["anthropic"]
[servers.__SCOPE__.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.controlled]
type = "responses"
responses = { process = "chat", streaming = "client" }
base_url = "http://controlled.invalid/v1"
default_model = "responses-wire-model"
auth = { type = "api_key", entries = [{ alias = "controlled", env = "CONTROLLED_KEY" }] }
concurrency = { max_in_flight = 128, acquire_timeout_ms = 60000, stale_lease_ms = 300000 }
[providers.controlled.models.responses-wire-model]
wire_name = "responses-wire-model"
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "tool_outputs", "reasoning", "web_search"]
[route_groups.__SCOPE__.pools.claude_client]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "anthropic", models = ["claude-client-alias"] }
targets = [{ kind = "provider_model", provider = "controlled", model = "responses-wire-model", key = "controlled", priority = 1 }]
[route_groups.__SCOPE__.pools.client_responses]
selection = { strategy = "priority" }
match = { precedence = 10, entry_protocol = "responses", models = ["client-responses"] }
targets = [{ kind = "provider_model", provider = "controlled", model = "responses-wire-model", key = "controlled", priority = 1 }]
[route_groups.__SCOPE__.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "controlled", model = "responses-wire-model", key = "controlled", priority = 1 }]
"#
    .replace("__SCOPE__", scope);
    compile_v3_config_05_manifest(parse_v3_config_02_authoring(&source).unwrap()).unwrap()
}

fn openai_chat_target_manifest() -> routecodex_v3_config::V3Config05ManifestPublished {
    compile_v3_config_05_manifest(
        parse_v3_config_02_authoring(
            r#"
version = 3
[servers.controlled]
bind = "127.0.0.1"
port = 5555
routing_group = "controlled"
endpoints = ["responses"]
[servers.controlled.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
attempt_store = {}
[providers.chat]
type = "openai_chat"
base_url = "http://controlled.invalid/v1"
default_model = "chat-wire-model"
auth = { type = "api_key", entries = [{ alias = "controlled", env = "CONTROLLED_KEY" }] }
[providers.chat.models.chat-wire-model]
wire_name = "chat-wire-model"
supports_streaming = true
supports_thinking = true
capabilities = ["text", "tools", "tool_outputs", "reasoning", "web_search"]
[route_groups.controlled.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "chat", model = "chat-wire-model", key = "controlled", priority = 1 }]
"#,
        )
        .unwrap(),
    )
    .unwrap()
}
