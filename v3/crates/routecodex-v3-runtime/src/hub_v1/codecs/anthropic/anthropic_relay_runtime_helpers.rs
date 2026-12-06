#[derive(Debug)]
pub enum V3AnthropicRelayClientBody {
    Json,
    Sse(crate::nodes::V3CommittedClientSseStream),
}

impl V3AnthropicRelayClientBody {
    pub fn is_sse(&self) -> bool {
        matches!(self, Self::Sse(_))
    }
}

#[derive(Debug)]
pub struct V3AnthropicRelayRuntimeOutput {
    pub terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub status: u16,
    pub client_response: Value,
    pub client_body: V3AnthropicRelayClientBody,
    pub node_trace: Vec<&'static str>,
    pub error_chain: Option<Vec<&'static str>>,
    pub observability: Option<V3RuntimeObservability>,
    pub provider_failure_attempts: Vec<V3RuntimeProviderFailureObservation>,
    pub diagnostic_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub diagnostic_cause: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub stream_observation: Option<V3RuntimeStreamObservation>,
    pub provider_snapshots: Option<V3RelayProviderSnapshots>,
}

impl V3AnthropicRelayRuntimeOutput {
    pub fn into_v3_resp_15_client_payload(self) -> crate::nodes::V3Resp15ClientPayload {
        let content_type = if self.client_body.is_sse() {
            "text/event-stream"
        } else {
            "application/json"
        };
        let body = match self.client_body {
            V3AnthropicRelayClientBody::Json => {
                crate::nodes::V3ClientBody::Json(self.client_response)
            }
            V3AnthropicRelayClientBody::Sse(stream) => {
                crate::nodes::V3ClientBody::CommittedSse(stream)
            }
        };
        crate::nodes::V3Resp15ClientPayload {
            status: self.status,
            headers: BTreeMap::from([("content-type".to_string(), content_type.to_string())]),
            body,
        }
    }
}

pub fn project_v3_anthropic_client_sse_stream(
    client_response: Value,
) -> Result<crate::nodes::V3CommittedClientSseStream, String> {
    project_v3_anthropic_client_sse_stream_with_budget(
        client_response,
        crate::nodes::V3AttemptBudget::process_default(),
    )
    .map(|(_, stream)| stream)
    .map_err(|error| error.to_string())
}

pub(crate) fn project_v3_anthropic_client_sse_stream_with_budget(
    client_response: Value,
    budget: crate::nodes::V3AttemptBudget,
) -> Result<(Value, crate::nodes::V3CommittedClientSseStream), V3RelayCoreError> {
    crate::operation_runner::response::ResponseStage::Frame.run(
        client_response,
        move |client_response| {
            let stream = frame_v3_anthropic_client_sse(&client_response, budget)
                .map_err(V3RelayCoreError::ResponseGovernance)?;
            Ok((client_response, stream))
        },
        |reason| {
            V3RelayCoreError::ResponseGovernance(V3HubRelayResponseError::ClientFrameFailed {
                reason,
            })
        },
    )
}

fn frame_v3_anthropic_client_sse(
    client_response: &Value,
    budget: crate::nodes::V3AttemptBudget,
) -> Result<crate::nodes::V3CommittedClientSseStream, V3HubRelayResponseError> {
    let frame_error = |reason: &str| V3HubRelayResponseError::ClientFrameFailed {
        reason: reason.to_string(),
    };
    let store_error = |error| V3HubRelayResponseError::ClientFrameStoreFailed { error };
    let events = client_response
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| frame_error("typed V3 Anthropic Relay SSE projection is missing events"))?;
    let terminal_is_valid = events.last().is_some_and(|event| {
        event.get("event").and_then(Value::as_str) == Some("message_stop")
            && v3_anthropic_relay_sse_event_semantic(event)
                .get("type")
                .and_then(Value::as_str)
                == Some("message_stop")
    });
    if !terminal_is_valid {
        return Err(frame_error(
            "typed V3 Anthropic Relay SSE projection is missing the final message_stop terminal",
        ));
    }
    let mut committed =
        crate::nodes::V3CommittedClientSseBuilder::with_budget(budget).map_err(store_error)?;
    for event in events {
        committed
            .push(
                build_v3_anthropic_client_sse_event_chunk(event)
                    .map_err(|reason| V3HubRelayResponseError::ClientFrameFailed { reason })?,
            )
            .map_err(store_error)?;
        if event.get("event").and_then(Value::as_str) == Some("message_stop") {
            committed
                .mark_last_frame_as_terminal()
                .map_err(store_error)?;
        }
    }
    committed
        .seal_after_validated_terminal()
        .map_err(store_error)
}

