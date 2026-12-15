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

fn default_interface_id() -> String {
    "default".to_string()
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

/// feature_id: v3.server_internal_observability_projection
/// GET /_routecodex/health/cooldown-pool — returns current cooldown entries for this listener.
pub(crate) async fn cooldown_pool(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
) -> Response {
    if let Some(response) = loopback_guard(&state, "/_routecodex/health/cooldown-pool", remote) {
        return response;
    }
    let now_ms = now_ms();
    let store = state.provider_health.store();
    let entries = store.cooldown_entries(now_ms);
    Json(serde_json::json!({
        "port": state.server.port,
        "server_id": state.server.id,
        "now_ms": now_ms,
        "entries": entries,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct RemoveCooldownRequest {
    pub provider_id: String,
    #[serde(default = "default_interface_id")]
    pub interface_id: String,
    #[serde(default)]
    pub auth_alias: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    pub kind: String,
}

/// POST /_routecodex/health/cooldown-pool — explicit operator action.
pub(crate) async fn remove_cooldown(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Json(request): Json<RemoveCooldownRequest>,
) -> Response {
    if let Some(response) = loopback_guard(&state, "/_routecodex/health/cooldown-pool", remote) {
        return response;
    }
    let parsed_kind = routecodex_v3_runtime::V3CooldownEntryKind::parse(request.kind.as_str());
    let release_ctx = routecodex_v3_runtime::V3CooldownOpContext {
        kind: parsed_kind,
        has_auth_alias: request.auth_alias.is_some(),
        has_model_id: request.model_id.is_some(),
        duration_ms: None,
    };
    let release_state = match parsed_kind {
        Some(routecodex_v3_runtime::V3CooldownEntryKind::Session) => {
            routecodex_v3_runtime::V3CooldownLifecycleState::SessionCooldown
        }
        Some(routecodex_v3_runtime::V3CooldownEntryKind::AuthKey) => {
            routecodex_v3_runtime::V3CooldownLifecycleState::AuthKeyCooldown
        }
        Some(routecodex_v3_runtime::V3CooldownEntryKind::Probe) | None => {
            routecodex_v3_runtime::V3CooldownLifecycleState::Blocked
        }
    };
    if request.provider_id.trim().is_empty()
        || routecodex_v3_runtime::evaluate_cooldown_transition(
            release_state,
            routecodex_v3_runtime::V3CooldownOp::Release,
            &release_ctx,
        )
        .is_err()
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid cooldown removal request" })),
        )
            .into_response();
    }
    let removed = match state
        .provider_health
        .store()
        .remove_cooldown_entry_for_interface(
            request.provider_id.trim(),
            request.interface_id.trim(),
            request.auth_alias.as_deref(),
            request.model_id.as_deref(),
            &request.kind,
        ) {
        Ok(removed) => removed,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    };
    Json(serde_json::json!({
        "ok": true,
        "removed": removed,
        "provider_id": request.provider_id,
        "interface_id": request.interface_id,
        "auth_alias": request.auth_alias,
        "model_id": request.model_id,
        "kind": request.kind,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct AddCooldownRequest {
    pub provider_id: String,
    #[serde(default = "default_interface_id")]
    pub interface_id: String,
    #[serde(default)]
    pub auth_alias: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    pub kind: String,
    pub duration_ms: u64,
}

/// POST /_routecodex/health/cooldown-pool/add — manual operator cooldown.
///
/// The store owns both the accepted `kind` set (`auth_key` | `probe`) and the
/// `1..=V3_COOLDOWN_MANUAL_MAX_MS` duration bound, so this handler does not
/// restate either. An `InvalidManualCooldown` from the store is the operator's
/// mistake and becomes `400`; every other store error stays `500`.
///
/// `auth_key` cools the whole provider+auth scope, so the applied model scope is
/// `None` and is reported as such rather than echoing the requested model.
pub(crate) async fn add_cooldown(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Json(request): Json<AddCooldownRequest>,
) -> Response {
    if let Some(response) = loopback_guard(&state, "/_routecodex/health/cooldown-pool/add", remote)
    {
        return response;
    }
    let provider_id = request.provider_id.trim().to_string();
    let until_ms = match state
        .provider_health
        .store()
        .add_cooldown_entry_for_interface(
            routecodex_v3_runtime::V3ProviderIdentityRef::new(
                &provider_id,
                request.auth_alias.as_deref(),
                request.model_id.as_deref(),
            ),
            request.interface_id.trim(),
            &request.kind,
            request.duration_ms,
            now_ms(),
        ) {
        Ok(until_ms) => until_ms,
        Err(error) if error.is_invalid_manual_cooldown() => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    };
    let applied_model_id = (request.kind != "auth_key")
        .then(|| request.model_id.clone())
        .flatten();
    Json(serde_json::json!({
        "ok": true,
        "applied": request.kind,
        "provider_id": provider_id,
        "interface_id": request.interface_id,
        "auth_alias": request.auth_alias,
        "model_id": applied_model_id,
        "until_ms": until_ms,
    }))
    .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ProbeCooldownRequest {
    pub provider_id: String,
    #[serde(default = "default_interface_id")]
    pub interface_id: String,
    #[serde(default)]
    pub auth_alias: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    /// Explicit consent to one potentially billable upstream diagnostic.
    #[serde(default)]
    pub allow_paid_diagnostic: bool,
}

/// POST /_routecodex/health/cooldown-pool/probe — make a business trial due.
///
/// This advances the trial cadence without changing the cooldown minimum.
/// The next eligible business request owns the trial. The action sends no
/// upstream request. `scheduled=false` means no trial cadence was changed.
/// `allow_paid_diagnostic=true` instead executes one observation-only provider
/// request, which may be billed, and leaves the trial cadence unchanged.
pub(crate) async fn probe_cooldown(
    State(state): State<Arc<V3ListenerState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Json(request): Json<ProbeCooldownRequest>,
) -> Response {
    if let Some(response) =
        loopback_guard(&state, "/_routecodex/health/cooldown-pool/probe", remote)
    {
        return response;
    }
    let provider_id = request.provider_id.trim().to_string();
    if provider_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid cooldown probe request" })),
        )
            .into_response();
    }
    if request.allow_paid_diagnostic {
        let auth_alias = request
            .auth_alias
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        let model_id = request
            .model_id
            .as_deref()
            .filter(|value| !value.trim().is_empty());
        let diag_ctx = routecodex_v3_runtime::V3CooldownOpContext {
            kind: Some(routecodex_v3_runtime::V3CooldownEntryKind::Probe),
            has_auth_alias: auth_alias.is_some(),
            has_model_id: model_id.is_some(),
            duration_ms: None,
        };
        if let Err(reason) = routecodex_v3_runtime::evaluate_cooldown_transition(
            routecodex_v3_runtime::V3CooldownLifecycleState::Blocked,
            routecodex_v3_runtime::V3CooldownOp::PaidDiagnostic,
            &diag_ctx,
        ) {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": reason,
                })),
            )
                .into_response();
        }
        let (Some(auth_alias), Some(model_id)) = (auth_alias, model_id) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "paid diagnostic requires auth_alias and model_id",
                })),
            )
                .into_response();
        };
        return match state
            .provider_health
            .runtime_health()
            .diagnose_provider_once(
                &state.manifest,
                &provider_id,
                request.interface_id.trim(),
                auth_alias,
                model_id,
            )
            .await
        {
            Ok(outcome) => Json(serde_json::json!({
                "ok": true,
                "scheduled": false,
                "diagnostic": outcome,
                "provider_id": provider_id,
                "interface_id": request.interface_id,
                "auth_alias": request.auth_alias,
                "model_id": request.model_id,
            }))
            .into_response(),
            Err(error) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": error })),
            )
                .into_response(),
        };
    }
    let scheduled = match state
        .provider_health
        .store()
        .trigger_probe_now_for_interface(
            &provider_id,
            request.interface_id.trim(),
            request.auth_alias.as_deref(),
            request.model_id.as_deref(),
            now_ms(),
        ) {
        Ok(scheduled) => scheduled,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": error.to_string() })),
            )
                .into_response()
        }
    };
    Json(serde_json::json!({
        "ok": true,
        "scheduled": scheduled,
        "provider_id": provider_id,
        "interface_id": request.interface_id,
        "auth_alias": request.auth_alias,
        "model_id": request.model_id,
    }))
    .into_response()
}
