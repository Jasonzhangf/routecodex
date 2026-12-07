//! 统一的 relay provider 失败结构、协议形状提取器与 error type/message 取用。

use crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault;
use crate::V3RuntimeProviderFailedAttemptEvidence;
use routecodex_v3_error::V3Error06ClientProjected;
use serde_json::Value;
use std::sync::Arc;

/// 统一的 relay provider 失败结构（替代各协议 `V3*RelayProviderFailure` 副本）。
///
/// 错误 body 形状是协议 wire 差异（gemini `error.code`、anthropic `error.type`），
/// 通过 `error_type_fn` / `error_message_fn` 提取函数指针表达；构造函数（协议本地）
/// 负责填协议形状的 body 与对应提取函数。
#[derive(Debug, Clone)]
pub struct V3RelayProviderFailure {
    pub status: u16,
    /// The upstream provider's real HTTP status; `None` when no HTTP response was
    /// received. Never the client-facing projection status.
    pub provider_status: Option<u16>,
    /// A typed body-read failure for an HTTP response whose status and headers
    /// really arrived. `None` for a response-less transport failure and for a
    /// completely received upstream HTTP error. The policy uses this field to
    /// distinguish a truncated transport from an ordinary provider HTTP error.
    pub provider_body_read_failure: Option<String>,
    pub client_response: Value,
    pub source_stage: &'static str,
    /// Original typed runtime cause, used only by an explicit active episode.
    pub attempt_source: Option<routecodex_v3_error::V3Error01SourceRaised>,
    pub terminal_projection: Option<V3Error06ClientProjected>,
    pub terminal_disposition: Option<routecodex_v3_error::V3ProviderTerminalDisposition>,
    pub error_operator_fault: Option<V3RelayErrorOperatorFault>,
    /// Failure-only attempt-local wire evidence transferred to the policy event.
    /// It is never read by error classification or provider health.
    pub failed_attempt_evidence: Option<Arc<V3RuntimeProviderFailedAttemptEvidence>>,
    /// 从 client_response 提取错误类型（协议形状相关）。
    pub error_type_fn: fn(&Value) -> Option<String>,
    /// 从 client_response 提取错误消息（协议形状相关）。
    pub error_message_fn: fn(&Value) -> String,
}

/// Keep a planning operator fault typed until the Relay failure output consumes
/// it. Reselection retains any preceding provider witness in the terminalizer.
pub(crate) fn provider_operator_fault_failure(
    fault: V3RelayErrorOperatorFault,
) -> V3RelayProviderFailure {
    V3RelayProviderFailure {
        status: 599,
        provider_status: None,
        provider_body_read_failure: None,
        client_response: Value::Null,
        source_stage: fault.policy_failure.source_stage,
        attempt_source: None,
        terminal_projection: None,
        terminal_disposition: None,
        error_operator_fault: Some(fault),
        failed_attempt_evidence: None,
        error_type_fn: extract_error_code_style,
        error_message_fn: extract_message_code_style,
    }
}

/// code/status 风格错误提取（gemini / openai / responses 形状：`error.code` 或 `error.status`）。
pub fn extract_error_code_style(value: &Value) -> Option<String> {
    value
        .pointer("/error/status")
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/error/code").and_then(Value::as_str))
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

/// type 风格错误提取（anthropic 形状：`error.type`）。
pub fn extract_error_type_style(value: &Value) -> Option<String> {
    value
        .pointer("/error/type")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

/// code/status 风格错误消息（gemini / openai / responses 形状）。
pub fn extract_message_code_style(value: &Value) -> String {
    match value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/error/status").and_then(Value::as_str))
        .or_else(|| value.pointer("/error/code").and_then(Value::as_str))
        .filter(|value| !value.trim().is_empty())
    {
        Some(value) => value.to_string(),
        None => "provider returned HTTP error".to_string(),
    }
}

/// type 风格错误消息（anthropic 形状）。
pub fn extract_message_type_style(value: &Value) -> String {
    match value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.pointer("/error/type").and_then(Value::as_str))
        .filter(|value| !value.trim().is_empty())
    {
        Some(value) => value.to_string(),
        None => "provider returned HTTP error".to_string(),
    }
}
/// 从 failure 提取 error type（共享版；走协议提取函数字段）。
pub fn failure_error_type(failure: &V3RelayProviderFailure) -> Option<String> {
    (failure.error_type_fn)(&failure.client_response)
}
/// 从 failure 提取错误消息（共享版；走协议提取函数字段）。
pub fn provider_failure_message(failure: &V3RelayProviderFailure) -> String {
    (failure.error_message_fn)(&failure.client_response)
}
