use super::{
    V3HubInvocationSource, V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized,
};
use crate::operation_runner::{
    resolve_request_target, run_precompiled_request_ingress, OperationRunnerError,
    V3ResolveTargetExecutionMode, V3ResolveTargetOperatorError, V3ResolveTargetSideOutput,
};
use serde_json::Value;
use std::sync::Arc;

pub(crate) enum V3RelayRequestIngressError<E> {
    Normalize(E),
    Resolve(V3ResolveTargetOperatorError),
    Runner(OperationRunnerError),
}

pub(crate) fn run_v3_relay_request_ingress<E>(
    mut request: V3HubReqInbound01ClientRaw,
    normalize: impl FnOnce(V3HubReqInbound01ClientRaw) -> Result<V3HubReqInbound02Normalized, E>,
    resolve_mode: V3ResolveTargetExecutionMode,
    has_history_images: impl FnOnce(&Value) -> bool,
    trace: &mut Vec<&'static str>,
) -> Result<(V3HubReqInbound02Normalized, V3ResolveTargetSideOutput), V3RelayRequestIngressError<E>>
{
    let payload = Arc::unwrap_or_clone(std::mem::take(&mut request.payload.0));
    let mut normalized_trace: Vec<&'static str> = Vec::with_capacity(2);
    let result = run_precompiled_request_ingress(
        payload,
        |payload| {
            request.payload.0 = Arc::new(payload);
            let mut normalized =
                normalize(request).map_err(V3RelayRequestIngressError::Normalize)?;
            normalized_trace.push("V3HubReqInbound02Normalized");
            if normalized.previous.invocation_source == V3HubInvocationSource::Refill {
                normalized_trace.push("normalize_request_losslessly:internal_followup");
            }
            let body = Arc::unwrap_or_clone(std::mem::take(&mut normalized.previous.payload.0));
            Ok((body, normalized))
        },
        |payload, normalized| {
            let has_images = has_history_images(&payload);
            let (resolved_body, target) = resolve_request_target(payload, resolve_mode, has_images)
                .map_err(V3RelayRequestIngressError::Resolve)?;
            Ok((resolved_body, (normalized, target)))
        },
        |_stage, err| V3RelayRequestIngressError::Runner(err),
    );
    trace.extend(normalized_trace);
    let (resolved_payload, (mut normalized, target)) = result?;
    normalized.previous.payload.0 = Arc::new(resolved_payload);
    Ok((normalized, target))
}