use super::*;
use crate::hub_v1::relay_sse_hooks::V3RelaySseHookCatalog;
use crate::nodes::{V3ClientBody, V3Resp15ClientPayload};
use crate::provider_failure_runtime_policy::{
    V3ProviderFailureRuntimeHealth, V3RelayProviderFailureRetryPolicy,
};
use futures_util::StreamExt;
use routecodex_v3_config::V3Config05ManifestPublished;
use routecodex_v3_error::{
    build_v3_error_01_source_raised, V3ErrorSourceKind, V3ProviderFailureSessionScope,
};
use routecodex_v3_provider_responses::{ResponsesTransport, V3ProviderError, V3ProviderSseStream};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
pub type V3OpenAiChatClientStream = V3RelayProjectedSseStream;
pub type V3OpenAiChatCommittedStream = V3RelayCommittedSseStream;
pub enum V3OpenAiChatRelayClientBody {
    Json(Value),
    Sse(V3OpenAiChatCommittedStream),
}
impl V3OpenAiChatRelayClientBody {
    pub fn is_sse(&self) -> bool {
        matches!(self, Self::Sse(_))
    }
    pub fn into_v3_client_body(self) -> V3ClientBody {
        match self {
            Self::Json(value) => V3ClientBody::Json(value),
            Self::Sse(stream) => V3ClientBody::CommittedSse(stream),
        }
    }
}
impl From<String> for V3OpenAiChatRelayRuntimeError {
    fn from(value: String) -> Self {
        Self::Target(value)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct V3OpenAiChatRelayRuntimeInput {
    pub server_id: String,
    pub failure_session_scope: V3ProviderFailureSessionScope,
    pub request_id: String,
    pub payload: Value,
}
pub struct V3OpenAiChatRelayRuntimeOutput {
    pub status: u16,
    pub terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub client_body: V3OpenAiChatRelayClientBody,
    pub node_trace: Vec<&'static str>,
    pub error_chain: Option<Vec<&'static str>>,
    pub error_class: Option<&'static str>,
    pub error_detail: Option<String>,
    pub observability: Option<V3RuntimeObservability>,
    pub stream_observation: Option<V3RuntimeStreamObservation>,
    pub provider_snapshots: Option<V3RelayProviderSnapshots>,
    pub provider_failure_attempts: Vec<V3RuntimeProviderFailureObservation>,
    pub diagnostic_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub diagnostic_cause: Option<routecodex_v3_error::V3Error01SourceRaised>,
}
impl V3OpenAiChatRelayRuntimeOutput {
    pub fn into_v3_resp_15_client_payload(self) -> V3Resp15ClientPayload {
        let content_type = if self.client_body.is_sse() {
            "text/event-stream"
        } else {
            "application/json"
        };
        V3Resp15ClientPayload {
            status: self.status,
            headers: BTreeMap::from([("content-type".to_string(), content_type.to_string())]),
            body: self.client_body.into_v3_client_body(),
        }
    }
}
impl std::fmt::Debug for V3OpenAiChatRelayRuntimeOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3OpenAiChatRelayRuntimeOutput")
            .field("status", &self.status)
            .field(
                "client_body",
                &match self.client_body {
                    V3OpenAiChatRelayClientBody::Json(_) => "json",
                    V3OpenAiChatRelayClientBody::Sse(_) => "sse",
                },
            )
            .field("node_trace", &self.node_trace)
            .field("error_chain", &self.error_chain)
            .field("observability", &self.observability)
            .field("stream_observation", &self.stream_observation)
            .field(
                "provider_snapshots",
                &self.provider_snapshots.as_ref().map(|_| "present"),
            )
            .finish()
    }
}
#[derive(Debug, thiserror::Error)]
pub enum V3OpenAiChatRelayRuntimeError {
    #[error("{source}")]
    WithProviderFailureEvidence {
        source: Box<V3OpenAiChatRelayRuntimeError>,
        attempts: Vec<V3RuntimeProviderFailureObservation>,
    },
    #[error(transparent)]
    Request(#[from] V3HubRelayRequestError),
    #[error(transparent)]
    Response(#[from] V3HubRelayResponseError),
    #[error(transparent)]
    Codec(#[from] V3OpenAiChatCodecError),
    #[error("V3 Hub static hook registry failed: {0}")]
    StaticRegistry(String),
    #[error("V3 OpenAI Chat target resolution failed: {0}")]
    Target(String),
    #[error("V3 OpenAI Chat provider pool exhausted after {attempted_candidates:?}")]
    ProviderPoolExhausted { attempted_candidates: Vec<String> },
    #[error("V3 OpenAI Chat provider contract failed: {0}")]
    Provider(#[from] V3ProviderError),
    #[error("V3 OpenAI Chat provider compat failed: {0}")]
    ProviderCompat(#[from] V3ProviderCompatError),
    #[error("V3 OpenAI Chat JSON provider body is malformed: {0}")]
    ProviderJson(#[from] serde_json::Error),
    #[error("V3 OpenAI Chat structured SSE projection failed: {0}")]
    StructuredSse(String),
}
pub async fn execute_v3_openai_chat_relay_runtime_with_default_transport(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime(manifest, input, crate::default_responses_transport())
        .await
}

pub async fn execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    provider_health: V3ProviderFailureRuntimeHealth,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health_and_execution_mode(
        manifest,
        input,
        provider_health,
        V3HubExecutionMode::Relay,
    )
    .await
}

pub async fn execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health_and_execution_mode(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    provider_health: V3ProviderFailureRuntimeHealth,
    execution_mode: V3HubExecutionMode,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_with_provider_health_and_execution_mode(
        manifest,
        input,
        crate::default_responses_transport(),
        provider_health,
        execution_mode,
    )
    .await
}

pub async fn execute_v3_openai_chat_relay_runtime_with_default_transport_provider_health_and_handoff(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    provider_health: V3ProviderFailureRuntimeHealth,
    handoff: crate::V3ResponsesProtocolRelayHandoff,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_inner(
        manifest,
        input,
        crate::default_responses_transport(),
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        V3HubExecutionMode::Relay,
        Some(handoff),
        None,
    )
    .await
}

pub async fn execute_v3_openai_chat_relay_runtime<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    transport: &T,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_with_provider_health(
        manifest,
        input,
        transport,
        V3ProviderFailureRuntimeHealth::from_manifest(manifest),
    )
    .await
}

pub async fn execute_v3_openai_chat_relay_runtime_with_provider_health<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_with_provider_health_and_execution_mode(
        manifest,
        input,
        transport,
        provider_health,
        V3HubExecutionMode::Relay,
    )
    .await
}

pub async fn execute_v3_openai_chat_relay_runtime_with_provider_health_and_execution_mode<
    T: ResponsesTransport,
>(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    execution_mode: V3HubExecutionMode,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_inner(
        manifest,
        input,
        transport,
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        execution_mode,
        None,
        None,
    )
    .await
}

async fn execute_v3_openai_chat_relay_runtime_inner<T: ResponsesTransport>(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    transport: &T,
    provider_health: V3ProviderFailureRuntimeHealth,
    retry_policy: V3RelayProviderFailureRetryPolicy,
    execution_mode: V3HubExecutionMode,
    initial_handoff: Option<crate::V3ResponsesProtocolRelayHandoff>,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    // 统一 relay 主循环骨架（大骨架）：生命周期与编排在 execute_v3_relay_runtime_core，
    // 协议差异收敛在 V3OpenAiChatRelayCodec；Chat Process 有界续杯循环在骨架之上的
    // 共享入口，策略仍只有 decide_v3_chat_process_refill 一处实现。
    let _routing_group = server_routing_group(manifest, &input.server_id)
        .map_err(|error| V3OpenAiChatRelayRuntimeError::Target(error.to_string()))?
        .to_string();
    let (output, _failure_events) =
        super::relay_runtime_core::execute_v3_relay_runtime_with_chat_process_refill::<
            V3OpenAiChatRelayCodec,
            T,
        >(
            manifest,
            &input.server_id,
            input.failure_session_scope.clone(),
            &input.request_id,
            "/v1/chat/completions",
            execution_mode,
            input.payload,
            transport,
            provider_health,
            retry_policy,
            initial_handoff,
            active_keys,
        )
        .await
        .map_err(|(error, failure_events)| {
            let source = match error {
                V3RelayCoreError::ProviderPoolExhausted {
                    attempted_candidates,
                } => V3OpenAiChatRelayRuntimeError::ProviderPoolExhausted {
                    attempted_candidates,
                },
                V3RelayCoreError::ResponseGovernance(error) => {
                    V3OpenAiChatRelayRuntimeError::Response(error)
                }
                // 直接取内部消息，不叠加 V3RelayCoreError 的 Display 前缀（与原实现消息一致）。
                V3RelayCoreError::Target(message)
                | V3RelayCoreError::StaticRegistry(message)
                | V3RelayCoreError::EndpointPath(message)
                | V3RelayCoreError::ExecutionControlResponse(message) => {
                    V3OpenAiChatRelayRuntimeError::Target(message)
                }
            };
            if failure_events.is_empty() {
                source
            } else {
                V3OpenAiChatRelayRuntimeError::WithProviderFailureEvidence {
                    source: Box::new(source),
                    attempts: failure_events,
                }
            }
        })?;
    Ok(output)
}

pub async fn execute_v3_openai_chat_relay_runtime_with_active_keys(
    manifest: &V3Config05ManifestPublished,
    input: V3OpenAiChatRelayRuntimeInput,
    provider_health: V3ProviderFailureRuntimeHealth,
    active_keys: Option<std::sync::Arc<routecodex_v3_target::V3ActiveKeySelectionState>>,
) -> Result<V3OpenAiChatRelayRuntimeOutput, V3OpenAiChatRelayRuntimeError> {
    execute_v3_openai_chat_relay_runtime_inner(
        manifest,
        input,
        crate::default_responses_transport(),
        provider_health,
        V3RelayProviderFailureRetryPolicy::from_manifest(manifest),
        V3HubExecutionMode::Relay,
        None,
        active_keys,
    )
    .await
}

pub fn project_v3_openai_chat_relay_runtime_failure(
    error: V3OpenAiChatRelayRuntimeError,
) -> V3OpenAiChatRelayRuntimeOutput {
    let (error, attempts) = match error {
        V3OpenAiChatRelayRuntimeError::WithProviderFailureEvidence { source, attempts } => {
            (*source, attempts)
        }
        error => (error, Vec::new()),
    };
    let request_payload_invalid = matches!(
        &error,
        V3OpenAiChatRelayRuntimeError::ProviderCompat(error)
            if error.classification() == V3ProviderCompatErrorClassification::RequestPayloadInvalid
    );
    let provider_pool_exhausted = matches!(
        &error,
        V3OpenAiChatRelayRuntimeError::ProviderPoolExhausted { .. }
    );
    let source = match error {
        V3OpenAiChatRelayRuntimeError::ProviderPoolExhausted {
            attempted_candidates,
        } => provider_pool_exhausted_source(
            "V3Target10ConcreteProviderSelected",
            &attempted_candidates,
        ),
        V3OpenAiChatRelayRuntimeError::ProviderCompat(error) => match error.classification() {
            V3ProviderCompatErrorClassification::PayloadBoundaryViolation => {
                super::provider_compat_boundary_source("ProviderRespCompat02ProviderCompat", &error)
            }
            V3ProviderCompatErrorClassification::RequestPayloadInvalid => {
                super::provider_request_payload_source("ProviderReqCompat06ProviderCompat", &error)
            }
            V3ProviderCompatErrorClassification::Other => crate::shared::direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3HubRuntime",
                "openai_chat_relay_runtime_error",
                error.to_string(),
            ),
        },
        error => crate::shared::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3HubRuntime",
            "openai_chat_relay_runtime_error",
            error.to_string(),
        ),
    };
    let mut output = match source {
        Ok(source) => error_output(
            source,
            if request_payload_invalid { 400 } else { 500 },
            "none",
            Vec::new(),
        ),
        Err(fault) => {
            openai_chat_relay_failure_output::error_output_from_projection(Err(fault), Vec::new())
        }
    };
    output.provider_failure_attempts = attempts;
    if provider_pool_exhausted {
        output.terminal_disposition =
            Some(routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse);
    }
    output
}

fn project_json_response(
    request_id: Option<&str>,
    _session_id: Option<&str>,
    provider_value: Value,
    provider_protocol: V3HubProviderWireProtocol,
    chat_request: &Value,
    transport_intent: V3HubTransportIntent,
    trace: &mut Vec<&'static str>,
    compatibility_profile: Option<&str>,
    retain_response_cipher: bool,
    tool_thinking_enabled: bool,
    _expected_model_id: &str,
    complete_provider_attempt: bool,
    serialized_tool_context: &super::resp_chat_process_03_governed::V3HubRelaySerializedToolContext,
    refill: Option<&mut super::relay_runtime_core::V3RelayRefillCarrier>,
) -> Result<Value, V3OpenAiChatRelayRuntimeError> {
    match provider_protocol {
        V3HubProviderWireProtocol::OpenAiChat => {
            validate_v3_openai_chat_provider_response_payload(
                &provider_value,
                provider_protocol,
                transport_intent,
            )?;
        }
        V3HubProviderWireProtocol::Anthropic => {
            validate_v3_anthropic_provider_response_payload(
                &provider_value,
                provider_protocol,
                transport_intent,
            )
            .map_err(|error| V3OpenAiChatRelayRuntimeError::Target(error.to_string()))?;
        }
        V3HubProviderWireProtocol::Responses => {
            // Responses JSON 是 Hub canonical 形状：后续走 resp02 canonical
            // 与 project_v3_openai_chat_client_response_from_canonical 投影；
            // 这里只做对象形状校验（fail-fast，不静默跳过）。
            if provider_value.as_object().is_none()
                || (provider_value.get("output").is_none()
                    && provider_value.get("status").is_none()
                    && provider_value.get("error").is_none())
            {
                return Err(V3OpenAiChatRelayRuntimeError::Target(format!(
                    "OpenAI Chat relay Responses provider JSON must be an object with output/status/error: {}",
                    serde_json::to_string(&provider_value).unwrap_or_default()
                )));
            }
        }
        V3HubProviderWireProtocol::Gemini => {}
    }
    let resp01 = build_v3_provider_resp_inbound_01_raw_with_compat_profile(
        provider_value,
        V3ProviderRespInbound01RawContext::new(
            V3HubEntryProtocol::OpenAiChat,
            provider_protocol,
            V3HubExecutionMode::Relay,
            V3HubInvocationSource::Client,
            transport_intent,
        )
        .with_compatibility_profile(compatibility_profile),
    );
    trace.push("V3ProviderRespInbound01Raw");
    if provider_protocol == V3HubProviderWireProtocol::Gemini {
        request_id.ok_or_else(|| {
            V3OpenAiChatRelayRuntimeError::Target(
                "Gemini response normalization requires the runtime request ID".to_string(),
            )
        })?;
    }

    struct State {
        chat_request: Value,
        request_id: Option<String>,
        response_profile: V3HubRelayResponseHookProfile,
        hooks: crate::hub_v1::resp_chat_process_03_governed::V3HubRelayResponseHookRegistry,
        resp01: Option<V3ProviderRespInbound01Raw>,
        compat: Option<ProviderRespCompat02ProviderCompat>,
        resp02: Option<V3HubRespInbound02Normalized>,
        resp03: Option<V3HubRespChatProcess03Governed>,
        resp05: Option<V3HubRespOutbound05ClientSemantic>,
        has_refill: bool,
        accumulated_items: Option<Vec<Value>>,
        accumulated_usage: Option<crate::V3RuntimeUsageSummary>,
        refill_round: Option<super::relay_runtime_core::V3RelayChatProcessRound>,
        has_source_summary: bool,
        source_terminal_reason: Option<String>,
        source_terminal_completed: bool,
        trace: Vec<&'static str>,
        typed_error: Option<V3OpenAiChatRelayRuntimeError>,
    }

    let initial_payload = resp01.payload.0.as_ref().clone();
    let (accumulated_items, accumulated_usage) = match refill.as_ref() {
        Some(r) => (
            Some(r.accumulated_items.clone()),
            r.accumulated_usage.clone(),
        ),
        None => (None, None),
    };
    let response_profile = V3HubRelayResponseHookProfile::empty()
        .with_complete_provider_attempt(complete_provider_attempt)
        .with_serialized_tool_context(serialized_tool_context.clone())
        .with_retain_response_cipher(retain_response_cipher)
        .with_tool_thinking_enabled(tool_thinking_enabled);
    let state = std::sync::Arc::new(std::sync::Mutex::new(State {
        chat_request: chat_request.clone(),
        request_id: request_id.map(str::to_string),
        response_profile,
        hooks: compile_v3_hub_relay_response_hooks(),
        resp01: Some(resp01),
        compat: None,
        resp02: None,
        resp03: None,
        resp05: None,
        has_refill: refill.is_some(),
        accumulated_items,
        accumulated_usage,
        refill_round: None,
        has_source_summary: false,
        source_terminal_reason: None,
        source_terminal_completed: false,
        trace: Vec::new(),
        typed_error: None,
    }));

    let s1 = std::sync::Arc::clone(&state);
    let s2 = std::sync::Arc::clone(&state);
    let s3 = std::sync::Arc::clone(&state);
    let s4 = std::sync::Arc::clone(&state);
    let s5 = std::sync::Arc::clone(&state);

    let operators = vec![
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.adjust_provider_private_response",
            move |_| {
                let mut g = s1
                    .lock()
                    .map_err(|_| "openai_chat response state poisoned".to_string())?;
                let mut resp01 = g
                    .resp01
                    .take()
                    .ok_or_else(|| "resp01 missing".to_string())?;
                let profile = resp01.compatibility_profile.clone();
                let compat_payload =
                    match super::provider_resp_compat_02_provider_compat::apply_v3_provider_resp_compat(
                        &resp01,
                        &profile,
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            let typed = V3OpenAiChatRelayRuntimeError::from(err);
                            let msg = typed.to_string();
                            g.typed_error = Some(typed);
                            return Err(msg);
                        }
                    };
                resp01.payload =
                    super::V3HubResponsePayload(std::sync::Arc::new(compat_payload.clone()));
                g.compat = Some(ProviderRespCompat02ProviderCompat {
                    previous: resp01,
                    profile,
                });
                g.trace.push("ProviderRespCompat02ProviderCompat");
                Ok(compat_payload)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.normalize_provider_response",
            move |_| {
                let mut g = s2
                    .lock()
                    .map_err(|_| "openai_chat response state poisoned".to_string())?;
                let compat = g
                    .compat
                    .take()
                    .ok_or_else(|| "compat missing".to_string())?;
                let chat_req = g.chat_request.clone();
                let req_id = g.request_id.clone();
                let resp02 = match build_v3_hub_resp_inbound_02_from_provider_resp_compat_02_with_chat_request_and_request_id(
                    compat,
                    Some(&chat_req),
                    req_id.as_deref(),
                ) {
                    Ok(r2) => r2,
                    Err(err) => {
                        g.typed_error = Some(V3OpenAiChatRelayRuntimeError::Target(err.clone()));
                        return Err(err);
                    }
                };
                g.has_source_summary =
                    super::resp_chat_process_03_governed::has_v3_source_explicit_nonempty_summary(
                        resp02.provider_payload(),
                    );
                let out = resp02.provider_payload().as_ref().clone();
                g.resp02 = Some(resp02);
                g.trace.push("V3HubRespInbound02Normalized");
                Ok(out)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.govern_chat_response",
            move |_| {
                let mut g = s3
                    .lock()
                    .map_err(|_| "openai_chat response state poisoned".to_string())?;
                let resp02 = g
                    .resp02
                    .take()
                    .ok_or_else(|| "resp02 missing".to_string())?;
                let resp03 = match g.hooks.govern(resp02, &g.response_profile) {
                    Ok(r3) => r3,
                    Err(err) => {
                        let typed = V3OpenAiChatRelayRuntimeError::from(err);
                        let msg = typed.to_string();
                        g.typed_error = Some(typed);
                        return Err(msg);
                    }
                };
                g.trace.push("V3HubRespChatProcess03Governed");
                let resp03 = resp03.into_governed();
                g.source_terminal_reason = resp03.previous.source_terminal_reason.clone();
                g.source_terminal_completed = resp03.previous.source_terminal_completed;
                if g.has_refill {
                    g.refill_round = Some(
                        super::relay_runtime_core::build_v3_relay_chat_process_round(
                            &resp03,
                            g.has_source_summary,
                            g.source_terminal_completed,
                        ),
                    );
                }
                let out = resp03.provider_payload().clone();
                g.resp03 = Some(resp03);
                Ok(out)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.inverse_project_client_response",
            move |mut payload| {
                let mut g = s4
                    .lock()
                    .map_err(|_| "openai_chat response state poisoned".to_string())?;
                let resp03 = g
                    .resp03
                    .take()
                    .ok_or_else(|| "resp03 missing".to_string())?;
                if let Some(accumulated_items) = g.accumulated_items.as_deref() {
                    super::resp_chat_process_03_governed::apply_v3_chat_process_refill_accumulation(
                        &mut payload,
                        accumulated_items,
                        g.accumulated_usage.as_ref(),
                    );
                }
                let projected = if payload.get("output").and_then(Value::as_array).is_some() {
                    match super::openai_chat_codec::project_v3_openai_chat_client_response_with_source_terminal(
                        &payload,
                        g.source_terminal_reason.as_deref(),
                        g.source_terminal_completed,
                    ) {
                        Ok(v) => v,
                        Err(err) => {
                            g.typed_error = Some(V3OpenAiChatRelayRuntimeError::Target(err.clone()));
                            return Err(err);
                        }
                    }
                } else {
                    payload
                };
                g.resp05 = Some(
                    super::resp_outbound_05_client_semantic::build_v3_hub_resp_outbound_05_from_v3_hub_resp_chat_process_03_with_client_payload(
                        resp03,
                        projected.clone(),
                    ),
                );
                g.trace.push("V3HubRespOutbound05ClientSemantic");
                Ok(projected)
            },
        ),
        crate::operation_runner::closure_graph_op(
            "routecodex.v3.operation.frame_committed_client_response",
            move |payload| {
                let mut g = s5
                    .lock()
                    .map_err(|_| "openai_chat response state poisoned".to_string())?;
                let _resp05 = g
                    .resp05
                    .take()
                    .ok_or_else(|| "resp05 missing".to_string())?;
                g.trace.push("V3ServerRespOutbound06ClientFrame");
                Ok(payload)
            },
        ),
    ];

    let graph_result =
        crate::operation_runner::run_precompiled_response_graph(initial_payload, operators);
    let mut g = state.lock().map_err(|_| {
        V3OpenAiChatRelayRuntimeError::Target("openai_chat response state poisoned".to_string())
    })?;
    trace.extend(g.trace.iter().copied());
    if let (Some(refill), Some(round)) = (refill, g.refill_round.take()) {
        refill.round = Some(round);
    }
    match graph_result {
        Ok(client_payload) => Ok(client_payload),
        Err(err) => Err(g
            .typed_error
            .take()
            .unwrap_or_else(|| V3OpenAiChatRelayRuntimeError::Target(err.to_string()))),
    }
}

struct V3OpenAiChatRelayTypedSemanticHook<'a> {
    observation: &'a V3RuntimeStreamObservation,
    catalog: V3RelaySseHookCatalog,
}

impl V3OpenAiChatSseSemanticHook for V3OpenAiChatRelayTypedSemanticHook<'_> {
    fn notify(&mut self, input: &V3OpenAiChatSseHookInput<'_>) -> Result<(), String> {
        self.observation
            .record_typed_object_type("openai_chat", &input.protocol.object)?;
        self.catalog.notify_chat(input);
        Ok(())
    }

