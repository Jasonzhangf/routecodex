//! Direct provider response projection runtime driver.
//!
//! Pure protocol transforms (response compat ordering, response-id stripping)
//! live in `routecodex_v3_protocol_ir`; this module keeps runtime attempt
//! carriers, provider response compat stage owner, JSON attempt admission,
//! SSE transport first-frame guard/timeout and typed error mapping.

use super::attempt_stream::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use crate::direct_response_compat_plan::{V3DirectResponseCompatBlock, V3DirectResponseCompatPlan};
use crate::hub_v1::{V3HubProviderWireProtocol, V3RuntimeStreamObservation, classify_v3_sse_first_frame_fields, v3_feature_enabled_for_server};
use futures_util::{StreamExt, stream};
use routecodex_v3_error::{V3ErrorSourceKind, V3ExternalErrorKind, V3InternalErrorCode};
use routecodex_v3_provider_responses::{V3ProviderResp14Raw, V3ProviderResponseBody, V3ProviderSseStream};
use routecodex_v3_sse::{SseIncrementalDecoder, SseTransportLimits, build_v3_sse_transport_in_01_raw_chunk};
use std::collections::BTreeMap;
use std::fmt;

use super::sse_observation::{build_v3_provider_sse_json_error, provider_body_source, provider_error_link, sse_transport_source};
use super::stream_idle_budget::{V3DirectSourceError, V3DirectSourceResult, direct_external_error, direct_internal_error, v3_direct_sse_default_timeout, v3_direct_sse_frame_interval_timeout};

pub(crate) enum DirectSseRawCompat {
    CustomToolFunction(provider_compat_core::CustomToolFunctionSseState),
    DeepSeekConsoleGo,
}

pub(crate) fn rewrite_direct_sse_chunk_for_compat(chunk: bytes::Bytes, compat: &mut Option<DirectSseRawCompat>, decoder: &mut SseIncrementalDecoder, provider_id: &str) -> V3DirectSourceResult<bytes::Bytes> {
    let Some(compat) = compat.as_mut() else { return Ok(chunk) };
    let frames = decoder.push_bytes(chunk).map_err(|error| sse_transport_source(provider_id, error))?;
    let mut output = Vec::new();
    for frame in frames {
        let raw = frame.frame().raw_bytes().expect("incremental decoder frames carry provider bytes");
        output.extend(match compat {
            DirectSseRawCompat::CustomToolFunction(state) => crate::shared_custom_tool_function_sse::apply_custom_tool_function_sse_frame(raw, state),
            DirectSseRawCompat::DeepSeekConsoleGo => routecodex_v3_protocol_ir::direct_sse::apply_deepseek_console_go_sse_chunk(raw),
        });
    }
    Ok(output.into())
}

pub(crate) enum V3ProviderAttemptBody {
    Json(serde_json::Value),
    Bytes(Vec<u8>),
    Sse(V3ProviderAttemptSseStream),
}