fn build_v3_anthropic_client_sse_event_chunk(event: &Value) -> Result<Vec<u8>, String> {
    let (Some(name), Some(data)) = (
        event.get("event").and_then(Value::as_str),
        event.get("data"),
    ) else {
        return Err("typed V3 Anthropic Relay SSE event is missing event or data".to_string());
    };
    let decoded = build_v3_sse_transport_in_02_from_fields(vec![
        SseField::Named {
            name: "event".to_string(),
            value: name.to_string(),
        },
        SseField::Named {
            name: "data".to_string(),
            value: data.to_string(),
        },
    ])
    .map_err(|error| error.to_string())?;
    let validated = build_v3_sse_transport_in_03_from_v3_sse_transport_in_02(decoded)
        .map_err(|error| error.to_string())?;
    Ok(build_v3_sse_transport_out_04_from_v3_sse_transport_in_03(&validated).into_bytes())
}

pub fn project_v3_anthropic_relay_runtime_failure(
    error: V3AnthropicRelayRuntimeError,
) -> V3AnthropicRelayRuntimeOutput {
    project_v3_anthropic_relay_runtime_failure_with_trace(error, Vec::new())
}

/// Request-local client-projection boundary failure.
///
/// A successful provider business response reached the Anthropic client
/// projector, but the model-generated tool arguments cannot be represented as
/// Anthropic `tool_use.input` (malformed string, missing, or non-object). The
/// provider/model content is not a provider failure: the runtime must terminate
/// only the affected client request, keep the typed original value and cause,
/// and never mutate shared provider health. The typed codec variant is the sole
/// signal; no error-string matching is used.
pub(crate) fn is_v3_anthropic_request_local_projection_failure(
    error: &V3AnthropicRelayRuntimeError,
) -> bool {
    matches!(
        error,
        V3AnthropicRelayRuntimeError::Codec(
            V3AnthropicCodecError::UnrepresentableToolArguments { .. }
        )
    )
}

pub(crate) fn project_v3_anthropic_relay_runtime_failure_with_trace(
    error: V3AnthropicRelayRuntimeError,
    trace: Vec<&'static str>,
) -> V3AnthropicRelayRuntimeOutput {
    let request_payload_invalid = matches!(
        &error,
        V3AnthropicRelayRuntimeError::ProviderCompat(error)
            if error.classification() == V3ProviderCompatErrorClassification::RequestPayloadInvalid
    );
    let provider_pool_exhausted = matches!(
        &error,
        V3AnthropicRelayRuntimeError::ProviderPoolExhausted { .. }
    );
    let request_local_projection_failure = is_v3_anthropic_request_local_projection_failure(&error);
    let internal_status = match &error {
        V3AnthropicRelayRuntimeError::ExecutionControlRequest(_) => Some(598),
        V3AnthropicRelayRuntimeError::ExecutionControlResponse(_) => Some(599),
        _ if request_local_projection_failure => Some(599),
        _ => None,
    };
    let source = match error {
        V3AnthropicRelayRuntimeError::ProviderPoolExhausted {
            attempted_candidates,
        } => provider_pool_exhausted_source(
            "V3Target10ConcreteProviderSelected",
            &attempted_candidates,
        ),
        V3AnthropicRelayRuntimeError::ProviderCompat(error) => match error.classification() {
            V3ProviderCompatErrorClassification::PayloadBoundaryViolation => {
                super::provider_compat_boundary_source("ProviderRespCompat02ProviderCompat", &error)
            }
            V3ProviderCompatErrorClassification::RequestPayloadInvalid => {
                super::provider_request_payload_source("ProviderReqCompat06ProviderCompat", &error)
            }
            V3ProviderCompatErrorClassification::Other => crate::shared_parts::direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3HubRuntime",
                "anthropic_relay_runtime_error",
                error.to_string(),
            ),
        },
        V3AnthropicRelayRuntimeError::ExecutionControlRequest(message) => {
            crate::shared_parts::direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ProviderReqOutbound09TransportRequest",
                "anthropic_relay_request_execution_control_error",
                message,
            )
        }
        V3AnthropicRelayRuntimeError::ExecutionControlResponse(message) => {
            crate::shared_parts::direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ServerRespOutbound06ClientFrame",
                "anthropic_relay_response_execution_control_error",
                message,
            )
        }
        V3AnthropicRelayRuntimeError::Codec(
            V3AnthropicCodecError::UnrepresentableToolArguments { arguments, reason },
        ) => crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ServerRespOutbound06ClientFrame",
            "anthropic_unrepresentable_tool_arguments",
            format!(
                "Anthropic client projection cannot represent provider tool arguments: {reason}; \
                 original_arguments={}",
                match arguments {
                    Some(value) => value.to_string(),
                    None => "<absent>".to_string(),
                }
            ),
        ),
        error => crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3HubRuntime",
            "anthropic_relay_runtime_error",
            error.to_string(),
        ),
    };
    let status = internal_status.unwrap_or(if request_payload_invalid { 400 } else { 500 });
    let (projected, trace) = match source {
        Ok(source) => crate::hub_v1::error_output(source, status, "none", trace),
        Err(fault) => (Err(fault), trace),
    };
    let mut output = error_output_from_projection(projected, trace);
    // Both terminals carry no client payload: the provider pool is exhausted, or
    // a successful business response cannot be represented in the client
    // protocol. Either way the client observes a true transport break, and the
    // typed cause stays in the Error chain instead of a fabricated error body.
    if provider_pool_exhausted || request_local_projection_failure {
        output.terminal_disposition =
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse);
    }
    output
}