    fn rewrite(
        &mut self,
        semantic: &mut V3OpenAiChatSseSemanticObject,
    ) -> Result<(), V3OpenAiChatSseTreeError> {
        self.catalog.rewrite_chat(semantic)
    }
}

struct V3OpenAiChatSseState {
    request_id: String,
    session_id: String,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    decoder: routecodex_v3_sse::SseIncrementalDecoder,
    pending: VecDeque<Result<Vec<u8>, String>>,
    terminal: bool,
    seen_done: bool,
    done: bool,
    compatibility_profile: Option<String>,
    /// 请求侧 VR 路由决策算好的"保留响应密文"标记，SSE 帧级 Resp03 消费。
    retain_response_cipher: bool,
    stream_observation: V3RuntimeStreamObservation,
    tool_thinking_enabled: bool,
    provider_outcome: V3OpenAiChatSseProviderOutcome,
}

pub(crate) struct V3OpenAiChatSseProviderOutcome {
    response_control: V3RuntimeStreamObservation,
    provider_health: V3ProviderFailureRuntimeHealth,
    failure_session_scope: V3ProviderFailureSessionScope,
    provider_id: String,
    interface_id: String,
    auth_alias: String,
    model_id: String,
    recorded: bool,
}

impl V3OpenAiChatSseProviderOutcome {
    async fn record_failure(&mut self, reason: &str) -> Result<(), String> {
        if self.recorded || self.response_control.has_response_governance_failure()? {
            return Ok(());
        }
        let source = build_v3_error_01_source_raised(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_sse_stream",
            reason,
        );
        self.provider_health
            .record_post_commit_provider_stream_failure_from_source_for_interface(
                &self.failure_session_scope,
                &self.provider_id,
                &self.interface_id,
                Some(&self.auth_alias),
                Some(&self.model_id),
                &source,
            )?;
        self.recorded = true;
        Ok(())
    }
}