impl fmt::Debug for V3ProviderAttemptBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(value) => formatter.debug_tuple("Json").field(value).finish(),
            Self::Bytes(bytes) => formatter.debug_struct("Bytes").field("byte_len", &bytes.len()).finish(),
            Self::Sse(_) => formatter.write_str("Sse(<provider-attempt-stream>)"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct V3ProviderAttemptPayload {
    pub(crate) status: u16,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: V3ProviderAttemptBody,
}

#[derive(Debug)]
pub struct V3ProviderResponseProjection {
    pub(crate) attempt_payload: V3ProviderAttemptPayload,
    pub(crate) stream_observation: Option<V3RuntimeStreamObservation>,
    pub(crate) compat_plan: V3DirectResponseCompatPlan,
    /// Per-frame idle budget for the returned provider SSE stream. The Direct
    /// kernel applies it while consuming the projected attempt stream.
    pub(crate) sse_frame_interval_timeout: Option<std::time::Duration>,
}

/// 客户端响应 id 剥离开关：开启后把返回给客户端的 Responses body 中
/// `id` 替换为空串。客户端必须全量发送后续上下文。
pub(crate) fn v3_strip_client_response_id_enabled_for_server(manifest: &routecodex_v3_config::V3Config05ManifestPublished, server_id: &str) -> bool {
    v3_feature_enabled_for_server(manifest, server_id, "strip_client_response_id", false)
}

/// 客户端响应 id 剥离唯一入口：把 Responses body 中顶层 `id`（或嵌套
/// `response.id`）替换为空串。JSON 路径与 SSE data 帧共用，返回是否改写。
pub(crate) use routecodex_v3_protocol_ir::responses_response_outbound::strip_v3_response_id_from_json_body;

pub(crate) async fn project_provider_raw_to_client_payload_with_plan_and_projection(
    raw: V3ProviderResp14Raw,
    plan: &V3DirectResponseCompatPlan,
    tool_thinking_enabled: bool,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    project_provider_raw_to_client_payload_inner(raw, plan, tool_thinking_enabled, false, true).await
}

/// Apply the configured provider-private response compatibility profile to a
/// provider response payload through the single provider response compat owner.
pub(crate) fn apply_direct_provider_response_compat(
    payload: serde_json::Value,
    profile: &str,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    request_id: &str,
    custom_tool_function_binding: Option<&provider_compat_core::CustomToolFunctionBinding>,
) -> V3DirectSourceResult<serde_json::Value> {
    apply_direct_provider_response_compat_value(payload, profile, provider_protocol, request_id, custom_tool_function_binding).map_err(|error| {
        direct_internal_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3DirectResp14ProviderCompat",
            "direct_provider_response_compat_failed",
            error,
            V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared,
        )
    })
}

pub(crate) fn apply_direct_provider_response_compat_value(
    payload: serde_json::Value,
    profile: &str,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    request_id: &str,
    custom_tool_function_binding: Option<&provider_compat_core::CustomToolFunctionBinding>,
) -> Result<serde_json::Value, String> {
    use crate::hub_v1::{
        V3HubEntryProtocol, V3HubExecutionMode, V3HubInvocationSource, V3HubTransportIntent, V3ProviderRespInbound01RawContext, build_provider_resp_compat_02_from_v3_provider_resp_inbound_01,
        build_v3_provider_resp_inbound_01_raw_with_compat_profile,
    };
    let entry_protocol = match provider_protocol {
        V3HubProviderWireProtocol::Responses => V3HubEntryProtocol::Responses,
        V3HubProviderWireProtocol::OpenAiChat => V3HubEntryProtocol::OpenAiChat,
        V3HubProviderWireProtocol::Anthropic => V3HubEntryProtocol::Anthropic,
        V3HubProviderWireProtocol::Gemini => V3HubEntryProtocol::Gemini,
        V3HubProviderWireProtocol::OpenAiImages => V3HubEntryProtocol::OpenAiImages,
    };
    let resp01 = build_v3_provider_resp_inbound_01_raw_with_compat_profile(
        payload,
        V3ProviderRespInbound01RawContext::new(entry_protocol, provider_protocol, V3HubExecutionMode::Direct, V3HubInvocationSource::Client, V3HubTransportIntent::Json)
            .with_compatibility_profile(Some(profile))
            .with_custom_tool_function_binding(custom_tool_function_binding.cloned()),
    );
    let resp02 = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01).map_err(|error| format!("profile {profile} request_id {request_id}: {error}"))?;
    Ok(std::sync::Arc::unwrap_or_clone(resp02.previous.payload.0))
}

pub(crate) async fn project_provider_raw_to_client_payload_for_complete_response_hooks(
    raw: V3ProviderResp14Raw,
    plan: &V3DirectResponseCompatPlan,
    tool_thinking_enabled: bool,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    project_provider_raw_to_client_payload_inner(raw, plan, tool_thinking_enabled, true, true).await
}

pub(crate) fn enforce_v3_provider_json_attempt_admission(provider_protocol: V3HubProviderWireProtocol, payload: &serde_json::Value, provider_id: &str, status: u16) -> V3DirectSourceResult<()> {
    if crate::hub_v1::v3_provider_json_attempt_has_deliverable_business_content(provider_protocol, payload) {
        return Ok(());
    }
    let message = "provider returned a complete response with no deliverable business content".to_string();
    Err(direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_empty",
        message.clone(),
        provider_error_link(provider_id, Some(status), "PROVIDER_RESPONSE_EMPTY", message, None),
    ))
}

