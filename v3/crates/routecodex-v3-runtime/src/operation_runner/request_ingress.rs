use super::{
    precompiled::run_precompiled_request_ingress, provider_request::RequestStage,
    resolve_target::resolve_request_target, OperationRunnerError, V3ResolveTargetExecutionMode,
    V3ResolveTargetOperatorError, V3ResolveTargetSideOutput,
};
use crate::hub_v1::{
    V3HubInvocationSource, V3HubReqInbound01ClientRaw, V3HubReqInbound02Normalized,
};
use crate::nodes::V3Server03HttpRequestRaw;
use routecodex_v3_error::V3ErrorSourceKind;
use serde_json::Value;
use std::sync::Arc;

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

/// Runs Direct normalization and target resolution through the native 2-chip
/// ingress `CompiledChain` without Mutex side-channel slots.
pub(crate) fn run_v3_direct_request_ingress<T, P, PE>(
    mut request: V3Server03HttpRequestRaw,
    _origin_kind: super::V3RequestOriginKind,
    normalize: impl FnOnce(V3Server03HttpRequestRaw) -> Result<T, String>,
    body_mut: fn(&mut T) -> &mut Value,
    prepare: impl FnOnce(&T) -> Result<P, PE>,
    resolve_mode: impl FnOnce(&T, &P) -> V3ResolveTargetExecutionMode,
    has_history_images: impl FnOnce(&Value, &P) -> bool,
) -> Result<V3DirectRequestIngress<T, P>, V3DirectRequestIngressError<PE>> {
    use V3DirectRequestIngressError::{Normalize, Prepare, Resolve};
    let payload = std::mem::take(&mut request.body);
    let (resolved_payload, (mut standardized, prepared, target)) = run_precompiled_request_ingress(
        payload,
        move |payload| {
            request.body = payload;
            let mut standardized = normalize(request).map_err(Normalize)?;
            let body = std::mem::take(body_mut(&mut standardized));
            Ok((body, standardized))
        },
        move |payload, mut standardized| {
            *body_mut(&mut standardized) = payload;
            let prepared = prepare(&standardized).map_err(Prepare)?;
            let mode = resolve_mode(&standardized, &prepared);
            let body = std::mem::take(body_mut(&mut standardized));
            let has_images = has_history_images(&body, &prepared);
            let (resolved_body, target) =
                resolve_request_target(body, mode, has_images).map_err(Resolve)?;
            Ok((resolved_body, (standardized, prepared, target)))
        },
        |stage, err| match stage {
            "normalize_request_losslessly" => Normalize(err.message),
            _ => Resolve(resolve_target_runner_error(err)),
        },
    )?;
    *body_mut(&mut standardized) = resolved_payload;
    Ok(V3DirectRequestIngress {
        standardized,
        prepared,
        target,
    })
}

pub(crate) fn normalize_v3_direct_request<T>(
    mut raw: crate::nodes::V3Server03HttpRequestRaw,
    _origin_kind: super::V3RequestOriginKind,
    normalize: fn(crate::nodes::V3Server03HttpRequestRaw) -> Result<T, String>,
    body_mut: fn(&mut T) -> &mut Value,
) -> Result<T, String> {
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
