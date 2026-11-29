use routecodex_v3_error::{
    V3Error01SourceRaised, V3ErrorSourceKind, V3ExternalErrorLink,
    V3InternalErrorCode,
};
use routecodex_v3_virtual_router::V3VirtualRouterError;


pub(crate) type V3DirectSourceError = Result<
    V3Error01SourceRaised,
    crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
>;

pub(crate) type V3DirectSourceResult<T> = Result<T, V3DirectSourceError>;

pub(crate) fn direct_source_error(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    source_input: crate::operation_runner::V3Err01SourceInput,
) -> V3DirectSourceError {
    crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
        source_kind,
        source_stage,
        code,
        message,
        source_input,
    )
    .map(|(_projection, source)| source)
}

pub(crate) fn direct_plain_error(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
) -> V3DirectSourceError {
    direct_source_error(
        source_kind,
        source_stage,
        code,
        message,
        crate::operation_runner::V3Err01SourceInput::Plain,
    )
}

pub(crate) fn direct_internal_error(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    internal_code: V3InternalErrorCode,
) -> V3DirectSourceError {
    direct_source_error(
        source_kind,
        source_stage,
        code,
        message,
        crate::operation_runner::V3Err01SourceInput::Internal(internal_code),
    )
}

pub(crate) fn direct_external_error(
    source_kind: V3ErrorSourceKind,
    source_stage: &'static str,
    code: impl Into<String>,
    message: impl Into<String>,
    external: V3ExternalErrorLink,
) -> V3DirectSourceError {
    direct_source_error(
        source_kind,
        source_stage,
        code,
        message,
        crate::operation_runner::V3Err01SourceInput::External(external),
    )
}

/// Direct SSE 首语义帧与帧间超时：provider 返回 200 后挂起时 fail-fast。
/// 未配置时使用 30s compatibility default；慢 provider 可显式覆盖该预算。
/// 超时归一化为 transport Error01 进入错误链（reselect / Error06 终态投影），
/// 不在 server/SSE 层裸造错误帧。
pub(crate) fn v3_direct_sse_default_timeout() -> std::time::Duration {
    std::time::Duration::from_millis(
        routecodex_v3_config::default_provider_sse_first_frame_timeout_ms(),
    )
}

pub(crate) fn v3_direct_sse_frame_interval_timeout(
    sse_first_frame_timeout_ms: Option<u64>,
) -> std::time::Duration {
    sse_first_frame_timeout_ms
        .map(std::time::Duration::from_millis)
        .unwrap_or_else(v3_direct_sse_default_timeout)
}

pub(crate) fn v3_route_plan_error_source(
    stage: &'static str,
    code: &'static str,
    error: V3VirtualRouterError,
) -> Result<V3Error01SourceRaised, crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault>
{
    // An unlisted model name is no longer a route-plan error: the router falls
    // back to normal classification, so every remaining route-plan failure is a
    // real runtime failure.
    raise_v3_runtime_failure_source(stage, code, error.to_string())
}

pub(crate) fn raise_v3_runtime_failure_source(
    stage: &'static str,
    code: &'static str,
    message: impl Into<String>,
) -> Result<V3Error01SourceRaised, crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault>
{
    crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        stage,
        code,
        message,
        crate::operation_runner::V3Err01SourceInput::Plain,
    )
    .map(|(_projection, source)| source)
}
