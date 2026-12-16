use crate::direct_response_hooks::{
    normalize_v3_direct_complete_json_response, rewrite_v3_direct_complete_response_attempt,
    V3DirectResponseCompatContext, V3DirectResponseHookFailure,
};
use crate::kernel::direct_request_key_hooks::{
    apply_v3_direct_request_key_hook, default_v3_direct_request_key_hook_catalog,
    V3DirectRequestKeyHookCatalog, V3DirectRequestProtocol,
};
use crate::kernel::V3DirectSseTypedHookCatalog;
use crate::nodes::{
    build_v3_responses_direct_11_policy_from_v3_target_10, V3ChatDirect11Policy,
    V3Req04StandardizedResponses, V3ResponsesDirect11Policy,
};
use crate::operation_runner::provider_request::{
    adjust_direct_provider_request, govern_v3_direct_request, V3DirectOutboundHooks,
    V3DirectProviderRequest, V3DirectProviderRequestError,
};
use crate::operation_runner::V3Err01SourceInput;
use crate::projection_drop_log::V3ProjectionDropContext;
use crate::provider_failure_runtime_policy::raise_v3_source_via_err01;
use crate::shared_parts::{
    project_provider_raw_to_client_payload_for_complete_response_hooks,
    project_provider_raw_to_client_payload_with_plan_and_projection, V3DirectSourceError,
    V3DirectSourceResult, V3ProviderAttemptBody, V3ProviderResponseProjection,
};
use provider_compat_core::namespace_tools::NamespaceToolIdentityRegistry;
use routecodex_v3_error::{
    V3Error01SourceRaised, V3Error05ExecutionDecision, V3ErrorActionScope, V3ErrorSourceKind,
    V3ExternalErrorKind, V3ExternalErrorLink, V3InternalErrorCode,
};
use routecodex_v3_provider_responses::{
    build_v3_provider_12_responses_wire_payload, V3Provider12ResponsesWirePayload, V3ProviderError,
    V3ProviderResp14Raw, V3Transport13ResponsesHttpRequest,
};
use routecodex_v3_target::V3Target10ConcreteProviderSelected;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;

fn apply_v3_direct_request_key_hook_with_catalog(
    body: Value,
    protocol: V3DirectRequestProtocol,
    catalog: &V3DirectRequestKeyHookCatalog,
) -> V3DirectSourceResult<Value> {
    let mut catalog = *catalog;
    apply_v3_direct_request_key_hook(body, protocol, &mut catalog).map_err(|error| {
        raise_v3_source_via_err01(
            V3ErrorSourceKind::RuntimeFailure,
            "V3DirectRequestKeyHook",
            "direct_request_key_hook_failed",
            error,
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .map(|(_, source)| source)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3HookPoint {
    Route,
    RequestProjection,
    ProviderTransport,
    ResponseProjection,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3RegisteredHook {
    pub hook_id: &'static str,
    pub hook_point: V3HookPoint,
    pub input_node: &'static str,
    pub output_node: &'static str,
}

type RouteHook = fn(
    V3Target10ConcreteProviderSelected,
    &V3Req04StandardizedResponses,
) -> V3ResponsesDirect11Policy;
pub(crate) type ResponsesProjected = (
    NamespaceToolIdentityRegistry,
    crate::hub_v1::V3HubProviderWireProtocol,
);
pub(crate) type ResponsesCompatible = (
    NamespaceToolIdentityRegistry,
    Option<provider_compat_core::CustomToolFunctionBinding>,
);
pub(crate) type ResponsesOutboundHooks =
    V3DirectOutboundHooks<V3ResponsesDirect11Policy, ResponsesProjected, ResponsesCompatible>;
type ResponseProjectionFuture =
    Pin<Box<dyn Future<Output = V3DirectSourceResult<V3ProviderResponseProjection>> + Send>>;
type ContextualResponseProjectionHook =
    fn(V3ProviderResp14Raw, V3DirectResponseCompatContext) -> ResponseProjectionFuture;
type CompleteResponseSseHook =
    fn(
        &[bytes::Bytes],
        usize,
        &crate::direct_response_hooks::V3DirectDsmlContext,
    ) -> Result<Option<(Vec<Vec<u8>>, usize)>, V3DirectResponseHookFailure>;
type CompleteResponseJsonHook = fn(
    &mut Value,
    &crate::direct_response_hooks::V3DirectDsmlContext,
) -> Result<(), V3DirectResponseHookFailure>;
type ErrorHook = fn(
    V3Error01SourceRaised,
    V3ErrorActionScope,
    usize,
    bool,
) -> Result<
    (Value, V3Error05ExecutionDecision),
    crate::operation_runner::OperationRunnerError,
>;

#[derive(Clone, Copy)]
pub struct V3HookRegistry {
    pub(crate) restore_direct_refill_history: fn(
        &mut Value,
        &crate::nodes::V3RequestExecutionControl,
        &routecodex_v3_target::V3ActiveKeyIdentity,
        crate::refill_history::V3RefillScope,
    ) -> Result<(), &'static str>,
    hooks: &'static [V3RegisteredHook],
    route: RouteHook,
    request_hooks: fn() -> ResponsesOutboundHooks,
    request_key_catalog: V3DirectRequestKeyHookCatalog,
    direct_sse_typed_hooks: V3DirectSseTypedHookCatalog,
    contextual_response_projection: ContextualResponseProjectionHook,
    complete_response_json: CompleteResponseJsonHook,
    complete_response_sse: CompleteResponseSseHook,
    error: ErrorHook,
}

#[derive(Debug)]
pub(crate) enum V3DirectCompleteResponseError {
    Normalization(V3DirectResponseHookFailure),
    Store(crate::execution_control::V3AttemptStoreError),
    Operator(String),
}

impl From<crate::execution_control::V3AttemptStoreError> for V3DirectCompleteResponseError {
    fn from(error: crate::execution_control::V3AttemptStoreError) -> Self {
        Self::Store(error)
    }
}

pub(crate) fn direct_complete_response_error_source(
    error: V3DirectCompleteResponseError,
) -> V3DirectSourceError {
    match error {
        V3DirectCompleteResponseError::Normalization(failure) => {
            direct_complete_response_hook_failure_source(failure)
        }
        V3DirectCompleteResponseError::Store(error) => crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3DirectResp14ProviderProjectionPrepared",
            "direct_response_hook_store",
            error.to_string(),
        ),
        V3DirectCompleteResponseError::Operator(error) => crate::shared_parts::direct_plain_error(
            V3ErrorSourceKind::RuntimeFailure,
            "V3DirectResp14ProviderProjectionPrepared",
            "direct_response_governance_operator_failed",
            error,
        ),
    }
}

pub(crate) fn direct_complete_response_hook_failure_source(
    failure: V3DirectResponseHookFailure,
) -> V3DirectSourceError {
    match failure {
        V3DirectResponseHookFailure::UnharvestableToolMarkup => {
            crate::shared_parts::direct_internal_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3DirectResp14ProviderProjectionPrepared",
                "direct_tool_markup_unharvestable",
                "direct response contains tool markup that cannot be harvested into a native call",
                V3InternalErrorCode::V3DirectResp14UnharvestableToolMarkup,
            )
        }
    }
}

impl std::fmt::Debug for V3HookRegistry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3HookRegistry")
            .field("hooks", &self.hooks)
            .finish()
    }
}

impl V3HookRegistry {
    pub(crate) fn project_complete_direct_json(
        &self,
        payload: &mut Value,
        context: &crate::direct_response_hooks::V3DirectDsmlContext,
    ) -> Result<(), V3DirectCompleteResponseError> {
        let hook = self.complete_response_json;
        let context = context.clone();
        let (governed, ()) = crate::operation_runner::response::ResponseStage::Govern.run(
            std::mem::take(payload),
            move |mut payload| {
                hook(&mut payload, &context)
                    .map_err(V3DirectCompleteResponseError::Normalization)?;
                Ok((payload, ()))
            },
            V3DirectCompleteResponseError::Operator,
        )?;
        *payload = governed;
        Ok(())
    }

    pub(crate) fn project_complete_direct_sse(
        &self,
        builder: &mut crate::execution_control::V3CommittedClientSseBuilder,
        context: &crate::direct_response_hooks::V3DirectDsmlContext,
    ) -> Result<(), V3DirectCompleteResponseError> {
        builder.rewrite_complete_attempt(|frames| {
            (self.complete_response_sse)(frames, 0, context)
                .map_err(V3DirectCompleteResponseError::Normalization)
        })
    }

    pub fn hooks(&self) -> &'static [V3RegisteredHook] {
        self.hooks
    }

    pub fn require_hook(&self, hook_id: &str) -> bool {
        self.hooks.iter().any(|hook| hook.hook_id == hook_id)
    }

    pub fn run_route(
        &self,
        selected: V3Target10ConcreteProviderSelected,
        standardized: &V3Req04StandardizedResponses,
    ) -> V3ResponsesDirect11Policy {
        (self.route)(selected, standardized)
    }

    pub(crate) fn run_provider_request(
        &self,
        policy: &V3ResponsesDirect11Policy,
        drop_context: &V3ProjectionDropContext,
        retain_request_cipher: bool,
        trace: Option<&mut Vec<&'static str>>,
    ) -> Result<V3DirectProviderRequest, V3DirectProviderRequestError> {
        (self.request_hooks)().run(
            policy.request_body.clone(),
            std::sync::Arc::new(policy.clone()),
            self.request_key_catalog,
            drop_context,
            retain_request_cipher,
            trace,
        )
    }

    pub(crate) fn direct_sse_typed_hooks(&self) -> V3DirectSseTypedHookCatalog {
        self.direct_sse_typed_hooks
    }

    pub async fn run_response_projection_with_context(
        &self,
        raw: V3ProviderResp14Raw,
        context: V3DirectResponseCompatContext,
    ) -> V3DirectSourceResult<V3ProviderResponseProjection> {
        (self.contextual_response_projection)(raw, context).await
    }

    pub fn run_error(
        &self,
        source: V3Error01SourceRaised,
        scope: V3ErrorActionScope,
        candidates_remaining: usize,
        default_pool_available: bool,
    ) -> Result<(Value, V3Error05ExecutionDecision), crate::operation_runner::OperationRunnerError>
    {
        (self.error)(source, scope, candidates_remaining, default_pool_available)
    }
}