fn project_sse_stream(
    request_id: String,
    session_id: String,
    provider: routecodex_v3_provider_responses::V3ProviderSseStream,
    compatibility_profile: Option<String>,
    retain_response_cipher: bool,
    tool_thinking_enabled: bool,
    stream_observation: V3RuntimeStreamObservation,
    provider_outcome: V3OpenAiChatSseProviderOutcome,
) -> V3RelayProjectedSseStream {
    let state = V3OpenAiChatSseState {
        request_id,
        session_id,
        provider,
        decoder: routecodex_v3_sse::SseIncrementalDecoder::new(
            routecodex_v3_sse::SseTransportLimits::default(),
        ),
        pending: VecDeque::new(),
        terminal: false,
        seen_done: false,
        done: false,
        compatibility_profile,
        retain_response_cipher,
        tool_thinking_enabled,
        stream_observation,
        provider_outcome,
    };
    Box::pin(futures_util::stream::unfold(
        state,
        |mut state| async move {
            loop {
                if let Some(item) = state.pending.pop_front() {
                    return Some((item, state));
                }
                if state.done {
                    return None;
                }
                let Some(chunk) = state.provider.next().await else {
                    state.done = true;
                    let decoder = std::mem::replace(
                        &mut state.decoder,
                        routecodex_v3_sse::SseIncrementalDecoder::new(
                            routecodex_v3_sse::SseTransportLimits::default(),
                        ),
                    );
                    if let Err(error) = decoder.finish() {
                        let error = error.to_string();
                        let result = state
                            .provider_outcome
                            .record_failure(&error)
                            .await
                            .map(|()| error)
                            .and_then(Err);
                        return Some((result, state));
                    }
                    if !state.terminal {
                        let error =
                            "OpenAI Chat SSE ended without terminal finish_reason".to_string();
                        let result = state
                            .provider_outcome
                            .record_failure(&error)
                            .await
                            .map(|()| error)
                            .and_then(Err);
                        return Some((result, state));
                    }
                    // provider 可在 [DONE] 前关闭流；客户端协议仍必须收到终止帧。
                    if !state.seen_done {
                        state.seen_done = true;
                        state.pending.push_back(Ok(b"data: [DONE]\n\n".to_vec()));
                    }
                    // Provider success is committed by Runtime only after complete
                    // governance and sealing; the codec reports protocol facts.
                    return state.pending.pop_front().map(|item| (item, state));
                };
                let result = match chunk {
                    Err(error @ V3ProviderError::ClientDisconnect { .. }) => {
                        if let Err(observation_error) =
                            state.stream_observation.record_client_disconnect()
                        {
                            state.done = true;
                            return Some((Err(observation_error), state));
                        }
                        state.done = true;
                        return Some((Err(error.to_string()), state));
                    }
                    Err(error) => Err(error.to_string()),
                    Ok(chunk) => {
                        let raw = routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(&chunk);
                        state.decoder.push(raw).map_err(|error| error.to_string())
                    }
                }
                .and_then(|frames| enqueue_sse_client_chunks(&mut state, frames));
                if let Err(error) = result {
                    state.done = true;
                    let result = state
                        .provider_outcome
                        .record_failure(&error.to_string())
                        .await
                        .map(|()| error)
                        .and_then(Err);
                    return Some((result, state));
                }
            }
        },
    ))
}