fn provider_http_failure(status: u16, body: &[u8], _provider_id: &str) -> V3RelayProviderFailure {
    V3RelayProviderFailure {
        status,
        provider_status: Some(status),
        provider_body_read_failure: None,
        client_response: project_v3_responses_error_as_anthropic_error(body),
        source_stage: "V3ProviderReqOutbound09TransportRequest",
        attempt_source: None,
        terminal_projection: None,
        terminal_disposition: None,
        error_operator_fault: None,
        failed_attempt_evidence: None,
        error_type_fn: extract_error_type_style,
        error_message_fn: extract_message_type_style,
    }
}

fn provider_request_failure(
    source_stage: &'static str,
    error_type: &'static str,
    error: impl std::fmt::Display,
) -> V3RelayProviderFailure {
    V3RelayProviderFailure {
        status: 502,
        // Request-construction failure: no upstream HTTP response exists.
        provider_status: None,
        provider_body_read_failure: None,
        client_response: json!({"type":"error","error":{"type":error_type,"message":error.to_string()}}),
        source_stage,
        attempt_source: None,
        terminal_projection: None,
        terminal_disposition: None,
        error_operator_fault: None,
        failed_attempt_evidence: None,
        error_type_fn: extract_error_type_style,
        error_message_fn: extract_message_type_style,
    }
}

fn provider_runtime_failure(error: V3ProviderError, provider_id: &str) -> V3RelayProviderFailure {
    if let V3ProviderError::InternalTransport { lane, .. } = &error {
        let source_stage = match lane {
            routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request => {
                "V3ProviderReqOutbound09TransportRequest"
            }
            routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Response => {
                "V3ProviderRespInbound01Raw"
            }
        };
        let fallback_message = error.to_string();
        let source = crate::hooks::build_v3_provider_error_source(source_stage, error);
        let (status, message, terminal_projection, error_operator_fault) =
            match source.and_then(|source| {
                crate::provider_failure_runtime_policy::project_v3_relay_error_source(
                    source,
                    V3ErrorActionScope::None,
                    0,
                    None,
                )
            }) {
                Ok(projected) => (
                    projected.status,
                    projected.error_detail.clone(),
                    Some(projected),
                    None,
                ),
                Err(fault) => (599, fallback_message, None, Some(fault)),
            };
        return V3RelayProviderFailure {
            status,
            // Internal transport handoff failure: no upstream HTTP response exists.
            provider_status: None,
            provider_body_read_failure: None,
            client_response: json!({
                "type": "error",
                "error": {
                    "type": "provider_internal_transport_error",
                    "message": message
                }
            }),
            source_stage,
            attempt_source: None,
            terminal_projection,
            terminal_disposition: None,
            error_operator_fault,
            failed_attempt_evidence: None,
            error_type_fn: extract_error_type_style,
            error_message_fn: extract_message_type_style,
        };
    }
    let (terminal_projection, error_operator_fault) =
        if matches!(&error, V3ProviderError::ClientDisconnect { .. }) {
            match project_v3_client_disconnect(
                provider_id,
                provider_runtime_failure_stage(&error),
                error.to_string(),
            ) {
                Ok(projected) => (Some(projected), None),
                Err(fault) => (None, Some(fault)),
            }
        } else {
            (None, None)
        };
    let error_type = match &error {
        V3ProviderError::Transport { reason, .. }
            if routecodex_v3_error::is_v3_provider_response_header_timeout_reason(reason) =>
        {
            routecodex_v3_error::V3_TRANSIENT_TRANSPORT_HANG_CODE
        }
        _ => "provider_error",
    };
    V3RelayProviderFailure {
        status: if terminal_projection.is_some() {
            499
        } else {
            502
        },
        // Only a real upstream HTTP status may be recorded here.
        provider_status: match &error {
            V3ProviderError::HttpStatus { response } => Some(response.status),
            _ => None,
        },
        provider_body_read_failure: match &error {
            V3ProviderError::ResponseBodyUnreadable { reason, .. } => Some(reason.clone()),
            _ => None,
        },
        client_response: json!({"type":"error","error":{"type":error_type,"message":error.to_string()}}),
        source_stage: provider_runtime_failure_stage(&error),
        attempt_source: None,
        terminal_projection,
        terminal_disposition: None,
        error_operator_fault,
        failed_attempt_evidence: None,
        error_type_fn: extract_error_type_style,
        error_message_fn: extract_message_type_style,
    }
}