pub fn register_responses_direct_hooks() -> V3HookRegistry {
    let catalog = default_v3_direct_request_key_hook_catalog();
    register_responses_direct_hooks_with_key_catalog(&catalog)
}

pub fn register_responses_direct_hooks_with_key_catalog(
    request_key_catalog: &V3DirectRequestKeyHookCatalog,
) -> V3HookRegistry {
    static HOOKS: &[V3RegisteredHook] = &[
        V3RegisteredHook {
            hook_id: "ResponsesDirectRouteHook",
            hook_point: V3HookPoint::Route,
            input_node: "V3Target10ConcreteProviderSelected",
            output_node: "V3ResponsesDirect11Policy",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectRequestProjectionHook",
            hook_point: V3HookPoint::RequestProjection,
            input_node: "V3ResponsesDirect11Policy",
            output_node: "V3Provider12ResponsesWirePayload",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectSystemPromptKeyHook",
            hook_point: V3HookPoint::RequestProjection,
            input_node: "V3Provider12ResponsesWirePayload",
            output_node: "V3Provider12ResponsesWirePayload",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectDeveloperPromptKeyHook",
            hook_point: V3HookPoint::RequestProjection,
            input_node: "V3Provider12ResponsesWirePayload",
            output_node: "V3Provider12ResponsesWirePayload",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectToolsKeyHook",
            hook_point: V3HookPoint::RequestProjection,
            input_node: "V3Provider12ResponsesWirePayload",
            output_node: "V3Provider12ResponsesWirePayload",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectProviderTransportHook",
            hook_point: V3HookPoint::ProviderTransport,
            input_node: "V3Provider12ResponsesWirePayload",
            output_node: "V3Transport13ResponsesHttpRequest",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectResponseProjectionHook",
            hook_point: V3HookPoint::ResponseProjection,
            input_node: "V3ProviderResp14Raw",
            output_node: "V3DirectResp14ProviderProjectionPrepared",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectSerializedToolsHook",
            hook_point: V3HookPoint::ResponseProjection,
            input_node: "V3DirectResp14ProviderProjectionPrepared",
            output_node: "V3DirectResp14ProviderProjectionPrepared",
        },
        V3RegisteredHook {
            hook_id: "ResponsesDirectErrorHook",
            hook_point: V3HookPoint::Error,
            input_node: "V3Error01SourceRaised",
            output_node: "V3Error05ExecutionDecision",
        },
    ];
    let direct_sse_typed_hooks = V3DirectSseTypedHookCatalog::new();
    V3HookRegistry {
        hooks: HOOKS,
        restore_direct_refill_history,
        route: responses_direct_route_hook,
        request_hooks: responses_direct_outbound_hooks,
        request_key_catalog: *request_key_catalog,
        direct_sse_typed_hooks,
        contextual_response_projection: responses_direct_response_projection_hook_with_context,
        complete_response_json: normalize_v3_direct_complete_json_response,
        complete_response_sse: rewrite_v3_direct_complete_response_attempt,
        error: responses_direct_error_hook,
    }
}

