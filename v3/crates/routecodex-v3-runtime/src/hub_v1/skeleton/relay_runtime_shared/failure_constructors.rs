//! 各失败入口构造函数：HTTP status / body 读取 / response governance / request / runtime。

use super::provider_failure::{
    extract_error_code_style, extract_message_code_style, provider_failure_message,
    V3RelayProviderFailure,
};
use super::V3RelayCoreError;
use crate::provider_failure_runtime_policy::{
    project_v3_client_disconnect, provider_runtime_failure_stage,
};
use routecodex_v3_error::{
    V3ErrorActionScope, V3ErrorSourceKind, V3_TRANSIENT_TRANSPORT_HANG_CODE,
};
use routecodex_v3_provider_responses::{V3ProviderError, V3ProviderHttpFailure};
use serde_json::json;

/// HTTP status 失败构造（共享版；gemini/openai/responses 形状：`error.code`）。
pub fn provider_http_failure(
    status: u16,
    body: &[u8],
    _provider_id: &str,
) -> V3RelayProviderFailure {
    let body =
        crate::provider_error_policy_matching::decode_provider_http_error(status, body, true);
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
        error_type_fn: extract_error_code_style,
        error_message_fn: extract_message_code_style,
    }
}
/// Preserve the received upstream status while recording that its body read
/// failed. This remains a provider failure, never a complete HTTP witness.
pub fn provider_http_body_read_failure(
    response: &V3ProviderHttpFailure,
    provider_id: &str,
) -> V3RelayProviderFailure {
    let reason = response
        .body_read_failure
        .as_deref()
        .expect("body read failure helper requires a failed read");
    let mut failure = provider_runtime_failure(
        V3ProviderError::ResponseBody {
            request_id: response.request_id.clone(),
            provider_id: provider_id.to_string(),
            reason: format!(
                "provider HTTP {} error body read failed: {reason}",
                response.status
            ),
        },
        provider_id,
    );
    failure.status = response.status;
    // The upstream did return an HTTP status; only its error body could not be
    // read, so the real status still belongs in `provider_status`.
    failure.provider_status = Some(response.status);
    failure.provider_body_read_failure = Some(reason.to_string());
    failure
}

/// 请求构造失败（共享版；gemini/openai/responses 形状）。
pub(crate) fn provider_response_governance_failure(
    error: V3RelayCoreError,
    request_id: &str,
    provider_id: &str,
) -> (
    V3RelayProviderFailure,
    Option<routecodex_v3_error::V3InternalErrorCode>,
) {
    match error {
        V3RelayCoreError::ResponseGovernance(super::super::V3HubRelayResponseError::GovernedAttemptEmpty) => (
            provider_request_failure("V3HubRespChatProcess03Governed", "provider_response_empty", "provider response contained no deliverable business content after Relay governance"), None,
        ),
        V3RelayCoreError::ResponseGovernance(super::super::V3HubRelayResponseError::UnharvestableToolMarkup) => (
            provider_request_failure("V3HubRespChatProcess03Governed", "relay_unharvestable_tool_markup", "recognized incomplete tool invocation cannot be delivered"),
            Some(routecodex_v3_error::V3InternalErrorCode::V3HubRelayResp03UnharvestableToolMarkup),
        ),
        V3RelayCoreError::ResponseGovernance(
            error @ (super::super::V3HubRelayResponseError::ClientFrameFailed { .. }
            | super::super::V3HubRelayResponseError::ClientFrameStoreFailed { .. }),
        ) => {
            let mut failure = provider_request_failure(
                "V3ServerRespOutbound06ClientFrame",
                "relay_client_frame_failed",
                &error,
            );
            failure.status = 599;
            if let super::super::V3HubRelayResponseError::ClientFrameStoreFailed { error } = error {
                match crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                    V3ErrorSourceKind::RuntimeFailure,
                    failure.source_stage,
                    "relay_client_frame_failed",
                    provider_failure_message(&failure),
                    crate::operation_runner::V3Err01SourceInput::ClientFrameStore(error),
                ) {
                    Ok((_, source)) => failure.attempt_source = Some(source),
                    Err(fault) => failure.error_operator_fault = Some(fault),
                }
            }
            (failure, Some(routecodex_v3_error::V3InternalErrorCode::V3RelayClientFrameProcessing))
        }
        V3RelayCoreError::ResponseGovernance(error) => {
            let mut failure = provider_request_failure("V3HubRespChatProcess03Governed", "relay_response_processing_failure", error);
            failure.status = 599;
            (failure, Some(routecodex_v3_error::V3InternalErrorCode::V3HubRelayResp03Processing))
        }
        other => (provider_runtime_failure(V3ProviderError::ResponseBody {
            request_id: request_id.to_string(), provider_id: provider_id.to_string(), reason: format!("provider response governance failed: {other}"),
        }, provider_id), None),
    }
}