fn provider_failure_output(
    failure: V3RelayProviderFailure,
    mut trace: Vec<&'static str>,
    provider_failure_attempts: Vec<V3RuntimeProviderFailureObservation>,
) -> V3AnthropicRelayRuntimeOutput {
    if let Some(fault) = failure.error_operator_fault {
        let terminal_disposition =
            crate::provider_failure_runtime_policy::sdk_fault_terminal_evidence(
                failure.terminal_disposition,
                None,
            );
        return V3AnthropicRelayRuntimeOutput {
            status: 599,
            terminal_disposition: Some(terminal_disposition),
            client_response: Value::Null,
            client_body: V3AnthropicRelayClientBody::Json,
            node_trace: trace,
            error_chain: None,
            observability: None,
            provider_failure_attempts,
            diagnostic_source: Some(*fault.policy_failure),
            diagnostic_cause: fault.original_source.map(|s| *s),
            stream_observation: None,
            provider_snapshots: None,
        };
    }
    let projected = failure
        .terminal_projection
        .expect("terminal Anthropic provider failure must carry typed Error06 projection");
    trace.push("V3Error06ClientProjected");
    V3AnthropicRelayRuntimeOutput {
        status: projected.status,
        terminal_disposition: failure.terminal_disposition,
        client_response: projected.body,
        client_body: V3AnthropicRelayClientBody::Json,
        node_trace: trace,
        error_chain: Some(projected.chain.to_vec()),
        observability: None,
        provider_failure_attempts,
        diagnostic_source: Some(projected.diagnostic_source),
        diagnostic_cause: None,
        stream_observation: None,
        provider_snapshots: None,
    }
}

fn error_output_from_projection(
    projected: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
    >,
    trace: Vec<&'static str>,
) -> V3AnthropicRelayRuntimeOutput {
    let projected = match projected {
        Ok(projected) => projected,
        Err(fault) => {
            return V3AnthropicRelayRuntimeOutput {
                status: 599,
                terminal_disposition: Some(
                    routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                ),
                client_response: Value::Null,
                client_body: V3AnthropicRelayClientBody::Json,
                node_trace: trace,
                error_chain: None,
                observability: None,
                provider_failure_attempts: Vec::new(),
                diagnostic_source: Some(*fault.policy_failure),
                diagnostic_cause: fault.original_source.map(|s| *s),
                stream_observation: None,
                provider_snapshots: None,
            }
        }
    };
    V3AnthropicRelayRuntimeOutput {
        status: projected.status,
        terminal_disposition: None,
        client_response: projected.body,
        client_body: V3AnthropicRelayClientBody::Json,
        node_trace: trace,
        error_chain: Some(projected.chain.to_vec()),
        observability: None,
        provider_failure_attempts: Vec::new(),
        diagnostic_source: Some(projected.diagnostic_source),
        diagnostic_cause: None,
        stream_observation: None,
        provider_snapshots: None,
    }
}

