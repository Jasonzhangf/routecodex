use super::{
    define_graph_callback_operator, precompiled::run_precompiled_request_ingress,
    provider_request::ResolveTargetOperator, resolve_target::resolve_request_target,
    OperationRunnerError, V3ResolveTargetExecutionMode, V3ResolveTargetOperatorError,
    V3ResolveTargetSideOutput,
};
use crate::hub_v1::{
    V3HubInvocationSource, V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized,
};
use crate::nodes::V3Server03HttpRequestRaw;
use routecodex_v3_error::V3ErrorSourceKind;
use serde_json::Value;
use std::sync::{Arc, Mutex};

define_graph_callback_operator!(
    NormalizeRequestOperator,
    "routecodex.v3.operation.normalize_request_losslessly",
    Any
);

pub(crate) enum V3RelayRequestIngressError<E> {
    Normalize(E),
    Resolve(V3ResolveTargetOperatorError),
    Runner(OperationRunnerError),
}

pub(crate) struct V3DirectRequestIngress<T, P> {
    pub(crate) standardized: T,
    pub(crate) prepared: P,
    pub(crate) target: V3ResolveTargetSideOutput,
}

pub(crate) enum V3DirectRequestIngressError<PE> {
    Normalize(String),
    Prepare(PE),
    Resolve(V3ResolveTargetOperatorError),
}

fn resolve_target_runner_error(error: OperationRunnerError) -> V3ResolveTargetOperatorError {
    match crate::provider_failure_runtime_policy::raise_v3_source_via_err01(
        V3ErrorSourceKind::RuntimeFailure,
        "V3Router05RequestClassified",
        "resolve_target_operator_failed",
        error.message,
        crate::operation_runner::V3Err01SourceInput::Plain,
    ) {
        Ok((_, source)) => V3ResolveTargetOperatorError::Typed(source),
        Err(fault) => V3ResolveTargetOperatorError::OperatorFault(fault),
    }
}

