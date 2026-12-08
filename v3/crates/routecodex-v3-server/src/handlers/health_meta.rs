use crate::*;
use axum::body::Body;
use axum::http::Response;
use serde_json::{json, Value};
use std::sync::Arc;

/// Record the terminal row for a client that disconnected while the runtime
/// outcome was pending, including before any business frame was delivered.
///
/// The transport owns this disconnect fact: only it sees the committed channel
/// drop, and its pending runtime task is aborted before the runtime closeout can
/// record anything. The typed `ClientDisconnect` source keeps the row a
/// `request.cancelled` with no upstream provider status, instead of a fabricated
/// provider 502. The source string names the typed Error01 fact this transport
/// path actually holds; it is not the typed `V3Error06ClientProjected` of the
/// Direct lane, so `exposed` stays false and no Error06 projection is claimed.
pub(crate) fn record_v3_transport_disconnect_cancelled(
    state: &V3ListenerState,
    endpoint: &str,
    request_id: &str,
    entry_protocol: &str,
    identity: &V3ConsoleLogIdentity,
) {
    let result = routecodex_v3_runtime::foundation::project_v3_server_boundary_error_via_sdk(
        V3ErrorSourceKind::ClientDisconnect,
        "V3ServerRespOutbound06ClientFrame",
        "client_disconnect",
        "client disconnected while the runtime outcome was pending",
        (),
        None,
    );
    record_v3_transport_disconnect_source_result(
        state,
        endpoint,
        request_id,
        entry_protocol,
        identity,
        result,
    );
}

fn record_v3_transport_disconnect_source_result(
    state: &V3ListenerState,
    endpoint: &str,
    request_id: &str,
    entry_protocol: &str,
    identity: &V3ConsoleLogIdentity,
    result: Result<V3Error01SourceRaised, routecodex_v3_runtime::V3RelayErrorOperatorFault>,
) {
    let source = match result {
        Ok(source) => source,
        Err(fault) => {
            append_v3_human_console_line(
                state,
                &format!(
                    "[v3-transport-disconnect] req={request_id} err01_source_fault policy_source={:?} original_source={:?}",
                    fault.policy_failure, fault.original_source
                ),
            );
            match fault.original_source {
                Some(original) => *original,
                None => return,
            }
        }
    };
    if let Err(error) = crate::webui_observability::record_v3_webui_error_projection(
        &state.webui_observability,
        state.server.port,
        request_id,
        endpoint,
        entry_protocol,
        identity.project_path.as_deref(),
        Some(&identity.session_id),
        499,
        None,
        crate::webui_observability::V3ObsErrorProjection {
            exposed: false,
            diagnostic_source: Some(&source),
            observed_source: Some(
                crate::webui_observability::V3_OBS_SOURCE_ERROR01_CLIENT_DISCONNECT,
            ),
            terminal_typed_status_cleared: true,
            ..Default::default()
        },
    ) {
        eprintln!("[webui-observability] req={request_id} error={error}");
    }
}

pub(crate) fn persist_responses_direct_frame_error_evidence(
    state: &V3ListenerState,
    entry_protocol: &str,
    path: &str,
    request_id: &str,
    request_payload: &Value,
    frame: &V3Server16HttpFrame,
) {
    if frame.status < 400 && frame.error_chain.is_empty() {
        return;
    }
    let status = (frame.status >= 400).then_some(frame.status);
    let _ = persist_v3_error_evidence_payload(
        state,
        entry_protocol,
        path,
        request_id,
        "request.json",
        &state
            .debug
            .project_payload_verbatim(request_payload.clone()),
        status,
    );
    let _ = persist_v3_error_evidence_payload(
        state, entry_protocol, path, request_id, "error.json",
        &state.debug.project_payload_verbatim(json!({
            "object": "routecodex.v3.error_evidence",
            "stage": "error",
            "status": frame.status,
            "request_id": request_id,
            "endpoint": path,
            "node_trace": frame.node_trace.clone(),
            "error_chain": frame.error_chain.clone(),
            "observability": frame.observability.as_ref().map(project_v3_runtime_observability_debug),
        })), status,
    );
}

pub(crate) fn finish_v3_protocol_execution_plan_failure(
    state: &Arc<V3ListenerState>,
    front_connection_identity: Option<V3FrontConnectionIdentity>,
    entry_protocol: &str,
    path: &str,
    request_id: &str,
    requested_stream: bool,
    terminal_evidence: V3ProviderTerminalEvidence<'_>,
    projected: Result<
        routecodex_v3_error::V3Error06ClientProjected,
        routecodex_v3_runtime::V3RelayErrorOperatorFault,
    >,
) -> Result<routecodex_v3_error::V3Error06ClientProjected, Box<Response<Body>>> {
    let projected = match projected {
        Ok(projected) => projected,
        Err(fault) => {
            persist_v3_chat_failure_evidence_sources(
                state,
                entry_protocol,
                path,
                request_id,
                &[],
                Some(fault.policy_failure.as_ref()),
                fault.original_source.as_deref(),
            );
            // The Error06 projection operator itself failed, so there is no
            // projected chain to carry; the typed policy source still names the
            // terminal cause. 599 is the established internal
            // projection-failure code, never a client-visible status.
            record_v3_provider_terminal_request_row(
                state,
                entry_protocol,
                path,
                request_id,
                599,
                &[],
                Some(&fault.policy_failure),
                &routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                None,
                false,
            );
            return Err(Box::new(provider_terminal_response(
                state,
                front_connection_identity,
                routecodex_v3_error::V3ProviderTerminalDisposition::NoResponse,
                requested_stream,
                terminal_evidence,
            )));
        }
    };
    Ok(projected)
}

#[cfg(test)]
#[path = "../tests/health_meta.rs"]
mod tests;
