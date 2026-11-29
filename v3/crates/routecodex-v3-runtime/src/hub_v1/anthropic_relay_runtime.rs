use super::relay_runtime_shared::provider_response_governance_failure;
use super::*;
mod response_closeout;
use crate::provider_failure_runtime_policy::{
    project_v3_client_disconnect, provider_runtime_failure_stage,
    v3_relay_provider_policy_now_epoch_ms, V3ProviderFailureRuntimeHealth,
    V3RelayProviderFailureRetryPolicy,
};
use futures_util::StreamExt;
use response_closeout::{closeout_anthropic_relay_response, closeout_anthropic_relay_sse_response};
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{V3ErrorActionScope, V3ErrorSourceKind, V3ProviderFailureSessionScope};
use routecodex_v3_provider_responses::{
    build_v3_anthropic_provider_request_header, is_v3_anthropic_provider_request_header_name,
    ResponsesTransport, V3ProviderError, V3ProviderSseStream,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_02_from_fields,
    build_v3_sse_transport_in_03_from_v3_sse_transport_in_02,
    build_v3_sse_transport_out_04_from_v3_sse_transport_in_03, SseField,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq)]
pub struct V3AnthropicRelayRuntimeInput {
    pub server_id: String,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub payload: Value,
}

impl From<String> for V3AnthropicRelayRuntimeError {
    fn from(value: String) -> Self {
        Self::Target(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3AnthropicRelayClientHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, thiserror::Error)]
pub enum V3AnthropicRelayRuntimeError {
    #[error("provider_response_empty: provider returned no deliverable business content")]
    ProviderResponseEmpty,
    #[error(transparent)]
    Protocol(#[from] V3AnthropicRelayProtocolHookError),
    #[error(transparent)]
    Request(#[from] V3HubRelayRequestError),
    #[error(transparent)]
    Response(#[from] V3HubRelayResponseError),
    #[error(transparent)]
    Codec(#[from] V3AnthropicCodecError),
    #[error("V3 Hub static hook registry failed: {0}")]
    StaticRegistry(String),
    #[error("V3 Relay target resolution failed: {0}")]
    Target(String),
    #[error("V3 Relay provider pool exhausted after {attempted_candidates:?}")]
    ProviderPoolExhausted { attempted_candidates: Vec<String> },
    #[error("V3 Relay provider contract failed: {0}")]
    Provider(#[from] V3ProviderError),
    #[error("V3 Relay provider compat failed: {0}")]
    ProviderCompat(#[from] V3ProviderCompatError),
    #[error("V3 Relay JSON provider body is malformed: {0}")]
    ProviderJson(#[from] serde_json::Error),
    #[error("V3 Relay structured SSE projection failed: {0}")]
    StructuredSse(String),
    #[error("V3 Anthropic request execution control failed: {0}")]
    ExecutionControlRequest(String),
    #[error("V3 Anthropic response execution control failed: {0}")]
    ExecutionControlResponse(String),
}

pub async fn execute_v3_anthropic_relay_runtime_with_default_transport(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime(manifest, input, crate::default_responses_transport()).await
}

pub async fn execute_v3_anthropic_relay_runtime_with_default_transport_provider_health(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    provider_health: V3ProviderFailureRuntimeHealth,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        manifest,
        input,
        crate::default_responses_transport(),
        Vec::new(),
        provider_health,
    )
    .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_default_transport_and_client_headers(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_with_client_headers(
        manifest,
        input,
        crate::default_responses_transport(),
        client_headers,
    )
    .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_default_transport_client_headers_provider_health(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    provider_health: V3ProviderFailureRuntimeHealth,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        manifest,
        input,
        crate::default_responses_transport(),
        client_headers,
        provider_health,
    )
    .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_default_transport_client_headers_provider_health_and_handoff(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    provider_health: V3ProviderFailureRuntimeHealth,
    handoff: crate::V3ResponsesProtocolRelayHandoff,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    let route_policy_pending = handoff.route_policy_pending.clone();
    let output = execute_v3_anthropic_relay_runtime_inner_with_refill(
        manifest,
        input,
        crate::default_responses_transport(),
        client_headers,
        V3HubRelayResponseHookProfile::empty(),
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        true,
        Some(handoff),
        None,
    )
    .await?;
    if output.status < 400 && output.terminal_disposition.is_none() {
        if let Some(pending) = route_policy_pending {
            pending
                .commit::<String>()
                .map_err(V3AnthropicRelayRuntimeError::Target)?;
        }
    }
    Ok(output)
}

pub async fn execute_v3_anthropic_relay_dry_run_runtime(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
) -> crate::V3FoundationRuntimeOutput {
    execute_v3_anthropic_relay_dry_run_runtime_with_client_headers(manifest, input, Vec::new())
        .await
}

pub async fn execute_v3_anthropic_relay_dry_run_runtime_with_client_headers(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
) -> crate::V3FoundationRuntimeOutput {
    let captured_provider_request = Arc::new(Mutex::new(None));
    let transport = V3ProviderRequestDryRunNoNetworkTransport::new(
        json!({
            "id": format!("dry_run_{}", input.request_id),
            "object": "response",
            "status": "completed",
            "output_text": "routecodex provider-request dry-run stopped before provider send",
            "output": [{
                "type": "output_text",
                "text": "routecodex provider-request dry-run stopped before provider send"
            }]
        }),
        Arc::clone(&captured_provider_request),
    );
    // dry-run 只做一次主线执行：续杯会再发一次请求，超出该入口的声明范围。
    let mut output = match execute_v3_anthropic_relay_single_attempt(
        manifest,
        input,
        &transport,
        client_headers,
        V3ProviderFailureRuntimeHealth::from_manifest(manifest),
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        false,
    )
    .await
    {
        Ok(output) => output,
        Err(error) => project_v3_anthropic_relay_runtime_failure(error),
    };
    if let Some(index) = output
        .node_trace
        .iter()
        .position(|node| *node == "V3ProviderReqOutbound09TransportRequest")
    {
        output
            .node_trace
            .insert(index + 1, "V3DryRunNoNetworkTerminalEffect");
    }
    output.node_trace.push("V3Server16HttpFrame");
    let provider_request = captured_provider_request
        .lock()
        .ok()
        .and_then(|captured| captured.clone())
        .unwrap_or(Value::Null);
    let dry_run_status = if provider_request.is_null() {
        output.status
    } else {
        200
    };
    crate::V3FoundationRuntimeOutput {
        status: dry_run_status,
        body: json!({
            "object": "routecodex.pipeline_dry_run",
            "kind": "provider_request",
            "dryRun": true,
            "evidence": {
                "stoppedBeforeProviderSend": true,
                "providerNetworkSend": false,
                "stoppedBeforeNetworkSend": true,
                "providerRequestCaptured": !provider_request.is_null()
            },
            "providerRequest": provider_request,
            "dry_run": {
                "probe_id": "anthropic_relay_provider_request",
                "server_id": "anthropic_relay",
                "method": "POST",
                "path": "/v1/messages",
                "terminal_effect": "no_network_send",
                "provider_pipeline_executed": true,
                "provider_network_send": false,
                "stopped_before_network_send": true,
                "stopped_before_provider_send": true,
                "provider_request": provider_request,
                "node_ids": output.node_trace,
                "snapshots": [],
                "response_payload": output.client_response
            }
        }),
        debug_node: "V3DryRunNoNetworkTerminalEffect",
        error_node: output
            .error_chain
            .as_ref()
            .map_or("none", |_| "V3Error06ClientProjected"),
        error_chain: output.error_chain.unwrap_or_default(),
        node_trace: output.node_trace,
        stopped_before_provider_send: true,
        diagnostic_source: output.diagnostic_source,
        diagnostic_cause: output.diagnostic_cause,
    }
}

pub async fn execute_v3_anthropic_relay_response_dry_run_runtime(
    manifest: &V3Config05ManifestPublished,
    fixture_id: String,
    input: V3AnthropicRelayRuntimeInput,
    response_payload: Value,
) -> crate::V3FoundationRuntimeOutput {
    let captured_provider_request = Arc::new(Mutex::new(None));
    let transport = V3ProviderRequestDryRunNoNetworkTransport::new(
        response_payload,
        Arc::clone(&captured_provider_request),
    );
    // dry-run 只做一次主线执行：续杯会再发一次请求，超出该入口的声明范围。
    let mut output = match execute_v3_anthropic_relay_single_attempt(
        manifest,
        input,
        &transport,
        Vec::new(),
        V3ProviderFailureRuntimeHealth::from_manifest(manifest),
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        false,
    )
    .await
    {
        Ok(output) => output,
        Err(error) => project_v3_anthropic_relay_runtime_failure(error),
    };
    if let Some(index) = output
        .node_trace
        .iter()
        .position(|node| *node == "V3ProviderReqOutbound09TransportRequest")
    {
        output
            .node_trace
            .insert(index + 1, "V3DryRunNoNetworkTerminalEffect");
    }
    output.node_trace.push("V3DryRunResponseReplayCaptured");
    output.node_trace.push("V3Server16HttpFrame");
    let provider_request = captured_provider_request
        .lock()
        .ok()
        .and_then(|captured| captured.clone())
        .unwrap_or(Value::Null);
    let client_response = output.client_response.clone();
    crate::V3FoundationRuntimeOutput {
        status: output.status,
        body: json!({
            "object": "routecodex.pipeline_dry_run",
            "kind": "provider_response",
            "dryRun": true,
            "evidence": {
                "stoppedBeforeProviderSend": true,
                "providerNetworkSend": false,
                "stoppedBeforeNetworkSend": true,
                "providerRequestCaptured": !provider_request.is_null(),
                "providerResponseConsumed": true
            },
            "providerRequest": provider_request,
            "clientResponse": client_response,
            "dry_run": {
                "fixture_id": fixture_id,
                "server_id": "anthropic_relay",
                "method": "POST",
                "path": "/v1/messages",
                "terminal_effect": "no_network_send",
                "provider_pipeline_executed": true,
                "provider_network_send": false,
                "stopped_before_network_send": true,
                "stopped_before_provider_send": true,
                "provider_request": provider_request,
                "node_ids": output.node_trace,
                "snapshots": [],
                "response_payload": client_response
            }
        }),
        debug_node: "V3DryRunResponseReplayCaptured",
        error_node: output
            .error_chain
            .as_ref()
            .map_or("none", |_| "V3Error06ClientProjected"),
        error_chain: output.error_chain.unwrap_or_default(),
        node_trace: output.node_trace,
        stopped_before_provider_send: true,
        diagnostic_source: output.diagnostic_source,
        diagnostic_cause: output.diagnostic_cause,
    }
}

pub async fn execute_v3_anthropic_relay_runtime<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_with_client_headers(manifest, input, transport, Vec::new())
        .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_client_headers<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_with_client_headers_provider_health(
        manifest,
        input,
        transport,
        client_headers,
        V3ProviderFailureRuntimeHealth::from_manifest(manifest),
    )
    .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_client_headers_provider_health<
    T: ResponsesTransport,
>(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    provider_health: V3ProviderFailureRuntimeHealth,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_inner_with_refill(
        manifest,
        input,
        transport,
        client_headers,
        V3HubRelayResponseHookProfile::empty(),
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        true,
        None,
        None,
    )
    .await
}

pub async fn execute_v3_anthropic_relay_runtime_with_active_keys(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    execute_v3_anthropic_relay_runtime_inner_with_refill(
        manifest,
        input,
        crate::default_responses_transport(),
        client_headers,
        V3HubRelayResponseHookProfile::empty(),
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        true,
        None,
        active_keys,
    )
    .await
}

fn map_anthropic_relay_core_error(error: V3RelayCoreError) -> V3AnthropicRelayRuntimeError {
    match error {
        V3RelayCoreError::StaticRegistry(message) => {
            V3AnthropicRelayRuntimeError::StaticRegistry(message)
        }
        V3RelayCoreError::EndpointPath(message) | V3RelayCoreError::Target(message) => {
            V3AnthropicRelayRuntimeError::Target(message)
        }
        V3RelayCoreError::ResponseGovernance(error) => {
            V3AnthropicRelayRuntimeError::Response(error)
        }
        V3RelayCoreError::ExecutionControlResponse(message) => {
            V3AnthropicRelayRuntimeError::ExecutionControlResponse(message)
        }
        V3RelayCoreError::ProviderPoolExhausted {
            attempted_candidates,
        } => V3AnthropicRelayRuntimeError::ProviderPoolExhausted {
            attempted_candidates,
        },
    }
}

fn map_anthropic_closeout_error(error: V3AnthropicRelayRuntimeError) -> V3RelayCoreError {
    if is_v3_anthropic_request_local_projection_failure(&error) {
        return V3RelayCoreError::ExecutionControlResponse(error.to_string());
    }
    match error {
        V3AnthropicRelayRuntimeError::Response(governance) => {
            V3RelayCoreError::ResponseGovernance(governance)
        }
        V3AnthropicRelayRuntimeError::ProviderResponseEmpty => {
            V3RelayCoreError::Target("provider_response_empty".to_string())
        }
        other => V3RelayCoreError::Target(other.to_string()),
    }
}

struct V3AnthropicRelayCodec;

impl super::relay_runtime_core::V3RelayProtocolCodec for V3AnthropicRelayCodec {
    type Output = V3AnthropicRelayRuntimeOutput;
    type SseOutcome = ();

    const ENTRY_PROTOCOL: V3HubEntryProtocol = V3HubEntryProtocol::Anthropic;
    const ENTRY_KIND: &'static str = "anthropic";
    const EXPECTED_PROVIDER_TYPE: Option<&'static str> = None;
    const BUFFERED_SSE_RESPONSE: bool = true;

    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError> {
        super::provider_wire_protocol_for_selected_candidate(selected)
            .map_err(V3RelayCoreError::Target)
    }

    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        _payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError> {
        let tool_thinking_enabled = v3_tool_thinking_enabled_for_server(manifest, server_id);
        Ok(if tool_thinking_enabled {
            V3HubRequestHookProfile::enabled().with_tool_thinking_enabled(true)
        } else {
            V3HubRequestHookProfile::disabled()
        })
    }

    fn req_inbound_02(
        req01: V3HubReqInbound01ClientRaw,
    ) -> Result<V3HubReqInbound02Normalized, V3RelayCoreError> {
        run_v3_anthropic_relay_runtime_req_inbound(req01)
            .map_err(|error| V3RelayCoreError::Target(error.to_string()))
    }

    fn provider_http_failure(
        status: u16,
        body: &[u8],
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        provider_http_failure(status, body, provider_id)
    }

    fn request_failure_builder(
        source_stage: &'static str,
        error_type: &'static str,
        error: impl std::fmt::Display,
    ) -> V3RelayProviderFailure {
        provider_request_failure(source_stage, error_type, error)
    }

    fn model_from_endpoint_path(_endpoint_path: &str) -> Result<String, V3RelayCoreError> {
        Ok(String::new())
    }

    fn validate_client_payload(_payload: &Value) -> Result<(), V3RelayCoreError> {
        Ok(())
    }

    fn project_json_response(
        request_id: &str,
        _session_id: &str,
        provider_value: Value,
        provider_wire_protocol: V3HubProviderWireProtocol,
        _chat_request: &Value,
        transport_intent: V3HubTransportIntent,
        trace: &mut Vec<&'static str>,
        compatibility_profile: Option<&str>,
        _retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        _expected_model_id: &str,
        _namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        refill: &mut super::relay_runtime_core::V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError> {
        let (hook_provider_value, hook_provider_protocol) =
            if provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
                let converted = project_v3_anthropic_message_as_responses_response(&provider_value)
                    .map_err(|error| {
                        V3RelayCoreError::Target(format!("provider_response_error: {error}"))
                    })?;
                (converted, V3HubProviderWireProtocol::Responses)
            } else {
                (provider_value, provider_wire_protocol)
            };
        let resp01 = build_v3_provider_resp_inbound_01_raw_with_compat_profile(
            hook_provider_value,
            V3ProviderRespInbound01RawContext::new(
                V3HubEntryProtocol::Anthropic,
                hook_provider_protocol,
                V3HubExecutionMode::Relay,
                V3HubInvocationSource::Client,
                transport_intent,
            )
            .with_source_provider_protocol(provider_wire_protocol)
            .with_compatibility_profile(compatibility_profile),
        );
        let (client_response, _) = closeout_anthropic_relay_response(
            resp01,
            request_id,
            &V3HubRelayResponseHookProfile::empty()
                .with_tool_thinking_enabled(tool_thinking_enabled),
            trace,
            Some(refill),
            move |finalized| {
                if provider_wire_protocol == V3HubProviderWireProtocol::OpenAiChat {
                    project_v3_anthropic_client_response_for_provider(
                        finalized,
                        provider_wire_protocol,
                        transport_intent,
                    )
                    .map_err(V3AnthropicRelayRuntimeError::from)
                } else if transport_intent == V3HubTransportIntent::Sse {
                    let client_events = project_v3_responses_json_as_anthropic_events(finalized)?;
                    Ok(project_v3_anthropic_client_events(client_events))
                } else {
                    Ok(project_v3_responses_json_as_anthropic_message(finalized)?)
                }
            },
        )
        .map_err(map_anthropic_closeout_error)?;
        Ok(client_response)
    }

    fn project_buffered_sse_response<'a>(
        request_id: &'a str,
        chunks: Vec<Vec<u8>>,
        provider_wire_protocol: V3HubProviderWireProtocol,
        transport_intent: V3HubTransportIntent,
        compatibility_profile: Option<&'a str>,
        tool_thinking_enabled: bool,
        attempt_drop_context: &'a crate::projection_drop_log::V3ProjectionDropContext,
        trace: &'a mut Vec<&'static str>,
        refill: &'a mut super::relay_runtime_core::V3RelayRefillCarrier,
    ) -> super::relay_runtime_core::V3RelayBufferedSseFuture<'a> {
        Box::pin(async move {
            let resp01 = build_v3_provider_resp_inbound_01_raw_from_sse_chunks(
                chunks,
                V3ProviderRespInbound01RawContext::new(
                    V3HubEntryProtocol::Anthropic,
                    provider_wire_protocol,
                    V3HubExecutionMode::Relay,
                    V3HubInvocationSource::Client,
                    V3HubTransportIntent::Sse,
                )
                .with_source_provider_protocol(provider_wire_protocol)
                .with_compatibility_profile(compatibility_profile),
            );
            closeout_anthropic_relay_sse_response(
                resp01,
                request_id,
                &V3HubRelayResponseHookProfile::empty()
                    .with_tool_thinking_enabled(tool_thinking_enabled),
                attempt_drop_context,
                trace,
                Some(refill),
                move |finalized| {
                    project_v3_anthropic_client_response_for_provider(
                        finalized,
                        provider_wire_protocol,
                        transport_intent,
                    )
                    .map_err(V3AnthropicRelayRuntimeError::from)
                },
            )
            .await
            .map_err(map_anthropic_closeout_error)
        })
    }

    fn buffered_sse_closeout_failure<'a>(
        error: V3RelayCoreError,
        chunks: Vec<Vec<u8>>,
        request_id: &'a str,
        provider_id: &'a str,
        provider_wire_protocol: V3HubProviderWireProtocol,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = (
                        V3RelayProviderFailure,
                        Option<routecodex_v3_error::V3InternalErrorCode>,
                    ),
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            match error {
                V3RelayCoreError::ResponseGovernance(governance) => {
                    provider_response_governance_failure(
                        V3RelayCoreError::ResponseGovernance(governance),
                        request_id,
                        provider_id,
                    )
                }
                V3RelayCoreError::Target(ref message)
                    if message == "provider_response_empty" =>
                {
                    (
                        provider_request_failure(
                            "V3ProviderRespInbound01Raw",
                            "provider_response_empty",
                            "provider_response_empty: provider returned no deliverable business content",
                        ),
                        None,
                    )
                }
                other => {
                    let compat_error = V3AnthropicRelayRuntimeError::ProviderCompat(
                        V3ProviderCompatError::other(
                            "response",
                            String::new(),
                            other.to_string(),
                        ),
                    );
                    if let Some(failure) = anthropic_provider_stream_failure_from_closeout_error(
                        &compat_error,
                        chunks,
                        request_id,
                        provider_id,
                        provider_wire_protocol,
                    )
                    .await
                    {
                        (failure, None)
                    } else {
                        (
                            provider_runtime_failure(
                                V3ProviderError::ResponseBody {
                                    request_id: request_id.to_string(),
                                    provider_id: provider_id.to_string(),
                                    reason: format!("provider response governance failed: {other}"),
                                },
                                provider_id,
                            ),
                            None,
                        )
                    }
                }
            }
        })
    }

    fn build_sse_outcome(
        _: &V3ProviderFailureRuntimeHealth,
        _: &V3ProviderFailureSessionScope,
        _: String,
        _: String,
        _: String,
        _: String,
        _: bool,
    ) {
    }

    fn project_sse(
        _: &str,
        _: V3ProviderSseStream,
        _: V3HubProviderWireProtocol,
        _: Option<String>,
        _: bool,
        _: bool,
        _: V3RuntimeStreamObservation,
        _: bool,
        _: (),
    ) -> Result<V3RelayProjectedSseStream, V3RelayCoreError> {
        Err(V3RelayCoreError::Target(
            "Anthropic Relay uses buffered SSE closeout".to_string(),
        ))
    }

    fn assemble_json_output(
        client_response: Value,
        trace: Vec<&'static str>,
        mut observability: V3RuntimeObservability,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> V3AnthropicRelayRuntimeOutput {
        if observability.finish_reason.is_none() {
            observability.finish_reason =
                extract_v3_anthropic_relay_finish_reason(&client_response);
        }
        observability.usage = extract_v3_anthropic_relay_usage_summary(&client_response);
        V3AnthropicRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_response,
            client_body: V3AnthropicRelayClientBody::Json,
            node_trace: trace,
            error_chain: None,
            observability: Some(observability),
            provider_failure_attempts: Vec::new(),
            diagnostic_source: None,
            diagnostic_cause: None,
            stream_observation: Some(V3RuntimeStreamObservation::default()),
            provider_snapshots: Some(provider_snapshots),
        }
    }

    fn finalize_buffered_output(
        mut output: V3AnthropicRelayRuntimeOutput,
        transport_intent: V3HubTransportIntent,
        attempt_budget: &crate::nodes::V3AttemptBudget,
        stream_observation: Option<V3RuntimeStreamObservation>,
    ) -> Result<V3AnthropicRelayRuntimeOutput, V3RelayCoreError> {
        if let Some(observation) = stream_observation {
            output.stream_observation = Some(observation);
        }
        if transport_intent == V3HubTransportIntent::Sse {
            let stream = project_v3_anthropic_client_sse_stream_with_budget(
                output.client_response.clone(),
                attempt_budget.clone(),
            )
            .map_err(V3RelayCoreError::ExecutionControlResponse)?;
            output.client_body = V3AnthropicRelayClientBody::Sse(stream);
        }
        Ok(output)
    }

    fn json_projection_failure(
        error: V3RelayCoreError,
        request_id: &str,
        provider_id: &str,
    ) -> (
        V3RelayProviderFailure,
        Option<routecodex_v3_error::V3InternalErrorCode>,
    ) {
        if let V3RelayCoreError::Target(ref message) = error {
            if let Some(reason) = message.strip_prefix("provider_response_error: ") {
                return (
                    provider_request_failure(
                        "V3ProviderRespInbound01Raw",
                        "provider_response_error",
                        reason,
                    ),
                    None,
                );
            }
        }
        provider_response_governance_failure(error, request_id, provider_id)
    }

    fn assemble_sse_output(
        _: V3RelayCommittedSseStream,
        trace: Vec<&'static str>,
        _: V3RuntimeObservability,
        _: V3RuntimeStreamObservation,
        _: V3RelayProviderSnapshots,
    ) -> V3AnthropicRelayRuntimeOutput {
        provider_failure_output(
            provider_request_failure(
                "V3AnthropicRelayCodec",
                "unexpected_streaming_sse",
                "Anthropic Relay requires buffered SSE closeout",
            ),
            trace,
            Vec::new(),
        )
    }

    fn assemble_failure_output(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> V3AnthropicRelayRuntimeOutput {
        provider_failure_output(failure, trace, provider_failure_events)
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_v3_anthropic_relay_single_attempt<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    provider_health: V3ProviderFailureRuntimeHealth,
    retry_policy: V3RelayProviderFailureRetryPolicy,
    allow_exhaustion_rescue_probe: bool,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    let request_execution_control =
        crate::nodes::V3RequestExecutionControl::from_manifest(manifest, &input.server_id)
            .map_err(|error| {
                V3AnthropicRelayRuntimeError::ExecutionControlRequest(error.to_string())
            })?;
    let mut refill = super::relay_runtime_core::V3RelayRefillCarrier {
        active_keys: None,
        request_execution_control,
        accumulated_items: Vec::new(),
        accumulated_usage: None,
        round: None,
    };
    let mut failure_events = Vec::new();
    let provider_header_overrides =
        anthropic_relay_client_headers_as_provider_request_headers(&client_headers);
    super::relay_runtime_core::execute_v3_relay_runtime_core::<V3AnthropicRelayCodec, T>(
        manifest,
        &input.server_id,
        input.failure_session_scope,
        &input.request_id,
        "/v1/messages",
        V3HubExecutionMode::Relay,
        input.payload,
        transport,
        provider_health,
        retry_policy,
        provider_header_overrides,
        allow_exhaustion_rescue_probe,
        None,
        &mut failure_events,
        &mut refill,
    )
    .await
    .map_err(map_anthropic_relay_core_error)
}

#[allow(clippy::too_many_arguments)]
async fn execute_v3_anthropic_relay_runtime_inner_with_refill<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3AnthropicRelayRuntimeInput,
    transport: &T,
    client_headers: Vec<V3AnthropicRelayClientHeader>,
    _response_hook_profile: V3HubRelayResponseHookProfile,
    provider_health: V3ProviderFailureRuntimeHealth,
    retry_policy: V3RelayProviderFailureRetryPolicy,
    allow_exhaustion_rescue_probe: bool,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<V3AnthropicRelayRuntimeOutput, V3AnthropicRelayRuntimeError> {
    let provider_header_overrides =
        anthropic_relay_client_headers_as_provider_request_headers(&client_headers);
    let (output, _failure_events) =
        super::relay_runtime_core::execute_v3_relay_runtime_with_chat_process_refill_and_options::<
            V3AnthropicRelayCodec,
            T,
        >(
            manifest,
            &input.server_id,
            input.failure_session_scope,
            &input.request_id,
            "/v1/messages",
            V3HubExecutionMode::Relay,
            input.payload,
            transport,
            provider_health,
            retry_policy,
            provider_header_overrides,
            allow_exhaustion_rescue_probe,
            initial_handoff,
            active_keys,
        )
        .await
        .map_err(|(error, _)| map_anthropic_relay_core_error(error))?;
    Ok(output)
}

fn anthropic_relay_client_headers_as_provider_request_headers(
    client_headers: &[V3AnthropicRelayClientHeader],
) -> Vec<routecodex_v3_provider_responses::V3ProviderRequestHeader> {
    client_headers
        .iter()
        .filter_map(|header| {
            build_v3_anthropic_provider_request_header(&header.name, header.value.trim())
        })
        .collect()
}

fn record_provider_success_after_response_governance(
    receipt: &crate::nodes::V3AttemptSuccessReceipt,
    provider_health: &V3ProviderFailureRuntimeHealth,
    request_execution_control: &crate::execution_control::V3RequestExecutionControl,
    failure_session_scope: &V3ProviderFailureSessionScope,
    provider_id: &str,
    interface_id: &str,
    auth_alias: &str,
    model_id: &str,
) -> Result<(), V3AnthropicRelayRuntimeError> {
    provider_health
        .record_provider_success_with_business_recovery(
            request_execution_control,
            receipt,
            failure_session_scope,
            provider_id,
            interface_id,
            Some(auth_alias),
            Some(model_id),
            v3_relay_provider_policy_now_epoch_ms()
                .map_err(V3AnthropicRelayRuntimeError::Target)?,
        )
        .map_err(|error| V3AnthropicRelayRuntimeError::Target(error.to_string()))
}

async fn anthropic_provider_stream_failure_from_closeout_error(
    error: &V3AnthropicRelayRuntimeError,
    chunks: Vec<Vec<u8>>,
    request_id: &str,
    provider_id: &str,
    provider_wire_protocol: V3HubProviderWireProtocol,
) -> Option<V3RelayProviderFailure> {
    if matches!(error, V3AnthropicRelayRuntimeError::ProviderResponseEmpty) {
        return Some(provider_request_failure(
            "V3ProviderRespInbound01Raw",
            "provider_response_empty",
            error,
        ));
    }
    if !matches!(error, V3AnthropicRelayRuntimeError::ProviderCompat(_)) {
        return None;
    }
    let provider = Box::pin(futures_util::stream::iter(chunks.into_iter().map(Ok)));
    let materialization_result =
        crate::hub_v1::responses_relay_runtime::materialize_v3_provider_sse_as_canonical_response(
            provider_wire_protocol,
            provider,
        )
        .await;
    let materialization_error = materialization_result.err()?;
    let failure = crate::hub_v1::responses_relay_runtime::provider_response_stream_relay_failure(
        materialization_error,
        request_id,
        provider_id,
        None,
    )
    .ok()?;
    Some(V3RelayProviderFailure {
        status: failure.status,
        provider_status: failure.provider_status,
        provider_body_read_failure: failure.provider_body_read_failure,
        client_response: json!({
            "type": "error",
            "error": {
                "type": failure.policy_error_type,
                "message": failure.policy_error_message,
            }
        }),
        source_stage: failure.source_stage,
        attempt_source: failure.attempt_source,
        terminal_projection: failure.terminal_projection,
        terminal_disposition: failure.terminal_disposition,
        error_operator_fault: failure.error_operator_fault,
        failed_attempt_evidence: failure.failed_attempt_evidence,
        error_type_fn: extract_error_type_style,
        error_message_fn: extract_message_type_style,
    })
}

include!("anthropic_relay_runtime_helpers.rs");
