use super::responses_relay_failures::provider_response_stream_failure;
use super::responses_relay_runtime_inner::find_responses_tool_output_ids;
use super::*;
use routecodex_v3_error::V3ErrorHandlingCenterInput;

#[path = "responses_relay_runtime_extra_tests_notifications.rs"]
mod notification_tests;

#[path = "responses_relay_internal_transport_tests.rs"]
mod internal_transport_tests;

#[test]
fn responses_relay_json_projects_legacy_output_text_items_without_losing_fields() {
    let provider_response = json!({
        "id": "resp_json_legacy_output_items",
        "status": "completed",
        "output": [
            {
                "type": "output_text",
                "id": "legacy_structured_text",
                "text": {"segments": ["alpha", 2, true, null]},
                "annotations": [{
                    "type": "url_citation",
                    "url": "https://example.test/source",
                    "start_index": 0,
                    "end_index": 5
                }],
                "unknown_attr": {"nested": ["value", 7]}
            },
            {
                "type": "output_text",
                "id": "legacy_missing_text",
                "annotations": [],
                "unknown_attr": "keep-missing-text-absence"
            },
            {
                "type": "message",
                "id": "standard_message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "already standard"}],
                "unknown_message_attr": {"kept": true}
            },
            {
                "type": "function_call",
                "id": "standard_tool",
                "call_id": "call_standard_tool",
                "name": "lookup",
                "arguments": "{\"query\":\"unchanged\"}"
            }
        ]
    });
    let response = project_v3_responses_client_completed_response(&provider_response)
        .expect("Responses response outbound stage table must project client response");

    let output = response["output"]
        .as_array()
        .expect("client output must remain an array");
    assert_eq!(output.len(), 4, "output item order must be preserved");

    let structured = &output[0];
    assert_eq!(structured["type"], "message");
    assert_eq!(structured["role"], "assistant");
    assert_eq!(structured["id"], "legacy_structured_text");
    let structured_part = &structured["content"][0];
    assert_eq!(structured_part["type"], "output_text");
    assert_eq!(
        structured_part["text"],
        serde_json::to_string(&provider_response["output"][0]["text"]).unwrap()
    );
    assert_eq!(
        structured_part["annotations"],
        provider_response["output"][0]["annotations"]
    );
    assert_eq!(
        structured_part["unknown_attr"],
        provider_response["output"][0]["unknown_attr"]
    );
    assert!(
        structured_part.get("id").is_none(),
        "the legacy item id belongs on the message wrapper: {structured}"
    );

    let missing_text = &output[1];
    assert_eq!(missing_text["type"], "message");
    assert_eq!(missing_text["id"], "legacy_missing_text");
    let missing_text_part = &missing_text["content"][0];
    assert_eq!(missing_text_part["type"], "output_text");
    assert!(
        missing_text_part.get("text").is_none(),
        "a missing provider text must stay absent instead of becoming an empty string"
    );
    assert_eq!(
        missing_text_part["unknown_attr"],
        "keep-missing-text-absence"
    );

    assert_eq!(
        output[2], provider_response["output"][2],
        "an existing standard message must pass through unchanged"
    );
    assert_eq!(
        output[3], provider_response["output"][3],
        "an existing tool item must pass through unchanged after the legacy items"
    );
}

#[test]
fn malformed_tool_output_missing_call_id_projects_client_400_not_598() {
    let payload = serde_json::json!({
        "input": [{"type": "function_call_output", "output": "tool result"}]
    });

    let collected = find_responses_tool_output_ids(&payload)
        .expect_err("missing call_id must reject before canonicalization");
    let output = project_v3_responses_relay_runtime_failure(collected, None);

    assert_eq!(output.status, 400);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => panic!("must project JSON"),
    };
    assert_eq!(body["error"]["code"], "invalid_responses_request");
}

#[test]
fn provider_pool_exhaustion_projection_is_compact() {
    let output = project_v3_responses_relay_runtime_failure(
        V3ResponsesRelayRuntimeError::ProviderPoolExhausted {
            attempted_candidates: vec![
                "routecodex:key1:deepseek-v4-flash:availability(cooldown)".to_string()
            ],
        },
        None,
    );

    assert_eq!(output.status, 502);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => panic!("target exhaustion must project as JSON"),
    };
    assert_eq!(body["error"]["code"], "network_error");
    assert_eq!(body["error"]["message"], "network error");
    assert!(
        body["error"].get("class").is_none()
            && body["error"].get("target_exhausted").is_none()
            && body["error"].get("stage").is_none()
            && body["error"].get("decision").is_none(),
        "Error06 body must not carry control-plane fields: {}",
        body["error"]
    );
    assert!(!body.to_string().contains("routecodex:key1"));
    assert!(!body.to_string().contains("selected_target_exhausted"));
    assert_eq!(
        output.error_chain.as_deref(),
        Some(V3_ERROR_CHAIN_NODE_IDS.as_slice())
    );
}

#[test]
fn generic_target_failure_does_not_become_provider_pool_exhaustion() {
    let output = project_v3_responses_relay_runtime_failure(
        V3ResponsesRelayRuntimeError::Target("target clock failed".to_string()),
        None,
    );

    assert_eq!(output.status, 598);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => panic!("target failure must project as JSON"),
    };
    assert_eq!(body["error"]["code"], "responses_relay_runtime_error");
    assert_ne!(body["error"]["code"], "network_error");
}

#[test]
fn non_target_runtime_failure_remains_runtime_error() {
    let output = project_v3_responses_relay_runtime_failure(
        V3ResponsesRelayRuntimeError::StaticRegistry("registry unavailable".to_string()),
        None,
    );

    assert_eq!(output.status, 598);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => panic!("runtime failure must project as JSON"),
    };
    assert_eq!(body["error"]["code"], "responses_relay_runtime_error");
    assert_eq!(
        body["error"]["message"],
        "V3 Hub static hook registry failed: registry unavailable"
    );
    assert!(
        body["error"].get("class").is_none()
            && body["error"].get("stage").is_none()
            && body["error"].get("decision").is_none()
            && body["error"].get("target_exhausted").is_none()
            && body["error"].get("candidates_remaining").is_none()
            && body["error"].get("error_node").is_none(),
        "Error06 body must not carry control-plane fields: {}",
        body["error"]
    );
    assert_eq!(
        output.error_chain.as_deref(),
        Some(V3_ERROR_CHAIN_NODE_IDS.as_slice())
    );
}

