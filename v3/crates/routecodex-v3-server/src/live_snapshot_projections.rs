//! Foundation runtime response snapshot capture, runtime observability debug
//! projections, and the provider-terminal evidence record.
//!
//! Split out of `live_snapshot.rs` to keep that file within the V3
//! module-decomposition size limit. Behavior, node order and public
//! (`pub(crate)`) paths are unchanged; the crate-root facade in `lib.rs`
//! re-exports these symbols so callers keep their existing paths.
use crate::*;
use axum::body::Body;
use axum::http::Response;
use serde_json::{json, Value};

pub(crate) fn capture_v3_foundation_runtime_response(
    state: &V3ListenerState,
    entry_protocol: &str,
    execution_mode: V3EntryProtocolExecutionMode,
    endpoint: &str,
    request_id: &str,
    output: &V3FoundationRuntimeOutput,
) -> Option<Response<Body>> {
    persist_v3_stage_sample(
        state,
        "client-response",
        execution_mode,
        entry_protocol,
        endpoint,
        request_id,
        "response.json",
        &output.body,
        "V3Debug03RawResponseCaptured",
    )
}

pub(crate) fn project_v3_runtime_observability_debug(
    observability: &V3RuntimeObservability,
) -> Value {
    json!({
        "routing_group_id": observability.routing_group_id,
        "pool_id": observability.pool_id,
        "provider_id": observability.provider_id,
        "provider_key": observability.provider_key,
        "model_id": observability.model_id,
        "wire_model": observability.wire_model,
        "provider_type": observability.provider_type,
        "attempts": observability.attempts,
        "transport": observability.transport,
        "provider_status": observability.provider_status,
        "response_status": observability.response_status,
        "finish_reason": observability.finish_reason,
        "target_path": observability.target_path,
        "unavailable_candidates": observability.unavailable_candidates,
        "provider_failure_events": observability.provider_failure_events.iter().map(project_v3_runtime_provider_failure_event_debug).collect::<Vec<Value>>(),
        "usage": observability.usage.as_ref().map(project_v3_runtime_usage_debug),
    })
}

pub(crate) fn project_v3_runtime_provider_failure_event_debug(
    event: &V3RuntimeProviderFailureObservation,
) -> Value {
    json!({
        "provider_key": &event.provider_key,
        "provider_id": &event.provider_id,
        "auth_alias": event.auth_alias.as_ref(),
        "model_id": &event.model_id,
        "status": event.status,
        "error_type": event.error_type.as_ref(),
        "external_error_kind": event.external_error_kind.as_ref(),
        "external_error_code": event.external_error_code.as_ref(),
        "external_error_status": event.external_error_status,
        "internal_code": event.internal_code.as_ref(),
        "message": &event.message,
        "failure_count": event.failure_count,
        "health_state": &event.health_state,
        "cooldown_until_ms": event.cooldown_until_ms,
        "action": &event.action,
        "next_provider_key": event.next_provider_key.as_ref(),
        "wait_ms": event.wait_ms,
    })
}

pub(crate) fn project_v3_runtime_usage_debug(usage: &V3RuntimeUsageSummary) -> Value {
    json!({
        "input_tokens": usage.input_tokens,
        "output_tokens": usage.output_tokens,
        "total_tokens": usage.total_tokens,
        "cached_tokens": usage.cached_tokens,
    })
}

pub(crate) fn publish_v3_responses_closeout_observations(
    state: &V3ListenerState,
    scope: Option<&V3DebugTraceScope>,
    node_trace: &[&'static str],
    error_chain: Option<&[&'static str]>,
) {
    if let Some(scope) = scope {
        for node_id in node_trace {
            if let Err(error) = state.debug.record_node_event(
                scope,
                *node_id,
                "executed",
                error_chain.map(|chain| json!({"error_chain": chain})),
            ) {
                eprintln!("V3 execution observation publication failed: {error}");
                break;
            }
        }
    }
}