pub(crate) use crate::provider_failure_mapping::format_v3_provider_http_error_message;

pub(super) async fn project_provider_raw_to_client_payload_inner(
    raw: V3ProviderResp14Raw,
    compat_plan: &V3DirectResponseCompatPlan,
    _tool_thinking_enabled: bool,
    complete_response_hook_pending: bool,
    defer_json_attempt_admission: bool,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    let provider_id = raw.provider_id().to_string();
    let request_id = raw.request_id().to_string();
    if raw.status() >= 400 {
        let http_message = format_v3_provider_http_error_message(raw.status(), raw.json_body().unwrap_or(&[]));
        return Err(direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            format!("provider_http_{}", raw.status()),
            format!("provider {} returned {}", raw.provider_id(), raw.status()),
            provider_error_link(&provider_id, Some(raw.status()), &format!("HTTP_{}", raw.status()), http_message, None),
        ));
    }
    let status = raw.status();
    // provider 的 201 归一化为客户端 200 成功；>=400 已进入错误链。
    let status = if status == 201 { 200 } else { status };
    let deepseek_console_go = compat_plan.has_block(V3DirectResponseCompatBlock::DeepseekConsoleGoResponseShape);
    let provider_response_compat = compat_plan.has_block(V3DirectResponseCompatBlock::ProviderResponseCompat).then(|| compat_plan.provider_response_compat_profile()).flatten();
    let thinking_tags = !complete_response_hook_pending && compat_plan.has_block(V3DirectResponseCompatBlock::ThinkingTags) && compat_plan.provider_protocol == V3HubProviderWireProtocol::Responses;
    let sse_first_frame_timeout_ms = raw.sse_first_frame_timeout_ms();
    let sse_first_frame_elapsed = std::time::Duration::from_millis(raw.sse_first_frame_elapsed_ms());
    let content_type = raw.header_text("content-type").map_err(provider_body_source)?.map(ToOwned::to_owned).ok_or_else(|| {
        let message = "provider response missing content-type".to_string();
        direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_content_type_missing",
            message.clone(),
            provider_error_link(&provider_id, Some(status), "PROVIDER_CONTENT_TYPE_MISSING", message, None),
        )
    })?;
    let upstream_request_id = crate::provider_failure_mapping::upstream_request_id_from_headers(raw.headers());
    let provider_body = raw.into_body();
    let (body, stream_observation, sse_frame_interval_timeout, response_content_type) = match provider_body {
        V3ProviderResponseBody::Sse(stream) => {
            if !content_type.starts_with("text/event-stream") {
                let message = format!("{content_type} provider response arrived as SSE stream body");
                return Err(direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_body_kind_mismatch",
                    message.clone(),
                    provider_error_link(&provider_id, Some(status), "PROVIDER_RESPONSE_BODY_KIND_MISMATCH", message, None),
                ));
            }
            let (stream, interval) =
                process_direct_sse_stream_with_status(&provider_id, Some(status), upstream_request_id, stream, sse_first_frame_timeout_ms, sse_first_frame_elapsed, compat_plan.provider_protocol)
                    .await?;
            (V3ProviderAttemptBody::Sse(stream), Some(V3RuntimeStreamObservation::default()), Some(interval), content_type)
        }
        V3ProviderResponseBody::Json(body_bytes) => {
            if !content_type.starts_with("application/json") && !content_type.starts_with("text/event-stream") {
                let message = format!("unsupported provider response content-type {content_type}");
                return Err(direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_content_type_unsupported",
                    message.clone(),
                    provider_error_link(&provider_id, Some(status), "PROVIDER_CONTENT_TYPE_UNSUPPORTED", message, None),
                ));
            }
            let mut parsed: serde_json::Value = serde_json::from_slice(&body_bytes).map_err(|error| {
                let message = format!("provider response JSON parse failed: {error}");
                direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_json_invalid",
                    message.clone(),
                    provider_error_link(&provider_id, Some(status), "PROVIDER_RESPONSE_JSON_INVALID", message, None),
                )
            })?;
            if !parsed.is_object() {
                enforce_v3_provider_json_attempt_admission(compat_plan.provider_protocol, &parsed, &provider_id, status)?;
            } else if thinking_tags || deepseek_console_go || provider_response_compat.is_some() {
                let profile = provider_response_compat.map(str::to_owned);
                let provider_protocol = compat_plan.provider_protocol;
                let request_id = request_id.clone();
                let binding = compat_plan.custom_tool_function_binding.clone();
                (parsed, ()) = crate::operation_runner::response::ResponseStage::Compat.run(
                    parsed,
                    move |mut payload| {
                        payload = routecodex_v3_protocol_ir::direct_response_compat::apply_v3_direct_json_response_compat(payload, thinking_tags, deepseek_console_go);
                        if let Some(profile) = profile.as_deref() {
                            payload = apply_direct_provider_response_compat(payload, profile, provider_protocol, &request_id, binding.as_ref())?;
                        }
                        Ok((payload, ()))
                    },
                    |error| {
                        direct_internal_error(
                            V3ErrorSourceKind::RuntimeFailure,
                            "V3DirectResp14ProviderCompat",
                            "direct_provider_response_compat_operator_failed",
                            error,
                            V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared,
                        )
                    },
                )?;
            }
            if !defer_json_attempt_admission {
                enforce_v3_provider_json_attempt_admission(compat_plan.provider_protocol, &parsed, &provider_id, status)?;
            }
            (V3ProviderAttemptBody::Json(parsed), None, None, "application/json".to_string())
        }
    };
    Ok(V3ProviderResponseProjection {
        attempt_payload: V3ProviderAttemptPayload { status, headers: BTreeMap::from([("content-type".to_string(), response_content_type)]), body },
        stream_observation,
        compat_plan: compat_plan.clone(),
        sse_frame_interval_timeout,
    })
}