pub fn provider_request_failure(
    source_stage: &'static str,
    error_type: &'static str,
    error: impl std::fmt::Display,
) -> V3RelayProviderFailure {
    V3RelayProviderFailure {
        status: 502,
        // Request-construction failure: no upstream HTTP response exists.
        provider_status: None,
        provider_body_read_failure: None,
        client_response: json!({"error":{"code":error_type,"message":error.to_string()}}),
        source_stage,
        attempt_source: None,
        terminal_projection: None,
        terminal_disposition: None,
        error_operator_fault: None,
        failed_attempt_evidence: None,
        error_type_fn: extract_error_code_style,
        error_message_fn: extract_message_code_style,
    }
}

/// provider 运行时失败（共享版；gemini/openai/responses 形状；client_disconnect
/// 仍 health-neutral 投影 499）。
pub fn provider_runtime_failure(
    error: V3ProviderError,
    provider_id: &str,
) -> V3RelayProviderFailure {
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
        return match source.and_then(|source| {
            crate::provider_failure_runtime_policy::project_v3_relay_error_source(
                source,
                V3ErrorActionScope::None,
                0,
                None,
            )
        }) {
            Ok(projected) => V3RelayProviderFailure {
                status: projected.status,
                // Internal transport handoff failure: no upstream HTTP response exists.
                provider_status: None,
                provider_body_read_failure: None,
                client_response: json!({
                    "error": {
                        "code": "provider_internal_transport_error",
                        "message": projected.error_detail
                    }
                }),
                source_stage,
                attempt_source: None,
                terminal_projection: Some(projected),
                terminal_disposition: None,
                error_operator_fault: None,
                failed_attempt_evidence: None,
                error_type_fn: extract_error_code_style,
                error_message_fn: extract_message_code_style,
            },
            Err(fault) => V3RelayProviderFailure {
                status: 599,
                provider_status: None,
                provider_body_read_failure: None,
                client_response: json!({
                    "error": {
                        "code": "provider_internal_transport_error",
                        "message": fallback_message
                    }
                }),
                source_stage,
                attempt_source: None,
                terminal_projection: None,
                terminal_disposition: Some(
                    routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                ),
                error_operator_fault: Some(fault),
                failed_attempt_evidence: None,
                error_type_fn: extract_error_code_style,
                error_message_fn: extract_message_code_style,
            },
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
    let error_code = match &error {
        V3ProviderError::Transport { reason, .. }
            if routecodex_v3_error::is_v3_provider_response_header_timeout_reason(reason) =>
        {
            V3_TRANSIENT_TRANSPORT_HANG_CODE.to_string()
        }
        // SSE 已经完成 provider response inbound 的协议判定；把这个语义错误码
        // 保留下游，健康策略才能把它和 transport hang 区分开。不能降成通用
        // provider_error，否则 relay 会按 transient 同 provider 重试后直接投影给客户端。
        V3ProviderError::MalformedSse { .. } => "provider_response_sse_event_invalid".to_string(),
        _ => "provider_error".to_string(),
    };
    let mut failure = V3RelayProviderFailure {
        status: if terminal_projection.is_some() { 499 } else { 502 },
        // Only a real upstream HTTP status may be recorded here; a transport or
        // other response-less failure stays `None` instead of the projected 502.
        provider_status: match &error {
            V3ProviderError::HttpStatus { response } => Some(response.status),
            _ => None,
        },
        provider_body_read_failure: match &error {
            V3ProviderError::ResponseBodyUnreadable { reason, .. } => Some(reason.clone()),
            _ => None,
        },
        client_response: json!({"error":{"code":error_code,"message":error.to_string()}}),
        source_stage: provider_runtime_failure_stage(&error),
        attempt_source: None,
        terminal_projection,
        terminal_disposition: None,
        error_operator_fault,
        failed_attempt_evidence: None,
        error_type_fn: extract_error_code_style,
        error_message_fn: extract_message_code_style,
    };
    match crate::hooks::build_v3_provider_error_source(failure.source_stage, error) {
        Ok(source) => failure.attempt_source = Some(source),
        Err(fault) => failure.error_operator_fault = Some(fault),
    }
    failure
}
