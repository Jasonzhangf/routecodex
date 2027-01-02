//! Thin Axum shell for V4 WebUI static asset routes and observability/provider APIs.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

#[path = "webui_views.rs"]
mod webui_views;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use v4_config::ConfigManifest;
use v4_router::HealthStore;

use crate::driver::AppState;
use crate::event_ring::{EventRing, RecentEvent, DEFAULT_EVENT_RING_CAPACITY};
use crate::slot_store::SlotStore;

pub use webui_views::{build_providers_json, build_routes_json, WEBUI_STATIC_ASSETS};
use webui_views::{
    build_overview_from_meta, build_requests_json, format_upstream_http_request,
    parse_events_from_log_text, parse_optional_json, parse_upstream_http_response, OverviewMeta,
    StaticAssetRow, STANDALONE_ROOT_ASSETS,
};

fn serve_static(body: &'static str, content_type: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn register_assets<S: Clone + Send + Sync + 'static>(
    mut router: Router<S>,
    table: &'static [StaticAssetRow],
) -> Router<S> {
    for &(path, body, content_type) in table {
        router = router.route(path, get(move || async move { serve_static(body, content_type) }));
    }
    router
}

async fn api_overview(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let events = state.event_ring.snapshot_newest_first();
    let meta = OverviewMeta {
        uptime_secs: state.event_ring.uptime_secs(),
        generation: state.generation,
        supervisor_pid: state.supervisor_pid,
        mode: "live",
    };
    Json(build_overview_from_meta(&state.manifest, &state.health_store, &state.slot_store, &events, meta))
}

async fn api_providers(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_providers_json(&state.manifest, &state.health_store, &state.slot_store))
}

async fn api_routes(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_routes_json(&state.manifest))
}

async fn api_requests(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_requests_json(&state.event_ring.snapshot_newest_first()))
}

async fn api_ontology() -> impl IntoResponse {
    Json(v4_ontology::registry::inspect_ontology_json())
}

async fn api_provider_detail(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let (status, payload) = crate::provider_ops::get_provider_detail(
        &state.manifest, &state.health_store, &state.slot_store, state.config_path.as_deref(), &id,
    );
    (status, Json(payload))
}

async fn api_provider_save(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    let parsed = match parse_optional_json(&body) {
        Ok(Some(v)) => v,
        Ok(None) => json!({}),
        Err((st, err)) => return (st, Json(err)),
    };
    let (status, payload) = crate::provider_ops::save_provider_toml(
        &state.health_store, &state.slot_store, state.config_path.as_deref(), &id, &parsed,
    );
    (status, Json(payload))
}

async fn api_provider_test(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    let parsed = match parse_optional_json(&body) {
        Ok(v) => v,
        Err((st, err)) => return (st, Json(err)),
    };
    let (status, payload) = crate::provider_ops::probe_provider(&state.manifest, &id, parsed.as_ref()).await;
    (status, Json(payload))
}

/// Mount WebUI static assets and `/_routecodex/api/*` handlers onto the main router.
pub fn attach_webui_routes(router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    register_assets(router, WEBUI_STATIC_ASSETS)
        .route("/_routecodex/ui", get(|| async { Redirect::temporary("/_routecodex/ui/") }))
        .route("/_routecodex/api/overview", get(api_overview))
        .route("/_routecodex/api/providers", get(api_providers))
        .route("/_routecodex/api/providers/:id", get(api_provider_detail).put(api_provider_save))
        .route("/_routecodex/api/providers/:id/test", post(api_provider_test))
        .route("/_routecodex/api/routes", get(api_routes))
        .route("/_routecodex/api/requests", get(api_requests))
        .route("/_routecodex/api/ontology", get(api_ontology))
}

struct StandaloneState {
    manifest: Arc<ConfigManifest>,
    health: Arc<HealthStore>,
    slots: Arc<SlotStore>,
    events: Arc<EventRing>,
    upstream: Option<String>,
    state_dir: Option<PathBuf>,
    config_path: PathBuf,
}

fn load_events_from_log(state_dir: Option<&Path>) -> Vec<RecentEvent> {
    let Some(dir) = state_dir else { return Vec::new() };
    let Ok(raw) = std::fs::read_to_string(dir.join("server.log")) else { return Vec::new() };
    parse_events_from_log_text(&raw, DEFAULT_EVENT_RING_CAPACITY)
}

async fn request_upstream_json(
    upstream: &str,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(StatusCode, Value), String> {
    let host_port = upstream
        .trim()
        .trim_end_matches('/')
        .strip_prefix("http://")
        .ok_or_else(|| "upstream URL must start with http://".to_owned())?;
    let mut stream = tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(host_port))
        .await
        .map_err(|_| "upstream connect timed out".to_owned())?
        .map_err(|err| format!("upstream connect failed: {err}"))?;
    let req = format_upstream_http_request(method, api_path, host_port, body);
    stream.write_all(req.as_bytes()).await.map_err(|err| format!("upstream write failed: {err}"))?;
    let mut buf = Vec::new();
    tokio::time::timeout(timeout, stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "upstream read timed out".to_owned())?
        .map_err(|err| format!("upstream read failed: {err}"))?;
    let text = String::from_utf8(buf).map_err(|err| format!("upstream utf8 error: {err}"))?;
    parse_upstream_http_response(&text)
}

async fn standalone_api(
    state: Arc<StandaloneState>,
    api_path: &'static str,
    fallback: impl FnOnce(&StandaloneState) -> Value,
) -> Json<Value> {
    if let Some(upstream) = state.upstream.as_deref() {
        if let Ok((StatusCode::OK, live)) =
            request_upstream_json(upstream, "GET", api_path, None, Duration::from_secs(3)).await
        {
            return Json(live);
        }
    }
    Json(fallback(&state))
}