#[test]
fn client_inbound_reasoning_effort_validation_failure_projects_client_400() {
    let output = project_v3_responses_relay_runtime_failure(
        V3ResponsesRelayRuntimeError::ClientInboundCanonical(
            "Responses inbound canonicalization failed: Responses reasoning.effort has an invalid value"
                .to_string(),
        ),
        None,
    );

    assert_eq!(output.status, 400);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => {
            panic!("client inbound validation failure must project as JSON")
        }
    };
    assert_eq!(body["error"]["code"], "invalid_responses_request");
    assert_eq!(
        body["error"]["message"],
        "Responses inbound canonicalization failed: Responses reasoning.effort has an invalid value"
    );
    assert_eq!(
        output.error_chain.as_deref(),
        Some(V3_ERROR_CHAIN_NODE_IDS.as_slice())
    );
}

#[test]
fn provider_response_projection_failure_projects_internal_599() {
    let output = project_v3_responses_relay_runtime_failure(
        V3ResponsesRelayRuntimeError::ProviderResponseEventCodec(
            "Anthropic provider response projection failed".to_string(),
        ),
        None,
    );

    assert_eq!(output.status, 599);
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => {
            panic!("provider response projection failure must project as JSON")
        }
    };
    assert_eq!(body["error"]["code"], "provider_response_sse_event_invalid");
    assert_ne!(body["error"]["code"], "invalid_responses_request");
}

#[test]
fn provider_failure_output_keeps_real_http_witness_outside_error06_body() {
    let _upstream = routecodex_v3_error::V3ExternalHttpWitness::new(
        429,
        vec![("retry-after".to_string(), b"17".to_vec())],
        br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
    );
    let terminal_projection = V3ErrorHandlingCenter::project_terminal_decision(
        V3ErrorHandlingCenter::decide_provider(
            V3ErrorHandlingCenterInput {
                source: routecodex_v3_error::build_v3_error_01_source_raised_external(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderReqOutbound09TransportRequest",
                    "rate_limit_error",
                    "controlled rate limit",
                    routecodex_v3_error::V3ExternalErrorLink {
                        kind: routecodex_v3_error::V3ExternalErrorKind::Provider,
                        status: Some(429),
                        code: Some("rate_limit_error".to_string()),
                        provider_id: Some("controlled".to_string()),
                        upstream_request_id: None,
                        message: Some("controlled rate limit".to_string()),
                    },
                ),
                action_scope: V3ErrorActionScope::ProviderInstance {
                    provider_id: "controlled".to_string(),
                },
                candidates_remaining: 0,
                source_status: Some(429),
            },
            false,
        )
        .try_into_terminal()
        .expect("explicit route/default exhaustion proof must yield terminal Error05"),
    );
    let output = provider_failure_output(
        V3ResponsesRelayProviderFailure {
            attempt_source: None,
            status: 429,
            provider_status: Some(429),
            provider_body_read_failure: None,
            policy_error_type: "rate_limit_error".to_string(),
            policy_error_message: "controlled rate limit".to_string(),
            provider_id: "controlled".to_string(),
            source_stage: "V3ProviderReqOutbound09TransportRequest",
            terminal_projection: Some(terminal_projection),
            terminal_disposition: Some(
                routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
            ),
            error_operator_fault: None,
            observability: None,
            failed_attempt_evidence: None,
            matched_policy: None,
            response_processing_code: None,
        },
        vec!["V3ProviderReqOutbound09TransportRequest"],
        0,
    );
    assert_eq!(
        output.terminal_disposition,
        Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
    );
    let body = match &output.client_body {
        V3ResponsesRelayClientBody::Json(body) => body,
        V3ResponsesRelayClientBody::Sse(_) => panic!("provider error must project as JSON"),
    };
    assert_eq!(body["error"]["code"], "network_error");
    assert_eq!(body["error"]["message"], "network error");
    assert!(
        body["error"].get("stage").is_none()
            && body["error"].get("class").is_none()
            && body["error"].get("decision").is_none()
            && body["error"].get("target_exhausted").is_none()
            && body["error"].get("candidates_remaining").is_none()
            && body["error"].get("error_node").is_none()
            && body["error"].get("external_error").is_none(),
        "Error06 body must not carry control-plane fields: {}",
        body["error"]
    );
    assert!(
        body["error"].get("type").is_none(),
        "provider raw error body must not bypass ErrorErr06 projection: {body}"
    );
    assert_eq!(
        output.error_chain.as_deref(),
        Some(V3_ERROR_CHAIN_NODE_IDS.as_slice())
    );
    assert!(!output.node_trace.contains(&"V3ProviderRespInbound01Raw"));
    assert_eq!(output.node_trace.last(), Some(&"V3Error06ClientProjected"));
}

#[test]
fn provider_runtime_http_status_preserves_upstream_429_for_policy_projection() {
    let failure = super::responses_relay_failures::provider_runtime_failure(
        V3ProviderError::HttpStatus {
            response: Box::new(routecodex_v3_provider_responses::V3ProviderHttpFailure {
                request_id: "req-429".to_string(),
                provider_id: "goaichat".to_string(),
                status: 429,
                headers: Vec::new(),
                body: br#"{"error":{"type":"rate_limit_error"}}"#.to_vec(),
                body_read_failure: None,
            }),
        },
        "goaichat",
        None,
    );
    assert_eq!(failure.status, 429);
    // A real upstream 429 takes the typed upstream code, not a catch-all.
    assert_eq!(failure.policy_error_type, "provider_http_429");
    assert_eq!(failure.provider_status, Some(429));
}

fn test_provider_request(
    stream_intent: routecodex_v3_provider_responses::V3ResponsesStreamIntent,
) -> V3Transport13ResponsesHttpRequest {
    build_v3_transport_13_responses_http_request_from_parts(
            "req_snap_1",
            "provider_snap",
            "https://provider.example/v1/responses",
            V3ProviderAuthHandle {
                alias: "provider_snap:key1:test".to_string(),
                secret: routecodex_v3_provider_responses::V3ProviderAuthSecretHandle::Environment(
                    "ROUTECODEX_TEST_KEY".to_string(),
                ),
            },
            stream_intent,
            json!({
                "model": "gpt-test",
                "input": [{
                    "type": "message",
                    "role": "user",
                    "content": "snap test",
                    "tools": [{
                        "type": "function",
                        "name": "exec",
                        "parameters": {"type":"object"}
                    }]
                }],
                "stream": stream_intent == routecodex_v3_provider_responses::V3ResponsesStreamIntent::Sse
            }),
        )
        .expect("test provider request")
}

#[derive(Clone)]
struct JsonSnapTransport;

#[async_trait::async_trait]
impl ResponsesTransport for JsonSnapTransport {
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
            br#"{"id":"resp_snap_json","status":"completed","output_text":"ok"}"#.to_vec(),
        ))
    }
}

