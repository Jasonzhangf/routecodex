use super::request_ingress::NormalizeRequestOperator;
use super::{
    define_graph_callback_operator,
    precompiled::{run_typed_precompiled_node, NodeCallback},
    V3OperationGraph,
};
use pipeline_runtime::Operator;
use serde_json::Value;
use std::sync::{Arc, Mutex};

use crate::projection_drop_log::V3ProjectionDropContext;
use crate::shared_parts::{direct_plain_error, V3DirectSourceError, V3DirectSourceResult};
use crate::V3DirectRequestKeyHookCatalog;
use provider_compat_core::{namespace_identity::NamespaceToolAliases, CustomToolFunctionBinding};
use routecodex_v3_error::V3ErrorSourceKind;
use routecodex_v3_provider_responses::{
    V3Provider12ResponsesWirePayload, V3ResponsesStreamIntent, V3Transport13ResponsesHttpRequest,
};

define_graph_callback_operator!(
    ResolveTargetOperator,
    "routecodex.v3.operation.resolve_target"
);
define_graph_callback_operator!(
    PlanExecutionGraphOperator,
    "routecodex.v3.operation.plan_execution"
);
define_graph_callback_operator!(
    GovernChatRequestOperator,
    "routecodex.v3.operation.govern_chat_request"
);
define_graph_callback_operator!(
    ProjectProviderRequestOperator,
    "routecodex.v3.operation.project_standard_provider_request"
);

define_graph_callback_operator!(
    AdjustProviderPrivateRequestOperator,
    "routecodex.v3.operation.adjust_provider_private_request"
);
define_graph_callback_operator!(
    EncodeProviderWireOperator,
    "routecodex.v3.operation.encode_provider_wire"
);
define_graph_callback_operator!(
    ConstructTransportRequestOperator,
    "routecodex.v3.operation.construct_transport_request"
);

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

pub struct V3DirectProviderRequest {
    pub transport: V3Transport13ResponsesHttpRequest,
    pub stream_intent: V3ResponsesStreamIntent,
    pub upstream_requires_sse: bool,
    pub custom_tool_function_binding: Option<CustomToolFunctionBinding>,
    pub namespace_identities: NamespaceToolAliases,
}

pub enum V3DirectProviderRequestError {
    Projection(V3DirectSourceError),
    Transport(V3DirectSourceError),
}