/// Responses Direct Req04 pre-send preparation: tool-thinking and memory
/// capture injection. This is the single live owner used by the Responses
/// Direct kernel.
pub(crate) fn responses_direct_prepare_before_send(
    manifest: &routecodex_v3_config::V3Config05ManifestPublished,
    server_id: &str,
    standardized: &mut V3Req04StandardizedResponses,
    image_history: Option<&crate::image_history::V3ImageHistoryView>,
) -> V3DirectSourceResult<bool> {
    let enabled = crate::hub_v1::v3_tool_thinking_enabled_for_server(manifest, server_id);
    let memory_enabled = manifest.memory_raw_capture.enabled;
    let image_history = image_history.cloned();
    let inject_memory = memory_enabled && !standardized.memory_raw_capture_guidance_injected;
    let context = standardized.tool_thinking_turn_context.clone();
    let (context, active) = govern_v3_direct_request(&mut standardized.body, move |mut body| {
        if let Some(history) = image_history {
            history.project_responses(&mut body);
        }
        if inject_memory {
            routecodex_v3_agent_memory::inject_memory_raw_capture_guidance(&mut body).map_err(
                |error| {
                    crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3Req04StandardizedResponses",
                        "direct_memory_raw_capture_guidance_injection_failed",
                        error.to_string(),
                        V3Err01SourceInput::Internal(
                            V3InternalErrorCode::V3Req04StandardizedResponses,
                        ),
                    )
                    .map(|(_, source)| source)
                },
            )?;
        }
        if context.enabled_flag() {
            return Ok((body, (context, true)));
        }
        if crate::hub_v1::is_v3_tool_thinking_output_continuation(&body) {
            return Ok((body, (context, false)));
        }
        let current_payload_start = crate::hub_v1::current_v3_tool_thinking_payload_start(&body)
            .map_err(|error| {
                crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3Req04StandardizedResponses",
                    "direct_tool_thinking_req04_current_boundary_missing",
                    error,
                    V3Err01SourceInput::Internal(V3InternalErrorCode::V3Req04StandardizedResponses),
                )
                .map(|(_, source)| source)
            })?;
        let context = crate::hub_v1::compile_v3_tool_thinking_turn_context_at_req04(
            &mut body,
            current_payload_start,
            enabled,
        )
        .map_err(|error| {
            crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                "V3Req04StandardizedResponses",
                "direct_tool_thinking_req04_injection_failed",
                error.to_string(),
                V3Err01SourceInput::Internal(V3InternalErrorCode::V3Req04StandardizedResponses),
            )
            .map(|(_, source)| source)
        })?;
        Ok((body, (context, enabled || memory_enabled)))
    })?;
    standardized.tool_thinking_turn_context = context;
    standardized.memory_raw_capture_guidance_injected |= inject_memory;
    Ok(active)
}

fn responses_direct_route_hook(
    selected: V3Target10ConcreteProviderSelected,
    standardized: &V3Req04StandardizedResponses,
) -> V3ResponsesDirect11Policy {
    build_v3_responses_direct_11_policy_from_v3_target_10(selected, standardized)
}

#[cfg(test)]
pub(crate) fn responses_direct_request_projection_hook(
    policy: &V3ResponsesDirect11Policy,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let catalog = default_v3_direct_request_key_hook_catalog();
    responses_direct_request_projection_hook_with_key_catalog(policy, &catalog)
}

#[cfg(test)]
pub(crate) fn responses_direct_request_projection_hook_with_key_catalog(
    policy: &V3ResponsesDirect11Policy,
    key_catalog: &V3DirectRequestKeyHookCatalog,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    responses_direct_request_projection_hook_with_key_catalog_and_drop_context(
        policy,
        key_catalog,
        &V3ProjectionDropContext::disabled(),
    )
}

#[cfg(test)]
pub(crate) fn run_direct_wire_in_outbound_graph<
    P: Send + Sync + 'static,
    S: Send + 'static,
    A: Send + 'static,
>(
    hooks: V3DirectOutboundHooks<P, S, A>,
    input: Value,
    policy: std::sync::Arc<P>,
    key_catalog: &V3DirectRequestKeyHookCatalog,
    drop_context: &V3ProjectionDropContext,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let V3DirectOutboundHooks {
        project,
        compat,
        encode,
        ..
    } = hooks;
    let p1 = std::sync::Arc::clone(&policy);
    let p2 = std::sync::Arc::clone(&policy);
    let key_catalog = *key_catalog;
    let d1 = drop_context.clone();
    let d2 = drop_context.clone();
    let (body, mut wire) =
        crate::operation_runner::provider_request::run_provider_request_outbound(
            input,
            move |body| project(body, &p1, &key_catalog, &d1),
            move |body, projected| compat(body, projected, &p2, &d2),
            move |body, compatible| {
                let mut wire = encode(body, compatible, &policy)?;
                Ok((std::mem::take(wire.body_mut()), wire))
            },
            |body, wire| Ok((body, wire)),
            crate::operation_runner::provider_request::direct_outbound_graph_error,
            None,
        )?;
    *wire.body_mut() = body;
    Ok(wire)
}

#[cfg(test)]
pub(crate) fn responses_direct_request_projection_hook_with_key_catalog_and_drop_context(
    policy: &V3ResponsesDirect11Policy,
    key_catalog: &V3DirectRequestKeyHookCatalog,
    drop_context: &V3ProjectionDropContext,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    run_direct_wire_in_outbound_graph(
        responses_direct_outbound_hooks(),
        policy.request_body.clone(),
        std::sync::Arc::new(policy.clone()),
        key_catalog,
        drop_context,
    )
}

pub(crate) fn responses_direct_outbound_hooks() -> ResponsesOutboundHooks {
    V3DirectOutboundHooks {
        project: |body, policy, key_catalog, drop_context| {
            let candidate = &policy.target.candidate;
            let protocol = responses_direct_provider_protocol(candidate)?;
            let profile = crate::hub_v1::V3ProviderCompatProfileId::from_config(
                candidate.compatibility_profile.as_deref(),
            );
            let (body, namespace) = project_responses_direct_standard_request(
                body,
                candidate,
                protocol,
                &profile,
                key_catalog,
                drop_context,
            )?;
            Ok((body, (namespace, protocol)))
        },
        compat: |body, (namespace, protocol), policy, drop_context| {
            let (body, binding) = adjust_direct_provider_request(
                body,
                &policy.target.candidate,
                protocol,
                Some(drop_context),
            )
            .map_err(responses_direct_compat_failure)?;
            Ok((body, (namespace, binding)))
        },
        encode: |body, (namespace, binding), policy| {
            encode_responses_direct_provider_wire(
                policy.request_id.clone(),
                &policy.target.candidate,
                policy.request_purpose == crate::nodes::V3RequestPurpose::NativeCompaction,
                body,
                namespace,
                binding,
            )
        },
        transport: responses_direct_provider_transport_hook,
    }
}