#[tokio::test]
async fn runtime_provider_snap_captures_provider_request_and_json_response() {
    let transport = V3LiveSnapResponsesTransport {
        inner: JsonSnapTransport,
        snapshots: V3LiveSnapProviderSnapshotRecorder::default(),
    };

    let raw = transport
        .send(test_provider_request(
            routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json,
        ))
        .await
        .expect("provider response");
    let bytes = raw.into_body_bytes().await.expect("json body survives");
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["output_text"],
        "ok"
    );

    let provider_request = transport
        .snapshots()
        .provider_request_payload()
        .expect("provider request snapshot");
    assert_eq!(provider_request["attempts"][0]["attempt"], 1);
    assert_eq!(
        provider_request["attempts"][0]["request"]["body"]["input"][0]["tools"][0]["name"],
        "exec"
    );
    assert_eq!(
        provider_request["attempts"][0]["request"]["headers"].get("authorization"),
        None
    );
    assert_ne!(
        provider_request["attempts"][0]["request"].to_string(),
        "[REDACTED]"
    );
    assert!(
        provider_request["attempts"][0]["request"]["body"]
            .get("tools")
            .is_none(),
        "snap capture must not rebuild nested tool shape into top-level tools"
    );

    let provider_response = transport
        .snapshots()
        .provider_response_payload()
        .expect("provider response snapshot");
    assert_eq!(
        provider_response["attempts"][0]["response"]["body"]["output_text"],
        "ok"
    );
    assert_eq!(
        provider_response["attempts"][0]["response"]["bodyKind"],
        "json"
    );
}

#[tokio::test]
async fn runtime_provider_snap_respects_stage_selector_for_provider_request_only() {
    let transport = V3LiveSnapResponsesTransport {
        inner: JsonSnapTransport,
        snapshots: V3LiveSnapProviderSnapshotRecorder::default(),
    };

    let raw = transport
        .send(test_provider_request(
            routecodex_v3_provider_responses::V3ResponsesStreamIntent::Json,
        ))
        .await
        .expect("provider response");
    let _ = raw.into_body_bytes().await.expect("json body survives");

    assert!(
        transport.snapshots().provider_request_payload().is_some(),
        "provider-request stage must be available when selected"
    );
    assert!(
        transport
            .snapshots()
            .provider_response_payload_for_selector("client-request,provider-request")
            .is_none(),
        "provider-response stage must stay off when selector excludes it"
    );
}

#[derive(Clone)]
struct SseSnapTransport;

#[async_trait::async_trait]
impl ResponsesTransport for SseSnapTransport {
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
                Box::pin(futures_util::stream::iter(vec![
                    Ok(b"event: response.output_text.delta\ndata: {\"delta\":\"he\"}\n\n"
                        .to_vec().into()),
                    Ok(b"event: response.completed\ndata: {\"response\":{\"status\":\"completed\"}}\n\n".to_vec().into()),
                ])),
            ))
    }
}

#[tokio::test]
async fn runtime_provider_snap_captures_sse_response_without_consuming_stream() {
    let transport = V3LiveSnapResponsesTransport {
        inner: SseSnapTransport,
        snapshots: V3LiveSnapProviderSnapshotRecorder::default(),
    };

    let raw = transport
        .send(test_provider_request(
            routecodex_v3_provider_responses::V3ResponsesStreamIntent::Sse,
        ))
        .await
        .expect("provider response");
    let bytes = raw.into_body_bytes().await.expect("sse body survives");
    let sse_text = String::from_utf8(bytes).unwrap();
    assert!(sse_text.contains("response.output_text.delta"));
    assert!(sse_text.contains("response.completed"));

    let provider_response = transport
        .snapshots()
        .provider_response_payload()
        .expect("provider response snapshot");
    assert_eq!(
        provider_response["attempts"][0]["response"]["bodyKind"],
        "sse"
    );
    let raw_sse = provider_response["attempts"][0]["response"]["rawSse"]
        .as_str()
        .expect("raw SSE");
    assert!(raw_sse.contains("response.output_text.delta"));
    assert!(raw_sse.contains("response.completed"));
}

async fn collect_projected_sse(
    stream: Result<V3ResponsesRelayClientStream, String>,
) -> Vec<Result<String, String>> {
    let stream = stream.expect("Responses client projection must be valid before stream creation");
    stream
        .map(|item| String::from_utf8(item.to_vec()).map_err(|error| error.to_string()))
        .collect()
        .await
}

#[tokio::test]
async fn provider_sse_eof_without_terminal_fails_before_client_projection() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
            b"event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n".to_vec().into(),
        )]));
    let error =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap_err();

    assert!(error
        .to_string()
        .contains("provider response event stream ended before response.completed"));
}

#[tokio::test]
async fn provider_sse_empty_body_classifies_as_provider_response_empty() {
    let provider = Box::pin(stream::empty::<
        std::result::Result<bytes::Bytes, routecodex_v3_provider_responses::V3ProviderError>,
    >());
    let error = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Responses,
        provider,
    )
    .await
    .unwrap_err();

    match &error {
        V3ResponsesRelayRuntimeError::ProviderResponseEmpty { .. } => {}
        other => panic!("expected ProviderResponseEmpty, got {other:?}"),
    }
    assert!(is_v3_responses_provider_response_failure(&error));
    let typed = provider_response_stream_failure(error, "req-empty", "glmrelay_anthropic")
        .expect("provider response empty attribution");
    match typed {
        V3ProviderError::ResponseBody { reason, .. } => {
            assert!(reason.contains("provider response body is empty"));
        }
        other => panic!("expected ResponseBody, got {other:?}"),
    }
}

#[tokio::test]
async fn provider_sse_failed_terminal_returns_provider_sse_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
            b"event: response.failed\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"message\":\"upstream stream failed\"}}}\n\n".to_vec().into(),
        )]));
    let error =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap_err();

    assert!(error.to_string().contains("upstream stream failed"));
    assert_eq!(
        observation.snapshot().unwrap().response_status.as_deref(),
        Some("failed")
    );
}

#[tokio::test]
async fn provider_sse_json_failure_wins_over_opaque_event_label() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
            b"event: response.created\ndata: {\"type\":\"response.failed\",\"response\":{\"status\":\"failed\",\"error\":{\"message\":\"json failure\"}}}\n\n".to_vec().into(),
        )]));
    let error =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap_err();

    assert!(error.to_string().contains("json failure"));
    assert!(!error.to_string().contains("event/type mismatch"));
}