async fn forward_or_bad_gateway(
    upstream: &str,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> (StatusCode, Json<Value>) {
    match request_upstream_json(upstream, method, api_path, body, timeout).await {
        Ok((status, payload)) => (status, Json(payload)),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({ "ok": false, "error": "UPSTREAM_UNREACHABLE", "message": err })),
        ),
    }
}

async fn standalone_provider_detail(
    State(state): State<Arc<StandaloneState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    if let Some(upstream) = state.upstream.as_deref() {
        let path = format!("/_routecodex/api/providers/{id}");
        return forward_or_bad_gateway(upstream, "GET", &path, None, Duration::from_secs(3)).await;
    }
    let (status, payload) = crate::provider_ops::get_provider_detail(
        &state.manifest, &state.health, &state.slots, Some(&state.config_path), &id,
    );
    (status, Json(payload))
}

async fn standalone_provider_save(
    State(state): State<Arc<StandaloneState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    let parsed = match parse_optional_json(&body) {
        Ok(Some(v)) => v,
        Ok(None) => json!({}),
        Err((st, err)) => return (st, Json(err)),
    };
    if let Some(upstream) = state.upstream.as_deref() {
        let path = format!("/_routecodex/api/providers/{id}");
        return forward_or_bad_gateway(upstream, "PUT", &path, Some(&parsed), Duration::from_secs(10)).await;
    }
    let (status, payload) = crate::provider_ops::save_provider_toml(
        &state.health, &state.slots, Some(&state.config_path), &id, &parsed,
    );
    (status, Json(payload))
}

async fn standalone_provider_test(
    State(state): State<Arc<StandaloneState>>,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> impl IntoResponse {
    let parsed = match parse_optional_json(&body) {
        Ok(v) => v,
        Err((st, err)) => return (st, Json(err)),
    };
    if let Some(upstream) = state.upstream.as_deref() {
        let path = format!("/_routecodex/api/providers/{id}/test");
        return forward_or_bad_gateway(upstream, "POST", &path, parsed.as_ref(), Duration::from_secs(20)).await;
    }
    let (status, payload) = crate::provider_ops::probe_provider(&state.manifest, &id, parsed.as_ref()).await;
    (status, Json(payload))
}

async fn standalone_overview(State(state): State<Arc<StandaloneState>>) -> Json<Value> {
    standalone_api(state, "/_routecodex/api/overview", |st| {
        let events = load_events_from_log(st.state_dir.as_deref());
        let meta = OverviewMeta { uptime_secs: st.events.uptime_secs(), generation: 0, supervisor_pid: std::process::id(), mode: "standalone-fallback" };
        build_overview_from_meta(&st.manifest, &st.health, &st.slots, &events, meta)
    })
    .await
}

async fn standalone_providers(State(state): State<Arc<StandaloneState>>) -> Json<Value> {
    standalone_api(state, "/_routecodex/api/providers", |st| {
        build_providers_json(&st.manifest, &st.health, &st.slots)
    })
    .await
}

async fn standalone_routes(State(state): State<Arc<StandaloneState>>) -> Json<Value> {
    standalone_api(state, "/_routecodex/api/routes", |st| build_routes_json(&st.manifest)).await
}

async fn standalone_requests(State(state): State<Arc<StandaloneState>>) -> Json<Value> {
    standalone_api(state, "/_routecodex/api/requests", |st| {
        build_requests_json(&load_events_from_log(st.state_dir.as_deref()))
    })
    .await
}

fn build_standalone_router(state: Arc<StandaloneState>) -> Router {
    let base = register_assets(Router::new(), STANDALONE_ROOT_ASSETS);
    register_assets(base, WEBUI_STATIC_ASSETS)
        .route("/_routecodex/api/overview", get(standalone_overview))
        .route("/_routecodex/api/providers", get(standalone_providers))
        .route("/_routecodex/api/providers/:id", get(standalone_provider_detail).put(standalone_provider_save))
        .route("/_routecodex/api/providers/:id/test", post(standalone_provider_test))
        .route("/_routecodex/api/routes", get(standalone_routes))
        .route("/_routecodex/api/requests", get(standalone_requests))
        .route("/_routecodex/api/ontology", get(api_ontology))
        .with_state(state)
}

/// Run a standalone V4 WebUI server (e.g. `127.0.0.1:8777` or `0.0.0.0:8777`).
pub async fn run_standalone_webui(
    bind: &str,
    config_path: &Path,
    upstream: Option<String>,
    state_dir: Option<PathBuf>,
) -> Result<(), String> {
    let manifest = v4_config::load_config_manifest(config_path).map_err(|e| e.to_string())?;
    let resolved_config = config_path.canonicalize().unwrap_or_else(|_| config_path.to_path_buf());
    let state = Arc::new(StandaloneState {
        manifest: Arc::new(manifest),
        health: Arc::new(HealthStore::new()),
        slots: Arc::new(SlotStore::new()),
        events: Arc::new(EventRing::default()),
        upstream,
        state_dir,
        config_path: resolved_config,
    });
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|err| format!("WEBUI_BIND_FAILED `{bind}`: {err}"))?;
    eprintln!("rccv4 webui listening on http://{bind}/");
    axum::serve(listener, build_standalone_router(state))
        .await
        .map_err(|err| format!("WEBUI_SERVE_FAILED: {err}"))
}

#[cfg(test)]
#[path = "webui_tests.rs"]
mod webui_tests;