/// Anthropic client 响应 usage 归一化提取：JSON 路径 client_response 是 message
/// 形状（顶层 `usage`）；SSE 路径 client_response 是 events 数组，usage 在
/// `message_start.data.message.usage` / `message_delta.data.usage`（SSE 事件
/// 采用 `{"event","data"}` 信封，data 内才是协议语义对象）。只读业务响应投影，
/// 写入 typed observability。
fn extract_v3_anthropic_relay_usage_summary(
    client_response: &Value,
) -> Option<V3RuntimeUsageSummary> {
    if let Some(summary) = extract_v3_runtime_usage_summary(client_response) {
        return Some(summary);
    }
    let events = client_response.get("events")?.as_array()?;
    for event in events {
        let semantic = v3_anthropic_relay_sse_event_semantic(event);
        if let Some(summary) = event
            .get("message")
            .and_then(extract_v3_runtime_usage_summary)
        {
            return Some(summary);
        }
        if let Some(summary) = semantic
            .get("message")
            .and_then(extract_v3_runtime_usage_summary)
            .or_else(|| extract_v3_runtime_usage_summary(semantic))
        {
            return Some(summary);
        }
    }
    None
}

#[cfg(test)]
mod anthropic_client_sse_projection_tests {
    use super::*;
    use routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS;

    #[tokio::test]
    async fn closeout_replay_uses_selected_provider_wire_protocol() {
        let chunks = vec![br#"event: response.output_text.delta
data: {"type":"response.output_text.delta","response_id":"resp_partial","delta":"partial"}

"#
        .to_vec()];
        let error = V3AnthropicRelayRuntimeError::ProviderCompat(V3ProviderCompatError::other(
            "response",
            "compat:passthrough".to_string(),
            "provider response event stream ended before response.completed".to_string(),
        ));

        let responses_failure = anthropic_provider_stream_failure_from_closeout_error(
            &error,
            chunks.clone(),
            "req-provider-wire",
            "flaky",
            V3HubProviderWireProtocol::Responses,
        )
        .await
        .expect("Responses wire closeout must be replayed as a provider failure");
        let anthropic_failure = anthropic_provider_stream_failure_from_closeout_error(
            &error,
            chunks,
            "req-provider-wire",
            "flaky",
            V3HubProviderWireProtocol::Anthropic,
        )
        .await
        .expect("Anthropic wire closeout must also be replayed as a provider failure");

        let responses_message = responses_failure.client_response["error"]["message"]
            .as_str()
            .unwrap();
        let anthropic_message = anthropic_failure.client_response["error"]["message"]
            .as_str()
            .unwrap();
        assert!(
            responses_message.contains("response.completed"),
            "Responses closeout must retain Responses failure semantics: {responses_message}"
        );
        assert_ne!(
            responses_message, anthropic_message,
            "provider wire protocol must remain bound through closeout failure replay"
        );
    }

    #[test]
    fn anthropic_header_wait_timeout_keeps_health_neutral_hang_code() {
        let reason = format!(
            "{} {}",
            routecodex_v3_error::V3_PROVIDER_RESPONSE_HEADER_TIMEOUT_REASON_PREFIX,
            "after 120000ms"
        );
        let failure = provider_runtime_failure(
            V3ProviderError::Transport {
                request_id: "req-header-timeout".to_string(),
                provider_id: "provider-1".to_string(),
                reason,
            },
            "provider-1",
        );

        assert_eq!(
            crate::hub_v1::relay_runtime_shared::failure_error_type(&failure).as_deref(),
            Some(routecodex_v3_error::V3_TRANSIENT_TRANSPORT_HANG_CODE)
        );
    }

    #[test]
    fn provider_pool_exhaustion_projects_compact_network_error() {
        let output = project_v3_anthropic_relay_runtime_failure(
            V3AnthropicRelayRuntimeError::ProviderPoolExhausted {
                attempted_candidates: vec![
                    "provider-a:key-a:model-a:availability(cooldown)".to_string()
                ],
            },
        );

        assert_eq!(output.status, 502);
        assert_eq!(
            output.client_response,
            json!({"error":{"code":"network_error","message":"network error"}})
        );
        assert_eq!(
            output.error_chain.as_deref(),
            Some(V3_ERROR_CHAIN_NODE_IDS.as_slice())
        );
        assert!(!output.client_response.to_string().contains("provider-a"));
        assert!(!output
            .client_response
            .to_string()
            .contains("selected_target_exhausted"));
    }

    #[test]
    fn invalid_client_sse_event_is_rejected_before_stream_creation() {
        let error = match project_v3_anthropic_client_sse_stream(json!({
            "events": [
                {"event": "message_delta"},
                {
                    "event": "message_stop",
                    "data": {"type": "message_stop"}
                }
            ]
        })) {
            Ok(_) => panic!("invalid Anthropic event must fail before client stream creation"),
            Err(error) => error,
        };
        assert!(error.contains("missing event or data"), "{error}");
    }

