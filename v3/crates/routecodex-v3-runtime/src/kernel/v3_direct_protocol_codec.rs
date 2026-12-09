//! V3 Direct 执行统一骨架的协议 codec。
//!
//! Jason 2026-08-08：不同协议（responses / openai_chat / anthropic / gemini）
//! 到 relay 与 direct 必须共用同一个执行框架，只有 codec 不同；禁止每个协议
//! 独立写一套 runtime。本 trait 收敛 direct 骨架的协议差异面：
//! - 标准化类型/构建（`Standardized` / `build_standardized`）
//! - 路由事实（`router_facts`）
//! - direct 策略（`Policy` / `run_route`）
//! - 出站 wire 与 transport（`run_request_projection` / `run_provider_transport`）
//! - 协议控制面（续接与 web search 等，responses 实现，chat 等默认无）
//!
//! 骨架执行流程（路由 -> 选择 -> 决策 -> 策略 -> wire -> transport -> 发送 ->
//! 响应投影 -> 客户端帧 + 失败策略循环）在 `crate::kernel::execute_v3_direct_runtime_kernel_core`
//! 中只实现一份。
use crate::nodes::{V3ChatDirect11Policy, V3Req04StandardizedChat};
use crate::V3DirectOutboundHooks;
use crate::{
    direct_response_hooks::V3DirectResponseCompatContext, operation_runner::V3Err01SourceInput,
    shared_parts::V3DirectSourceResult,
};
use routecodex_v3_error::{V3Error01SourceRaised, V3ErrorSourceKind, V3InternalErrorCode};
use routecodex_v3_provider_responses::V3ProviderResp14Raw;
use routecodex_v3_target::V3Target10ConcreteProviderSelected;
use std::future::Future;
use std::pin::Pin;

pub type V3DirectResponseProjectionFuture = Pin<
    Box<
        dyn Future<Output = V3DirectSourceResult<crate::shared_parts::V3ProviderResponseProjection>>
            + Send,
    >,
>;

pub(crate) fn build_direct_response_compat_context(
    target: &V3Target10ConcreteProviderSelected,
    namespace_tool_identities: provider_compat_core::namespace_identity::NamespaceToolAliases,
    tool_thinking_enabled: bool,
    tool_thinking_turn_context: crate::hub_v1::V3ToolThinkingTurnContext,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
) -> Result<V3DirectResponseCompatContext, String> {
    Ok(V3DirectResponseCompatContext {
        provider_protocol: crate::hub_v1::provider_wire_protocol_for_selected_candidate(
            &target.candidate,
        )?,
        canonical_model_id: target.candidate.model_id.clone(),
        model_capabilities: target.candidate.model_capabilities.clone(),
        compatibility_profile: target.candidate.compatibility_profile.clone(),
        tool_thinking_enabled,
        tool_thinking_turn_context,
        custom_tool_function_binding,
        namespace_tool_identities,
        runtime_timing: crate::runtime_timing::V3RuntimeTimingState::start(),
    })
}

pub trait V3DirectProtocolCodec {
    type Standardized;
    type Policy: Clone + Send + Sync + 'static;
    type Control;
    type Projected: Send + 'static;
    type Compatible: Send + 'static;

    const ENTRY_PROTOCOL: &'static str;
    const HUB_ENTRY_PROTOCOL: crate::hub_v1::V3HubEntryProtocol;
    const STANDARDIZED_STAGE: &'static str;
    const POLICY_STAGE: &'static str;

    fn build_standardized(
        raw: crate::nodes::V3Server03HttpRequestRaw,
    ) -> Result<Self::Standardized, String>;

    fn server_id(standardized: &Self::Standardized) -> &str;
    fn endpoint(standardized: &Self::Standardized) -> &str;
    fn request_id(standardized: &Self::Standardized) -> &str;
    fn body(standardized: &Self::Standardized) -> &serde_json::Value;
    fn body_mut(standardized: &mut Self::Standardized) -> &mut serde_json::Value;
    fn tool_thinking_turn_context(
        standardized: &Self::Standardized,
    ) -> &crate::hub_v1::V3ToolThinkingTurnContext;
    fn policy_target(policy: &Self::Policy) -> &V3Target10ConcreteProviderSelected;
    fn policy_body(policy: &Self::Policy) -> &serde_json::Value;