fn is_v3_openai_chat_settlement_tail_frame(data: &str) -> bool {
    if data == "[DONE]" {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    if value.get("type").and_then(serde_json::Value::as_str) == Some("ping") {
        return true;
    }
    matches!(
        value.get("choices").and_then(serde_json::Value::as_array),
        Some(choices) if choices.is_empty()
    )
}

/// Responses SSE 结算尾部帧判定：`response.completed` 之后 provider 可能继续发送
/// 非语义 keepalive/成本帧（如 opencode.ai/zen/go 的 `{"type":"ping","cost":"0"}`）。
/// 这些帧不携带输出语义，必须容忍（跳过），否则会把良性协议尾误判为流错误并
/// abort 已向客户端提交 [DONE] 的连接。语义事件（输出增量/工具调用参数）在
/// completed 之后出现仍是异常，必须保持 fail-fast。
fn is_v3_responses_settlement_tail_frame(data: &str) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
        return false;
    };
    let Some(event_type) = value.get("type").and_then(serde_json::Value::as_str) else {
        // 无 type 的裸帧（纯 usage/cost 结算帧）视为结算尾。
        return true;
    };
    match event_type {
        "response.completed" | "response.incomplete" | "response.failed" => false,
        _ if event_type.contains("output")
            || event_type.contains("function_call")
            || event_type.contains("tool_call") =>
        {
            false
        }
        // ping / usage / 未知 keepalive 类帧 → 结算尾。
        _ => true,
    }
}

