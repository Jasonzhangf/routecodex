use super::{
    define_graph_callback_operator, precompiled::run_precompiled_request_ingress,
    provider_request::ResolveTargetOperator, resolve_target::resolve_request_target,
    OperationRunnerError, V3ResolveTargetExecutionMode, V3ResolveTargetOperatorError,
    V3ResolveTargetSideOutput,
};
use crate::hub_v1::{V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized};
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

pub(crate) fn normalize_v3_direct_request<T: Send + 'static>(
    mut raw: crate::nodes::V3Server03HttpRequestRaw,
    normalize: fn(crate::nodes::V3Server03HttpRequestRaw) -> Result<T, String>,
    body_mut: fn(&mut T) -> &mut Value,
) -> Result<T, String> {
    use super::provider_request::RequestStage;

    let (body, mut standardized) = RequestStage::Normalize.run(
        std::mem::take(&mut raw.body),
        None,
        move |body| {
            raw.body = body;
            let mut standardized = normalize(raw)?;
            Ok((std::mem::take(body_mut(&mut standardized)), standardized))
        },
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
    let payload = Arc::unwrap_or_clone(std::mem::take(&mut request.payload.0));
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
                        let payload =
                            Arc::unwrap_or_clone(std::mem::take(&mut request.previous.payload.0));
                        *outcome = Some(Ok(request));
                        Ok(payload)
                    }
                    Err(error) => {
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
                        *outcome = Some(Ok(target));
                        Ok(payload)
                    }
                    Err(error) => {
                        *outcome = Some(Err(error));
                        Err("request target resolution failed".to_string())
                    }
                }
            })),
        ],
    );
    let mut request = take_outcome(&normalized, "normalization", &output)
        .map_err(V3RelayRequestIngressError::Runner)?
        .map_err(V3RelayRequestIngressError::Normalize)?;
    trace.push("V3HubReqInbound02Normalized");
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