#[tokio::test]
async fn provider_sse_json_completed_wins_over_opaque_event_label() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
            b"event: provider-specific-label\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_json_authority\",\"status\":\"completed\"}}\n\n".to_vec().into(),
        )]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .expect("JSON response.completed must remain terminal");

    assert_eq!(response["id"], "resp_json_authority");
    assert_eq!(response["status"], "completed");
}

#[tokio::test]
async fn provider_sse_content_filter_incomplete_preserves_terminal_and_usage() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
            b"event: response.incomplete\ndata: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"resp_incomplete_filtered\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"content_filter\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":5,\"total_tokens\":15}}}\n\n".to_vec().into(),
        )]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .expect("content_filter is a representable business terminal");
    assert_eq!(response["status"], "incomplete");
    assert_eq!(response["incomplete_details"]["reason"], "content_filter");
    assert_eq!(response["usage"]["output_tokens"], 5);
    let snapshot = observation.snapshot().unwrap();
    assert_eq!(snapshot.response_status.as_deref(), Some("incomplete"));
}

#[tokio::test]
async fn provider_sse_raw_json_error_body_exposes_upstream_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"error\":{\"message\":\"Panic detected\",\"type\":\"new_api_panic\"}}\n\n"
            .to_vec()
            .into(),
    )]));
    let error =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap_err();

    assert!(error.to_string().contains("new_api_panic"));
    assert!(error.to_string().contains("Panic detected"));
}

#[tokio::test]
async fn client_sse_function_call_projection_missing_call_id_fails_explicitly() {
    let result = build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(json!({
        "id": "resp_bad_call_id",
        "status": "requires_action",
        "output": [{
            "type": "function_call",
            "name": "exec_command",
            "arguments": "{\"cmd\":\"pwd\"}"
        }]
    }));
    let error = match result {
        Ok(_) => panic!("missing call_id must fail before stream creation"),
        Err(error) => error,
    };

    assert!(
        error.contains("missing call_id"),
        "missing function_call call_id must be an explicit SSE projection error: {error}"
    );
}

#[tokio::test]
async fn client_sse_function_call_projection_preserves_missing_arguments_without_502() {
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(json!({
            "id": "resp_missing_arguments",
            "status": "requires_action",
            "output": [{
                "type": "function_call",
                "call_id": "call_missing_args",
                "name": "exec_command"
            }]
        })),
    )
    .await;
    let frames = projected
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("missing arguments must not turn a native tool call into 502");
    let text = frames.join("\n");
    assert!(text.contains("\"call_id\":\"call_missing_args\""));
    assert!(!text.contains("\"arguments\""));
    assert!(!text.contains("response.function_call_arguments.done"));
    assert!(text.contains("response.completed"));
}

#[tokio::test]
async fn client_sse_function_call_projection_serializes_structured_arguments_without_changing_values(
) {
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(json!({
            "id": "resp_structured_arguments",
            "status": "requires_action",
            "output": [{
                "type": "function_call",
                "call_id": "call_structured_args",
                "name": "exec_command",
                "arguments": {"cmd": "pwd", "path": "."}
            }]
        })),
    )
    .await;
    let frames = projected
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("structured arguments must remain a valid client tool call");
    let text = frames.join("\n");
    assert!(text.contains("\\\"cmd\\\":\\\"pwd\\\""));
    assert!(text.contains("\\\"path\\\":\\\".\\\""));
}