fn enqueue_sse_client_chunks(
    state: &mut V3OpenAiChatSseState,
    frames: Vec<routecodex_v3_sse::SseTransportIn03ValidatedFrameStream>,
) -> Result<(), String> {
    for frame in frames {
        if state.seen_done {
            let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
            let is_tail = object
                .normalized_data_json()
                .as_deref()
                .is_some_and(is_v3_openai_chat_settlement_tail_frame);
            if !object.has_data() {
                if object.event_name().is_some() {
                    return Err("OpenAI Chat SSE emitted an event frame after [DONE]".into());
                }
                // Comment-only keep-alive frames after [DONE] are benign.
                continue;
            }
            if is_tail {
                // Comment-only keep-alive frames and non-semantic settlement
                // frames (e.g. `{"choices":[],"cost":"0"}`) after [DONE] are
                // benign protocol tails, not stream corruption.
                continue;
            }
            return Err("OpenAI Chat SSE emitted a frame after [DONE]".into());
        }
        let object = crate::sse_object_pipeline::SseObjectFrame::from_frame(&frame);
        if object.is_done() {
            if !state.terminal {
                return Err("OpenAI Chat SSE emitted [DONE] before terminal finish_reason".into());
            }
            state.seen_done = true;
            state.pending.push_back(Ok(b"data: [DONE]\n\n".to_vec()));
            continue;
        }
        if object.has_data() && !object.is_json_valid() {
            return Err("OpenAI Chat SSE data is not valid JSON".into());
        }
        let Some(payload) = object.data_value().cloned() else {
            continue;
        };
        if !payload.is_object() {
            continue;
        }
        let transport_object = V3OpenAiChatSseTransportObject::new(
            object.event_name().map(ToOwned::to_owned),
            payload.clone(),
        );
        let protocol = V3OpenAiChatSseProtocolMetadata::from_chunk(&payload)
            .map_err(|error| error.to_string())?;
        let semantic =
            classify_v3_openai_chat_sse_chunk(&payload).map_err(|error| error.to_string())?;
        let mut semantic_hook = V3OpenAiChatRelayTypedSemanticHook {
            observation: &state.stream_observation,
            catalog: compile_v3_hub_relay_response_hooks().typed_sse_catalog(),
        };
        let mut semantic = semantic;
        apply_v3_openai_chat_sse_semantic_hook_with_observation(
            &mut semantic,
            &transport_object,
            &protocol,
            &mut semantic_hook,
            Some(&state.stream_observation),
        )
        .map_err(|error| error.to_string())?;
        // Usage 必须经唯一观测入口写入 stream_observation；最终由
        // merge_v3_runtime_stream_observation 合并进 observability.usage。
        state
            .stream_observation
            .record_provider_event_json(&semantic.to_normalized_value())
            .map_err(|error| error.to_string())?;
        let projected_payload = project_v3_openai_chat_sse_chunk_json(&semantic);
        let client_payload = project_sse_event_payload(
            state.request_id.as_str(),
            Some(state.session_id.as_str()),
            projected_payload,
            state.compatibility_profile.as_deref(),
            state.retain_response_cipher,
            state.provider_outcome.model_id.as_str(),
            &state.provider_outcome.response_control,
        )
        .map_err(|error| error.to_string())?;
        let choices = client_payload
            .get("choices")
            .and_then(Value::as_array)
            .ok_or_else(|| "OpenAI Chat SSE choices are missing".to_string())?;
        if state.terminal && !choices.is_empty() {
            return Err(
                "OpenAI Chat SSE emitted a non-usage frame after terminal finish_reason".into(),
            );
        }
        state.terminal =
            state.terminal || openai_chat_sse_payload_has_terminal_finish_reason(&client_payload)?;
        state
            .pending
            .push_back(Ok(format!("data: {client_payload}\n\n").into_bytes()));
    }
    Ok(())
}