    #[test]
    fn valid_client_sse_events_create_only_success_frames() {
        let stream = project_v3_anthropic_client_sse_stream(json!({
            "events": [{
                "event": "message_stop",
                "data": {"type": "message_stop"}
            }]
        }))
        .expect("valid Anthropic event must build");
        let _ = stream;
    }
}

/// Anthropic client 响应 finish_reason 归一化提取：JSON 路径 client_response 是
/// message 形状（顶层 `stop_reason`）；SSE 路径是 events 数组，终态在
/// `message_delta.data.delta.stop_reason`（SSE 事件采用 `{"event","data"}`
/// 信封，data 内才是协议语义对象）。只读业务响应投影，写入 typed observability。
fn extract_v3_anthropic_relay_finish_reason(client_response: &Value) -> Option<String> {
    let events = client_response.get("events")?.as_array()?;
    for event in events {
        let semantic = v3_anthropic_relay_sse_event_semantic(event);
        let candidate = event
            .get("delta")
            .or_else(|| semantic.get("delta"))
            .and_then(|delta| delta.get("stop_reason"))
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty());
        if let Some(finish_reason) = candidate {
            return Some(finish_reason.to_string());
        }
    }
    None
}

/// SSE 事件信封 `{"event": "...", "data": {...}}` 解包：data 存在且为对象时
/// 返回 data，否则原样返回（兼容无信封的裸事件对象 / JSON 路径 message 形状）。
fn v3_anthropic_relay_sse_event_semantic(event: &Value) -> &Value {
    event
        .get("data")
        .filter(|data| data.is_object())
        .unwrap_or(event)
}