fn responses_direct_provider_protocol(
    candidate: &routecodex_v3_target::V3TargetCandidate,
) -> V3DirectSourceResult<crate::hub_v1::V3HubProviderWireProtocol> {
    crate::hub_v1::provider_wire_protocol_for_selected_candidate(candidate).map_err(|error| {
        raise_v3_source_via_err01(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ResponsesDirect11Policy",
            "responses_provider_protocol_resolution_failed",
            error,
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .map(|(_, source)| source)
    })
}

fn project_responses_direct_standard_request(
    body: Value,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    profile: &crate::hub_v1::V3ProviderCompatProfileId,
    key_catalog: &V3DirectRequestKeyHookCatalog,
    drop_context: &V3ProjectionDropContext,
) -> V3DirectSourceResult<(Value, NamespaceToolIdentityRegistry)> {
    let request_body = crate::selected_provider_model_binding::bind_v3_selected_provider_model(
        body, candidate,
    )
    .map(crate::selected_provider_model_binding::V3SelectedProviderModelBinding::into_payload)
    .map_err(|reason| {
        raise_v3_source_via_err01(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ResponsesDirect11Policy",
            "selected_provider_model_binding_failed",
            reason,
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .map(|(_, source)| source)
    })?;
    let mut request_body = match provider_protocol {
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat => {
            let (wire_body, mut projection_drops) =
                crate::hub_v1::build_v3_chat_canonical_request_from_responses_payload_for_req_inbound(
                    &request_body,
                )
                .and_then(|canonical| {
                    crate::hub_v1::build_v3_openai_chat_standard_request_from_chat_canonical_recording(
                        &canonical,
                        drop_context,
                    )
                })
                .map_err(|error| {
                    raise_v3_source_via_err01(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3ResponsesDirect11Policy",
                        "responses_openai_chat_wire_projection_failed",
                        error,
                        V3Err01SourceInput::Internal(
                            V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                        ),
                    )
                    .map(|(_, source)| source)
                })?;
            drop_context.restamp_and_emit(&mut projection_drops);
            wire_body
        }
        crate::hub_v1::V3HubProviderWireProtocol::Anthropic => {
            return Err(raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ResponsesDirect11Policy",
                "responses_direct_cross_protocol_projection_unsupported",
                "Responses direct does not have a response-side Anthropic projection contract",
                V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
            )
            .map(|(_, source)| source));
        }
        crate::hub_v1::V3HubProviderWireProtocol::Responses
            if request_body.get("messages").is_some() =>
        {
            let (wire_body, mut projection_drops) =
                crate::hub_v1::build_v3_openai_responses_standard_request_for_selected_target_with_drops(
                    &request_body,
                )
                .map_err(|error| {
                    raise_v3_source_via_err01(
                        V3ErrorSourceKind::RuntimeFailure,
                        "V3ResponsesDirect11Policy",
                        "responses_provider_request_projection_failed",
                        error,
                        V3Err01SourceInput::Internal(
                            V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                        ),
                    )
                    .map(|(_, source)| source)
                })?;
            drop_context.restamp_and_emit(&mut projection_drops);
            wire_body
        }
        _ => request_body,
    };
    if provider_protocol == crate::hub_v1::V3HubProviderWireProtocol::Responses {
        crate::hub_v1::normalize_v3_openai_responses_provider_request_payload(&mut request_body)
            .map_err(|error| {
                raise_v3_source_via_err01(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3ResponsesDirect11Policy",
                    "responses_provider_request_projection_failed",
                    error,
                    V3Err01SourceInput::Internal(
                        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                    ),
                )
                .map(|(_, source)| source)
            })?;
    }
    let direct_request_protocol = match provider_protocol {
        crate::hub_v1::V3HubProviderWireProtocol::Responses => V3DirectRequestProtocol::Responses,
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat => V3DirectRequestProtocol::OpenAiChat,
        crate::hub_v1::V3HubProviderWireProtocol::Anthropic => {
            return Err(raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ResponsesDirect11Policy",
                "responses_direct_request_key_protocol_unsupported",
                "Responses direct request key hooks do not support Anthropic projection",
                V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
            )
            .map(|(_, source)| source));
        }
        _ => {
            return Err(raise_v3_source_via_err01(
                V3ErrorSourceKind::RuntimeFailure,
                "V3ResponsesDirect11Policy",
                "responses_direct_request_key_protocol_unsupported",
                "Responses direct request key hooks require a registered provider protocol",
                V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
            )
            .map(|(_, source)| source));
        }
    };
    let mut request_body = apply_v3_direct_request_key_hook_with_catalog(
        request_body,
        direct_request_protocol,
        key_catalog,
    )?;
    let protocol_id = crate::hub_v1::provider_protocol_compat_id(provider_protocol);
    let namespace_registry =
        NamespaceToolIdentityRegistry::from_request(&request_body, &protocol_id)
            .and_then(|mut registry| {
                if provider_protocol == crate::hub_v1::V3HubProviderWireProtocol::Responses {
                    registry.bind_responses_flat_function_names(&request_body);
                }
                if provider_protocol == crate::hub_v1::V3HubProviderWireProtocol::Responses
                    && (matches!(
                        profile,
                        crate::hub_v1::V3ProviderCompatProfileId::Passthrough
                    ) || profile.as_str().eq_ignore_ascii_case(
                        provider_compat_core::XINGCHIAPI_AGENT_MESSAGE_PROFILE,
                    ))
                {
                    registry.project_responses_passthrough_request(&mut request_body)?;
                } else {
                    registry.project_request(&mut request_body, &protocol_id)?;
                }
                Ok(registry)
            })
            .map_err(|error| {
                raise_v3_source_via_err01(
                    V3ErrorSourceKind::RuntimeFailure,
                    "V3ResponsesDirect11Policy",
                    "namespace_projection_failed",
                    error,
                    V3Err01SourceInput::Internal(
                        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
                    ),
                )
                .map(|(_, source)| source)
            })?;
    Ok((request_body, namespace_registry))
}

fn direct_compat_failure(
    stage: &'static str,
    code: &'static str,
    error: crate::hub_v1::V3ProviderCompatError,
) -> V3DirectSourceError {
    crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
        stage,
        code,
        error.to_string(),
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    )
}

fn responses_direct_compat_failure(
    error: crate::hub_v1::V3ProviderCompatError,
) -> V3DirectSourceError {
    direct_compat_failure(
        "V3ResponsesDirect11Policy",
        "responses_direct_provider_compat_failed",
        error,
    )
}

fn encode_responses_direct_provider_wire(
    request_id: String,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    native_compaction: bool,
    mut body: Value,
    namespace_registry: NamespaceToolIdentityRegistry,
    custom_tool_function_binding: Option<provider_compat_core::CustomToolFunctionBinding>,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let target = crate::hub_v1::build_v3_direct_provider_target(candidate).map_err(|reason| {
        crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
            "V3Provider12ResponsesWirePayload",
            "provider_auth_handle_missing",
            reason,
            V3InternalErrorCode::V3Provider12ResponsesWirePayload,
        )
    })?;
    let endpoint = if native_compaction {
        if let Some(body) = body.as_object_mut() {
            body.remove("stream");
        }
        routecodex_v3_provider_responses::V3ResponsesRequestEndpoint::Compact
    } else {
        routecodex_v3_provider_responses::V3ResponsesRequestEndpoint::Responses
    };
    routecodex_v3_provider_responses::wire::project_v3_direct_responses_wire_before_transport(
        request_id,
        target,
        body,
        namespace_registry,
        endpoint,
    )
    .map(|wire| wire.with_custom_tool_function_binding(custom_tool_function_binding))
    .map_err(provider_error_source("V3Provider12ResponsesWirePayload"))
}

/// Apply only to the final request for this target. The common request and
/// diagnostic snapshots never acquire the private association.
fn restore_direct_refill_history(
    body: &mut Value,
    control: &crate::nodes::V3RequestExecutionControl,
    identity: &routecodex_v3_target::V3ActiveKeyIdentity,
    scope: crate::refill_history::V3RefillScope,
) -> Result<(), &'static str> {
    let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let rounds = control
        .direct_refill_history
        .lock()
        .map_err(|_| "Direct refill history unavailable")?;
    // Offsets refer to the clean continuation. Insert later rounds first.
    for (start, history) in rounds.iter().rev() {
        for (index, item) in history.items(identity, scope) {
            let turn = input
                .get_mut(*start..)
                .ok_or("Direct refill input lost its source turn")?;
            if let Some(existing) = turn
                .iter_mut()
                .take_while(|entry| entry["role"] != "user")
                .find(|entry| entry["type"] == "reasoning" && entry["id"] == item["id"])
            {
                if let Some(cipher) = item.get("encrypted_content") {
                    existing["encrypted_content"] = cipher.clone();
                }
            } else {
                let turn_len = turn
                    .iter()
                    .take_while(|entry| entry["role"] != "user")
                    .count();
                input.insert(*start + index.min(turn_len), item.clone());
            }
        }
    }
    Ok(())
}

