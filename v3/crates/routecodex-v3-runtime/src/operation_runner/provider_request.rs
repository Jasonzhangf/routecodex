use super::{
    precompiled::{
        run_direct_typed_graph_stage, run_precompiled_request_outbound,
        run_precompiled_request_planning,
    },
    V3OperationGraph,
};
use serde_json::Value;
use std::sync::Arc;

use crate::projection_drop_log::V3ProjectionDropContext;
use crate::shared_parts::{direct_plain_error, V3DirectSourceError, V3DirectSourceResult};
use crate::V3DirectRequestKeyHookCatalog;
use provider_compat_core::{namespace_identity::NamespaceToolAliases, CustomToolFunctionBinding};
use routecodex_v3_error::V3ErrorSourceKind;
use routecodex_v3_provider_responses::{
    V3Provider12ResponsesWirePayload, V3ResponsesStreamIntent, V3Transport13ResponsesHttpRequest,
};

#[derive(Clone, Copy)]
pub(crate) enum RequestStage {
    Normalize,
    #[cfg(test)]
    Resolve,
    Plan,
    Govern,
    Project,
    Compat,
    Wire,
    Transport,
}

#[derive(Debug)]
pub struct V3DirectProviderRequest {
    pub transport: V3Transport13ResponsesHttpRequest,
    pub stream_intent: V3ResponsesStreamIntent,
    pub upstream_requires_sse: bool,
    pub custom_tool_function_binding: Option<CustomToolFunctionBinding>,
    pub namespace_identities: NamespaceToolAliases,
}

#[derive(Debug)]
pub enum V3DirectProviderRequestError {
    Projection(V3DirectSourceError),
    Transport(V3DirectSourceError),
}

type DirectProjectHook<P, S> = fn(
    Value,
    &P,
    &V3DirectRequestKeyHookCatalog,
    &V3ProjectionDropContext,
) -> V3DirectSourceResult<(Value, S)>;

type DirectCompatHook<P, S, A> =
    fn(Value, S, &P, &V3ProjectionDropContext) -> V3DirectSourceResult<(Value, A)>;