#[tokio::test]
async fn client_sse_completed_response_projects_output_text_items_to_message_shape() {
    // 同一 SSE 流内 completed/done 内嵌 response 的 output item 必须与
    // output_item.done 一致（output_text -> message 包裹），不允许同一
    // output 条目出现两种 client 语义。
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(json!({
            "id": "resp_completed_shape",
            "status": "completed",
            "output": [{"type": "output_text", "text": "done"}]
        })),
    )
    .await;
    let text: String = projected
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("SSE projection must not error")
        .join("\n");
    let completed = text
        .find("event: response.completed")
        .map(|index| &text[index..])
        .expect("response.completed frame must be present");
    assert!(
            completed.contains(r#""output":[{"content":[{"text":"done","type":"output_text"}],"role":"assistant","type":"message"}]"#),
            "completed response.output must use message shape consistent with output_item.done: {completed}"
        );
    // Responses 客户端帧序列与上游 provider/Direct 路径一致：协议没有
    // `response.done` 事件，`data: [DONE]` 是 Chat Completions 约定，终态只能由
    // response.completed/response.incomplete/response.failed 承载。
    assert!(
        !text.contains("event: response.done"),
        "Responses client stream must not carry a response.done frame: {text}"
    );
    assert!(
        !text.contains("data: [DONE]"),
        "Responses client stream must not carry a Chat-completions [DONE] terminator: {text}"
    );
    assert!(
        text.contains("event: response.in_progress"),
        "response.in_progress frame must be present: {text}"
    );
    let created_frame = {
        let rest = text
            .find("event: response.created")
            .map(|index| &text[index..])
            .expect("response.created frame must be present");
        // 截到该 SSE 帧结束（空行）；只截首个换行会退化成 `event:` 行而永真。
        &rest[..rest.find("\n\n").unwrap_or(rest.len())]
    };
    assert!(
        created_frame.contains(r#""status":"in_progress""#)
            && created_frame.contains(r#""output":[]"#),
        "response.created must carry an in-progress snapshot with empty output: {created_frame}"
    );
    // in-progress 快照必须以 null 显式表达终态字段尚未产生，而不是省略或填充。
    for absent in [r#""usage":{"#, r#""incomplete_details":{"#] {
        assert!(!created_frame.contains(absent), "{created_frame}");
    }
    for present in [r#""usage":null"#, r#""incomplete_details":null"#] {
        assert!(created_frame.contains(present), "{created_frame}");
    }
}

#[tokio::test]
async fn client_sse_incomplete_terminal_streams_partial_output_not_failed() {
    // response.incomplete 是 Responses 协议合法终态：必须保留部分输出并投影
    // response.created + output_item.done + response.incomplete，禁止映射成
    // response.failed 丢弃部分输出，也不得追加非协议终止帧。
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(json!({
            "id": "resp_incomplete_shape",
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "output": [{"type": "output_text", "text": "partial"}]
        })),
    )
    .await;
    let text: String = projected
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("SSE projection must not error")
        .join("\n");
    assert!(
        !text.contains("response.failed"),
        "incomplete must not project response.failed: {text}"
    );
    assert!(
        text.contains("event: response.created"),
        "response.created frame must be present: {text}"
    );
    assert!(
        text.contains(r#""type":"response.output_item.done""#),
        "partial output_item.done frames must be streamed: {text}"
    );
    assert!(
        text.contains("event: response.incomplete"),
        "response.incomplete frame must be present: {text}"
    );
    assert!(
        text.contains(r#""status":"incomplete""#),
        "incomplete frame must preserve status=incomplete: {text}"
    );
    assert!(
        text.contains(r#""reason":"max_output_tokens""#),
        "incomplete frame must preserve incomplete_details.reason: {text}"
    );
    assert!(
        text.contains("partial"),
        "partial output must not be dropped: {text}"
    );
    assert!(
        !text.contains("event: response.done"),
        "incomplete terminal must not add a non-protocol response.done frame: {text}"
    );
    assert!(
        !text.contains("data: [DONE]"),
        "incomplete terminal must not add a Chat-completions [DONE] terminator: {text}"
    );
}

#[tokio::test]
async fn anthropic_refusal_without_stop_details_survives_materialization_and_projection() {
    let raw = br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_refusal","type":"message","role":"assistant","model":"wire-test","content":[],"stop_reason":null,"usage":{"input_tokens":1,"output_tokens":0}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"provider declined this request"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"refusal","stop_sequence":null},"usage":{"output_tokens":5}}

event: message_stop
data: {"type":"message_stop"}

"#;
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(stream::iter(vec![Ok(raw.to_vec().into())])),
    )
    .await
    .expect("representable Anthropic refusal must materialize");
    assert_eq!(response["status"], "incomplete");
    assert_eq!(response["incomplete_details"]["reason"], "content_filter");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "provider declined this request"
    );
    assert!(response.get("stop_details").is_none());
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(response),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()
    .expect("refusal must project")
    .concat();
    assert!(projected.contains("event: response.incomplete"));
    assert!(projected.contains("provider declined this request"));
    assert!(!projected.contains("event: response.completed"));

    struct RefusalTransport(Vec<u8>);
    #[async_trait::async_trait]
    impl ResponsesTransport for RefusalTransport {
        async fn send(
            &self,
            request: V3Transport13ResponsesHttpRequest,
        ) -> Result<V3ProviderResp14Raw, V3ProviderError> {
            if request.url() != "http://controlled.invalid/v1/messages?beta=true" {
                eprintln!(
                    "fixture first divergence: unmatched Anthropic URL {} -> HTTP 404",
                    request.url()
                );
                return Err(V3ProviderError::HttpStatus {
                    response: Box::new(routecodex_v3_provider_responses::V3ProviderHttpFailure {
                        request_id: request.request_id().to_string(),
                        provider_id: request.provider_id().to_string(),
                        status: 404,
                        headers: Vec::new(),
                        body: Vec::new(),
                        body_read_failure: None,
                    }),
                });
            }
            Ok(V3ProviderResp14Raw::from_sse(
                request.request_id().to_string(),
                request.provider_id().to_string(),
                200,
                vec![V3ProviderResponseHeader {
                    name: "content-type".to_string(),
                    value: b"text/event-stream".to_vec(),
                }],
                Box::pin(stream::iter(
                    String::from_utf8(self.0.clone())
                        .unwrap()
                        .split("\n\n")
                        .filter(|frame| !frame.is_empty())
                        .map(|frame| Ok(format!("{frame}\n\n").into_bytes().into()))
                        .collect::<Vec<_>>(),
                )),
            ))
        }
    }
    std::env::set_var("V3_REFUSAL_HARNESS_KEY", "controlled-secret");
    let manifest = compile_v3_config_05_manifest(parse_v3_config_02_authoring(r#"
version = 3
[servers.test]
bind = "127.0.0.1"
port = 4444
routing_group = "default"
[servers.test.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "refill", "dry_run"]
allowed_transports = ["json", "sse"]
[providers.test]
type = "anthropic"
base_url = "http://controlled.invalid"
default_model = "test"
auth = { type = "api_key", entries = [{ alias = "key", env = "V3_REFUSAL_HARNESS_KEY" }] }
health = { enabled = false, failure_threshold = 1, cooldown_ms = 5000 }
responses = { process = "chat", streaming = "always" }
[providers.test.models.test]
wire_name = "wire-test"
capabilities = ["text", "tools"]
supports_streaming = true
max_tokens = 4096
max_context_tokens = 128000
[route_groups.default.pools.default]
selection = { strategy = "priority" }
targets = [{ kind = "provider_model", provider = "test", model = "test", key = "key", priority = 1 }]
"#).unwrap()).unwrap();
    let output = execute_v3_responses_relay_runtime_inner(
        &manifest,
        V3ResponsesRelayRuntimeInput {
            server_id: "test".to_string(),
            failure_session_scope: V3ProviderFailureSessionScope::new("test", "default", "refusal-no-details").unwrap(),
            request_id: "refusal-no-details".to_string(),
            payload: json!({"model":"test.test","input":"controlled response regression","stream":true,
                "tools":[{"type":"function","name":"lookup","parameters":{"type":"object","properties":{"q":{"type":"string"}},"required":["q"]}}]}),
        },
        &RefusalTransport(raw.to_vec()),
        V3ProviderFailureRuntimeHealth::from_manifest_for_isolated_tests(&manifest),
        V3ResponsesRelayRetryPolicy::default(), false,
        Some(Arc::new(|_, failure| eprintln!("refusal harness typed failure: {failure:?}"))),
        None, None, None,
        V3ResponsesRelayRuntimeSeeds::default(),
    ).await.expect("real relay chain must accept representable refusal");
    assert_eq!(output.status, 200, "relay failure: {:?}", output);
    let body = match output.client_body {
        V3ResponsesRelayClientBody::Sse(body) => body,
        V3ResponsesRelayClientBody::Json(body) => panic!("relay failure instead of SSE: {body}"),
    };
    let text = body
        .map(|item| String::from_utf8(item.to_vec()).unwrap())
        .collect::<Vec<_>>()
        .await
        .concat();
    assert!(text.contains("event: response.incomplete"), "{text}");
    assert!(text.contains("provider declined this request"), "{text}");
    assert!(!text.contains("event: response.completed"), "{text}");
}

#[tokio::test]
async fn anthropic_provider_sse_canonicalizes_responses_response_before_chatprocess() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_sse\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"MiniMax-M3\",\"content\":[],\"stop_reason\":null,\"usage\":{\"input_tokens\":10}}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"V3_ANTHROPIC_\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"SSE_OK\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":2}}\n\n".to_vec().into()),
            Ok(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let response = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .expect("Anthropic provider event stream must canonicalize before Responses Chat Process");

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(
        response["output"][0]["content"][0]["text"],
        "V3_ANTHROPIC_SSE_OK"
    );
    let snapshot = observation.snapshot().expect("stream observation");
    assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
    assert_eq!(snapshot.finish_reason.as_deref(), Some("end_turn"));
}

#[tokio::test]
async fn anthropic_provider_sse_uses_responses_projection_context_for_metadata_and_custom_tools() {
    let observation = V3RuntimeStreamObservation::default();
    let context = V3AnthropicResponsesProjectionContext::from_chat_canonical_request(&json!({
        "tools":[{
            "type":"custom",
            "name":"apply_patch",
            "description":"apply a patch"
        }],
        "routecodex_chat_extension":{
            "responses_request":{
                "metadata":{"trace_id":"sse-context-kept"}
            }
        }
    }))
    .expect("projection context");
    let provider = Box::pin(stream::iter(vec![
            Ok(br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_sse_custom","type":"message","role":"assistant","model":"claude-fable-5","content":[],"usage":{"input_tokens":10}}}

"#
            .to_vec().into()),
            Ok(br#"event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_apply_patch","name":"apply_patch"}}

"#
            .to_vec().into()),
            Ok(br#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"input\":\"*** Begin Patch\\n*** End Patch\"}"}}

"#
            .to_vec().into()),
            Ok(br#"event: content_block_stop
data: {"type":"content_block_stop","index":0}

"#
            .to_vec().into()),
            Ok(br#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":2}}

"#
            .to_vec().into()),
            Ok(br#"event: message_stop
data: {"type":"message_stop"}

"#
            .to_vec().into()),
        ]));

    let response =
        build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol_with_context(
            V3HubProviderWireProtocol::Anthropic,
            provider,
            &observation,
            &context,
        )
        .await
        .expect("Anthropic SSE projection must use request context");

    assert_eq!(response["metadata"]["trace_id"], "sse-context-kept");
    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["call_id"], "call_apply_patch");
    assert_eq!(response["output"][0]["name"], "apply_patch");
    assert_eq!(
        response["output"][0]["input"],
        "*** Begin Patch\n*** End Patch"
    );
}

#[tokio::test]
async fn anthropic_provider_sse_message_stop_closes_open_thinking_block_without_502() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_glmrelay\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"glm-5.2\",\"content\":[],\"usage\":{\"input_tokens\":210584,\"output_tokens\":0}}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Working on it\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"Visible answer\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":205404,\"cache_read_input_tokens\":203776,\"output_tokens\":28},\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n".to_vec().into()),
            Ok(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let response = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .expect("terminal Anthropic message_stop must preserve thinking alongside visible text");

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["type"], "reasoning");
    assert_eq!(response["output"][0]["summary"][0]["text"], "Working on it");
    let snapshot = observation.snapshot().expect("stream observation");
    assert_eq!(snapshot.response_status.as_deref(), Some("completed"));
    assert_eq!(snapshot.finish_reason.as_deref(), Some("end_turn"));
}