/// Sole direct-provider SSE entry: first-frame guard owns transport admission;
/// the Direct kernel's projection stream owns per-frame idle timeout,
/// observation, compatibility and terminal classification.
async fn process_direct_sse_stream_with_status(
    provider_id: &str,
    provider_status: Option<u16>,
    upstream_request_id: Option<String>,
    stream: V3ProviderSseStream,
    sse_first_frame_timeout_ms: Option<u64>,
    sse_first_frame_elapsed: std::time::Duration,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> Result<(V3ProviderAttemptSseStream, std::time::Duration), V3DirectSourceError> {
    let first_event_timeout = sse_first_frame_timeout_ms.map(std::time::Duration::from_millis).unwrap_or_else(v3_direct_sse_default_timeout).saturating_sub(sse_first_frame_elapsed);
    let stream = guard_initial_direct_sse_provider_failure_with_timeout_and_status(provider_id, provider_status, upstream_request_id, stream, first_event_timeout, provider_protocol).await?;
    Ok((V3ProviderAttemptSseStream::new(stream.map(|item| item.map_err(provider_body_source))), v3_direct_sse_frame_interval_timeout(sse_first_frame_timeout_ms)))
}

/// Shared first-frame guard for Direct and Relay provider SSE streams.
pub(crate) enum V3SseFirstFrameGuardError {
    Timeout { before_any_chunk: bool },
    Empty { before_any_chunk: bool },
    Transport(routecodex_v3_provider_responses::V3ProviderError),
    SseTransport(routecodex_v3_sse::SseTransportError),
    InvalidEvent { code: &'static str, message: String },
    ProviderFailure { kind: V3ExternalErrorKind, code: String, message: String },
}

pub(crate) async fn guard_v3_provider_sse_first_frame(
    provider_protocol: V3HubProviderWireProtocol,
    mut stream: V3ProviderSseStream,
    first_frame_timeout: std::time::Duration,
    allow_responses_incomplete: bool,
    validate_responses_event: bool,
    finish_on_eof: bool,
) -> Result<V3ProviderSseStream, V3SseFirstFrameGuardError> {
    use routecodex_v3_protocol_ir::provider_sse_json_codec::ProviderSseFirstFrameDecision as Decision;
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut consumed = Vec::<bytes::Bytes>::new();
    let deadline = tokio::time::Instant::now() + first_frame_timeout;
    let mut chunk_seen = false;
    loop {
        let next = tokio::time::timeout_at(deadline, stream.next()).await.map_err(|_| V3SseFirstFrameGuardError::Timeout { before_any_chunk: !chunk_seen })?;
        let chunk = match next {
            Some(Ok(chunk)) => chunk,
            Some(Err(error)) => return Err(V3SseFirstFrameGuardError::Transport(error)),
            None => {
                if finish_on_eof {
                    decoder.finish().map_err(V3SseFirstFrameGuardError::SseTransport)?;
                }
                return Err(V3SseFirstFrameGuardError::Empty { before_any_chunk: !chunk_seen });
            }
        };
        chunk_seen = true;
        consumed.push(chunk.clone());
        let frames = decoder.push(build_v3_sse_transport_in_01_raw_chunk(&chunk)).map_err(V3SseFirstFrameGuardError::SseTransport)?;
        let mut start = false;
        for frame in frames {
            match classify_v3_sse_first_frame_fields(provider_protocol, frame.frame().fields(), allow_responses_incomplete, validate_responses_event) {
                Decision::StartClientStream => start = true,
                Decision::ContinueBuffering => {}
                Decision::InvalidEvent { code, message } => {
                    return Err(V3SseFirstFrameGuardError::InvalidEvent { code, message });
                }
                Decision::ProviderFailure { application_event, code, message } => {
                    return Err(V3SseFirstFrameGuardError::ProviderFailure {
                        kind: if application_event { V3ExternalErrorKind::ProviderApplicationEvent } else { V3ExternalErrorKind::Provider },
                        code,
                        message,
                    });
                }
            }
        }
        if start {
            let replay = stream::iter(consumed.into_iter().map(Ok)).chain(stream);
            return Ok(Box::pin(replay));
        }
    }
}

async fn guard_initial_direct_sse_provider_failure_with_timeout_and_status(
    provider_id: &str,
    provider_status: Option<u16>,
    upstream_request_id: Option<String>,
    stream: V3ProviderSseStream,
    first_event_timeout: std::time::Duration,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3DirectSourceResult<V3ProviderSseStream> {
    match guard_v3_provider_sse_first_frame(provider_protocol, stream, first_event_timeout, false, true, true).await {
        Ok(stream) => Ok(stream),
        Err(V3SseFirstFrameGuardError::Timeout { .. }) => {
            let message = "provider response SSE stream did not produce a first semantic event within timeout".to_string();
            Err(direct_external_error(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                "provider_response_sse_first_event_timeout",
                message.clone(),
                provider_error_link(provider_id, provider_status, "PROVIDER_RESPONSE_SSE_FIRST_EVENT_TIMEOUT", message, None),
            ))
        }
        Err(V3SseFirstFrameGuardError::Empty { .. }) => {
            let message = "provider response SSE stream ended before first semantic event".to_string();
            Err(direct_external_error(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                "provider_response_sse_empty",
                message.clone(),
                provider_error_link(provider_id, provider_status, "PROVIDER_RESPONSE_SSE_EMPTY", message, None),
            ))
        }
        Err(V3SseFirstFrameGuardError::Transport(error)) => Err(provider_body_source(error)),
        Err(V3SseFirstFrameGuardError::SseTransport(error)) => Err(sse_transport_source(provider_id, error)),
        Err(V3SseFirstFrameGuardError::InvalidEvent { code, message }) => Err(build_v3_provider_sse_json_error(provider_id, code, message)),
        Err(V3SseFirstFrameGuardError::ProviderFailure { kind, code, message }) => {
            let mut link = provider_error_link(provider_id, provider_status, &code, message.clone(), upstream_request_id);
            link.kind = kind;
            Err(direct_external_error(V3ErrorSourceKind::ProviderFailure, "V3ProviderResp14Raw", code, message, link))
        }
    }
}
