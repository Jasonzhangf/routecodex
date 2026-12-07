//! relay runtime 共享编排辅助（骨架逻辑无生命周期）。
//!
//! 这些函数只被 relay 主循环（execute_v3_*_relay_runtime_inner）调用，不自己管理
//! retry/error/SSE 状态；生命周期由主循环持有。目标：消除 4 个 relay runtime
//! （responses / anthropic / openai_chat / gemini）各自复制的辅助副本
//! （server_routing_group / provider_target / handle_provider_failure /
//! provider_*_failure / failure_error_type / provider_failure_message / error_output）。
//!
//! 错误统一以 `String` 表达，调用方（协议 runtime）负责 map_err 到自身错误类型；
//! 统一失败结构 [`V3RelayProviderFailure`] 替代各协议 `V3*RelayProviderFailure` 副本。
//!
//! 本文件是组合骨架：骨架类型 [`V3RelayCoreError`] 与对外重导出；实现按单一职责
//! 分居下列子模块（对外可见路径保持不变）：
//! - `transport_timeouts`：transport / SSE 超时预算
//! - `provider_failure`：统一失败结构、错误提取器与 error type/message 取用
//! - `witness`：external HTTP witness 与 provider 失败 attempt 证据
//! - `failure_constructors`：HTTP status / body-read / governance / request / runtime 失败构造
//! - `terminalize`：失败终态化（Error01 -> Error06 投影与 terminal disposition）
//! - `routing`：server / provider 选择与池
//! - `policy_events`：失败策略/健康交互与 policy 事件观测
//! - `observability`：observability、SSE 响应链 trace、客户端 SSE usage 观测
//! - `execution_control`：relay 交接入口状态与请求执行控制

use std::fmt;

#[path = "relay_runtime_shared/execution_control.rs"]
mod execution_control;
#[path = "relay_runtime_shared/failure_constructors.rs"]
mod failure_constructors;
#[path = "relay_runtime_shared/observability.rs"]
mod observability;
#[path = "relay_runtime_shared/policy_events.rs"]
mod policy_events;
#[path = "relay_runtime_shared/provider_failure.rs"]
mod provider_failure;
#[path = "relay_runtime_shared/routing.rs"]
mod routing;
#[path = "relay_runtime_shared/terminalize.rs"]
mod terminalize;
#[path = "relay_runtime_shared/transport_timeouts.rs"]
mod transport_timeouts;
#[path = "relay_runtime_shared/witness.rs"]
mod witness;

#[cfg(test)]
#[path = "relay_runtime_shared/tests.rs"]
mod tests;

pub(crate) use execution_control::{
    relay_handoff_entry_state, relay_request_execution_control,
};

pub(crate) use failure_constructors::provider_response_governance_failure;
pub use failure_constructors::{
    provider_http_body_read_failure, provider_http_failure, provider_request_failure,
    provider_runtime_failure,
};

pub(crate) use observability::{
    build_v3_relay_observability, wrap_v3_relay_client_sse_usage_observation,
    V3RelayCommittedSseStream, V3RelayProjectedSseStream,
};
pub use observability::{error_output, push_sse_response_chain_trace};

pub(crate) use policy_events::{
    build_v3_runtime_provider_failure_observation_from_policy_event,
    handle_provider_failure_with_response_code_and_active_keys,
};

pub use provider_failure::{extract_error_type_style, extract_message_type_style};
#[cfg(test)]
pub(crate) use provider_failure::{failure_error_type, provider_failure_message};
pub(crate) use provider_failure::{provider_operator_fault_failure, V3RelayProviderFailure};

pub(crate) use routing::{bind_v3_selected_business_auth_kind, provider_pool_exhausted_source};
pub use routing::{provider_target, server_routing_group};

pub use terminalize::{terminalize_provider_failure, terminalize_provider_failure_with_source};

pub(crate) use transport_timeouts::{
    v3_provider_sse_idle_timeout, v3_relay_transport_send_timeout,
};
#[cfg(test)]
pub(crate) use transport_timeouts::v3_relay_transport_response_timeout;

pub(crate) use witness::{
    build_v3_runtime_provider_failed_attempt_evidence_from_error,
    build_v3_runtime_provider_failed_attempt_evidence_from_response,
    external_http_witness_from_provider_error,
};
pub use witness::{external_http_witness, external_http_witness_head};

/// 骨架内部错误（协议入口负责映射到自身错误类型）。
#[derive(Debug, Clone, PartialEq)]
pub enum V3RelayCoreError {
    StaticRegistry(String),
    EndpointPath(String),
    Target(String),
    ResponseGovernance(super::V3HubRelayResponseError),
    ExecutionControlResponse(String),
}

impl fmt::Display for V3RelayCoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            V3RelayCoreError::StaticRegistry(message) => write!(f, "static registry: {message}"),
            V3RelayCoreError::EndpointPath(message) => write!(f, "endpoint path: {message}"),
            V3RelayCoreError::Target(message) => write!(f, "target: {message}"),
            V3RelayCoreError::ResponseGovernance(error) => error.fmt(f),
            V3RelayCoreError::ExecutionControlResponse(message) => {
                write!(f, "execution control response: {message}")
            }
        }
    }
}