#[tokio::test]
async fn anthropic_provider_sse_preserves_empty_signed_thinking_without_502() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_empty_thinking\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"glm-5.2\",\"content\":[],\"usage\":{\"input_tokens\":9,\"output_tokens\":0}}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig-empty-thinking\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"Visible answer\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"input_tokens\":9,\"output_tokens\":4},\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n".to_vec().into()),
            Ok(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let response = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .expect("a signed empty Anthropic thinking block must remain representable");

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"][0]["type"], "reasoning");
    assert_eq!(response["output"][0]["summary"], json!([]));
    assert_eq!(
        response["output"][0]["encrypted_content"],
        "sig-empty-thinking"
    );
    assert_eq!(
        response["output"][0]["routecodex_chat_extension"]["anthropic_reasoning"]["thinking"],
        ""
    );
    assert_eq!(
        response["output"][1]["content"][0]["text"],
        "Visible answer"
    );
}

#[tokio::test]
async fn anthropic_provider_sse_rejects_thinking_text_alias() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_alias\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fable-5\",\"content\":[]}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"text\":\"alias text\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error
        .to_string()
        .contains("Anthropic codec malformed thinking"));
}

#[tokio::test]
async fn anthropic_provider_sse_rejects_thinking_delta_text_alias() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_delta_alias\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fable-5\",\"content\":[]}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"text\":\"alias text\"}}\n\n".to_vec().into()),
        ]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error
        .to_string()
        .contains("Anthropic thinking_delta requires thinking"));
}

#[tokio::test]
async fn anthropic_provider_sse_rejects_redacted_signature_alias() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_redacted_alias\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fable-5\",\"content\":[]}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"redacted_thinking\",\"signature\":\"alias data\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("Anthropic codec malformed data"));
}

#[tokio::test]
async fn anthropic_provider_sse_preserves_native_reasoning_with_extra_provider_fields() {
    for content_block in [
        r#"{"type":"thinking","thinking":"native","text":"alias"}"#,
        r#"{"type":"redacted_thinking","data":"native","signature":"alias"}"#,
    ] {
        let observation = V3RuntimeStreamObservation::default();
        let stream = format!(
                "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_dual\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-fable-5\",\"content\":[]}}}}\n\nevent: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{content_block}}}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\"}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
            );
        let business = "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"Visible answer\"}}\n\nevent: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n";
        let terminal = stream.find("event: message_delta").unwrap();
        let provider = Box::pin(stream::iter(vec![
            Ok(stream.as_bytes()[..terminal].to_vec().into()),
            Ok(business.as_bytes().to_vec().into()),
            Ok(stream.as_bytes()[terminal..].to_vec().into()),
        ]));
        let response = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
            V3HubProviderWireProtocol::Anthropic,
            provider,
            &observation,
        )
        .await
        .expect("representable reasoning with extra fields and visible text must not be rejected");
        assert_eq!(response["status"], "completed");
        let serialized = response["output"][0].to_string();
        assert!(
            serialized.contains("native") && serialized.contains("alias"),
            "{serialized}"
        );
    }
}

#[tokio::test]
async fn anthropic_provider_sse_message_stop_does_not_close_open_tool_block() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_tool_missing_stop\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"glm-5.2\",\"content\":[]}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"call_1\",\"name\":\"exec_command\",\"input\":{}}}\n\n".to_vec().into()),
            Ok(b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n\n".to_vec().into()),
            Ok(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".to_vec().into()),
        ]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error
        .to_string()
        .contains("content block 0 ended without content_block_stop"));
}

#[tokio::test]
async fn anthropic_provider_sse_eof_without_message_stop_fails_before_success() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_sse\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[]}}\n\n".to_vec().into()),
            Ok(b"event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n".to_vec().into()),
        ]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error
        .to_string()
        .contains("Anthropic provider event stream ended without message_stop"));
}

