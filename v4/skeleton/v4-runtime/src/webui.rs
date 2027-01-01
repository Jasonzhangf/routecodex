//! Flat table-driven V4 WebUI static asset registry and read-only observability API.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use v4_config::ConfigManifest;
use v4_router::HealthStore;

use crate::driver::AppState;
use crate::event_ring::{EventRing, RecentEvent, DEFAULT_EVENT_RING_CAPACITY};
use crate::slot_store::SlotStore;

const STATIC_INDEX_HTML: &str = include_str!("../../../webui/index.html");
const STATIC_TOKENS_CSS: &str = include_str!("../../../webui/tokens.css");
const STATIC_APP_CSS: &str = include_str!("../../../webui/app.css");
const STATIC_APP_JS: &str = include_str!("../../../webui/app.js");

type StaticAssetRow = (&'static str, &'static str, &'static str);

/// Single source of truth for browser-served V4 WebUI assets (no `ServeDir`, no wildcard).
// @table:protocols id=v4.protocols.webui_static_assets object=ServerSupervisor
pub const WEBUI_STATIC_ASSETS: &[StaticAssetRow] = &[
    ("/_routecodex/ui/", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/_routecodex/ui/index.html", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/_routecodex/ui/tokens.css", STATIC_TOKENS_CSS, "text/css; charset=utf-8"),
    ("/_routecodex/ui/app.css", STATIC_APP_CSS, "text/css; charset=utf-8"),
    ("/_routecodex/ui/app.js", STATIC_APP_JS, "text/javascript; charset=utf-8"),
];

const STANDALONE_ROOT_ASSETS: &[StaticAssetRow] = &[
    ("/", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/index.html", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/tokens.css", STATIC_TOKENS_CSS, "text/css; charset=utf-8"),
    ("/app.css", STATIC_APP_CSS, "text/css; charset=utf-8"),
    ("/app.js", STATIC_APP_JS, "text/javascript; charset=utf-8"),
];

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

fn provider_health_map(health: &HealthStore) -> BTreeMap<String, String> {
    health
        .snapshot()
        .into_iter()
        .map(|(name, st)| (name, format!("{st:?}")))
        .collect()
}

fn in_flight_map(manifest: &ConfigManifest, slots: &SlotStore) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for p in manifest.providers() {
        let count = slots.active_count(p.id(), p.concurrency().stale_lease_ms());
        out.insert(p.id().as_str().to_owned(), count);
    }
    out
}

fn build_overview_json(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
    events: &[RecentEvent],
    uptime_secs: u64,
    generation: u64,
    supervisor_pid: u32,
    mode: &str,
) -> Value {
    let hmap = provider_health_map(health);
    let mut health_counts: BTreeMap<String, usize> = BTreeMap::new();
    for p in manifest.providers() {
        let label = hmap
            .get(p.id().as_str())
            .cloned()
            .unwrap_or_else(|| "Healthy".to_owned());
        *health_counts.entry(label).or_insert(0) += 1;
    }

    let mut status_counts: BTreeMap<String, usize> = BTreeMap::new();
    for ev in events {
        if ev.status > 0 {
            *status_counts.entry(ev.status.to_string()).or_insert(0) += 1;
        }
    }

    let inflight = in_flight_map(manifest, slots);
    let total_in_flight: usize = inflight.values().sum();
    let servers: Vec<Value> = manifest
        .servers()
        .iter()
        .map(|s| {
            let endpoints: Vec<&str> = s.endpoints().iter().map(|e| e.as_str()).collect();
            json!({
                "id": s.id().as_str(),
                "bind": s.bind(),
                "port": s.port(),
                "enabled": s.enabled(),
                "endpoints": endpoints,
            })
        })
        .collect();

    json!({
        "mode": mode,
        "generation": generation,
        "supervisor_pid": supervisor_pid,
        "uptime_secs": uptime_secs,
        "provider_count": manifest.provider_count(),
        "total_in_flight": total_in_flight,
        "recent_event_count": events.len(),
        "health_counts": health_counts,
        "status_counts": status_counts,
        "servers": servers,
    })
}

