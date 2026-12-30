// feature_id: v3.webui_request_observability
// Loopback-only listener control endpoints that remain after observability
// moved to per-listener JSONL files. Admin reads files directly.

use crate::V3ListenerState;
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use std::net::SocketAddr;
use std::sync::Arc;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn loopback_guard(
    _state: &V3ListenerState,
    path: &'static str,
    remote: SocketAddr,
) -> Option<Response> {
    if remote.ip().is_loopback() {
        return None;
    }
    Some(
        (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "error": format!("observability endpoint {path} is loopback-only"),
            })),
        )
            .into_response(),
    )
}

/// feature_id: v3.server_internal_observability_projection
/// GET /_routecodex/routing/topology — returns canonical four-layer routing topology.
pub(crate) async fn routing_topology(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(response) = loopback_guard(&state, "/_routecodex/routing/topology", remote) {
        return response;
    }
    let now_ms = now_ms();
    match routecodex_v3_runtime::project_v3_routing_topology_with_active_keys(
        &state.manifest,
        &state.server.id,
        &state.provider_health.runtime_health(),
        state.active_keys.as_deref(),
        now_ms,
    ) {
        Some(projection) => Json(projection).into_response(),
        None => (
            axum::http::StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error": "routing topology unavailable"})),
        )
            .into_response(),
    }
}

/// feature_id: v3.server_internal_observability_projection
/// GET /_routecodex/dagpipe/inspect — returns compiled Ontology, native bind_chips chains, and canonical DAG graphs.
pub(crate) async fn dagpipe_inspect(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(response) = loopback_guard(&state, "/_routecodex/dagpipe/inspect", remote) {
        return response;
    }
    match routecodex_v3_runtime::v3_dagpipe_inspect_report() {
        Ok(report) => Json(report).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}