#[tokio::test]
async fn anthropic_provider_sse_raw_json_error_body_exposes_upstream_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"error\":{\"message\":\"Panic detected\",\"type\":\"new_api_panic\"}}\n\n"
            .to_vec()
            .into(),
    )]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::Anthropic,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("new_api_panic"));
    assert!(error.to_string().contains("Panic detected"));
}

#[tokio::test]
async fn openai_chat_provider_sse_raw_json_error_body_exposes_upstream_error() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![Ok(
        b"data: {\"error\":{\"message\":\"Panic detected\",\"type\":\"new_api_panic\"}}\n\n"
            .to_vec()
            .into(),
    )]));
    let error = build_v3_hub_resp_inbound_02_from_provider_stream_events_for_protocol(
        V3HubProviderWireProtocol::OpenAiChat,
        provider,
        &observation,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("new_api_panic"));
    assert!(error.to_string().contains("Panic detected"));
}

#[tokio::test]
async fn responses_provider_sse_materializes_created_tool_usage_without_silent_loss() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_scaffold\",\"model\":\"provider-model\",\"created_at\":123}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"exec_command\",\"arguments\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"call_id\":\"call_1\",\"delta\":\"{\\\"cmd\\\":\"}\n\n".to_vec().into()),
            Ok(b"event: response.function_call_arguments.done\ndata: {\"type\":\"response.function_call_arguments.done\",\"call_id\":\"call_1\",\"arguments\":\"{\\\"cmd\\\":\\\"pwd\\\"}\"}\n\n".to_vec().into()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"requires_action\",\"usage\":{\"input_tokens\":2,\"output_tokens\":3,\"total_tokens\":5}},\"required_action\":{\"type\":\"submit_tool_outputs\"}}\n\n".to_vec().into()),
            Ok(b"data: [DONE]\n\n".to_vec().into()),
        ]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap();

    assert_eq!(response["id"], "resp_scaffold");
    assert_eq!(response["model"], "provider-model");
    assert_eq!(response["created_at"], 123);
    assert_eq!(response["status"], "requires_action");
    assert_eq!(response["required_action"]["type"], "submit_tool_outputs");
    assert_eq!(response["usage"]["total_tokens"], 5);
    assert_eq!(response["output"][0]["call_id"], "call_1");
    assert_eq!(response["output"][0]["arguments"], "{\"cmd\":\"pwd\"}");
}

#[tokio::test]
async fn responses_provider_sse_reasoning_summary_events_materialize_without_provider_failure() {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_reasoning_summary\",\"model\":\"provider-model\",\"created_at\":123}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[]}}\n\n".to_vec().into()),
            Ok(b"event: response.reasoning_summary_part.added\ndata: {\"type\":\"response.reasoning_summary_part.added\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"part\":{\"type\":\"summary_text\",\"text\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"delta\":\"Need \"}\n\n".to_vec().into()),
            Ok(b"event: response.reasoning_summary_text.delta\ndata: {\"type\":\"response.reasoning_summary_text.delta\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"delta\":\"inspect\"}\n\n".to_vec().into()),
            Ok(b"event: response.reasoning_summary_text.done\ndata: {\"type\":\"response.reasoning_summary_text.done\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"text\":\"Need inspect\"}\n\n".to_vec().into()),
            Ok(b"event: response.reasoning_summary_part.done\ndata: {\"type\":\"response.reasoning_summary_part.done\",\"output_index\":0,\"item_id\":\"rs_1\",\"summary_index\":0,\"part\":{\"type\":\"summary_text\",\"text\":\"Need inspect\"}}\n\n".to_vec().into()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":3,\"total_tokens\":5}}}\n\n".to_vec().into()),
            Ok(b"data: [DONE]\n\n".to_vec().into()),
        ]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap();

    assert_eq!(response["id"], "resp_reasoning_summary");
    assert_eq!(response["status"], "completed");
    assert_eq!(response["usage"]["total_tokens"], 5);
    assert_eq!(response["output"][0]["id"], "rs_1");
    assert_eq!(response["output"][0]["type"], "reasoning");
    assert_eq!(
        response["output"][0]["summary"][0],
        json!({"type":"summary_text","text":"Need inspect"})
    );
}

#[tokio::test]
async fn responses_provider_sse_custom_tool_call_input_events_materialize_without_provider_failure()
{
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_custom_tool_call_input\",\"model\":\"provider-model\",\"created_at\":123}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"custom_tool_call\",\"call_id\":\"call_ctc\",\"name\":\"exec_command\",\"input\":\"\"}}\n\n".to_vec().into()),
            Ok(b"event: response.custom_tool_call_input.delta\ndata: {\"type\":\"response.custom_tool_call_input.delta\",\"output_index\":0,\"item_id\":\"ctc_1\",\"delta\":\"{\\\"cmd\\\":\\\"\"}\n\n".to_vec().into()),
            Ok(b"event: response.custom_tool_call_input.delta\ndata: {\"type\":\"response.custom_tool_call_input.delta\",\"output_index\":0,\"item_id\":\"ctc_1\",\"delta\":\"pwd\\\"}\"}\n\n".to_vec().into()),
            Ok(b"event: response.custom_tool_call_input.done\ndata: {\"type\":\"response.custom_tool_call_input.done\",\"output_index\":0,\"item_id\":\"ctc_1\",\"input\":\"{\\\"cmd\\\":\\\"pwd\\\"}\"}\n\n".to_vec().into()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":2,\"output_tokens\":3,\"total_tokens\":5}}}\n\n".to_vec().into()),
            Ok(b"data: [DONE]\n\n".to_vec().into()),
        ]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap();

    assert_eq!(response["id"], "resp_custom_tool_call_input");
    assert_eq!(response["status"], "completed");
    assert_eq!(response["usage"]["total_tokens"], 5);
    assert_eq!(response["output"][0]["type"], "custom_tool_call");
    assert_eq!(response["output"][0]["call_id"], "call_ctc");
    assert_eq!(response["output"][0]["input"], "{\"cmd\":\"pwd\"}");
}

