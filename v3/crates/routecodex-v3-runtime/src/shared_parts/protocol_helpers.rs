use super::attempt_stream::V3SharedProviderAttemptSseStream as V3ProviderAttemptSseStream;
use crate::direct_response_compat_plan::{V3DirectResponseCompatBlock, V3DirectResponseCompatPlan};
use crate::hub_v1::{
    classify_v3_provider_sse_json_data, normalize_v3_provider_sse_json_data_for_event_name,
    parse_v3_provider_sse_json_data, v3_feature_enabled_for_server, V3HubProviderWireProtocol,
    V3ProviderResponsesJsonFrameOutcome, V3RuntimeStreamObservation,
};
use futures_util::{stream, StreamExt};
use routecodex_v3_error::{
    V3ErrorSourceKind, V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode,
};
use routecodex_v3_provider_responses::{
    V3ProviderResp14Raw, V3ProviderResponseBody, V3ProviderSseStream,
};
use routecodex_v3_sse::{
    build_v3_sse_transport_in_01_raw_chunk, SseField, SseIncrementalDecoder, SseTransportLimits,
};
use std::collections::BTreeMap;
use std::fmt;

use super::sse_observation::{
    build_v3_provider_sse_json_error, observed_sse_client_stream_with_timeout_and_request_id,
    provider_body_source, sse_transport_source,
};
use super::stream_idle_budget::{
    direct_external_error, direct_internal_error, v3_direct_sse_default_timeout,
    v3_direct_sse_frame_interval_timeout, V3DirectSourceError, V3DirectSourceResult,
};

pub(crate) enum V3ProviderAttemptBody {
    Json(serde_json::Value),
    Bytes(Vec<u8>),
    Sse(V3ProviderAttemptSseStream),
}

impl fmt::Debug for V3ProviderAttemptBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(value) => formatter.debug_tuple("Json").field(value).finish(),
            Self::Bytes(bytes) => formatter
                .debug_struct("Bytes")
                .field("byte_len", &bytes.len())
                .finish(),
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
}

/// 客户端响应 id 剥离开关：开启后把返回给客户端的 Responses body 中
/// `id` 替换为空串。客户端必须全量发送后续上下文。
pub(crate) fn v3_strip_client_response_id_enabled_for_server(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    server_id: &str,
) -> bool {
    v3_feature_enabled_for_server(manifest, server_id, "strip_client_response_id", false)
}

/// 客户端响应 id 剥离唯一入口：把 Responses body 中顶层 `id`（或嵌套
/// `response.id`）替换为空串。JSON 路径与 SSE data 帧共用，返回是否改写。
pub(crate) fn strip_v3_response_id_from_json_body(body: &mut serde_json::Value) -> bool {
    let mut changed = false;
    if let Some(object) = body.as_object_mut() {
        if object
            .get("id")
            .is_some_and(|id| !id.as_str().unwrap_or("").is_empty())
        {
            object.insert("id".to_string(), serde_json::Value::String(String::new()));
            changed = true;
        }
        if let Some(response) = object
            .get_mut("response")
            .and_then(serde_json::Value::as_object_mut)
        {
            if response
                .get("id")
                .is_some_and(|id| !id.as_str().unwrap_or("").is_empty())
            {
                response.insert("id".to_string(), serde_json::Value::String(String::new()));
                changed = true;
            }
        }
    }
    changed
}

pub(crate) async fn project_provider_raw_to_client_payload_with_plan_and_projection(
    raw: V3ProviderResp14Raw,
    plan: &V3DirectResponseCompatPlan,
    tool_thinking_enabled: bool,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    project_provider_raw_to_client_payload_inner(raw, plan, tool_thinking_enabled, false, true)
        .await
}