/// Codec hooks for the fixed Direct request graph. Only the Runtime chooses
/// when to invoke a stage. Side outputs stay typed across the native Chip chain.
pub struct V3DirectOutboundHooks<P, S, A> {
    pub project: DirectProjectHook<P, S>,
    pub compat: DirectCompatHook<P, S, A>,
    pub encode: fn(Value, A, &P) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>,
    pub transport: fn(
        V3Provider12ResponsesWirePayload,
        bool,
    ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest>,
}

impl<P, S, A> V3DirectOutboundHooks<P, S, A> {
    pub(crate) fn run(
        self,
        input: Value,
        policy: Arc<P>,
        key_catalog: V3DirectRequestKeyHookCatalog,
        drop_context: &V3ProjectionDropContext,
        retain_request_cipher: bool,
        trace: Option<&mut Vec<&'static str>>,
    ) -> Result<V3DirectProviderRequest, V3DirectProviderRequestError> {
        let Self {
            project,
            compat,
            encode,
            transport,
        } = self;
        run_direct_provider_request_outbound(
            input,
            |body| project(body, &policy, &key_catalog, drop_context),
            |body, projected| compat(body, projected, &policy, drop_context),
            |body, compatible| encode(body, compatible, &policy),
            |wire| transport(wire, retain_request_cipher),
            trace,
        )
    }
}

pub(crate) fn direct_outbound_graph_error(message: String) -> V3DirectSourceError {
    direct_plain_error(
        V3ErrorSourceKind::RuntimeFailure,
        "V3RequestProjection",
        "provider_request_outbound_graph_failed",
        message,
    )
}

pub(crate) fn adjust_direct_provider_request(
    body: Value,
    candidate: &routecodex_v3_target::V3TargetCandidate,
    protocol: crate::hub_v1::V3HubProviderWireProtocol,
    drop_context: Option<&crate::projection_drop_log::V3ProjectionDropContext>,
) -> Result<(Value, Option<CustomToolFunctionBinding>), crate::hub_v1::V3ProviderCompatError> {
    let profile = crate::hub_v1::V3ProviderCompatProfileId::from_config(
        candidate.compatibility_profile.as_deref(),
    );
    let (body, binding, mut drops, _) =
        crate::hub_v1::adjust_v3_provider_request(body, candidate, protocol, &profile)?;
    if let Some(drop_context) = drop_context {
        drop_context.restamp_and_emit(&mut drops);
    }
    Ok((body, binding))
}

impl V3DirectProviderRequest {
    pub(crate) fn from_wire(
        wire: V3Provider12ResponsesWirePayload,
        construct: impl FnOnce(
            V3Provider12ResponsesWirePayload,
        ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest>,
    ) -> V3DirectSourceResult<Self> {
        let stream_intent = wire.stream_intent();
        let upstream_requires_sse = crate::hub_v1::v3_provider_profile_requires_upstream_sse(
            wire.target().compatibility_profile.as_deref(),
        );
        let custom_tool_function_binding = wire.custom_tool_function_binding().cloned();
        let namespace_identities = wire.namespace_identities().clone();
        Ok(Self {
            transport: construct(wire)?,
            stream_intent,
            upstream_requires_sse,
            custom_tool_function_binding,
            namespace_identities,
        })
    }
}

pub(crate) fn run_direct_provider_request_outbound<P, C>(
    input: Value,
    project: impl FnOnce(Value) -> V3DirectSourceResult<(Value, P)>,
    compat: impl FnOnce(Value, P) -> V3DirectSourceResult<(Value, C)>,
    encode: impl FnOnce(Value, C) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>,
    construct: impl FnOnce(
        V3Provider12ResponsesWirePayload,
    ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest>,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<V3DirectProviderRequest, V3DirectProviderRequestError> {
    use V3DirectProviderRequestError::{Projection, Transport};
    let (body, mut result) = run_provider_request_outbound(
        input,
        move |body| project(body).map_err(Projection),
        move |body, output| compat(body, output).map_err(Projection),
        move |body, output| {
            let mut wire = encode(body, output).map_err(Projection)?;
            Ok((std::mem::take(wire.body_mut()), wire))
        },
        move |body, mut wire| {
            *wire.body_mut() = body;
            let mut request =
                V3DirectProviderRequest::from_wire(wire, construct).map_err(Transport)?;
            let body = std::mem::take(request.transport.body_mut());
            Ok((body, request))
        },
        |message| Projection(direct_outbound_graph_error(message)),
        trace,
    )?;
    *result.transport.body_mut() = body;
    Ok(result)
}

pub(crate) fn run_request_planning<P, T, E>(
    input: Value,
    plan: impl FnOnce(Value) -> Result<(Value, P), E>,
    govern: impl FnOnce(Value, P) -> Result<(Value, T), E>,
    runner_error: impl Fn(String) -> E + Copy,
) -> Result<(Value, T), E> {
    run_precompiled_request_planning(input, plan, govern, runner_error)
}

pub(crate) fn run_provider_request_outbound<P, C, W, T, E>(
    input: Value,
    project: impl FnOnce(Value) -> Result<(Value, P), E>,
    compat: impl FnOnce(Value, P) -> Result<(Value, C), E>,
    encode: impl FnOnce(Value, C) -> Result<(Value, W), E>,
    construct: impl FnOnce(Value, W) -> Result<(Value, T), E>,
    runner_error: impl Fn(String) -> E + Copy,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<(Value, T), E> {
    run_precompiled_request_outbound(
        input,
        project,
        compat,
        encode,
        construct,
        runner_error,
        trace,
    )
}

pub(crate) fn govern_v3_direct_request<T>(
    body: &mut Value,
    hook: impl FnOnce(Value) -> V3DirectSourceResult<(Value, T)>,
) -> V3DirectSourceResult<T> {
    let (governed, output) =
        RequestStage::Govern.run(std::mem::take(body), None, hook, |error| {
            direct_plain_error(
                V3ErrorSourceKind::RuntimeFailure,
                "V3RequestGovernance",
                "direct_request_governance_operator_failed",
                error,
            )
        })?;
    *body = governed;
    Ok(output)
}

impl RequestStage {
    pub(crate) const fn node_id(self) -> &'static str {
        match self {
            Self::Normalize => "normalize_request_losslessly",
            #[cfg(test)]
            Self::Resolve => "resolve_target",
            Self::Plan => "plan_execution",
            Self::Govern => "govern_chat_request",
            Self::Project => "project_standard_provider_request",
            Self::Compat => "adjust_provider_private_request",
            Self::Wire => "encode_provider_wire",
            Self::Transport => "construct_transport_request",
        }
    }

    pub(crate) fn run<T, E>(
        self,
        input: Value,
        trace: Option<&mut Vec<&'static str>>,
        operation: impl FnOnce(Value) -> Result<(Value, T), E>,
        runner_error: impl FnOnce(String) -> E,
    ) -> Result<(Value, T), E> {
        run_direct_typed_graph_stage(
            V3OperationGraph::Request,
            self.node_id(),
            input,
            trace,
            operation,
            runner_error,
        )
    }
}