#[tokio::test]
async fn responses_provider_sse_merges_stream_output_items_into_terminal_output_without_silent_loss(
) {
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_tool_search_merge\",\"model\":\"provider-model\",\"created_at\":123}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Searching\"}]}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":1,\"item\":{\"id\":\"tsc_1\",\"type\":\"tool_search_call\",\"call_id\":\"call_search\",\"execution\":\"client\",\"status\":\"completed\",\"arguments\":{\"query\":\"computer use control local Mac apps screenshot click type\",\"limit\":5}}}\n\n".to_vec().into()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_tool_search_merge\",\"status\":\"completed\",\"output\":[{\"id\":\"rs_1\",\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"Searching\"}]}],\"usage\":{\"input_tokens\":2,\"output_tokens\":214,\"total_tokens\":216}}}\n\n".to_vec().into()),
            Ok(b"data: [DONE]\n\n".to_vec().into()),
        ]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap();

    assert_eq!(response["status"], "completed");
    assert_eq!(response["usage"]["output_tokens"], 214);
    assert_eq!(response["output"].as_array().unwrap().len(), 2);
    assert_eq!(response["output"][0]["type"], "reasoning");
    assert_eq!(response["output"][1]["type"], "tool_search_call");
    assert_eq!(response["output"][1]["call_id"], "call_search");
    assert_eq!(
        response["output"][1]["arguments"]["query"],
        "computer use control local Mac apps screenshot click type"
    );
}

#[tokio::test]
async fn responses_provider_sse_stream_output_without_identity_does_not_overwrite_terminal_output()
{
    let observation = V3RuntimeStreamObservation::default();
    let provider = Box::pin(stream::iter(vec![
            Ok(b"event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_no_identity_merge\",\"model\":\"provider-model\",\"created_at\":123}}\n\n".to_vec().into()),
            Ok(b"event: response.output_item.done\ndata: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"stream text\"}]}}\n\n".to_vec().into()),
            Ok(b"event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_no_identity_merge\",\"status\":\"completed\",\"output\":[{\"type\":\"reasoning\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"terminal reasoning\"}]}],\"usage\":{\"input_tokens\":2,\"output_tokens\":4,\"total_tokens\":6}}}\n\n".to_vec().into()),
            Ok(b"data: [DONE]\n\n".to_vec().into()),
        ]));
    let response =
        build_v3_hub_resp_inbound_02_from_responses_provider_stream_events(provider, &observation)
            .await
            .unwrap();

    assert_eq!(response["status"], "completed");
    assert_eq!(response["output"].as_array().unwrap().len(), 2);
    assert_eq!(response["output"][0]["type"], "message");
    assert_eq!(response["output"][1]["type"], "reasoning");
    assert_eq!(
        response["output"][1]["summary"][0]["text"],
        "terminal reasoning"
    );
}

#[tokio::test]
async fn anthropic_split_text_around_tool_use_emits_output_text_deltas_for_all_message_items() {
    let raw = br#"event: message_start
data: {"type":"message_start","message":{"id":"msg_split","type":"message","role":"assistant","model":"minimax-m4","content":[],"stop_reason":null,"usage":{"input_tokens":10,"output_tokens":0}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"\u6211\u5c06\u68c0"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: content_block_start
data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"call_read_1","name":"read_file","input":{}}}

event: content_block_delta
data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"/tmp/demo.txt\"}"}}

event: content_block_stop
data: {"type":"content_block_stop","index":1}

event: content_block_start
data: {"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"\u67e5 /tmp/demo.txt \u8fd9\u4e2a\u6587\u4ef6\u7684\u5185\u5bb9\u3002\n\n"}}

event: content_block_stop
data: {"type":"content_block_stop","index":2}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":42}}

event: message_stop
data: {"type":"message_stop"}

"#;
    let response = materialize_v3_provider_sse_as_canonical_response(
        V3HubProviderWireProtocol::Anthropic,
        Box::pin(stream::iter(vec![Ok(raw.to_vec().into())])),
    )
    .await
    .expect("split text + tool_use + text Anthropic stream must materialize");
    let projected = collect_projected_sse(
        build_v3_server_resp_outbound_06_sse_transport_frames_from_resp05(response),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()
    .expect("Responses SSE projection must succeed");

    let events: Vec<Value> = projected
        .join("")
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .filter_map(|data| serde_json::from_str::<Value>(data).ok())
        .collect();

    let deltas: Vec<(u64, String)> = events
        .iter()
        .filter(|event| event["type"] == "response.output_text.delta")
        .map(|event| {
            (
                event["output_index"].as_u64().expect("output_index"),
                event["delta"].as_str().expect("delta").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        deltas,
        vec![
            (0, "我将检".to_owned()),
            (2, "查 /tmp/demo.txt 这个文件的内容。\n\n".to_owned()),
        ],
        "expected output_text.delta for both message items: {events:?}"
    );
    let combined: String = deltas.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(combined, "我将检查 /tmp/demo.txt 这个文件的内容。\n\n");

    for expected_index in [0u64, 2u64] {
        let pos = |event_type: &str| {
            events
                .iter()
                .position(|event| {
                    event["type"] == event_type
                        && event["output_index"].as_u64() == Some(expected_index)
                })
                .unwrap_or_else(|| {
                    panic!("missing {event_type} for output_index={expected_index}: {events:?}")
                })
        };
        let added = pos("response.output_item.added");
        let part_added = pos("response.content_part.added");
        let delta = pos("response.output_text.delta");
        let text_done = pos("response.output_text.done");
        let part_done = pos("response.content_part.done");
        let item_done = pos("response.output_item.done");
        assert!(
            added < part_added
                && part_added < delta
                && delta < text_done
                && text_done < part_done
                && part_done < item_done,
            "unexpected event ordering for output_index={expected_index}: {events:?}"
        );
    }

    let completed = events
        .iter()
        .find(|event| event["type"] == "response.completed")
        .expect("response.completed");
    let output = completed["response"]["output"]
        .as_array()
        .expect("completed output array");
    assert_eq!(output.len(), 3);
    assert_eq!(output[0]["type"], "message");
    assert_eq!(output[0]["content"][0]["text"], "我将检");
    assert_eq!(output[1]["type"], "function_call");
    assert_eq!(output[1]["name"], "read_file");
    assert_eq!(output[2]["type"], "message");
    assert_eq!(
        output[2]["content"][0]["text"],
        "查 /tmp/demo.txt 这个文件的内容。\n\n"
    );
}

#[test]
fn responses_client_message_part_progress_table_covers_all_combinations() {
    for (is_output_text, has_non_empty_text, expected) in [
        (
            true,
            true,
            V3ResponsesClientMessagePartProgressAction::EmitTextDeltaAndDone,
        ),
        (
            true,
            false,
            V3ResponsesClientMessagePartProgressAction::EmitEmptyTextPartDone,
        ),
        (
            false,
            false,
            V3ResponsesClientMessagePartProgressAction::SkipPart,
        ),
        (
            false,
            true,
            V3ResponsesClientMessagePartProgressAction::SkipPart,
        ),
    ] {
        assert_eq!(
            resolve_v3_responses_client_message_part_progress_action(
                is_output_text,
                has_non_empty_text
            ),
            expected,
            "mismatch for is_output_text={is_output_text} has_non_empty_text={has_non_empty_text}"
        );
    }
}