/// Responses SSE → OpenAI Chat SSE 流式转换器。
///
/// 线上根因（2026-08-14 10000 端口 zterm/opencode 持续 "Connection reset by
/// server" / undici "socket connection was closed unexpectedly"）：opencode.ai/
/// zen/go 在 response.completed 后还会发送结算尾部帧 `{"type":"ping","cost":"0"}`
/// （keepalive）。旧实现把 completed 后的任何 data 帧一律判为流错误 → 转换器
/// Err → io::Error → hyper abort 客户端连接（chunked 无终止块）→ 客户端
/// IncompleteRead；此时内容（finish_reason:stop + [DONE]）已完整发出，纯属
/// 传输层被误 abort。修复：completed 后容忍非语义结算尾帧（ping/usage/无
/// type 帧，见 `is_v3_responses_settlement_tail_frame`），语义帧仍 fail-fast。
/// 字节级证据见 ~/.rcc/sse-dumps（--sse-dump 开启）。
fn project_responses_sse_as_openai_chat_stream(
    request_id: String,
    session_id: String,
    stream: routecodex_v3_provider_responses::V3ProviderSseStream,
    compatibility_profile: Option<String>,
    retain_response_cipher: bool,
    tool_thinking_enabled: bool,
    stream_observation: V3RuntimeStreamObservation,
    client_include_usage: bool,
    provider_outcome: V3OpenAiChatSseProviderOutcome,
) -> V3RelayProjectedSseStream {
    use futures_util::StreamExt;
    let decoder = routecodex_v3_sse::SseIncrementalDecoder::new(
        routecodex_v3_sse::SseTransportLimits::default(),
    );
    let transducer =
        V3OpenAiChatResponsesSseTransducer::new_with_usage_option(client_include_usage);
    Box::pin(futures_util::stream::unfold(
        (
            stream,
            decoder,
            transducer,
            VecDeque::<Vec<u8>>::new(),
            false,
            false,
            stream_observation,
            compatibility_profile,
            retain_response_cipher,
            tool_thinking_enabled,
            provider_outcome,
        ),
        move |(
            mut provider,
            mut decoder,
            mut transducer,
            mut pending,
            mut done_seen,
            mut finished,
            stream_observation,
            compatibility_profile,
            retain_response_cipher,
            tool_thinking_enabled,
            mut provider_outcome,
        )| {
            let request_id = request_id.clone();
            let session_id = session_id.clone();
            async move {
                loop {
                    if let Some(frame) = pending.pop_front() {
                        return Some((
                            Ok(frame),
                            (
                                provider,
                                decoder,
                                transducer,
                                pending,
                                done_seen,
                                finished,
                                stream_observation,
                                compatibility_profile,
                                retain_response_cipher,
                                tool_thinking_enabled,
                                provider_outcome,
                            ),
                        ));
                    }
                    if finished {
                        return None;
                    }
                    let Some(chunk) = provider.next().await else {
                        finished = true;
                        let decoder_to_finish = std::mem::replace(
                            &mut decoder,
                            routecodex_v3_sse::SseIncrementalDecoder::new(
                                routecodex_v3_sse::SseTransportLimits::default(),
                            ),
                        );
                        let decoder_result = decoder_to_finish
                            .finish()
                            .map_err(|error| error.to_string());
                        let result = decoder_result.and_then(|_| transducer.finish());
                        if let Err(error) = result {
                            return Some((
                                Err(error),
                                (
                                    provider,
                                    decoder,
                                    transducer,
                                    pending,
                                    done_seen,
                                    finished,
                                    stream_observation,
                                    compatibility_profile,
                                    retain_response_cipher,
                                    tool_thinking_enabled,
                                    provider_outcome,
                                ),
                            ));
                        }
                        // Provider success is committed by Runtime only after
                        // complete governance and sealing.
                        return None;
                    };
                    let result = (|| -> Result<(), String> {
                        let raw = match &chunk {
                            Err(error @ V3ProviderError::ClientDisconnect { .. }) => {
                                finished = true;
                                return Err(error.to_string());
                            }
                            Err(error) => return Err(error.to_string()),
                            Ok(chunk) => {
                                routecodex_v3_sse::build_v3_sse_transport_in_01_raw_chunk(chunk)
                            }
                        };
                        for frame in decoder.push(raw).map_err(|error| error.to_string())? {
                            let mut data = None;
                            for field in frame.frame().fields() {
                                if let routecodex_v3_sse::SseField::Named { name, value } = field {
                                    if name == "data" {
                                        data = Some(value.clone());
                                    }
                                }
                            }
                            let Some(data) = data else {
                                if done_seen
                                    && frame.frame().fields().iter().any(|field| {
                                        matches!(
                                            field,
                                            routecodex_v3_sse::SseField::Named { name, .. }
                                                if name == "event"
                                        )
                                    })
                                {
                                    return Err(
                                        "Responses SSE emitted an event without data after response.completed"
                                            .to_string(),
                                    );
                                }
                                continue;
                            };
                            if data == "[DONE]"
                                || crate::hub_v1::is_v3_provider_sse_transport_keepalive_data(&data)
                            {
                                continue;
                            }
                            if done_seen {
                                // 结算尾部帧（opencode.ai/zen/go 在 response.completed 后
                                // 发送 `{"type":"ping","cost":"0"}` keepalive）是良性协议尾，
                                // 不是流错误；误判会 abort 客户端连接（客户端已收到 [DONE]）。
                                if is_v3_responses_settlement_tail_frame(&data) {
                                    continue;
                                }
                                let preview: String = data.chars().take(300).collect();
                                return Err(format!(
                                "Responses SSE emitted data after response.completed: {preview}"
                            ));
                            }
                            let event: Value =
                                serde_json::from_str(&data).map_err(|error| error.to_string())?;
                            // Keep the relay boundary aligned with the shared
                            // Responses provider-event codec: JSON values that
                            // are not objects are transport/control data, not
                            // semantic Responses events.  Do not send them to
                            // the Responses tree or turn them into a client
                            // stream error.
                            if !event.is_object() {
                                continue;
                            }
                            let mut normalized = event;
                            crate::hub_v1::normalize_v3_responses_function_call_arguments(
                                &mut normalized,
                            )?;
                            let event = classify_v3_responses_sse_event(&normalized)
                                .map(|semantic| project_v3_responses_sse_event_json(&semantic))
                                .map_err(|error| error.to_string())?;
                            let event_type = event
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            // 统一 usage 观测入口：Responses SSE 事件也必须写入
                            // stream_observation，避免转译为 Chat SSE 后丢失 usage。
                            stream_observation
                                .record_provider_event_json(&event)
                                .map_err(|error| error.to_string())?;
                            for payload in transducer.push_event(event)? {
                                let governed = project_sse_event_payload(
                                    request_id.as_str(),
                                    Some(session_id.as_str()),
                                    payload,
                                    compatibility_profile.as_deref(),
                                    retain_response_cipher,
                                    provider_outcome.model_id.as_str(),
                                    &provider_outcome.response_control,
                                )
                                .map_err(|error| error.to_string())?;
                                pending.push_back(format!("data: {governed}\n\n").into_bytes());
                            }
                            if event_type == "response.completed"
                                || event_type == "response.incomplete"
                            {
                                pending.push_back(b"data: [DONE]\n\n".to_vec());
                                done_seen = true;
                            }
                        }
                        Ok(())
                    })();
                    match result {
                        Ok(()) if !pending.is_empty() => {
                            continue;
                        }
                        Ok(_) => continue,
                        Err(error) => {
                            finished = true;
                            if matches!(&chunk, Err(V3ProviderError::ClientDisconnect { .. })) {
                                // client disconnect 是健康中性事件（客户端断开导致
                                // provider 流中止）：禁止写 provider 失败/冷却，与
                                // project_sse_stream / gemini / direct 路径一致。
                                if let Err(observation_error) =
                                    stream_observation.record_client_disconnect()
                                {
                                    return Some((
                                        Err(observation_error),
                                        (
                                            provider,
                                            decoder,
                                            transducer,
                                            pending,
                                            done_seen,
                                            finished,
                                            stream_observation,
                                            compatibility_profile,
                                            retain_response_cipher,
                                            tool_thinking_enabled,
                                            provider_outcome,
                                        ),
                                    ));
                                }
                                return Some((
                                    Err(error),
                                    (
                                        provider,
                                        decoder,
                                        transducer,
                                        pending,
                                        done_seen,
                                        finished,
                                        stream_observation,
                                        compatibility_profile,
                                        retain_response_cipher,
                                        tool_thinking_enabled,
                                        provider_outcome,
                                    ),
                                ));
                            }
                            let recorded = provider_outcome.record_failure(&error).await;
                            return Some((
                                Err(recorded.map(|_| error).unwrap_or_else(|record| record)),
                                (
                                    provider,
                                    decoder,
                                    transducer,
                                    pending,
                                    done_seen,
                                    finished,
                                    stream_observation,
                                    compatibility_profile,
                                    retain_response_cipher,
                                    tool_thinking_enabled,
                                    provider_outcome,
                                ),
                            ));
                        }
                    }
                }
            }
        },
    ))
}