/// Codec hooks for the fixed Direct request graph. Only the Runtime chooses
/// when to invoke a stage. Side outputs stay typed across the graph arcs.
pub struct V3DirectOutboundHooks<P, S, A> {
    pub project: fn(
        Value,
        &P,
        &V3DirectRequestKeyHookCatalog,
        &V3ProjectionDropContext,
    ) -> V3DirectSourceResult<(Value, S)>,
    pub compat: fn(Value, S, &P, &V3ProjectionDropContext) -> V3DirectSourceResult<(Value, A)>,
    pub encode: fn(Value, A, &P) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>,
    pub transport: fn(
        V3Provider12ResponsesWirePayload,
        bool,
    ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest>,
}

impl<P: Send + Sync + 'static, S: Send + 'static, A: Send + 'static>
    V3DirectOutboundHooks<P, S, A>
{
    pub(crate) fn run_transport(
        &self,
        mut wire: V3Provider12ResponsesWirePayload,
        retain_request_cipher: bool,
    ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest> {
        let transport = self.transport;
        let input = std::mem::take(wire.body_mut());
        let (body, mut request) = RequestStage::Transport.run(
            input,
            None,
            move |body| {
                *wire.body_mut() = body;
                let mut request = transport(wire, retain_request_cipher)?;
                Ok((std::mem::take(request.body_mut()), request))
            },
            direct_outbound_graph_error,
        )?;
        *request.body_mut() = body;
        Ok(request)
    }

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
        let projection_policy = Arc::clone(&policy);
        let compat_policy = Arc::clone(&policy);
        let projection_context = drop_context.clone();
        let compat_context = drop_context.clone();
        run_direct_provider_request_outbound(
            input,
            move |body| project(body, &projection_policy, &key_catalog, &projection_context),
            move |body, projected| compat(body, projected, &compat_policy, &compat_context),
            move |body, compatible| encode(body, compatible, &policy),
            move |wire| transport(wire, retain_request_cipher),
            trace,
        )
    }

    pub(crate) fn run_wire(
        &self,
        input: Value,
        policy: &P,
        key_catalog: &V3DirectRequestKeyHookCatalog,
        drop_context: &V3ProjectionDropContext,
    ) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>
    where
        P: Clone,
    {
        let project = self.project;
        let compat = self.compat;
        let encode = self.encode;
        let policy = Arc::new(policy.clone());
        let projection_policy = Arc::clone(&policy);
        let compat_policy = Arc::clone(&policy);
        let key_catalog = *key_catalog;
        let projection_context = drop_context.clone();
        let compat_context = drop_context.clone();
        let failure = Arc::new(Mutex::new(None));
        let (operators, wire) = bind_provider_wire(
            move |body| project(body, &projection_policy, &key_catalog, &projection_context),
            move |body, projected| compat(body, projected, &compat_policy, &compat_context),
            move |body, compatible| {
                let mut wire = encode(body, compatible, &policy)?;
                Ok((std::mem::take(wire.body_mut()), wire))
            },
            &failure,
            direct_outbound_graph_error,
        );
        let result = super::precompiled::run_precompiled_request_wire(input, operators);
        let (body, mut wire) =
            finish_request_graph(result, failure, wire, direct_outbound_graph_error)?;
        *wire.body_mut() = body;
        Ok(wire)
    }
}

fn direct_outbound_graph_error(message: String) -> V3DirectSourceError {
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
    project: impl FnOnce(Value) -> V3DirectSourceResult<(Value, P)> + Send + 'static,
    compat: impl FnOnce(Value, P) -> V3DirectSourceResult<(Value, C)> + Send + 'static,
    encode: impl FnOnce(Value, C) -> V3DirectSourceResult<V3Provider12ResponsesWirePayload>
        + Send
        + 'static,
    construct: impl FnOnce(
            V3Provider12ResponsesWirePayload,
        ) -> V3DirectSourceResult<V3Transport13ResponsesHttpRequest>
        + Send
        + 'static,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<V3DirectProviderRequest, V3DirectProviderRequestError>
where
    P: Send + 'static,
    C: Send + 'static,
{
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

type StageOutput<T> = Arc<Mutex<Option<T>>>;

pub(crate) fn run_request_planning<P, T, E>(
    input: Value,
    plan: impl FnOnce(Value) -> Result<(Value, P), E> + Send + 'static,
    govern: impl FnOnce(Value, P) -> Result<(Value, T), E> + Send + 'static,
    runner_error: impl Fn(String) -> E + Copy + Send + 'static,
) -> Result<(Value, T), E>
where
    P: Send + 'static,
    T: Send + 'static,
    E: Send + 'static,
{
    let failure = Arc::new(Mutex::new(None));
    let (plan, planned) = bind_request_stage(RequestStage::Plan, &failure, plan);
    let (govern, governed) = bind_request_stage(RequestStage::Govern, &failure, move |body| {
        govern(body, take_stage_output(planned, runner_error)?)
    });
    let result = super::precompiled::run_precompiled_request_planning(input, vec![plan, govern]);
    finish_request_graph(result, failure, governed, runner_error)
}

pub(crate) fn run_provider_request_outbound<P, C, W, T, E>(
    input: Value,
    project: impl FnOnce(Value) -> Result<(Value, P), E> + Send + 'static,
    compat: impl FnOnce(Value, P) -> Result<(Value, C), E> + Send + 'static,
    encode: impl FnOnce(Value, C) -> Result<(Value, W), E> + Send + 'static,
    construct: impl FnOnce(Value, W) -> Result<(Value, T), E> + Send + 'static,
    runner_error: impl Fn(String) -> E + Copy + Send + 'static,
    trace: Option<&mut Vec<&'static str>>,
) -> Result<(Value, T), E>
where
    P: Send + 'static,
    C: Send + 'static,
    W: Send + 'static,
    T: Send + 'static,
    E: Send + 'static,
{
    let failure = Arc::new(Mutex::new(None));
    let (mut operators, encoded) =
        bind_provider_wire(project, compat, encode, &failure, runner_error);
    let (construct, transport) =
        bind_request_stage(RequestStage::Transport, &failure, move |body| {
            construct(body, take_stage_output(encoded, runner_error)?)
        });
    operators.push(construct);
    let result = super::precompiled::run_precompiled_request_outbound(input, operators, trace);
    finish_request_graph(result, failure, transport, runner_error)
}

fn bind_provider_wire<P, C, W, E>(
    project: impl FnOnce(Value) -> Result<(Value, P), E> + Send + 'static,
    compat: impl FnOnce(Value, P) -> Result<(Value, C), E> + Send + 'static,
    encode: impl FnOnce(Value, C) -> Result<(Value, W), E> + Send + 'static,
    failure: &StageOutput<E>,
    runner_error: impl Fn(String) -> E + Copy + Send + 'static,
) -> (Vec<Box<dyn Operator>>, StageOutput<W>)
where
    P: Send + 'static,
    C: Send + 'static,
    W: Send + 'static,
    E: Send + 'static,
{
    let (project, projected) = bind_request_stage(RequestStage::Project, failure, project);
    let (compat, adjusted) = bind_request_stage(RequestStage::Compat, failure, move |body| {
        compat(body, take_stage_output(projected, runner_error)?)
    });
    let (encode, encoded) = bind_request_stage(RequestStage::Wire, failure, move |body| {
        encode(body, take_stage_output(adjusted, runner_error)?)
    });
    (vec![project, compat, encode], encoded)
}

fn finish_request_graph<T, E>(
    result: Result<Value, super::OperationRunnerError>,
    failure: StageOutput<E>,
    output: StageOutput<T>,
    runner_error: impl Fn(String) -> E,
) -> Result<(Value, T), E> {
    if let Some(error) = failure
        .lock()
        .map_err(|error| runner_error(error.to_string()))?
        .take()
    {
        return Err(error);
    }
    let body = result.map_err(|error| runner_error(error.to_string()))?;
    Ok((body, take_stage_output(output, runner_error)?))
}

fn bind_request_stage<T, E>(
    stage: RequestStage,
    failure: &StageOutput<E>,
    operation: impl FnOnce(Value) -> Result<(Value, T), E> + Send + 'static,
) -> (Box<dyn Operator>, StageOutput<T>)
where
    T: Send + 'static,
    E: Send + 'static,
{
    let failure = Arc::clone(failure);
    let output = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&output);
    let (_, operator) = stage.bind(Box::new(move |input| match operation(input) {
        Ok((body, typed)) => {
            *slot.lock().map_err(|error| error.to_string())? = Some(typed);
            Ok(body)
        }
        Err(error) => {
            *failure.lock().map_err(|error| error.to_string())? = Some(error);
            Err("typed request stage failed".to_string())
        }
    }));
    (operator, output)
}

fn take_stage_output<T, E>(
    output: StageOutput<T>,
    runner_error: impl FnOnce(String) -> E,
) -> Result<T, E> {
    let value = output
        .lock()
        .map_err(|error| error.to_string())
        .and_then(|mut output| {
            output
                .take()
                .ok_or_else(|| "provider request stage omitted its typed output".to_string())
        });
    value.map_err(runner_error)
}

pub(crate) fn govern_v3_direct_request<T: Send + 'static>(
    body: &mut Value,
    hook: impl FnOnce(Value) -> V3DirectSourceResult<(Value, T)> + Send + 'static,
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
    pub(crate) fn run<T, E>(
        self,
        input: Value,
        trace: Option<&mut Vec<&'static str>>,
        operation: impl FnOnce(Value) -> Result<(Value, T), E> + Send + 'static,
        runner_error: impl FnOnce(String) -> E,
    ) -> Result<(Value, T), E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        run_typed_precompiled_node(
            V3OperationGraph::Request,
            input,
            None,
            trace,
            operation,
            |callback| self.bind(callback),
            runner_error,
        )
    }

    pub(crate) fn bind(self, callback: NodeCallback) -> (&'static str, Box<dyn Operator>) {
        match self {
            Self::Normalize => (
                "normalize_request_losslessly",
                Box::new(NormalizeRequestOperator::new(callback)),
            ),
            #[cfg(test)]
            Self::Resolve => (
                "resolve_target",
                Box::new(ResolveTargetOperator::new(callback)),
            ),
            Self::Plan => (
                "plan_execution",
                Box::new(PlanExecutionGraphOperator::new(callback)),
            ),
            Self::Govern => (
                "govern_chat_request",
                Box::new(GovernChatRequestOperator::new(callback)),
            ),
            Self::Project => (
                "project_standard_provider_request",
                Box::new(ProjectProviderRequestOperator::new(callback)),
            ),
            Self::Compat => (
                "adjust_provider_private_request",
                Box::new(AdjustProviderPrivateRequestOperator::new(callback)),
            ),
            Self::Wire => (
                "encode_provider_wire",
                Box::new(EncodeProviderWireOperator::new(callback)),
            ),
            Self::Transport => (
                "construct_transport_request",
                Box::new(ConstructTransportRequestOperator::new(callback)),
            ),
        }
    }
}