    fn request_hooks() -> V3DirectOutboundHooks<Self::Policy, Self::Projected, Self::Compatible>;

    fn run_route(
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy;

    fn provider_transport_handoff_scope(
        standardized: &Self::Standardized,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderTransportHandoffScope, String>;

    fn run_response_projection(
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture;

    /// 协议控制面：失败会话作用域（responses 续接作用域；chat 用请求本身）。
    fn failure_session_scope(
        control: &Self::Control,
        standardized: &Self::Standardized,
    ) -> routecodex_v3_error::V3ProviderFailureSessionScope;

    /// 协议控制面：续接精确 pin 目标（responses 实现；chat 无）。
    fn pinned_target(
        control: &mut Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        standardized: &Self::Standardized,
        provider_health: &crate::provider_failure_runtime_policy::V3ProviderFailureRuntimeHealth,
        now_epoch_ms: u64,
    ) -> Result<Option<V3Target10ConcreteProviderSelected>, V3Error01SourceRaised> {
        let _ = (
            control,
            manifest,
            standardized,
            provider_health,
            now_epoch_ms,
        );
        Ok(None)
    }

    /// 协议控制面：发送前的控制准备（responses 的 web search；
    /// chat 等默认无）。返回 false 表示骨架应跳过控制准备。
    fn prepare_before_send(
        control: &mut Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &mut Self::Standardized,
        request_id: &str,
        now_epoch_ms: u64,
        trace: &mut Vec<&'static str>,
    ) -> V3DirectSourceResult<bool> {
        let _ = (
            control,
            manifest,
            server_id,
            standardized,
            request_id,
            now_epoch_ms,
            trace,
        );
        Ok(false)
    }

    /// 协议控制面：响应后的提交/释放（当前默认无额外协议 commit）。
    fn commit_after_response(
        _receipt: &crate::nodes::V3AttemptSuccessReceipt,
        control: &Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &Self::Standardized,
        request_id: &str,
        trace: &mut Vec<&'static str>,
    ) -> Result<(), V3Error01SourceRaised> {
        let _ = (
            _receipt,
            control,
            manifest,
            server_id,
            standardized,
            request_id,
            trace,
        );
        Ok(())
    }

    /// 协议控制面：错误路径的续接释放（responses 实现；chat 无）。
    fn release_after_error(
        control: &Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &Self::Standardized,
        request_id: &str,
        trace: &mut Vec<&'static str>,
    ) -> Result<(), V3Error01SourceRaised> {
        let _ = (
            control,
            manifest,
            server_id,
            standardized,
            request_id,
            trace,
        );
        Ok(())
    }

    fn matches_raw_request(
        _standardized: &Self::Standardized,
        _raw: &crate::nodes::V3Server03HttpRequestRaw,
    ) -> bool {
        true
    }

    fn check_retired_continuation(
        _body: &serde_json::Value,
    ) -> Option<
        Result<
            V3Error01SourceRaised,
            crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
        >,
    > {
        None
    }

    fn has_unprojected_history_images(
        _payload: &serde_json::Value,
        _control: &crate::nodes::V3RequestExecutionControl,
    ) -> bool {
        false
    }

    fn request_purpose(
        _standardized: &Self::Standardized,
        fallback: crate::nodes::V3RequestPurpose,
    ) -> crate::nodes::V3RequestPurpose {
        fallback
    }

    fn hook_registry_override(_control: &Self::Control) -> Option<&crate::V3HookRegistry> {
        None
    }

    fn run_route_with_control(
        _control: &Self::Control,
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy {
        Self::run_route(selected, standardized)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_before_send_with_execution_control(
        control: &mut Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &mut Self::Standardized,
        request_id: &str,
        now_epoch_ms: u64,
        _execution_control: &crate::nodes::V3RequestExecutionControl,
        trace: &mut Vec<&'static str>,
    ) -> V3DirectSourceResult<bool> {
        Self::prepare_before_send(
            control,
            manifest,
            server_id,
            standardized,
            request_id,
            now_epoch_ms,
            trace,
        )
    }

    fn run_provider_request_with_control(
        _control: &Self::Control,
        _policy: &Self::Policy,
        _drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
        _retain_request_cipher: bool,
        _trace: Option<&mut Vec<&'static str>>,
    ) -> Option<
        Result<
            crate::operation_runner::provider_request::V3DirectProviderRequest,
            crate::operation_runner::provider_request::V3DirectProviderRequestError,
        >,
    > {
        None
    }

    fn run_response_projection_with_control(
        _control: &Self::Control,
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        Self::run_response_projection(raw, context)
    }
}

pub struct V3ResponsesDirectControl {
    pub hook_registry: crate::V3HookRegistry,
}

/// Responses 协议 codec（同协议 direct wire = responses wire，接入统一 direct 骨架）。
pub struct V3ResponsesDirectCodec;

impl V3DirectProtocolCodec for V3ResponsesDirectCodec {
    type Standardized = crate::nodes::V3Req04StandardizedResponses;
    type Policy = crate::nodes::V3ResponsesDirect11Policy;
    type Control = V3ResponsesDirectControl;
    type Projected = crate::hooks::ResponsesProjected;
    type Compatible = crate::hooks::ResponsesCompatible;

    const ENTRY_PROTOCOL: &'static str = "responses";
    const HUB_ENTRY_PROTOCOL: crate::hub_v1::V3HubEntryProtocol =
        crate::hub_v1::V3HubEntryProtocol::Responses;
    const STANDARDIZED_STAGE: &'static str = "V3Req04StandardizedResponses";
    const POLICY_STAGE: &'static str = "V3ResponsesDirect11Policy";

    fn build_standardized(
        raw: crate::nodes::V3Server03HttpRequestRaw,
    ) -> Result<Self::Standardized, String> {
        crate::nodes::build_v3_req_04_standardized_responses_from_v3_server_03(raw)
    }

    fn server_id(standardized: &Self::Standardized) -> &str {
        &standardized.server_id
    }
    fn endpoint(standardized: &Self::Standardized) -> &str {
        &standardized.endpoint
    }
    fn request_id(standardized: &Self::Standardized) -> &str {
        &standardized.request_id
    }
    fn body(standardized: &Self::Standardized) -> &serde_json::Value {
        &standardized.body
    }
    fn body_mut(standardized: &mut Self::Standardized) -> &mut serde_json::Value {
        &mut standardized.body
    }
    fn tool_thinking_turn_context(
        standardized: &Self::Standardized,
    ) -> &crate::hub_v1::V3ToolThinkingTurnContext {
        &standardized.tool_thinking_turn_context
    }
    fn policy_target(policy: &Self::Policy) -> &V3Target10ConcreteProviderSelected {
        &policy.target
    }
    fn policy_body(policy: &Self::Policy) -> &serde_json::Value {
        &policy.request_body
    }

    fn request_hooks() -> V3DirectOutboundHooks<Self::Policy, Self::Projected, Self::Compatible> {
        crate::hooks::responses_direct_outbound_hooks()
    }

    fn run_route(
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy {
        crate::hooks::register_responses_direct_hooks().run_route(selected, standardized)
    }

    fn run_route_with_control(
        control: &Self::Control,
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy {
        control.hook_registry.run_route(selected, standardized)
    }

    fn provider_transport_handoff_scope(
        standardized: &Self::Standardized,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderTransportHandoffScope, String> {
        match (
            standardized.pipeline_id.clone(),
            standardized.port,
            standardized
                .failure_session_scope
                .transport_handoff_scope()
                .map(|(_, _, generation)| generation),
        ) {
            (Some(pipeline_id), Some(port), Some(runtime_generation)) => {
                Ok(routecodex_v3_provider_responses::V3ProviderTransportHandoffScope {
                    pipeline_id,
                    server_id: standardized.server_id.clone(),
                    port,
                    session_scope: format!(
                        "{}:{}:{}",
                        standardized.failure_session_scope.server_id(),
                        standardized.failure_session_scope.routing_group(),
                        standardized.failure_session_scope.session_id()
                    ),
                    runtime_generation,
                })
            }
            _ => Err("provider transport handoff scope is missing".to_string()),
        }
    }

    fn run_response_projection(
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        let registry = crate::hooks::register_responses_direct_hooks();
        Box::pin(async move {
            registry
                .run_response_projection_with_context(raw, context)
                .await
        })
    }

    fn run_response_projection_with_control(
        control: &Self::Control,
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        let registry = control.hook_registry.clone();
        Box::pin(async move {
            registry
                .run_response_projection_with_context(raw, context)
                .await
        })
    }

    fn failure_session_scope(
        _control: &Self::Control,
        standardized: &Self::Standardized,
    ) -> routecodex_v3_error::V3ProviderFailureSessionScope {
        standardized.failure_session_scope.clone()
    }

    fn matches_raw_request(
        standardized: &Self::Standardized,
        raw: &crate::nodes::V3Server03HttpRequestRaw,
    ) -> bool {
        standardized.request_id == raw.request_id
            && standardized.execution_id == raw.execution_id
            && standardized.server_id == raw.server_id
            && standardized.port == raw.port
            && standardized.pipeline_id == raw.pipeline_id
            && standardized.failure_session_scope == raw.failure_session_scope
            && standardized.endpoint == raw.path
            && standardized.method == raw.method
            && standardized.request_purpose == raw.request_purpose
    }

    fn check_retired_continuation(
        body: &serde_json::Value,
    ) -> Option<
        Result<
            V3Error01SourceRaised,
            crate::provider_failure_runtime_policy::V3RelayErrorOperatorFault,
        >,
    > {
        crate::kernel::v3_direct_retired_continuation_error(body)
    }

    fn has_unprojected_history_images(
        payload: &serde_json::Value,
        control: &crate::nodes::V3RequestExecutionControl,
    ) -> bool {
        crate::image_history::has_unprojected_history_images(
            payload,
            control.image_history.as_ref(),
        )
    }

    fn request_purpose(
        standardized: &Self::Standardized,
        _fallback: crate::nodes::V3RequestPurpose,
    ) -> crate::nodes::V3RequestPurpose {
        standardized.request_purpose
    }

    fn hook_registry_override(control: &Self::Control) -> Option<&crate::V3HookRegistry> {
        Some(&control.hook_registry)
    }

    fn prepare_before_send_with_execution_control(
        _control: &mut Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &mut Self::Standardized,
        _request_id: &str,
        _now_epoch_ms: u64,
        execution_control: &crate::nodes::V3RequestExecutionControl,
        _trace: &mut Vec<&'static str>,
    ) -> V3DirectSourceResult<bool> {
        crate::hooks::responses_direct_prepare_before_send(
            manifest,
            server_id,
            standardized,
            execution_control.image_history.as_ref(),
        )?;
        Ok(crate::hub_v1::v3_tool_thinking_enabled_for_server(
            manifest, server_id,
        ))
    }

    fn run_provider_request_with_control(
        control: &Self::Control,
        policy: &Self::Policy,
        drop_context: &crate::projection_drop_log::V3ProjectionDropContext,
        retain_request_cipher: bool,
        trace: Option<&mut Vec<&'static str>>,
    ) -> Option<
        Result<
            crate::operation_runner::provider_request::V3DirectProviderRequest,
            crate::operation_runner::provider_request::V3DirectProviderRequestError,
        >,
    > {
        Some(control.hook_registry.run_provider_request(
            policy,
            drop_context,
            retain_request_cipher,
            trace,
        ))
    }
}

/// Chat 协议 codec（同协议 direct wire = openai_chat wire）。
pub struct V3ChatDirectCodec;

impl V3DirectProtocolCodec for V3ChatDirectCodec {
    type Standardized = V3Req04StandardizedChat;
    type Policy = V3ChatDirect11Policy;
    type Control = ();
    type Projected = ();
    type Compatible = ();

    const ENTRY_PROTOCOL: &'static str = "openai_chat";
    const HUB_ENTRY_PROTOCOL: crate::hub_v1::V3HubEntryProtocol =
        crate::hub_v1::V3HubEntryProtocol::OpenAiChat;
    const STANDARDIZED_STAGE: &'static str = "V3Req04StandardizedChat";
    const POLICY_STAGE: &'static str = "V3ChatDirect11Policy";

    fn build_standardized(
        raw: crate::nodes::V3Server03HttpRequestRaw,
    ) -> Result<Self::Standardized, String> {
        crate::nodes::build_v3_chat_req_04_standardized_from_v3_server_03(raw)
    }

    fn server_id(standardized: &Self::Standardized) -> &str {
        &standardized.server_id
    }
    fn endpoint(standardized: &Self::Standardized) -> &str {
        &standardized.endpoint
    }
    fn request_id(standardized: &Self::Standardized) -> &str {
        &standardized.request_id
    }
    fn body(standardized: &Self::Standardized) -> &serde_json::Value {
        &standardized.body
    }
    fn body_mut(standardized: &mut Self::Standardized) -> &mut serde_json::Value {
        &mut standardized.body
    }
    fn tool_thinking_turn_context(
        standardized: &Self::Standardized,
    ) -> &crate::hub_v1::V3ToolThinkingTurnContext {
        &standardized.tool_thinking_turn_context
    }
    fn policy_target(policy: &Self::Policy) -> &V3Target10ConcreteProviderSelected {
        &policy.target
    }

    fn run_route(
        selected: V3Target10ConcreteProviderSelected,
        standardized: &Self::Standardized,
    ) -> Self::Policy {
        crate::nodes::build_v3_chat_direct_11_policy_from_v3_target_10(selected, standardized)
    }

    fn policy_body(policy: &Self::Policy) -> &serde_json::Value {
        &policy.request_body
    }

    fn request_hooks() -> V3DirectOutboundHooks<Self::Policy, (), ()> {
        crate::hooks::chat_direct_outbound_hooks()
    }

    fn provider_transport_handoff_scope(
        standardized: &Self::Standardized,
    ) -> Result<routecodex_v3_provider_responses::V3ProviderTransportHandoffScope, String> {
        Ok(
            routecodex_v3_provider_responses::V3ProviderTransportHandoffScope {
                pipeline_id: standardized.pipeline_id.clone().ok_or_else(|| {
                    "provider transport handoff pipeline_id is missing".to_string()
                })?,
                server_id: standardized.server_id.clone(),
                port: standardized
                    .port
                    .ok_or_else(|| "provider transport handoff port is missing".to_string())?,
                session_scope: format!(
                    "{}:{}:{}",
                    standardized.failure_session_scope.server_id(),
                    standardized.failure_session_scope.routing_group(),
                    standardized.failure_session_scope.session_id()
                ),
                runtime_generation: standardized
                    .failure_session_scope
                    .transport_handoff_scope()
                    .map(|(_, _, generation)| generation)
                    .ok_or_else(|| {
                        "provider transport handoff runtime_generation is missing".to_string()
                    })?,
            },
        )
    }

    fn run_response_projection(
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectResponseProjectionFuture {
        crate::hooks::chat_direct_response_projection_hook(raw, context)
    }

    fn prepare_before_send(
        _control: &mut Self::Control,
        manifest: &routecodex_v3_config::V3Config05ManifestPublished,
        server_id: &str,
        standardized: &mut Self::Standardized,
        _request_id: &str,
        _now_epoch_ms: u64,
        _trace: &mut Vec<&'static str>,
    ) -> V3DirectSourceResult<bool> {
        let enabled = crate::hub_v1::v3_tool_thinking_enabled_for_server(manifest, server_id);
        if standardized.tool_thinking_turn_context.enabled_flag() {
            return Ok(true);
        }
        standardized.tool_thinking_turn_context =
            crate::operation_runner::provider_request::govern_v3_direct_request(
                &mut standardized.body,
                move |mut body| {
                    let current_payload_start =
                        crate::hub_v1::current_v3_tool_thinking_payload_start(&body).map_err(
                            |error| {
                                crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                                    V3ErrorSourceKind::RuntimeFailure,
                                    "V3Req04StandardizedChat",
                                    "direct_tool_thinking_req04_current_boundary_missing",
                                    error,
                                    V3Err01SourceInput::Internal(
                                        V3InternalErrorCode::V3Req04StandardizedChat,
                                    ),
                                )
                                .map(|(_, source)| source)
                            },
                        )?;
                    let context = crate::hub_v1::compile_v3_tool_thinking_turn_context_at_req04(
                        &mut body,
                        current_payload_start,
                        enabled,
                    )
                    .map_err(|error| {
                        crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                            V3ErrorSourceKind::RuntimeFailure,
                            "V3Req04StandardizedChat",
                            "direct_tool_thinking_req04_injection_failed",
                            error.to_string(),
                            V3Err01SourceInput::Internal(
                                V3InternalErrorCode::V3Req04StandardizedChat,
                            ),
                        )
                        .map(|(_, source)| source)
                    })?;
                    Ok((body, context))
                },
            )?;
        Ok(enabled)
    }

    fn failure_session_scope(
        _control: &Self::Control,
        standardized: &Self::Standardized,
    ) -> routecodex_v3_error::V3ProviderFailureSessionScope {
        standardized.failure_session_scope.clone()
    }
}