/// Build secret-free provider observability payload (never includes keys/env/file paths/headers).
pub fn build_providers_json(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
) -> Value {
    let hmap = provider_health_map(health);
    let inflight = in_flight_map(manifest, slots);
    let providers: Vec<Value> = manifest
        .providers()
        .iter()
        .map(|p| {
            let pid = p.id().as_str();
            let auth_aliases: Vec<&str> = p.auth_entries().iter().map(|e| e.alias()).collect();
            let conc = p.concurrency();
            let rot = p.account_rotation().map(|r| {
                json!({
                    "member_count": r.members().len(),
                    "period_ms": r.period_ms(),
                    "active_size": r.active_size(),
                })
            });
            let mut turn_limits = Map::new();
            for (model, limit) in p.model_turn_limits() {
                turn_limits.insert(model.clone(), json!(limit));
            }
            json!({
                "id": pid,
                "protocol": p.protocol().as_str(),
                "health": hmap.get(pid).cloned().unwrap_or_else(|| "Healthy".to_owned()),
                "in_flight": inflight.get(pid).copied().unwrap_or(0),
                "models": p.models(),
                "auth_entry_count": auth_aliases.len(),
                "auth_aliases": auth_aliases,
                "compat_profile": p.compat_profile(),
                "timeout_ms": p.timeout_ms(),
                "sse_first_frame_timeout_ms": p.sse_first_frame_timeout_ms(),
                "concurrency": {
                    "max_in_flight": conc.max_in_flight(),
                    "acquire_timeout_ms": conc.acquire_timeout_ms(),
                    "stale_lease_ms": conc.stale_lease_ms(),
                    "wait_until_slot": conc.wait_until_slot(),
                    "backoff_ladder_ms": conc.backoff_ladder_ms(),
                },
                "account_rotation": rot,
                "model_turn_limits": Value::Object(turn_limits),
            })
        })
        .collect();
    json!({ "providers": providers })
}

pub fn build_routes_json(manifest: &ConfigManifest) -> Value {
    let servers: Vec<Value> = manifest
        .servers()
        .iter()
        .map(|srv| {
            let pools: Vec<Value> = srv
                .pool_names()
                .into_iter()
                .map(|pool_name| {
                    let tiers: Vec<Value> = srv
                        .pool_tiers(pool_name)
                        .unwrap_or(&[])
                        .iter()
                        .map(|tier| {
                            let members: Vec<Value> = tier
                                .iter()
                                .map(|m| {
                                    json!({
                                        "provider": m.provider_id().as_str(),
                                        "model": m.model(),
                                        "interface": m.interface(),
                                        "weight": m.weight(),
                                    })
                                })
                                .collect();
                            Value::Array(members)
                        })
                        .collect();
                    json!({
                        "name": pool_name,
                        "selection": format!("{:?}", srv.pool_selection(pool_name)),
                        "tiers": tiers,
                    })
                })
                .collect();
            let endpoints: Vec<&str> = srv.endpoints().iter().map(|e| e.as_str()).collect();
            json!({
                "id": srv.id().as_str(),
                "bind": srv.bind(),
                "port": srv.port(),
                "enabled": srv.enabled(),
                "endpoints": endpoints,
                "expose_models": srv.expose_models(),
                "turn_route_split": srv.turn_route_split(),
                "pools": pools,
            })
        })
        .collect();
    json!({ "servers": servers })
}

fn build_requests_json(events: &[RecentEvent]) -> Value {
    let items: Vec<Value> = events.iter().map(RecentEvent::to_json).collect();
    json!({ "events": items })
}

async fn api_overview(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let events = state.event_ring.snapshot_newest_first();
    Json(build_overview_json(
        &state.manifest,
        &state.health_store,
        &state.slot_store,
        &events,
        state.event_ring.uptime_secs(),
        state.generation,
        state.supervisor_pid,
        "live",
    ))
}