include!("openai_chat_relay_runtime_sse.rs");

fn openai_chat_sse_payload_has_terminal_finish_reason(payload: &Value) -> Result<bool, String> {
    let choices = payload
        .get("choices")
        .and_then(Value::as_array)
        .ok_or_else(|| "OpenAI Chat SSE choices are missing".to_string())?;
    let mut terminal = false;
    for choice in choices {
        if choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .is_some_and(|reason| !reason.trim().is_empty())
        {
            terminal = true;
        }
    }
    Ok(terminal)
}

fn openai_chat_provider_http_failure(
    status: u16,
    body: &[u8],
    _provider_id: &str,
) -> V3RelayProviderFailure {
    let body = match serde_json::from_slice::<Value>(body) {
        Ok(value) => value,
        Err(_) if body.is_empty() => json!({
            "error": {
                "type": "provider_error",
                "message": format!("provider returned HTTP {status}")
            }
        }),
        Err(error) => json!({
            "error": {
                "type": "provider_error",
                "message": format!("provider returned HTTP {status} with malformed JSON error body: {error}")
            }
        }),
    };
    V3RelayProviderFailure {
        status,
        provider_status: Some(status),
        provider_body_read_failure: None,
        client_response: body,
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

#[path = "openai_chat_relay_failure_output.rs"]
mod openai_chat_relay_failure_output;
use openai_chat_relay_failure_output::{error_output, provider_failure_output};

/// OpenAI Chat relay 协议 codec：协议差异的唯一收敛面（骨架驱动）。
pub struct V3OpenAiChatRelayCodec;

impl V3RelayProtocolCodec for V3OpenAiChatRelayCodec {
    type Output = V3OpenAiChatRelayRuntimeOutput;
    type SseOutcome = V3OpenAiChatSseProviderOutcome;

    const ENTRY_PROTOCOL: V3HubEntryProtocol = V3HubEntryProtocol::OpenAiChat;
    const ENTRY_KIND: &'static str = "openai_chat";
    const EXPECTED_PROVIDER_TYPE: Option<&'static str> = None;

    fn wire_protocol(
        selected: &routecodex_v3_target::V3TargetCandidate,
    ) -> Result<V3HubProviderWireProtocol, V3RelayCoreError> {
        provider_wire_protocol_for_selected_candidate(selected)
            .map_err(|error| V3RelayCoreError::Target(error.to_string()))
    }

    fn request_hook_profile(
        manifest: &V3Config05ManifestPublished,
        server_id: &str,
        payload: &Value,
    ) -> Result<V3HubRequestHookProfile, V3RelayCoreError> {
        let _ = (manifest, payload);
        let tool_thinking_enabled = v3_tool_thinking_enabled_for_server(manifest, server_id);
        if tool_thinking_enabled {
            Ok(V3HubRequestHookProfile::enabled().with_tool_thinking_enabled(true))
        } else {
            Ok(V3HubRequestHookProfile::disabled())
        }
    }

    fn provider_http_failure(
        status: u16,
        body: &[u8],
        provider_id: &str,
    ) -> V3RelayProviderFailure {
        // openai_chat 本地构造：body 原样 + type-style 提取（provider 错误 body
        // 为 `{"error":{"type":...,"message":...}}` 形状）。
        openai_chat_provider_http_failure(status, body, provider_id)
    }

    fn request_failure_builder(
        source_stage: &'static str,
        error_type: &'static str,
        error: impl std::fmt::Display,
    ) -> V3RelayProviderFailure {
        // openai_chat wire 用 error.type（与 provider_http_failure 的 type-style 一致；
        // 默认共享版是 gemini/responses 的 error.code 风格）。
        V3RelayProviderFailure {
            status: 502,
            // Request-construction failure: no upstream HTTP response exists.
            provider_status: None,
            provider_body_read_failure: None,
            client_response: json!({"error":{"type":error_type,"message":error.to_string()}}),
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

    fn model_from_endpoint_path(_endpoint_path: &str) -> Result<String, V3RelayCoreError> {
        // openai_chat 不从 endpoint 提取 model（固定 /v1/chat/completions；model 在 payload）。
        Ok(String::new())
    }

    fn validate_client_payload(payload: &Value) -> Result<(), V3RelayCoreError> {
        validate_v3_openai_chat_client_input_payload(payload, V3HubEntryProtocol::OpenAiChat)
            .map_err(|error| V3RelayCoreError::Target(error.to_string()))
    }

    fn project_json_response(
        request_id: &str,
        session_id: &str,
        provider_value: Value,
        provider_wire_protocol: V3HubProviderWireProtocol,
        chat_request: &Value,
        transport_intent: V3HubTransportIntent,
        trace: &mut Vec<&'static str>,
        compatibility_profile: Option<&str>,
        retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        expected_model_id: &str,
        namespace_registry: &provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry,
        refill: &mut super::relay_runtime_core::V3RelayRefillCarrier,
    ) -> Result<Value, V3RelayCoreError> {
        project_json_response(
            Some(request_id),
            Some(session_id),
            provider_value,
            provider_wire_protocol,
            chat_request,
            transport_intent,
            trace,
            compatibility_profile,
            retain_response_cipher,
            tool_thinking_enabled,
            expected_model_id,
            true,
            &super::resp_chat_process_03_governed::V3HubRelaySerializedToolContext::from_registry(
                namespace_registry,
            ),
            Some(refill),
        )
        .map_err(|error| match error {
            V3OpenAiChatRelayRuntimeError::Response(error) => {
                V3RelayCoreError::ResponseGovernance(error)
            }
            other => V3RelayCoreError::Target(other.to_string()),
        })
    }

    fn build_sse_outcome(
        provider_health: &V3ProviderFailureRuntimeHealth,
        failure_session_scope: &V3ProviderFailureSessionScope,
        provider_id: String,
        interface_id: String,
        auth_alias: String,
        model_id: String,
        recorded: bool,
    ) -> V3OpenAiChatSseProviderOutcome {
        V3OpenAiChatSseProviderOutcome {
            response_control: V3RuntimeStreamObservation::default(),
            provider_health: provider_health.clone(),
            failure_session_scope: failure_session_scope.clone(),
            provider_id,
            interface_id,
            auth_alias,
            model_id,
            recorded,
        }
    }

    fn project_sse(
        request_id: &str,
        provider: V3ProviderSseStream,
        provider_wire_protocol: V3HubProviderWireProtocol,
        compatibility_profile: Option<String>,
        _retain_response_cipher: bool,
        tool_thinking_enabled: bool,
        stream_observation: V3RuntimeStreamObservation,
        client_include_usage: bool,
        mut outcome: V3OpenAiChatSseProviderOutcome,
    ) -> Result<V3OpenAiChatClientStream, V3RelayCoreError> {
        outcome.response_control = stream_observation.clone();
        let session_id = outcome.failure_session_scope.session_id().to_owned();
        if provider_wire_protocol == V3HubProviderWireProtocol::Gemini {
            return Ok(project_gemini_sse_as_openai_chat_stream(
                request_id.to_owned(),
                session_id,
                provider,
                compatibility_profile,
                _retain_response_cipher,
                tool_thinking_enabled,
                stream_observation,
                client_include_usage,
                outcome,
            ));
        }
        if provider_wire_protocol == V3HubProviderWireProtocol::Anthropic {
            return Ok(project_anthropic_sse_as_openai_chat_stream(
                request_id.to_owned(),
                session_id.clone(),
                provider,
                compatibility_profile,
                _retain_response_cipher,
                tool_thinking_enabled,
                stream_observation.clone(),
                outcome,
            ));
        }
        if provider_wire_protocol == V3HubProviderWireProtocol::Responses {
            // provider 以 Responses 协议 SSE 返回（如 cc-sol）：经 transducer
            // 流式转换为 Chat SSE（response.created/output_text.delta/... ->
            // chat.completion.chunk + [DONE]），不允许把 responses SSE 直接
            // 当 chat SSE 透传（缺 choices 会让 chat 状态机 fail-fast）。
            return Ok(project_responses_sse_as_openai_chat_stream(
                request_id.to_owned(),
                session_id.clone(),
                provider,
                compatibility_profile,
                _retain_response_cipher,
                tool_thinking_enabled,
                stream_observation.clone(),
                client_include_usage,
                outcome,
            ));
        }
        // OpenAiChat wire SSE: stream each frame through shared projection.
        Ok(project_sse_stream(
            request_id.to_owned(),
            session_id,
            provider,
            compatibility_profile,
            _retain_response_cipher,
            tool_thinking_enabled,
            stream_observation,
            outcome,
        ))
    }

    fn assemble_json_output(
        client_response: Value,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> V3OpenAiChatRelayRuntimeOutput {
        V3OpenAiChatRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body: V3OpenAiChatRelayClientBody::Json(client_response),
            node_trace: trace,
            error_chain: None,
            error_class: None,
            error_detail: None,
            provider_failure_attempts: Vec::new(),
            diagnostic_source: None,
            diagnostic_cause: None,
            observability: Some(observability),
            stream_observation: None,
            provider_snapshots: Some(provider_snapshots),
        }
    }

    fn assemble_sse_output(
        sse: V3RelayCommittedSseStream,
        trace: Vec<&'static str>,
        observability: V3RuntimeObservability,
        stream_observation: V3RuntimeStreamObservation,
        provider_snapshots: V3RelayProviderSnapshots,
    ) -> V3OpenAiChatRelayRuntimeOutput {
        V3OpenAiChatRelayRuntimeOutput {
            status: 200,
            terminal_disposition: None,
            client_body: V3OpenAiChatRelayClientBody::Sse(sse),
            node_trace: trace,
            error_chain: None,
            error_class: None,
            error_detail: None,
            provider_failure_attempts: Vec::new(),
            diagnostic_source: None,
            diagnostic_cause: None,
            observability: Some(observability),
            stream_observation: Some(stream_observation),
            provider_snapshots: Some(provider_snapshots),
        }
    }

    fn assemble_failure_output(
        failure: V3RelayProviderFailure,
        trace: Vec<&'static str>,
        provider_failure_events: Vec<V3RuntimeProviderFailureObservation>,
    ) -> V3OpenAiChatRelayRuntimeOutput {
        provider_failure_output(failure, trace, provider_failure_events)
    }
}

include!("../../tests/support/openai_chat_relay_runtime_unit.rs");