/// Runs Direct normalization and target resolution in the canonical ingress
/// slice. The normalized value, any control prepared at the Resolve boundary,
/// and the target remain typed outside the SDK payload.
pub(crate) fn run_v3_direct_request_ingress<T, P, PE>(
    mut request: V3Server03HttpRequestRaw,
    origin_kind: super::V3RequestOriginKind,
    normalize: impl FnOnce(V3Server03HttpRequestRaw) -> Result<T, String> + Send + 'static,
    body_mut: fn(&mut T) -> &mut Value,
    prepare: impl FnOnce(&T) -> Result<P, PE> + Send + 'static,
    resolve_mode: impl FnOnce(&T, &P) -> V3ResolveTargetExecutionMode + Send + 'static,
    has_history_images: impl FnOnce(&Value, &P) -> bool + Send + 'static,
) -> Result<V3DirectRequestIngress<T, P>, V3DirectRequestIngressError<PE>>
where
    T: Send + 'static,
    P: Send + 'static,
    PE: Send + 'static,
{
    let payload = std::mem::take(&mut request.body);
    let fsm = Arc::new(Mutex::new(super::V3RequestPipelineDriver::new(
        super::V3RequestPipelineSlice::Ingress,
    )));
    let fsm_norm = Arc::clone(&fsm);
    let fsm_resolve = Arc::clone(&fsm);
    let normalized = Arc::new(Mutex::new(None));
    let prepared = Arc::new(Mutex::new(None::<Result<P, PE>>));
    let resolved = Arc::new(Mutex::new(
        None::<Result<V3ResolveTargetSideOutput, V3ResolveTargetOperatorError>>,
    ));
    let normalized_outcome = Arc::clone(&normalized);
    let normalize_outcome = Arc::clone(&normalized);
    let prepared_outcome = Arc::clone(&prepared);
    let resolved_outcome = Arc::clone(&resolved);
    let output = run_precompiled_request_ingress(
        payload,
        vec![
            Box::new(NormalizeRequestOperator::new(move |payload| {
                request.body = payload;
                let mut standardized = match normalize(request) {
                    Ok(standardized) => standardized,
                    Err(error) => {
                        if let Ok(mut guard) = fsm_norm.lock() {
                            guard.mark_failed();
                        }
                        *normalize_outcome
                            .lock()
                            .map_err(|error| error.to_string())? = Some(Err(error));
                        return Err("request normalization failed".to_string());
                    }
                };
                fsm_norm
                    .lock()
                    .map_err(|error| error.to_string())?
                    .advance(super::V3RequestPipelineOp::Normalize)?;
                let payload = std::mem::take(body_mut(&mut standardized));
                *normalize_outcome
                    .lock()
                    .map_err(|error| error.to_string())? = Some(Ok(standardized));
                Ok(payload)
            })),
            Box::new(ResolveTargetOperator::new(move |payload| {
                let mut normalized = normalized_outcome
                    .lock()
                    .map_err(|error| error.to_string())?;
                let standardized = match normalized.as_mut() {
                    Some(Ok(standardized)) => standardized,
                    Some(Err(_)) => return Err("request normalization failed".to_string()),
                    None => return Err("request normalization omitted its outcome".to_string()),
                };
                *body_mut(standardized) = payload;
                let prepared_value = match prepare(standardized) {
                    Ok(prepared) => prepared,
                    Err(error) => {
                        if let Ok(mut guard) = fsm_resolve.lock() {
                            guard.mark_failed();
                        }
                        *prepared_outcome.lock().map_err(|error| error.to_string())? =
                            Some(Err(error));
                        return Err("request ingress preparation failed".to_string());
                    }
                };
                let mode = resolve_mode(standardized, &prepared_value);
                let payload = std::mem::take(body_mut(standardized));
                let has_history_images = has_history_images(&payload, &prepared_value);
                *prepared_outcome.lock().map_err(|error| error.to_string())? =
                    Some(Ok(prepared_value));
                drop(normalized);
                match resolve_request_target(payload, mode, has_history_images) {
                    Ok((payload, target)) => {
                        fsm_resolve
                            .lock()
                            .map_err(|error| error.to_string())?
                            .advance(super::V3RequestPipelineOp::ResolveTarget)?;
                        *resolved_outcome.lock().map_err(|error| error.to_string())? =
                            Some(Ok(target));
                        Ok(payload)
                    }
                    Err(error) => {
                        if let Ok(mut guard) = fsm_resolve.lock() {
                            guard.mark_failed();
                        }
                        *resolved_outcome
                            .lock()
                            .map_err(|lock_error| lock_error.to_string())? = Some(Err(error));
                        Err("request target resolution failed".to_string())
                    }
                }
            })),
        ],
        Some(origin_kind),
    );
    use V3DirectRequestIngressError::{Normalize, Prepare, Resolve};
    let mut standardized = take_outcome(&normalized, "normalization", &output)
        .map_err(|error| Normalize(error.to_string()))?
        .map_err(Normalize)?;
    let map_runner = |error| Resolve(resolve_target_runner_error(error));
    let prepared = take_outcome(&prepared, "preparation", &output)
        .map_err(map_runner)?
        .map_err(Prepare)?;
    let target = take_outcome(&resolved, "target resolution", &output)
        .map_err(map_runner)?
        .map_err(Resolve)?;
    *body_mut(&mut standardized) = output.map_err(map_runner)?;
    Ok(V3DirectRequestIngress {
        standardized,
        prepared,
        target,
    })
}

pub(crate) fn normalize_v3_direct_request<T: Send + 'static>(
    mut raw: crate::nodes::V3Server03HttpRequestRaw,
    origin_kind: super::V3RequestOriginKind,
    normalize: fn(crate::nodes::V3Server03HttpRequestRaw) -> Result<T, String>,
    body_mut: fn(&mut T) -> &mut Value,
) -> Result<T, String> {
    use super::provider_request::RequestStage;

    let (body, mut standardized) = super::precompiled::run_typed_precompiled_node(
        super::V3OperationGraph::Request,
        std::mem::take(&mut raw.body),
        Some(origin_kind),
        None,
        move |body| {
            raw.body = body;
            let mut standardized = normalize(raw)?;
            Ok((std::mem::take(body_mut(&mut standardized)), standardized))
        },
        |callback| RequestStage::Normalize.bind(callback),
        |error| error,
    )?;
    *body_mut(&mut standardized) = body;
    Ok(standardized)
}