async fn api_providers(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_providers_json(
        &state.manifest,
        &state.health_store,
        &state.slot_store,
    ))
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

fn parse_optional_json(bytes: &Bytes) -> Result<Option<Value>, (StatusCode, Value)> {
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(None);
    }
    serde_json::from_slice::<Value>(bytes).map(Some).map_err(|err| {
        (
            StatusCode::BAD_REQUEST,
            json!({
                "ok": false,
                "error": "INVALID_JSON",
                "message": format!("failed to parse JSON body: {err}"),
            }),
        )
    })
}

async fn api_provider_detail(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> impl IntoResponse {
    let (status, payload) = crate::provider_ops::get_provider_detail(
        &state.manifest,
        &state.health_store,
        &state.slot_store,
        state.config_path.as_deref(),
        &id,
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
        &state.health_store,
        &state.slot_store,
        state.config_path.as_deref(),
        &id,
        &parsed,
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
    let (status, payload) =
        crate::provider_ops::probe_provider(&state.manifest, &id, parsed.as_ref()).await;
    (status, Json(payload))
}

/// Mount WebUI static assets and `/_routecodex/api/*` handlers onto the main router.
pub fn attach_webui_routes(router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
    let with_assets = register_assets(router, WEBUI_STATIC_ASSETS);
    with_assets
        .route("/_routecodex/ui", get(|| async { Redirect::temporary("/_routecodex/ui/") }))
        .route("/_routecodex/api/overview", get(api_overview))
        .route("/_routecodex/api/providers", get(api_providers))
        .route(
            "/_routecodex/api/providers/:id",
            get(api_provider_detail).put(api_provider_save),
        )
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
    let Some(dir) = state_dir else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(dir.join("server.log")) else {
        return Vec::new();
    };
    let mut parsed = Vec::new();
    for line in raw.lines().rev() {
        if parsed.len() >= DEFAULT_EVENT_RING_CAPACITY {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if v.get("target_provider").and_then(Value::as_str).is_none() {
            continue;
        }
        parsed.push(RecentEvent {
            ts: v.get("ts").and_then(Value::as_u64).unwrap_or(0),
            event: v.get("event").and_then(Value::as_str).unwrap_or("").to_owned(),
            req_seq: v.get("req_seq").and_then(Value::as_u64).unwrap_or(0),
            server_id: v.get("server_id").and_then(Value::as_str).unwrap_or("").to_owned(),
            port: v.get("port").and_then(Value::as_u64).unwrap_or(0) as u16,
            entry_protocol: v.get("entry_protocol").and_then(Value::as_str).unwrap_or("").to_owned(),
            route_pool: v.get("route_pool").and_then(Value::as_str).unwrap_or("").to_owned(),
            endpoint: v.get("endpoint").and_then(Value::as_str).unwrap_or("").to_owned(),
            project: v.get("project").and_then(Value::as_str).map(str::to_owned),
            target_provider: v.get("target_provider").and_then(Value::as_str).unwrap_or("").to_owned(),
            target_model: v.get("target_model").and_then(Value::as_str).unwrap_or("").to_owned(),
            key_alias: v.get("key_alias").and_then(Value::as_str).unwrap_or("").to_owned(),
            stream: v.get("stream").and_then(Value::as_bool).unwrap_or(false),
            status: v.get("status").and_then(Value::as_u64).unwrap_or(0) as u16,
            latency_ms: v.get("latency_ms").and_then(Value::as_u64).unwrap_or(0),
            finish_reason: v.get("finish_reason").and_then(Value::as_str).map(str::to_owned),
            usage_in: v.get("usage_in").and_then(Value::as_u64),
            usage_out: v.get("usage_out").and_then(Value::as_u64),
            usage_cached: v.get("usage_cached").and_then(Value::as_u64),
            usage_total: v.get("usage_total").and_then(Value::as_u64),
            error_hint: v.get("error_hint").and_then(Value::as_str).map(str::to_owned),
        });
    }
    parsed
}

async fn request_upstream_json(
    upstream: &str,
    method: &str,
    api_path: &str,
    body: Option<&Value>,
    timeout: Duration,
) -> Result<(StatusCode, Value), String> {
    let trimmed = upstream.trim().trim_end_matches('/');
    let host_port = trimmed
        .strip_prefix("http://")
        .ok_or_else(|| "upstream URL must start with http://".to_owned())?;
    let mut stream = tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(host_port))
        .await
        .map_err(|_| "upstream connect timed out".to_owned())?
        .map_err(|err| format!("upstream connect failed: {err}"))?;
    let payload = body.map(Value::to_string);
    let req = match payload.as_deref() {
        Some(json_str) => format!(
            "{method} {api_path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_str}",
            json_str.len()
        ),
        None => format!(
            "{method} {api_path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"
        ),
    };
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|err| format!("upstream write failed: {err}"))?;
    let mut buf = Vec::new();
    tokio::time::timeout(timeout, stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "upstream read timed out".to_owned())?
        .map_err(|err| format!("upstream read failed: {err}"))?;
    let text = String::from_utf8(buf).map_err(|err| format!("upstream utf8 error: {err}"))?;
    let (head, resp_body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed upstream HTTP response".to_owned())?;
    let status_code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|tok| tok.parse::<u16>().ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .ok_or_else(|| "invalid upstream HTTP status line".to_owned())?;
    let json = serde_json::from_str::<Value>(resp_body)
        .map_err(|err| format!("invalid upstream JSON body: {err}"))?;
    Ok((status_code, json))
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
            Json(json!({
                "ok": false,
                "error": "UPSTREAM_UNREACHABLE",
                "message": err,
            })),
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
        &state.manifest,
        &state.health,
        &state.slots,
        Some(&state.config_path),
        &id,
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
        return forward_or_bad_gateway(
            upstream,
            "PUT",
            &path,
            Some(&parsed),
            Duration::from_secs(10),
        )
        .await;
    }
    let (status, payload) = crate::provider_ops::save_provider_toml(
        &state.health,
        &state.slots,
        Some(&state.config_path),
        &id,
        &parsed,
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
        return forward_or_bad_gateway(
            upstream,
            "POST",
            &path,
            parsed.as_ref(),
            Duration::from_secs(20),
        )
        .await;
    }
    let (status, payload) =
        crate::provider_ops::probe_provider(&state.manifest, &id, parsed.as_ref()).await;
    (status, Json(payload))
}

/// Run a standalone V4 WebUI server (e.g. `127.0.0.1:8777`).
pub async fn run_standalone_webui(
    bind: &str,
    config_path: &Path,
    upstream: Option<String>,
    state_dir: Option<PathBuf>,
) -> Result<(), String> {
    let manifest = v4_config::load_config_manifest(config_path).map_err(|e| e.to_string())?;
    let resolved_config = config_path
        .canonicalize()
        .unwrap_or_else(|_| config_path.to_path_buf());
    let state = Arc::new(StandaloneState {
        manifest: Arc::new(manifest),
        health: Arc::new(HealthStore::new()),
        slots: Arc::new(SlotStore::new()),
        events: Arc::new(EventRing::default()),
        upstream,
        state_dir,
        config_path: resolved_config,
    });
    let base = register_assets(Router::new(), STANDALONE_ROOT_ASSETS);
    let app = register_assets(base, WEBUI_STATIC_ASSETS)
        .route("/_routecodex/api/overview", get({
            let s = state.clone();
            move || standalone_api(s, "/_routecodex/api/overview", |st| {
                let events = load_events_from_log(st.state_dir.as_deref());
                build_overview_json(&st.manifest, &st.health, &st.slots, &events, st.events.uptime_secs(), 0, std::process::id(), "standalone-fallback")
            })
        }))
        .route("/_routecodex/api/providers", get({
            let s = state.clone();
            move || standalone_api(s, "/_routecodex/api/providers", |st| {
                build_providers_json(&st.manifest, &st.health, &st.slots)
            })
        }))
        .route(
            "/_routecodex/api/providers/:id",
            get(standalone_provider_detail).put(standalone_provider_save),
        )
        .route(
            "/_routecodex/api/providers/:id/test",
            post(standalone_provider_test),
        )
        .route("/_routecodex/api/routes", get({
            let s = state.clone();
            move || standalone_api(s, "/_routecodex/api/routes", |st| build_routes_json(&st.manifest))
        }))
        .route("/_routecodex/api/requests", get({
            let s = state.clone();
            move || standalone_api(s, "/_routecodex/api/requests", |st| {
                build_requests_json(&load_events_from_log(st.state_dir.as_deref()))
            })
        }))
        .route("/_routecodex/api/ontology", get(|| async { Json(v4_ontology::registry::inspect_ontology_json()) }))
        .with_state(state);

    let listener = TcpListener::bind(bind)
        .await
        .map_err(|err| format!("WEBUI_BIND_FAILED `{bind}`: {err}"))?;
    eprintln!("rccv4 webui listening on http://{bind}/");
    axum::serve(listener, app)
        .await
        .map_err(|err| format!("WEBUI_SERVE_FAILED: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pipeline_runtime::ontology::CompositeChip;
    use v4_config::{v4_config_publish_circuit, ConfigRawSource, V4ConfigPublishColdPolicy};

    fn sample_manifest() -> ConfigManifest {
        let toml = r#"
version = 2
[providers.alpha]
protocol = "openai-chat"
base_url = "https://example.invalid/v1"
models = ["m1"]
sse_first_frame_timeout_ms = 9000
[providers.alpha.concurrency]
max_in_flight = 4
[providers.alpha.auth]
type = "api_key"
[[providers.alpha.auth.entries]]
alias = "primary"
api_key = "sk-super-secret-do-not-leak"
[servers.s1]
enabled = true
bind = "127.0.0.1"
port = 15555
endpoints = ["openai-chat"]
expose_models = ["m1"]
[servers.s1.routes.default]
tiers = [[{ provider = "alpha", model = "m1" }]]
"#;
        v4_config_publish_circuit()
            .run(
                &V4ConfigPublishColdPolicy::canonical(),
                ConfigRawSource::new(toml.to_owned()),
            )
            .expect("circuit ok")
            .expect("manifest valid")
    }

    #[test]
    fn static_asset_table_covers_all_ui_files_and_api_redacts_secrets() {
        let paths: Vec<&str> = WEBUI_STATIC_ASSETS.iter().map(|r| r.0).collect();
        for required in [
            "/_routecodex/ui/",
            "/_routecodex/ui/index.html",
            "/_routecodex/ui/tokens.css",
            "/_routecodex/ui/app.css",
            "/_routecodex/ui/app.js",
        ] {
            assert!(paths.contains(&required), "missing {required}");
        }
        for &(_, body, _) in WEBUI_STATIC_ASSETS {
            assert!(!body.is_empty());
        }

        let manifest = sample_manifest();
        let health = HealthStore::new();
        let slots = SlotStore::new();
        let providers = build_providers_json(&manifest, &health, &slots);
        let serialized = providers.to_string();
        assert!(!serialized.contains("sk-super-secret"), "secret leaked!");
        assert_eq!(providers["providers"][0]["auth_entry_count"], 1);
        assert_eq!(providers["providers"][0]["auth_aliases"][0], "primary");
        assert_eq!(providers["providers"][0]["concurrency"]["max_in_flight"], 4);

        let routes = build_routes_json(&manifest);
        assert_eq!(routes["servers"][0]["port"], 15555);
        let overview = build_overview_json(&manifest, &health, &slots, &[], 5, 8, 99, "live");
        assert_eq!(overview["generation"], 8);
        assert_eq!(overview["provider_count"], 1);
    }
}