fn direct_provider_transport_hook(
    provider_protocol: crate::hub_v1::V3HubProviderWireProtocol,
    wire: V3Provider12ResponsesWirePayload,
    retain_request_cipher: bool,
    error_code: &'static str,
) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest> {
    crate::hub_v1::construct_direct_provider_transport(
        provider_protocol,
        wire,
        retain_request_cipher,
    )
    .map_err(|error| {
        crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
            "V3Transport13ResponsesHttpRequest",
            error_code,
            error,
            V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
        )
    })
}

fn responses_direct_provider_transport_hook(
    wire: V3Provider12ResponsesWirePayload,
    retain_request_cipher: bool,
) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest> {
    let provider_protocol = crate::hub_v1::provider_wire_protocol_for_provider_type(
        wire.target().provider_id.as_str(),
        wire.target().provider_type.as_str(),
    )
    .map_err(|error| {
        crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
            "V3Transport13ResponsesHttpRequest",
            "responses_provider_protocol_resolution_failed",
            error,
            V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
        )
    })?;
    direct_provider_transport_hook(
        provider_protocol,
        wire,
        retain_request_cipher,
        "responses_provider_transport_error",
    )
}

fn direct_response_projection_hook_core(
    raw: V3ProviderResp14Raw,
    context: V3DirectResponseCompatContext,
    for_complete_hooks: bool,
    restore_responses_namespace: bool,
) -> ResponseProjectionFuture {
    Box::pin(async move {
        let plan = context.compile_plan().map_err(|error| {
            crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
                "V3DirectResp14ProviderCompat",
                "direct_response_compat_plan_compile_failed",
                error,
                V3InternalErrorCode::V3DirectResp14ProviderProjectionPrepared,
            )
        })?;
        let mut projection = if for_complete_hooks {
            project_provider_raw_to_client_payload_for_complete_response_hooks(
                raw,
                &plan,
                context.tool_thinking_enabled,
            )
            .await?
        } else {
            project_provider_raw_to_client_payload_with_plan_and_projection(
                raw,
                &plan,
                context.tool_thinking_enabled,
            )
            .await?
        };
        if let V3ProviderAttemptBody::Json(payload) = &mut projection.attempt_payload.body {
            if restore_responses_namespace {
                crate::hub_v1::restore_v3_responses_namespace_identities(
                    payload,
                    &context.namespace_tool_identities,
                );
            }
            if context.tool_thinking_enabled {
                crate::hub_v1::strip_v3_tool_thinking_fields_at_resp03(payload, true);
                if let Some(names) = context
                    .tool_thinking_turn_context
                    .original_custom_tool_names()
                {
                    crate::hub_v1::restore_v3_tool_thinking_custom_calls_in_payload_at_resp03(
                        payload, names,
                    );
                }
            }
        }
        Ok(projection)
    })
}

pub(crate) fn responses_direct_response_projection_hook_with_context(
    raw: V3ProviderResp14Raw,
    context: V3DirectResponseCompatContext,
) -> ResponseProjectionFuture {
    direct_response_projection_hook_core(raw, context, true, true)
}

pub(crate) fn chat_direct_response_projection_hook(
    raw: V3ProviderResp14Raw,
    context: V3DirectResponseCompatContext,
) -> ResponseProjectionFuture {
    direct_response_projection_hook_core(raw, context, false, false)
}

fn provider_error_source(
    stage: &'static str,
) -> impl FnOnce(V3ProviderError) -> crate::shared_parts::V3DirectSourceError {
    move |error| build_v3_provider_error_source(stage, error)
}

#[cfg(test)]
pub(crate) fn chat_direct_request_projection_hook(
    policy: &V3ChatDirect11Policy,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let catalog = default_v3_direct_request_key_hook_catalog();
    chat_direct_request_projection_hook_with_key_catalog(policy, &catalog)
}

#[cfg(test)]
pub(crate) fn chat_direct_request_projection_hook_with_key_catalog(
    policy: &V3ChatDirect11Policy,
    key_catalog: &V3DirectRequestKeyHookCatalog,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    chat_direct_request_projection_hook_with_key_catalog_and_drop_context(
        policy,
        key_catalog,
        &V3ProjectionDropContext::disabled(),
    )
}

#[cfg(test)]
pub(crate) fn chat_direct_request_projection_hook_with_key_catalog_and_drop_context(
    policy: &V3ChatDirect11Policy,
    key_catalog: &V3DirectRequestKeyHookCatalog,
    drop_context: &V3ProjectionDropContext,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    run_direct_wire_in_outbound_graph(
        chat_direct_outbound_hooks(),
        policy.request_body.clone(),
        std::sync::Arc::new(policy.clone()),
        key_catalog,
        drop_context,
    )
}

pub(crate) fn chat_direct_outbound_hooks() -> V3DirectOutboundHooks<V3ChatDirect11Policy, (), ()> {
    V3DirectOutboundHooks {
        project: |body, policy, key_catalog, drop_context| {
            project_chat_direct_standard_request(
                body,
                &policy.target.candidate,
                key_catalog,
                drop_context,
            )
            .map(|body| (body, ()))
        },
        compat: |body, (), policy, drop_context| {
            let (body, _) = adjust_direct_provider_request(
                body,
                &policy.target.candidate,
                crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
                Some(drop_context),
            )
            .map_err(chat_direct_compat_failure)?;
            Ok((body, ()))
        },
        encode: |body, (), policy| {
            encode_chat_direct_provider_wire(
                policy.request_id.clone(),
                &policy.target.candidate,
                body,
            )
        },
        transport: chat_direct_provider_transport_hook,
    }
}