pub(crate) fn run_v3_relay_request_ingress<E: Send + 'static>(
    mut request: V3HubReqInbound01ClientRaw,
    normalize: impl FnOnce(V3HubReqInbound01ClientRaw) -> Result<V3HubReqInbound02Normalized, E>
        + Send
        + 'static,
    resolve_mode: V3ResolveTargetExecutionMode,
    has_history_images: impl FnOnce(&Value) -> bool + Send + 'static,
    trace: &mut Vec<&'static str>,
) -> Result<(V3HubReqInbound02Normalized, V3ResolveTargetSideOutput), V3RelayRequestIngressError<E>>
{
    let origin_kind = match request.invocation_source {
        V3HubInvocationSource::Client => Some(super::V3RequestOriginKind::ClientEntry),
        V3HubInvocationSource::Refill => Some(super::V3RequestOriginKind::InternalFollowup),
        V3HubInvocationSource::DryRun => None,
    };
    let payload = Arc::unwrap_or_clone(std::mem::take(&mut request.payload.0));
    let fsm = Arc::new(Mutex::new(super::V3RequestPipelineDriver::new(
        super::V3RequestPipelineSlice::Ingress,
    )));
    let fsm_norm = Arc::clone(&fsm);
    let fsm_resolve = Arc::clone(&fsm);
    let normalized = Arc::new(Mutex::new(None));
    let resolved = Arc::new(Mutex::new(None));
    let normalized_outcome = Arc::clone(&normalized);
    let resolved_outcome = Arc::clone(&resolved);
    let output = run_precompiled_request_ingress(
        payload,
        vec![
            Box::new(NormalizeRequestOperator::new(move |payload| {
                request.payload.0 = Arc::new(payload);
                let mut outcome = normalized_outcome
                    .lock()
                    .map_err(|error| error.to_string())?;
                match normalize(request) {
                    Ok(mut request) => {
                        fsm_norm
                            .lock()
                            .map_err(|error| error.to_string())?
                            .advance(super::V3RequestPipelineOp::Normalize)?;
                        let payload =
                            Arc::unwrap_or_clone(std::mem::take(&mut request.previous.payload.0));
                        *outcome = Some(Ok(request));
                        Ok(payload)
                    }
                    Err(error) => {
                        if let Ok(mut guard) = fsm_norm.lock() {
                            guard.mark_failed();
                        }
                        *outcome = Some(Err(error));
                        Err("request normalization failed".to_string())
                    }
                }
            })),
            Box::new(ResolveTargetOperator::new(move |payload| {
                let has_history_images = has_history_images(&payload);
                let mut outcome = resolved_outcome.lock().map_err(|error| error.to_string())?;
                match resolve_request_target(payload, resolve_mode, has_history_images) {
                    Ok((payload, target)) => {
                        fsm_resolve
                            .lock()
                            .map_err(|error| error.to_string())?
                            .advance(super::V3RequestPipelineOp::ResolveTarget)?;
                        *outcome = Some(Ok(target));
                        Ok(payload)
                    }
                    Err(error) => {
                        if let Ok(mut guard) = fsm_resolve.lock() {
                            guard.mark_failed();
                        }
                        *outcome = Some(Err(error));
                        Err("request target resolution failed".to_string())
                    }
                }
            })),
        ],
        origin_kind,
    );
    let mut request = take_outcome(&normalized, "normalization", &output)
        .map_err(V3RelayRequestIngressError::Runner)?
        .map_err(V3RelayRequestIngressError::Normalize)?;
    trace.push("V3HubReqInbound02Normalized");
    if request.previous.invocation_source == V3HubInvocationSource::Refill {
        trace.push("normalize_request_losslessly:internal_followup");
    }
    let target = take_outcome(&resolved, "target resolution", &output)
        .map_err(V3RelayRequestIngressError::Runner)?
        .map_err(V3RelayRequestIngressError::Resolve)?;
    request.previous.payload.0 = Arc::new(output.map_err(V3RelayRequestIngressError::Runner)?);
    Ok((request, target))
}

fn take_outcome<T>(
    outcome: &Mutex<Option<T>>,
    stage: &str,
    output: &Result<Value, OperationRunnerError>,
) -> Result<T, OperationRunnerError> {
    outcome
        .lock()
        .map_err(|error| OperationRunnerError::new(error.to_string()))?
        .take()
        .ok_or_else(|| match output {
            Err(error) => error.clone(),
            Ok(_) => {
                OperationRunnerError::new(format!("request {stage} omitted its typed outcome"))
            }
        })
}