/// Apply the configured provider-private response compatibility profile to a
/// provider response payload.
///
/// This delegates to the single provider response compat owner
/// (`build_provider_resp_compat_02_from_v3_provider_resp_inbound_01` ->
/// `run_resp_inbound_stage3_compat`). The Direct path must never reimplement
/// these rewrites; it only reaches the same owner Relay uses.
pub(crate) fn apply_direct_provider_response_compat(
    payload: serde_json::Value,
    profile: &str,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    request_id: &str,
    custom_tool_function_binding: Option<&provider_compat_core::CustomToolFunctionBinding>,
) -> V3DirectSourceResult<serde_json::Value> {
    apply_direct_provider_response_compat_value(
        payload,
        profile,
        provider_protocol,
        request_id,
        custom_tool_function_binding,
    )
    .map_err(|error| {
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
        build_provider_resp_compat_02_from_v3_provider_resp_inbound_01,
        build_v3_provider_resp_inbound_01_raw_with_compat_profile, V3HubEntryProtocol,
        V3HubExecutionMode, V3HubInvocationSource, V3HubTransportIntent,
        V3ProviderRespInbound01RawContext,
    };
    let resp01 = build_v3_provider_resp_inbound_01_raw_with_compat_profile(
        payload,
        V3ProviderRespInbound01RawContext::new(
            match provider_protocol {
                V3HubProviderWireProtocol::Responses => V3HubEntryProtocol::Responses,
                V3HubProviderWireProtocol::OpenAiChat => V3HubEntryProtocol::OpenAiChat,
                V3HubProviderWireProtocol::Anthropic => V3HubEntryProtocol::Anthropic,
                V3HubProviderWireProtocol::Gemini => V3HubEntryProtocol::Gemini,
                V3HubProviderWireProtocol::OpenAiImages => V3HubEntryProtocol::OpenAiImages,
            },
            provider_protocol,
            V3HubExecutionMode::Direct,
            V3HubInvocationSource::Client,
            V3HubTransportIntent::Json,
        )
        .with_compatibility_profile(Some(profile))
        .with_custom_tool_function_binding(custom_tool_function_binding.cloned()),
    );
    let resp02 = build_provider_resp_compat_02_from_v3_provider_resp_inbound_01(resp01)
        .map_err(|error| format!("profile {profile} request_id {request_id}: {error}"))?;
    Ok(std::sync::Arc::unwrap_or_clone(resp02.previous.payload.0))
}

pub(crate) async fn project_provider_raw_to_client_payload_for_complete_response_hooks(
    raw: V3ProviderResp14Raw,
    plan: &V3DirectResponseCompatPlan,
    tool_thinking_enabled: bool,
) -> V3DirectSourceResult<V3ProviderResponseProjection> {
    project_provider_raw_to_client_payload_inner(raw, plan, tool_thinking_enabled, true, true).await
}

pub(crate) fn enforce_v3_provider_json_attempt_admission(
    provider_protocol: V3HubProviderWireProtocol,
    payload: &serde_json::Value,
    provider_id: &str,
    status: u16,
) -> V3DirectSourceResult<()> {
    if crate::hub_v1::v3_provider_json_attempt_has_deliverable_business_content(
        provider_protocol,
        payload,
    ) {
        return Ok(());
    }
    Err(direct_external_error(
        V3ErrorSourceKind::ProviderFailure,
        "V3ProviderResp14Raw",
        "provider_response_empty",
        "provider returned a complete response with no deliverable business content",
        V3ExternalErrorLink {
            kind: V3ExternalErrorKind::Provider,
            status: Some(status),
            code: Some("PROVIDER_RESPONSE_EMPTY".to_string()),
            provider_id: Some(provider_id.to_string()),
            upstream_request_id: None,
            message: Some(
                "provider returned a complete response with no deliverable business content"
                    .to_string(),
            ),
        },
    ))
}

/// Format a provider HTTP >= 400 status with any upstream JSON/text error detail.
pub(crate) fn format_v3_provider_http_error_message(status: u16, body: &[u8]) -> String {
    let detail = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(serde_json::Value::as_str)
                .or_else(|| {
                    value
                        .pointer("/message")
                        .and_then(serde_json::Value::as_str)
                })
                .or_else(|| value.pointer("/error").and_then(serde_json::Value::as_str))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(ToString::to_string)
        })
        .or_else(|| {
            let text = String::from_utf8_lossy(body);
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .map(|text| text.chars().take(512).collect::<String>());
    match detail {
        Some(detail) => format!("provider returned HTTP {status}: {detail}"),
        None => format!("provider returned HTTP {status}"),
    }
}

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
        let http_message =
            format_v3_provider_http_error_message(raw.status(), raw.json_body().unwrap_or(&[]));
        return Err(direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            format!("provider_http_{}", raw.status()),
            format!("provider {} returned {}", raw.provider_id(), raw.status()),
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: Some(raw.status()),
                code: Some(format!("HTTP_{}", raw.status())),
                provider_id: Some(provider_id),
                upstream_request_id: None,
                message: Some(http_message),
            },
        ));
    }
    let status = raw.status();
    // 客户端↔proxy 响应状态由 proxy（routecodex）管理，与 provider 无关：
    // provider 的 201（OpenAI Responses API 创建成功）归一化为 200 成功，
    // 避免透传非标准状态码让客户端误判（如 Codex 收到 201 → 无可见答案 →
    // 无限重试）；>=400 已在上方进入错误链（切 provider）。
    let status = if status == 201 { 200 } else { status };
    // 响应侧能力回射按 target 声明并编译出的 compatibility profile 门控，
    // 不按 provider_id 部署身份分支（与请求侧 wire 层同一契约）。
    let deepseek_console_go =
        compat_plan.has_block(V3DirectResponseCompatBlock::DeepseekConsoleGoResponseShape);
    // Provider-private response compatibility (chat:* profiles) is applied by the
    // single provider response compat owner, never reimplemented here.
    let provider_response_compat = compat_plan
        .has_block(V3DirectResponseCompatBlock::ProviderResponseCompat)
        .then(|| compat_plan.provider_response_compat_profile())
        .flatten();
    // The thinking-tag wrapper is a Responses event rewriter and requires a
    // Responses terminal event. Chat and Anthropic streams have different
    // terminal contracts; applying the wrapper there aborts the stream before
    // The registered complete hook normalizes thinking once, after serialized
    // tools have been harvested. Legacy raw-projection consumers keep their
    // configured profile behavior.
    let thinking_tags = !complete_response_hook_pending
        && compat_plan.has_block(V3DirectResponseCompatBlock::ThinkingTags)
        && compat_plan.provider_protocol == V3HubProviderWireProtocol::Responses;
    let sse_first_frame_timeout_ms = raw.sse_first_frame_timeout_ms();
    let sse_first_frame_elapsed =
        std::time::Duration::from_millis(raw.sse_first_frame_elapsed_ms());
    let content_type = raw
        .header_text("content-type")
        .map_err(provider_body_source)?
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            direct_external_error(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                "provider_content_type_missing",
                "provider response missing content-type",
                V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: Some(status),
                    code: Some("PROVIDER_CONTENT_TYPE_MISSING".to_string()),
                    provider_id: Some(provider_id.clone()),
                    upstream_request_id: None,
                    message: Some("provider response missing content-type".to_string()),
                },
            )
        })?;
    let provider_body = raw.into_body();
    let (body, stream_observation, response_content_type) = match provider_body {
        V3ProviderResponseBody::Sse(stream) => {
            if !content_type.starts_with("text/event-stream") {
                return Err(direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_body_kind_mismatch",
                    format!("{content_type} provider response arrived as SSE stream body"),
                    V3ExternalErrorLink {
                        kind: V3ExternalErrorKind::Provider,
                        status: Some(status),
                        code: Some("PROVIDER_RESPONSE_BODY_KIND_MISMATCH".to_string()),
                        provider_id: Some(provider_id.clone()),
                        upstream_request_id: None,
                        message: Some(format!(
                            "{content_type} provider response arrived as SSE stream body"
                        )),
                    },
                ));
            }
            let (stream, stream_observation) = Box::pin(process_direct_sse_stream_with_status(
                &provider_id,
                &request_id,
                Some(status),
                stream,
                sse_first_frame_timeout_ms,
                sse_first_frame_elapsed,
                thinking_tags,
                deepseek_console_go,
                provider_response_compat,
                compat_plan.custom_tool_function_binding.clone(),
                compat_plan.provider_protocol,
            ))
            .await?;
            (
                V3ProviderAttemptBody::Sse(stream),
                stream_observation,
                content_type,
            )
        }
        V3ProviderResponseBody::Json(body_bytes) => {
            if !content_type.starts_with("application/json")
                && !content_type.starts_with("text/event-stream")
            {
                return Err(direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_content_type_unsupported",
                    format!("unsupported provider response content-type {content_type}"),
                    V3ExternalErrorLink {
                        kind: V3ExternalErrorKind::Provider,
                        status: Some(status),
                        code: Some("PROVIDER_CONTENT_TYPE_UNSUPPORTED".to_string()),
                        provider_id: Some(provider_id),
                        upstream_request_id: None,
                        message: Some(format!(
                            "unsupported provider response content-type {content_type}"
                        )),
                    },
                ));
            }
            let parsed = project_direct_json_provider_body(
                &body_bytes,
                &provider_id,
                &request_id,
                status,
                thinking_tags,
                deepseek_console_go,
                provider_response_compat,
                compat_plan,
                defer_json_attempt_admission,
            )?;
            (
                V3ProviderAttemptBody::Json(parsed),
                None,
                "application/json".to_string(),
            )
        }
    };
    Ok(V3ProviderResponseProjection {
        attempt_payload: V3ProviderAttemptPayload {
            status,
            headers: BTreeMap::from([("content-type".to_string(), response_content_type)]),
            body,
        },
        stream_observation,
        compat_plan: compat_plan.clone(),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn project_direct_json_provider_body(
    body_bytes: &[u8],
    provider_id: &str,
    request_id: &str,
    status: u16,
    thinking_tags: bool,
    deepseek_console_go: bool,
    provider_response_compat: Option<&str>,
    compat_plan: &V3DirectResponseCompatPlan,
    defer_json_attempt_admission: bool,
) -> Result<serde_json::Value, V3DirectSourceError> {
    let mut parsed: serde_json::Value = serde_json::from_slice(body_bytes).map_err(|error| {
        direct_external_error(
            V3ErrorSourceKind::ProviderFailure,
            "V3ProviderResp14Raw",
            "provider_response_json_invalid",
            format!("provider response JSON parse failed: {error}"),
            V3ExternalErrorLink {
                kind: V3ExternalErrorKind::Provider,
                status: Some(status),
                code: Some("PROVIDER_RESPONSE_JSON_INVALID".to_string()),
                provider_id: Some(provider_id.to_string()),
                upstream_request_id: None,
                message: Some(format!("provider response JSON parse failed: {error}")),
            },
        )
    })?;
    if !parsed.is_object() {
        return enforce_v3_provider_json_attempt_admission(
            compat_plan.provider_protocol,
            &parsed,
            provider_id,
            status,
        )
        .map(|()| parsed);
    }
    if thinking_tags || deepseek_console_go || provider_response_compat.is_some() {
        let profile = provider_response_compat.map(str::to_owned);
        let provider_protocol = compat_plan.provider_protocol;
        let request_id = request_id.to_owned();
        let binding = compat_plan.custom_tool_function_binding.clone();
        (parsed, ()) = crate::operation_runner::response::ResponseStage::Compat.run(
            parsed,
            move |mut payload| {
                if thinking_tags {
                    payload = provider_compat_core::apply_cc_sol_response_compat(payload);
                }
                if deepseek_console_go {
                    payload =
                        provider_compat_core::apply_deepseek_console_go_response_compat(payload);
                }
                if let Some(profile) = profile.as_deref() {
                    payload = apply_direct_provider_response_compat(
                        payload,
                        profile,
                        provider_protocol,
                        &request_id,
                        binding.as_ref(),
                    )?;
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
    // Complete-attempt success acceptance for the buffered JSON body: a
    // provider response with no deliverable business content is an internal
    // 502 for the Error chain, never a normal empty completion. The
    // judgment is shared with the Relay/SSE boundaries.
    if !defer_json_attempt_admission {
        enforce_v3_provider_json_attempt_admission(
            compat_plan.provider_protocol,
            &parsed,
            provider_id,
            status,
        )?;
    }
    Ok(parsed)
}

/// Sole direct-provider SSE entry. Every direct SSE response must pass through
/// this lifecycle: initial guard, client projection, frame observation,
/// provider-error classification, and compatibility mapping.
#[allow(clippy::too_many_arguments)]
async fn process_direct_sse_stream_with_status(
    provider_id: &str,
    request_id: &str,
    provider_status: Option<u16>,
    stream: V3ProviderSseStream,
    sse_first_frame_timeout_ms: Option<u64>,
    sse_first_frame_elapsed: std::time::Duration,
    thinking_tags: bool,
    deepseek_console_go: bool,
    provider_response_compat: Option<&str>,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> Result<
    (
        V3ProviderAttemptSseStream,
        Option<V3RuntimeStreamObservation>,
    ),
    V3DirectSourceError,
> {
    let compatibility_profile = thinking_tags
        .then_some("responses:thinking-tags")
        .or_else(|| deepseek_console_go.then_some("responses:deepseek-console-go"))
        .or_else(|| {
            provider_response_compat
                .filter(|profile| *profile == provider_compat_core::CUSTOM_TOOL_FUNCTION_PROFILE)
        });
    let first_event_timeout = sse_first_frame_timeout_ms
        .map(std::time::Duration::from_millis)
        .unwrap_or_else(v3_direct_sse_default_timeout)
        .saturating_sub(sse_first_frame_elapsed);
    let stream = guard_initial_direct_sse_provider_failure_with_timeout_and_status(
        provider_id,
        provider_status,
        stream,
        first_event_timeout,
        compatibility_profile,
        provider_protocol,
    )
    .await?;
    let usage_observation = V3RuntimeStreamObservation::default();
    let client_stream = observed_sse_client_stream_with_timeout_and_request_id(
        provider_id.to_string(),
        request_id.to_string(),
        stream,
        usage_observation.clone(),
        v3_direct_sse_frame_interval_timeout(sse_first_frame_timeout_ms),
        compatibility_profile,
        custom_tool_function_binding,
        provider_protocol,
    );
    Ok((client_stream, Some(usage_observation)))
}

#[cfg(test)]
pub(crate) async fn guard_initial_direct_sse_provider_failure_with_timeout(
    provider_id: &str,
    stream: V3ProviderSseStream,
    first_event_timeout: std::time::Duration,
    compatibility_profile: Option<&str>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3DirectSourceResult<V3ProviderSseStream> {
    guard_initial_direct_sse_provider_failure_with_timeout_and_status(
        provider_id,
        None,
        stream,
        first_event_timeout,
        compatibility_profile,
        provider_protocol,
    )
    .await
}

async fn guard_initial_direct_sse_provider_failure_with_timeout_and_status(
    provider_id: &str,
    provider_status: Option<u16>,
    mut stream: V3ProviderSseStream,
    first_event_timeout: std::time::Duration,
    compatibility_profile: Option<&str>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3DirectSourceResult<V3ProviderSseStream> {
    let mut decoder = SseIncrementalDecoder::new(SseTransportLimits::default());
    let mut buffered = Vec::<bytes::Bytes>::new();
    // This is a deadline for the first semantic event, not a per-chunk idle
    // timer. Transport keepalives must preserve the client connection, but
    // must not extend a provider stream that never produces a semantic frame.
    let first_event_deadline = tokio::time::Instant::now() + first_event_timeout;
    loop {
        // 首帧超时守卫：provider 返回 200 但 SSE 首帧挂起（连接保持、无数据）时，
        // 必须 fail-fast 产生显式 provider 错误（而不是无限等待 -> 客户端超时/EOF
        // 且无 console 打印）。超时错误进入 provider 失败链，可触发 reselect 与
        // console 错误投影；客户端连接由 server 侧 keepalive 保持存活，与 provider
        // 状态解耦。
        let next = tokio::time::timeout_at(first_event_deadline, stream.next())
            .await
            .map_err(|_| {
                direct_external_error(
                    V3ErrorSourceKind::ProviderFailure,
                    "V3ProviderResp14Raw",
                    "provider_response_sse_first_event_timeout",
                    "provider response SSE stream did not produce a first semantic event within timeout",
                    V3ExternalErrorLink {
                        kind: V3ExternalErrorKind::Provider,
                        status: provider_status,
                        code: Some("PROVIDER_RESPONSE_SSE_FIRST_EVENT_TIMEOUT".to_string()),
                        provider_id: Some(provider_id.to_string()),
                        upstream_request_id: None,
                        message: Some(
                            "provider response SSE stream did not produce a first semantic event within timeout"
                                .to_string(),
                        ),
                    },
                )
            })?;
        let Some(next) = next else {
            decoder
                .finish()
                .map_err(|error| sse_transport_source(provider_id, error))?;
            return Err(direct_external_error(
                V3ErrorSourceKind::ProviderFailure,
                "V3ProviderResp14Raw",
                "provider_response_sse_empty",
                "provider response SSE stream ended before first semantic event",
                V3ExternalErrorLink {
                    kind: V3ExternalErrorKind::Provider,
                    status: provider_status,
                    code: Some("PROVIDER_RESPONSE_SSE_EMPTY".to_string()),
                    provider_id: Some(provider_id.to_string()),
                    upstream_request_id: None,
                    message: Some(
                        "provider response SSE stream ended before first semantic event"
                            .to_string(),
                    ),
                },
            ));
        };
        let chunk = next.map_err(provider_body_source)?;
        let frames = decoder
            .push(build_v3_sse_transport_in_01_raw_chunk(&chunk))
            .map_err(|error| sse_transport_source(provider_id, error))?;
        let mut should_start_client_stream = false;
        for frame in frames {
            if direct_sse_frame_provider_failure_source(
                provider_id,
                frame.frame().fields(),
                compatibility_profile,
                provider_protocol,
            )? == DirectSseInitialFrameAction::StartClientStream
            {
                should_start_client_stream = true;
            }
        }
        buffered.push(chunk);
        if should_start_client_stream {
            let replay = stream::iter(buffered.into_iter().map(Ok)).chain(stream);
            return Ok(Box::pin(replay));
        }
    }
}

pub(crate) fn direct_sse_frame_provider_failure_source(
    provider_id: &str,
    fields: &[SseField],
    _compatibility_profile: Option<&str>,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
) -> V3DirectSourceResult<DirectSseInitialFrameAction> {
    let data = normalize_v3_provider_sse_json_data_for_event_name(provider_protocol, fields)
        .map_err(|message| {
            build_v3_provider_sse_json_error(
                provider_id,
                "provider_response_sse_event_invalid",
                message,
            )
        })?;
    let parsed = match classify_v3_provider_sse_json_data(provider_protocol, &data) {
        Ok(parsed) => parsed,
        Err(message) => {
            return Err(build_v3_provider_sse_json_error(
                provider_id,
                "provider_response_sse_event_invalid",
                message,
            ));
        }
    };
    let Some(outcome) = parsed else {
        return Ok(DirectSseInitialFrameAction::ContinueBuffering);
    };
    if matches!(
        provider_protocol,
        crate::hub_v1::V3HubProviderWireProtocol::Responses
    ) {
        let event = parse_v3_provider_sse_json_data(&data)
            .map_err(|message| {
                build_v3_provider_sse_json_error(
                    provider_id,
                    "provider_response_sse_event_invalid",
                    message,
                )
            })?
            .ok_or_else(|| {
                build_v3_provider_sse_json_error(
                    provider_id,
                    "provider_response_sse_event_invalid",
                    "provider Responses SSE semantic event is empty".to_owned(),
                )
            })?;
        if event
            .get("type")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|event_type| event_type.starts_with("response."))
        {
            crate::hub_v1::classify_v3_responses_sse_event(&event).map_err(|error| {
                build_v3_provider_sse_json_error(
                    provider_id,
                    "provider_response_sse_event_invalid",
                    error.to_string(),
                )
            })?;
        }
    }
    match outcome {
        V3ProviderResponsesJsonFrameOutcome::ContinueBuffering => {
            Ok(DirectSseInitialFrameAction::ContinueBuffering)
        }
        V3ProviderResponsesJsonFrameOutcome::StartClientStream
        | V3ProviderResponsesJsonFrameOutcome::Terminal
        | V3ProviderResponsesJsonFrameOutcome::TerminalWithoutOutput => {
            Ok(DirectSseInitialFrameAction::StartClientStream)
        }
        V3ProviderResponsesJsonFrameOutcome::Failure { code, message } => Err(
            build_v3_provider_sse_json_error(provider_id, &code, message),
        ),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectSseInitialFrameAction {
    ContinueBuffering,
    StartClientStream,
}