fn project_chat_direct_standard_request(
    body: Value,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    key_catalog: &V3DirectRequestKeyHookCatalog,
    drop_context: &V3ProjectionDropContext,
) -> V3DirectSourceResult<Value> {
    let request_body = crate::selected_provider_model_binding::bind_v3_selected_provider_model(
        body, candidate,
    )
    .map(crate::selected_provider_model_binding::V3SelectedProviderModelBinding::into_payload)
    .map_err(|reason| {
        raise_v3_source_via_err01(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ChatDirect11Policy",
            "selected_provider_model_binding_failed",
            reason,
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .map(|(_, source)| source)
    })?;
    let projected =
        crate::hub_v1::build_v3_openai_chat_standard_request_from_chat_canonical_recording(
            &request_body,
            drop_context,
        );
    let (wire_body, mut projection_drops) = projected.map_err(|error| {
        raise_v3_source_via_err01(
            V3ErrorSourceKind::RuntimeFailure,
            "V3ChatDirect11Policy",
            "chat_wire_projection_failed",
            error,
            V3Err01SourceInput::Internal(V3InternalErrorCode::V3Provider12ResponsesWirePayload),
        )
        .map(|(_, source)| source)
    })?;
    drop_context.restamp_and_emit(&mut projection_drops);
    apply_v3_direct_request_key_hook_with_catalog(
        wire_body,
        V3DirectRequestProtocol::OpenAiChat,
        key_catalog,
    )
}

fn chat_direct_compat_failure(error: crate::hub_v1::V3ProviderCompatError) -> V3DirectSourceError {
    direct_compat_failure(
        "V3ChatDirect11Policy",
        "chat_direct_provider_compat_failed",
        error,
    )
}

fn encode_chat_direct_provider_wire(
    request_id: String,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    body: Value,
) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload> {
    let target = crate::hub_v1::build_v3_direct_provider_target(candidate).map_err(|reason| {
        crate::kernel::v3_direct_protocol_codec::direct_internal_source_error(
            "V3Provider12ResponsesWirePayload",
            "provider_auth_handle_missing",
            reason,
            V3InternalErrorCode::V3Provider12ResponsesWirePayload,
        )
    })?;
    build_v3_provider_12_responses_wire_payload(request_id, target, body)
        .map_err(provider_error_source("V3Provider12ResponsesWirePayload"))
}

fn chat_direct_provider_transport_hook(
    wire: V3Provider12ResponsesWirePayload,
    retain_request_cipher: bool,
) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest> {
    direct_provider_transport_hook(
        crate::hub_v1::V3HubProviderWireProtocol::OpenAiChat,
        wire,
        retain_request_cipher,
        "chat_provider_transport_error",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureClass {
    InvalidRequestPayload,
    ModelBindingMismatch,
    LocalRuntimeConfigOrAuth,
    RequestNotSent,
    InternalTransportRequest,
    InternalTransportResponse,
    ConcurrencyBusy,
    ClientDisconnect,
    ExternalHttpStatus,
    ExternalTransport,
    ExternalResponseBodyUnreadable,
    ExternalWebSocketProtocol,
    ExternalWebSocketApplicationEvent,
    ExternalUnexpectedContentType,
    ExternalResponseBody,
    ExternalMalformedSse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureStageRule {
    Caller,
    Fixed(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureCodeRule {
    Static(&'static str),
    HttpIrrecoverableOrStatus,
    WebSocketEventOrStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderFailureWireCodeRule {
    Fixed(&'static str),
    HttpStatus,
    WebSocketEventOrHttpStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderFailureAttachmentRule {
    Plain,
    StageInternal,
    External(V3ExternalErrorKind, ProviderFailureWireCodeRule),
}

type ProviderFailureMappingRow = (
    ProviderFailureClass,
    V3ErrorSourceKind,
    ProviderFailureStageRule,
    ProviderFailureCodeRule,
    ProviderFailureCodeRule,
    ProviderFailureAttachmentRule,
);

// @table:decisions object=StageInternalErrorCode module=runtime
const STAGE_INTERNAL_ERROR_CODE_TABLE: &[(&str, V3InternalErrorCode)] = &[
    (
        "V3Provider12ResponsesWirePayload",
        V3InternalErrorCode::V3Provider12ResponsesWirePayload,
    ),
    (
        "V3Transport13ResponsesHttpRequest",
        V3InternalErrorCode::V3Transport13ResponsesHttpRequest,
    ),
    (
        "V3ProviderResp14Raw",
        V3InternalErrorCode::V3ProviderResp14Raw,
    ),
];

fn internal_error_code_for_stage(stage: &str) -> V3InternalErrorCode {
    routecodex_v3_config::table_fsm::select(STAGE_INTERNAL_ERROR_CODE_TABLE, |(s, _)| *s == stage)
        .map_or(V3InternalErrorCode::V3StaticHookRegistry, |(_, code)| *code)
}

// @table:decisions object=ProviderFailureMapping module=runtime
const PROVIDER_FAILURE_MAPPING_TABLE: &[ProviderFailureMappingRow] = &[
    (
        ProviderFailureClass::InvalidRequestPayload,
        V3ErrorSourceKind::InvalidRequest,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("invalid_provider_request_payload"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::Plain,
    ),
    (
        ProviderFailureClass::ModelBindingMismatch,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_model_binding_mismatch"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::StageInternal,
    ),
    (
        ProviderFailureClass::LocalRuntimeConfigOrAuth,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_local_runtime_error"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::StageInternal,
    ),
    (
        ProviderFailureClass::RequestNotSent,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_local_runtime_error"),
        ProviderFailureCodeRule::Static("provider_not_sent"),
        ProviderFailureAttachmentRule::StageInternal,
    ),
    (
        ProviderFailureClass::InternalTransportRequest,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageRule::Fixed("V3Transport13ResponsesHttpRequest"),
        ProviderFailureCodeRule::Static("provider_internal_transport_error"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::StageInternal,
    ),
    (
        ProviderFailureClass::InternalTransportResponse,
        V3ErrorSourceKind::RuntimeFailure,
        ProviderFailureStageRule::Fixed("V3ProviderResp14Raw"),
        ProviderFailureCodeRule::Static("provider_internal_transport_error"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::StageInternal,
    ),
    (
        ProviderFailureClass::ConcurrencyBusy,
        V3ErrorSourceKind::TargetPoolExhausted,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_concurrency_busy"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::Plain,
    ),
    (
        ProviderFailureClass::ClientDisconnect,
        V3ErrorSourceKind::ClientDisconnect,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("client_disconnect"),
        ProviderFailureCodeRule::Static("provider_responses_error"),
        ProviderFailureAttachmentRule::Plain,
    ),
    (
        ProviderFailureClass::ExternalHttpStatus,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::HttpIrrecoverableOrStatus,
        ProviderFailureCodeRule::HttpIrrecoverableOrStatus,
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Provider,
            ProviderFailureWireCodeRule::HttpStatus,
        ),
    ),
    (
        ProviderFailureClass::ExternalTransport,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_transport_error"),
        ProviderFailureCodeRule::Static("provider_transport_error"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Transport,
            ProviderFailureWireCodeRule::Fixed("TRANSPORT_ERROR"),
        ),
    ),
    (
        ProviderFailureClass::ExternalResponseBodyUnreadable,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_transport_error"),
        ProviderFailureCodeRule::Static("provider_transport_error"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Transport,
            ProviderFailureWireCodeRule::Fixed("TRANSPORT_ERROR"),
        ),
    ),
    (
        ProviderFailureClass::ExternalWebSocketProtocol,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_websocket_protocol_error"),
        ProviderFailureCodeRule::Static("provider_websocket_protocol_error"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Provider,
            ProviderFailureWireCodeRule::Fixed("WEBSOCKET_PROTOCOL_ERROR"),
        ),
    ),
    (
        ProviderFailureClass::ExternalWebSocketApplicationEvent,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::WebSocketEventOrStatus,
        ProviderFailureCodeRule::WebSocketEventOrStatus,
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::ProviderApplicationEvent,
            ProviderFailureWireCodeRule::WebSocketEventOrHttpStatus,
        ),
    ),
    (
        ProviderFailureClass::ExternalUnexpectedContentType,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_content_type_unexpected"),
        ProviderFailureCodeRule::Static("provider_content_type_unexpected"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Provider,
            ProviderFailureWireCodeRule::Fixed("UNEXPECTED_CONTENT_TYPE"),
        ),
    ),
    (
        ProviderFailureClass::ExternalResponseBody,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_response_body_error"),
        ProviderFailureCodeRule::Static("provider_response_body_error"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Provider,
            ProviderFailureWireCodeRule::Fixed("PROVIDER_RESPONSE_BODY"),
        ),
    ),
    (
        ProviderFailureClass::ExternalMalformedSse,
        V3ErrorSourceKind::ProviderFailure,
        ProviderFailureStageRule::Caller,
        ProviderFailureCodeRule::Static("provider_malformed_sse"),
        ProviderFailureCodeRule::Static("provider_malformed_sse"),
        ProviderFailureAttachmentRule::External(
            V3ExternalErrorKind::Provider,
            ProviderFailureWireCodeRule::Fixed("PROVIDER_MALFORMED_SSE"),
        ),
    ),
];

#[derive(Clone, Copy)]
struct ProviderFailureMappingPolicy {
    rows: &'static [ProviderFailureMappingRow],
}

struct ProviderFailureFacts {
    caller_stage: &'static str,
    class: ProviderFailureClass,
    display_message: String,
    provider_id: Option<String>,
    http_status: Option<u16>,
    event_code: Option<String>,
    irrecoverable_http_code: Option<String>,
    upstream_request_id: Option<String>,
    external_detail_message: String,
}

impl ProviderFailureFacts {
    fn local(
        caller_stage: &'static str,
        class: ProviderFailureClass,
        msg: String,
        provider_id: Option<String>,
    ) -> Self {
        Self {
            caller_stage,
            class,
            external_detail_message: msg.clone(),
            display_message: msg,
            provider_id,
            http_status: None,
            event_code: None,
            irrecoverable_http_code: None,
            upstream_request_id: None,
        }
    }

    fn external(
        caller_stage: &'static str,
        class: ProviderFailureClass,
        msg: String,
        provider_id: String,
        detail: String,
    ) -> Self {
        Self {
            caller_stage,
            class,
            display_message: msg,
            provider_id: Some(provider_id),
            http_status: None,
            event_code: None,
            irrecoverable_http_code: None,
            upstream_request_id: None,
            external_detail_message: detail,
        }
    }
}

enum ProviderFailurePlannedAttachment {
    Plain,
    Internal(V3InternalErrorCode),
    External(V3ExternalErrorLink),
}

struct ProviderFailureMappedPlan {
    source_kind: V3ErrorSourceKind,
    effective_stage: &'static str,
    direct_code: String,
    external_code: String,
    display_message: String,
    attachment: ProviderFailurePlannedAttachment,
}

struct MatchedProviderFailurePort {
    facts: ProviderFailureFacts,
    row: &'static ProviderFailureMappingRow,
}

fn extract_provider_failure_facts(
    stage: &'static str,
    error: &V3ProviderError,
) -> ProviderFailureFacts {
    use routecodex_v3_provider_responses::V3ProviderInternalTransportLane as Lane;
    use ProviderFailureClass as C;
    let msg = error.to_string();
    match error {
        V3ProviderError::InvalidWireBody { .. }
        | V3ProviderError::InvalidStreamIntent { .. }
        | V3ProviderError::InvalidDataImage { .. }
        | V3ProviderError::NamespaceToolFlattenFailed { .. }
        | V3ProviderError::FunctionToolShapeFailed { .. } => {
            ProviderFailureFacts::local(stage, C::InvalidRequestPayload, msg, None)
        }
        V3ProviderError::ProviderModelBindingMismatch { provider_id, .. } => {
            ProviderFailureFacts::local(
                stage,
                C::ModelBindingMismatch,
                msg,
                Some(provider_id.clone()),
            )
        }
        V3ProviderError::InvalidBaseUrl { provider_id, .. }
        | V3ProviderError::MissingAuthSecret { provider_id, .. }
        | V3ProviderError::AuthSecretRead { provider_id, .. }
        | V3ProviderError::OAuthCredential { provider_id, .. } => ProviderFailureFacts::local(
            stage,
            C::LocalRuntimeConfigOrAuth,
            msg,
            Some(provider_id.clone()),
        ),
        V3ProviderError::NotSent { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::RequestNotSent, msg, Some(provider_id.clone()))
        }
        V3ProviderError::InternalTransport {
            provider_id, lane, ..
        } => {
            let class = match lane {
                Lane::Request => C::InternalTransportRequest,
                Lane::Response => C::InternalTransportResponse,
            };
            ProviderFailureFacts::local(stage, class, msg, Some(provider_id.clone()))
        }
        V3ProviderError::ConcurrencyBusy { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::ConcurrencyBusy, msg, Some(provider_id.clone()))
        }
        V3ProviderError::ClientDisconnect { provider_id, .. } => {
            ProviderFailureFacts::local(stage, C::ClientDisconnect, msg, Some(provider_id.clone()))
        }
        V3ProviderError::HttpStatus { response } => {
            let irrecoverable_http_code = response
                .body_read_failure
                .is_none()
                .then(|| {
                    serde_json::from_slice::<serde_json::Value>(&response.body)
                        .ok()
                        .and_then(|body| {
                            routecodex_v3_error::v3_irrecoverable_provider_http_body_code(&body)
                                .map(str::to_owned)
                        })
                })
                .flatten();
            let detail = crate::shared_parts::format_v3_provider_http_error_message(
                response.status,
                &response.body,
            );
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalHttpStatus,
                msg,
                response.provider_id.clone(),
                detail,
            );
            facts.http_status = Some(response.status);
            facts.irrecoverable_http_code = irrecoverable_http_code;
            facts.upstream_request_id = upstream_request_id_from_headers(&response.headers);
            facts
        }
        V3ProviderError::Transport {
            provider_id,
            reason,
            ..
        }
        | V3ProviderError::WebSocketTransport {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalTransport,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::ResponseBodyUnreadable {
            provider_id,
            headers,
            reason,
            ..
        } => {
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalResponseBodyUnreadable,
                msg,
                provider_id.clone(),
                reason.clone(),
            );
            facts.upstream_request_id = upstream_request_id_from_headers(headers);
            facts
        }
        V3ProviderError::WebSocketProtocol {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalWebSocketProtocol,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::WebSocketProviderEvent {
            provider_id,
            status,
            code,
            message,
            ..
        } => {
            let mut facts = ProviderFailureFacts::external(
                stage,
                C::ExternalWebSocketApplicationEvent,
                msg,
                provider_id.clone(),
                message.clone(),
            );
            facts.http_status = *status;
            facts.event_code = code.clone();
            facts
        }
        V3ProviderError::UnexpectedContentType {
            provider_id,
            expected,
            content_type,
            ..
        } => {
            let detail = format!("expected {expected} content-type, got {content_type:?}");
            ProviderFailureFacts::external(
                stage,
                C::ExternalUnexpectedContentType,
                msg,
                provider_id.clone(),
                detail,
            )
        }
        V3ProviderError::ResponseBody {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalResponseBody,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
        V3ProviderError::MalformedSse {
            provider_id,
            reason,
            ..
        } => ProviderFailureFacts::external(
            stage,
            C::ExternalMalformedSse,
            msg,
            provider_id.clone(),
            reason.clone(),
        ),
    }
}

fn resolve_source_code_rule(rule: ProviderFailureCodeRule, facts: &ProviderFailureFacts) -> String {
    match rule {
        ProviderFailureCodeRule::Static(code) => code.to_string(),
        ProviderFailureCodeRule::HttpIrrecoverableOrStatus => facts
            .irrecoverable_http_code
            .clone()
            .unwrap_or_else(|| format!("provider_http_{}", facts.http_status.unwrap_or(502))),
        ProviderFailureCodeRule::WebSocketEventOrStatus => facts
            .event_code
            .clone()
            .or_else(|| facts.http_status.map(|v| format!("provider_http_{v}")))
            .unwrap_or_else(|| "provider_websocket_event_error".to_string()),
    }
}

fn chip_validate_provider_failure_facts(
    _ctx: &ProviderFailureMappingPolicy,
    facts: ProviderFailureFacts,
) -> Result<ProviderFailureFacts, String> {
    pipeline_runtime::ontology::gate::require(
        !facts.caller_stage.is_empty(),
        "PROVIDER_FAILURE_STAGE_EMPTY",
    )?;
    Ok(facts)
}

fn chip_match_provider_failure_rule(
    ctx: &ProviderFailureMappingPolicy,
    facts: ProviderFailureFacts,
) -> Result<MatchedProviderFailurePort, String> {
    let row = routecodex_v3_config::table_fsm::decide_one(ctx.rows, |r| r.0 == facts.class, |r| r)
        .map_err(|_| "PROVIDER_FAILURE_MAPPING_DECISION_ERROR".to_string())?;
    Ok(MatchedProviderFailurePort { facts, row })
}

fn chip_project_provider_failure_plan(
    _ctx: &ProviderFailureMappingPolicy,
    MatchedProviderFailurePort { facts, row }: MatchedProviderFailurePort,
) -> Result<ProviderFailureMappedPlan, String> {
    let (_, source_kind, stage_rule, direct_rule, external_rule, ref attachment_rule) = *row;
    let effective_stage = match stage_rule {
        ProviderFailureStageRule::Caller => facts.caller_stage,
        ProviderFailureStageRule::Fixed(fixed) => fixed,
    };
    let direct_code = resolve_source_code_rule(direct_rule, &facts);
    let external_code = resolve_source_code_rule(external_rule, &facts);
    let attachment = match attachment_rule {
        ProviderFailureAttachmentRule::Plain => ProviderFailurePlannedAttachment::Plain,
        ProviderFailureAttachmentRule::StageInternal => ProviderFailurePlannedAttachment::Internal(
            internal_error_code_for_stage(effective_stage),
        ),
        ProviderFailureAttachmentRule::External(kind, wire_rule) => {
            let (status, code) = match *wire_rule {
                ProviderFailureWireCodeRule::Fixed(c) => (None, Some(c.to_string())),
                ProviderFailureWireCodeRule::HttpStatus => (
                    facts.http_status,
                    facts.http_status.map(|s| format!("HTTP_{s}")),
                ),
                ProviderFailureWireCodeRule::WebSocketEventOrHttpStatus => (
                    facts.http_status,
                    facts
                        .event_code
                        .clone()
                        .or_else(|| facts.http_status.map(|s| format!("HTTP_{s}"))),
                ),
            };
            ProviderFailurePlannedAttachment::External(V3ExternalErrorLink {
                kind: kind.clone(),
                status,
                code,
                provider_id: facts.provider_id,
                upstream_request_id: facts.upstream_request_id,
                message: Some(facts.external_detail_message),
            })
        }
    };
    Ok(ProviderFailureMappedPlan {
        source_kind,
        effective_stage,
        direct_code,
        external_code,
        display_message: facts.display_message,
        attachment,
    })
}

#[appsdk_chip_compiler::compile_chips(typed)]
fn provider_failure_mapping_circuit() -> impl pipeline_runtime::ontology::CompositeChip<
    ProviderFailureMappingPolicy,
    ProviderFailureFacts,
    ProviderFailureMappedPlan,
> {
    pipeline_runtime::ontology::StaticChain::bind_chips(
        "v3.error.map_provider_failure",
        "provider-failure-facts",
        "provider-failure-source-plan",
        [
            pipeline_runtime::ontology::Chip::new(
                "validate_provider_failure_facts",
                "provider-failure-facts",
                "validated-provider-failure-facts",
                pipeline_runtime::ontology::Effect::Pure,
                chip_validate_provider_failure_facts,
            ),
            pipeline_runtime::ontology::Chip::new(
                "match_provider_failure_rule",
                "validated-provider-failure-facts",
                "matched-provider-failure-rule",
                pipeline_runtime::ontology::Effect::Pure,
                chip_match_provider_failure_rule,
            ),
            pipeline_runtime::ontology::Chip::new(
                "project_provider_failure_plan",
                "matched-provider-failure-rule",
                "provider-failure-source-plan",
                pipeline_runtime::ontology::Effect::Pure,
                chip_project_provider_failure_plan,
            ),
        ],
    )
}

pub(crate) fn provider_failure_mapping_chain_descriptor() -> Value {
    use pipeline_runtime::ontology::CompositeChip;
    routecodex_v3_config::ontology::describe_chip_inspection(
        &provider_failure_mapping_circuit().inspect(),
    )
}

fn run_provider_failure_mapping(
    caller_stage: &'static str,
    error: &V3ProviderError,
) -> ProviderFailureMappedPlan {
    use pipeline_runtime::ontology::CompositeChip;
    let policy = ProviderFailureMappingPolicy {
        rows: PROVIDER_FAILURE_MAPPING_TABLE,
    };
    provider_failure_mapping_circuit()
        .run(&policy, extract_provider_failure_facts(caller_stage, error))
        .expect("closed provider failure mapping table covers all V3ProviderError variants")
}

pub(crate) fn build_v3_provider_error_source(
    stage: &'static str,
    error: V3ProviderError,
) -> crate::shared_parts::V3DirectSourceError {
    let plan = run_provider_failure_mapping(stage, &error);
    match plan.attachment {
        ProviderFailurePlannedAttachment::Plain => crate::shared_parts::direct_plain_error(
            plan.source_kind,
            plan.effective_stage,
            plan.direct_code,
            plan.display_message,
        ),
        ProviderFailurePlannedAttachment::Internal(code) => {
            crate::shared_parts::direct_source_error(
                plan.source_kind,
                plan.effective_stage,
                plan.direct_code,
                plan.display_message,
                crate::operation_runner::V3Err01SourceInput::Internal(code),
            )
        }
        ProviderFailurePlannedAttachment::External(ext) => {
            crate::shared_parts::direct_external_error(
                plan.source_kind,
                plan.effective_stage,
                plan.direct_code,
                plan.display_message,
                ext,
            )
        }
    }
}

pub(crate) fn source_code_for_external_provider_error(error: &V3ProviderError) -> String {
    run_provider_failure_mapping("V3ProviderResp14Raw", error).external_code
}

fn upstream_request_id_from_headers(
    headers: &[routecodex_v3_provider_responses::V3ProviderResponseHeader],
) -> Option<String> {
    headers
        .iter()
        .find(|header| {
            matches!(
                header.name.to_ascii_lowercase().as_str(),
                "x-request-id" | "request-id" | "openai-request-id" | "x-openai-request-id"
            )
        })
        .and_then(|header| std::str::from_utf8(&header.value).ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn responses_direct_error_hook(
    source: V3Error01SourceRaised,
    scope: V3ErrorActionScope,
    candidates_remaining: usize,
    default_pool_available: bool,
) -> Result<(Value, V3Error05ExecutionDecision), crate::operation_runner::OperationRunnerError> {
    let source_projection = serde_json::to_value(&source).map_err(|error| {
        crate::operation_runner::OperationRunnerError {
            message: format!("serialize raised Error01 source: {error}"),
        }
    })?;
    crate::operation_runner::run_v3_error_02_to_05_decision_operators(
        source_projection,
        source,
        scope,
        candidates_remaining,
        default_pool_available,
    )
}

#[cfg(test)]
mod tests;