impl V3AnthropicRelayClientHeader {
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
        }
    }

    pub fn is_provider_protocol_header_name(name: &str) -> bool {
        is_v3_anthropic_provider_request_header_name(name)
    }

    pub fn provider_protocol(name: impl Into<String>, value: impl Into<String>) -> Option<Self> {
        build_v3_anthropic_provider_request_header(name, value).map(|header| Self {
            name: header.name().to_string(),
            value: header.value().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_internal_transport_preserves_both_source_lanes() {
        let request_error = V3ProviderError::InternalTransport {
            request_id: "req-internal-request".to_string(),
            provider_id: "provider-a".to_string(),
            lane: routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Request,
            reason: "admission lease mismatch".to_string(),
        };
        let expected_request_message = request_error.to_string();
        let failure = provider_runtime_failure(request_error, "provider-a");
        let projected = failure
            .terminal_projection
            .as_ref()
            .expect("InternalTransport must execute the real SDK projection");

        assert_eq!(
            failure.source_stage,
            "V3ProviderReqOutbound09TransportRequest"
        );
        assert_eq!(failure.status, 598);
        assert_eq!(projected.status, 598);
        assert_eq!(
            projected.chain,
            routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS
        );
        assert_eq!(
            projected.diagnostic_source.source_kind,
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure
        );
        assert_eq!(
            projected.diagnostic_source.source_stage,
            "V3Transport13ResponsesHttpRequest"
        );
        assert_eq!(
            projected.diagnostic_source.code,
            "provider_internal_transport_error"
        );
        assert_eq!(
            projected.diagnostic_source.message,
            expected_request_message
        );
        assert_eq!(
            failure.client_response["error"]["message"],
            projected.error_detail
        );
        assert!(failure.error_operator_fault.is_none());

        let response_error = V3ProviderError::InternalTransport {
            request_id: "req-internal-response".to_string(),
            provider_id: "provider-a".to_string(),
            lane: routecodex_v3_provider_responses::V3ProviderInternalTransportLane::Response,
            reason: "provider frame sequence mismatch".to_string(),
        };
        let expected_response_message = response_error.to_string();
        let response_failure = provider_runtime_failure(response_error, "provider-a");
        let response_projected = response_failure
            .terminal_projection
            .as_ref()
            .expect("InternalTransport response lane must execute the real SDK projection");

        assert_eq!(response_failure.source_stage, "V3ProviderRespInbound01Raw");
        assert_eq!(response_failure.status, 599);
        assert_eq!(response_projected.status, 599);
        assert_eq!(
            response_projected.chain,
            routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS
        );
        assert_eq!(
            response_projected.diagnostic_source.source_stage,
            "V3ProviderResp14Raw"
        );
        assert_eq!(
            response_projected.diagnostic_source.message,
            expected_response_message
        );
    }

    #[test]
    fn relay_error_operator_fault_projects_internal_599_without_client_error() {
        let source = routecodex_v3_error::build_v3_error_01_source_raised(
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
            "V3Error06ClientProjected",
            "relay_error_projection_nonterminal",
            "Error06 SDK completed without a terminal client projection",
        );
        let attempts = vec![
            V3RuntimeProviderFailureObservation {
                provider_id: "provider-a".to_string(),
                status: 502,
                message: "attempt-a".to_string(),
                ..Default::default()
            },
            V3RuntimeProviderFailureObservation {
                provider_id: "provider-b".to_string(),
                status: 503,
                message: "attempt-b".to_string(),
                ..Default::default()
            },
        ];
        let witness = routecodex_v3_error::V3ExternalHttpWitness::new(
            429,
            vec![("retry-after".to_string(), b"1".to_vec())],
            br#"{"type":"error","error":{"type":"rate_limit_error"}}"#.to_vec(),
        );
        let cases = [
            None,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(witness)),
        ];

        for terminal_disposition in cases {
            let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
                source.clone(),
                Ok(None),
            )
            .expect_err("Ok(None) must produce a typed operator fault");
            let diagnostic_source = (*fault.policy_failure).clone();
            let diagnostic_cause = fault
                .original_source
                .clone()
                .map(|s| *s)
                .expect("the real source must remain the fault cause");
            let expected_terminal_disposition = Some(match terminal_disposition.clone() {
                Some(routecodex_v3_error::V3ProviderTerminalDisposition::ProjectExternalHttp(
                    witness,
                )) => routecodex_v3_error::V3ProviderTerminalDisposition::ExternalHttp(witness),
                other => {
                    other.unwrap_or(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
                }
            });

            let output = provider_failure_output(
                V3RelayProviderFailure {
                    status: 502,
                    provider_status: None,
                    provider_body_read_failure: None,
                    client_response: Value::Null,
                    source_stage: "V3Error06ClientProjected",
                    attempt_source: None,
                    terminal_projection: None,
                    terminal_disposition: terminal_disposition.clone(),
                    error_operator_fault: Some(fault),
                    failed_attempt_evidence: None,
                    error_type_fn: |_| None,
                    error_message_fn: |_| "unused".to_string(),
                },
                vec!["V3ProviderRespInbound01Raw"],
                attempts.clone(),
            );

            assert_eq!(output.status, 599);
            assert_eq!(output.terminal_disposition, expected_terminal_disposition);
            assert!(output.client_response.is_null());
            assert!(matches!(
                &output.client_body,
                V3AnthropicRelayClientBody::Json
            ));
            assert!(output.error_chain.is_none());
            assert!(!output.node_trace.contains(&"V3Error06ClientProjected"));
            assert_eq!(output.diagnostic_source, Some(diagnostic_source.clone()));
            assert_eq!(output.diagnostic_cause, Some(diagnostic_cause.clone()));
            assert_eq!(
                diagnostic_source.source_kind,
                routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure
            );
            assert_eq!(diagnostic_source.code, "relay_error_projection_nonterminal");
            assert_eq!(diagnostic_cause, source);
            assert_eq!(output.provider_failure_attempts, attempts);
        }
    }

    #[test]
    fn local_error_sdk_fault_survives_consumer() {
        let source = routecodex_v3_error::build_v3_error_01_source_raised(
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
            "V3Error06ClientProjected",
            "local_error_projection_nonterminal",
            "local error SDK completed without a terminal client projection",
        );
        let runner_error = crate::operation_runner::run_v3_error_02_to_05_decision_operators(
            Value::Null,
            source.clone(),
            routecodex_v3_error::V3ErrorActionScope::None,
            0,
            false,
            false,
            None,
        )
        .expect_err("a non-object Error02 source projection must expose the real SDK fault");
        let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
            source.clone(),
            Err(runner_error),
        )
        .expect_err("an SDK fault must remain a typed relay error projection fault");
        let diagnostic_source = (*fault.policy_failure).clone();
        let original_source = fault
            .original_source
            .clone()
            .map(|s| *s)
            .expect("the real source must remain the fault cause");
        let trace = vec!["V3Error05ExecutionDecision"];

        let output = error_output_from_projection(Err(fault), trace.clone());

        assert_eq!(output.status, 599);
        assert_eq!(
            output.terminal_disposition,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
        );
        assert!(output.client_response.is_null());
        assert!(matches!(
            &output.client_body,
            V3AnthropicRelayClientBody::Json
        ));
        assert!(output.error_chain.is_none());
        assert_eq!(output.node_trace, trace);
        assert!(!output.node_trace.contains(&"V3Error06ClientProjected"));
        assert_eq!(output.diagnostic_source, Some(diagnostic_source.clone()));
        assert_eq!(output.diagnostic_cause, Some(original_source.clone()));
        assert_eq!(original_source, source);
        assert_eq!(
            diagnostic_source.source_kind,
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure
        );
        assert_eq!(diagnostic_source.code, "relay_error_operator_sdk_failure");
        assert_eq!(original_source.code, "local_error_projection_nonterminal");
    }

    #[test]
    fn provider_compat_source_fault_preserves_terminal_disposition_and_cause() {
        let source = routecodex_v3_error::build_v3_error_01_source_raised(
            routecodex_v3_error::V3ErrorSourceKind::RuntimeFailure,
            "V3Provider12ResponsesWirePayload",
            "seeded_compat_source",
            "seeded compat source",
        );
        let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
            source.clone(),
            Ok(None),
        )
        .expect_err("missing terminal Error06 is a typed SDK fault");
        let diagnostic_source = (*fault.policy_failure).clone();
        let diagnostic_cause = fault
            .original_source
            .clone()
            .map(|s| *s)
            .expect("the SDK fault keeps its original source");
        assert_eq!(diagnostic_cause, source);

        let output = provider_failure_output(
            V3RelayProviderFailure {
                status: 599,
                provider_status: None,
                provider_body_read_failure: None,
                client_response: Value::Null,
                source_stage: "ProviderRespCompat02ProviderCompat",
                attempt_source: None,
                terminal_projection: None,
                terminal_disposition: Some(
                    routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                ),
                error_operator_fault: Some(fault),
                failed_attempt_evidence: None,
                error_type_fn: extract_error_type_style,
                error_message_fn: extract_message_type_style,
            },
            vec!["ProviderRespCompat02ProviderCompat"],
            Vec::new(),
        );

        assert_eq!(output.status, 599);
        assert_eq!(
            output.terminal_disposition,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
        );
        assert!(output.client_response.is_null());
        assert!(output.error_chain.is_none());
        assert!(!output.node_trace.contains(&"V3Error06ClientProjected"));
        assert_eq!(output.diagnostic_source, Some(diagnostic_source));
        assert_eq!(output.diagnostic_cause, Some(diagnostic_cause));
    }

    #[test]
    fn other_provider_compat_uses_canonical_plain_error_source() {
        let error = V3ProviderCompatError::other(
            "response",
            "compat:passthrough".to_string(),
            "provider response compat failed".to_string(),
        );
        let expected = crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3HubRuntime",
            "anthropic_relay_runtime_error",
            error.to_string(),
        )
        .expect("plain Err01 must execute through the canonical Error graph");
        let output = project_v3_anthropic_relay_runtime_failure(
            V3AnthropicRelayRuntimeError::ProviderCompat(error),
        );

        assert_eq!(output.diagnostic_source, Some(expected));
        assert!(output.diagnostic_cause.is_none());
        assert_eq!(
            output.error_chain,
            Some(routecodex_v3_error::V3_ERROR_CHAIN_NODE_IDS.to_vec())
        );
        assert!(output.node_trace.contains(&"V3Error06ClientProjected"));
    }

    #[test]
    fn other_provider_compat_source_fault_short_circuits_anthropic_projection() {
        let error = V3ProviderCompatError::other(
            "response",
            "compat:passthrough".to_string(),
            "provider response compat failed".to_string(),
        );
        let source = crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3HubRuntime",
            "anthropic_relay_runtime_error",
            error.to_string(),
        )
        .expect("plain Err01 must execute through the canonical Error graph");
        let fault = crate::provider_failure_runtime_policy::finish_v3_relay_error_projection(
            source.clone(),
            Ok(None),
        )
        .expect_err("missing terminal Error06 must produce a typed SDK fault");
        let diagnostic_source = (*fault.policy_failure).clone();
        let diagnostic_cause = fault
            .original_source
            .clone()
            .map(|s| *s)
            .expect("the source fault preserves the canonical plain source");
        assert_eq!(diagnostic_cause, source);

        let output =
            error_output_from_projection(Err(fault), vec!["ProviderRespCompat02ProviderCompat"]);

        assert_eq!(output.status, 599);
        assert_eq!(
            output.terminal_disposition,
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse)
        );
        assert!(output.client_response.is_null());
        assert!(output.error_chain.is_none());
        assert!(!output.node_trace.contains(&"V3Error06ClientProjected"));
        assert_eq!(output.diagnostic_source, Some(diagnostic_source));
        assert_eq!(output.diagnostic_cause, Some(diagnostic_cause));
    }
}
