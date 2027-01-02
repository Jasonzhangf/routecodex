// @chip:circuit-pure
//! Pure static asset table, observability JSON view builders, and HTTP/log parsers for V4 WebUI.

use std::collections::BTreeMap;

use axum::http::StatusCode;
use pipeline_runtime::operators::{cmp, mux};
use serde_json::{json, Map, Value};
use v4_config::ConfigManifest;
use v4_router::HealthStore;

use crate::event_ring::RecentEvent;
use crate::slot_store::SlotStore;

const STATIC_INDEX_HTML: &str = include_str!("../../../webui/index.html");
const STATIC_TOKENS_CSS: &str = include_str!("../../../webui/tokens.css");
const STATIC_APP_CSS: &str = include_str!("../../../webui/app.css");
const STATIC_APP_JS: &str = include_str!("../../../webui/app.js");
const STATIC_PROVIDER_DRAWER_JS: &str = include_str!("../../../webui/provider_drawer.js");

pub type StaticAssetRow = (&'static str, &'static str, &'static str);

/// Single source of truth for browser-served V4 WebUI assets (no `ServeDir`, no wildcard).
// @table:protocols id=v4.protocols.webui_static_assets object=ServerSupervisor
pub const WEBUI_STATIC_ASSETS: &[StaticAssetRow] = &[
    ("/_routecodex/ui/", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/_routecodex/ui/index.html", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/_routecodex/ui/tokens.css", STATIC_TOKENS_CSS, "text/css; charset=utf-8"),
    ("/_routecodex/ui/app.css", STATIC_APP_CSS, "text/css; charset=utf-8"),
    ("/_routecodex/ui/provider_drawer.js", STATIC_PROVIDER_DRAWER_JS, "text/javascript; charset=utf-8"),
    ("/_routecodex/ui/app.js", STATIC_APP_JS, "text/javascript; charset=utf-8"),
];

pub const STANDALONE_ROOT_ASSETS: &[StaticAssetRow] = &[
    ("/", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/index.html", STATIC_INDEX_HTML, "text/html; charset=utf-8"),
    ("/tokens.css", STATIC_TOKENS_CSS, "text/css; charset=utf-8"),
    ("/app.css", STATIC_APP_CSS, "text/css; charset=utf-8"),
    ("/provider_drawer.js", STATIC_PROVIDER_DRAWER_JS, "text/javascript; charset=utf-8"),
    ("/app.js", STATIC_APP_JS, "text/javascript; charset=utf-8"),
];

fn provider_health_map(health: &HealthStore) -> BTreeMap<String, String> {
    health
        .snapshot()
        .into_iter()
        .map(|(name, st)| (name, format!("{st:?}")))
        .collect()
}

fn in_flight_map(manifest: &ConfigManifest, slots: &SlotStore) -> BTreeMap<String, usize> {
    manifest
        .providers()
        .iter()
        .map(|p| {
            let count = slots.active_count(p.id(), p.concurrency().stale_lease_ms());
            (p.id().as_str().to_owned(), count)
        })
        .collect()
}

fn count_by_key<I: Iterator<Item = String>>(items: I) -> BTreeMap<String, usize> {
    items.fold(BTreeMap::new(), |mut acc, key| {
        *acc.entry(key).or_insert(0) += 1;
        acc
    })
}

fn server_overview_json(srv: &v4_config::CompiledServer) -> Value {
    let endpoints: Vec<&str> = srv.endpoints().iter().map(|e| e.as_str()).collect();
    json!({
        "id": srv.id().as_str(),
        "bind": srv.bind(),
        "port": srv.port(),
        "enabled": srv.enabled(),
        "endpoints": endpoints,
    })
}

pub(crate) struct OverviewMeta<'a> {
    pub uptime_secs: u64,
    pub generation: u64,
    pub supervisor_pid: u32,
    pub mode: &'a str,
}

pub(crate) fn build_overview_from_meta(
    manifest: &ConfigManifest,
    health: &HealthStore,
    slots: &SlotStore,
    events: &[RecentEvent],
    meta: OverviewMeta<'_>,
) -> Value {
    let hmap = provider_health_map(health);
    let health_counts = count_by_key(manifest.providers().iter().map(|p| {
        hmap.get(p.id().as_str())
            .cloned()
            .unwrap_or_else(|| "Healthy".to_owned())
    }));
    let status_counts = count_by_key(
        events
            .iter()
            .filter(|ev| cmp::gt(ev.status, 0))
            .map(|ev| ev.status.to_string()),
    );
    let inflight = in_flight_map(manifest, slots);
    let total_in_flight: usize = inflight.values().sum();
    let servers: Vec<Value> = manifest.servers().iter().map(server_overview_json).collect();

    json!({
        "mode": meta.mode,
        "generation": meta.generation,
        "supervisor_pid": meta.supervisor_pid,
        "uptime_secs": meta.uptime_secs,
        "provider_count": manifest.provider_count(),
        "total_in_flight": total_in_flight,
        "recent_event_count": events.len(),
        "health_counts": health_counts,
        "status_counts": status_counts,
        "servers": servers,
    })
}

fn provider_entry_json(
    p: &v4_config::CompiledProvider,
    hmap: &BTreeMap<String, String>,
    inflight: &BTreeMap<String, usize>,
) -> Value {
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
    let turn_limits: Map<String, Value> = p
        .model_turn_limits()
        .iter()
        .map(|(model, limit)| (model.clone(), json!(limit)))
        .collect();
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
        .map(|p| provider_entry_json(p, &hmap, &inflight))
        .collect();
    json!({ "providers": providers })
}

fn route_member_json(m: &v4_config::CompiledRouteMember) -> Value {
    json!({
        "provider": m.provider_id().as_str(),
        "model": m.model(),
        "interface": m.interface(),
        "weight": m.weight(),
    })
}

fn route_pool_json(srv: &v4_config::CompiledServer, pool_name: &str) -> Value {
    let tiers: Vec<Value> = srv
        .pool_tiers(pool_name)
        .unwrap_or(&[])
        .iter()
        .map(|tier| Value::Array(tier.iter().map(route_member_json).collect()))
        .collect();
    json!({
        "name": pool_name,
        "selection": format!("{:?}", srv.pool_selection(pool_name)),
        "tiers": tiers,
    })
}

fn route_server_json(srv: &v4_config::CompiledServer) -> Value {
    let pools: Vec<Value> = srv
        .pool_names()
        .into_iter()
        .map(|pool_name| route_pool_json(srv, pool_name))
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
}

pub fn build_routes_json(manifest: &ConfigManifest) -> Value {
    let servers: Vec<Value> = manifest.servers().iter().map(route_server_json).collect();
    json!({ "servers": servers })
}

pub(crate) fn build_requests_json(events: &[RecentEvent]) -> Value {
    let items: Vec<Value> = events.iter().map(RecentEvent::to_json).collect();
    json!({ "events": items })
}

fn json_str(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn json_opt_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn json_u64(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn recent_event_from_log_value(v: &Value) -> Option<RecentEvent> {
    v.get("target_provider").and_then(Value::as_str)?;
    Some(RecentEvent {
        ts: json_u64(v, "ts"),
        event: json_str(v, "event"),
        req_seq: json_u64(v, "req_seq"),
        server_id: json_str(v, "server_id"),
        port: json_u64(v, "port") as u16,
        entry_protocol: json_str(v, "entry_protocol"),
        route_pool: json_str(v, "route_pool"),
        endpoint: json_str(v, "endpoint"),
        project: json_opt_str(v, "project"),
        target_provider: json_str(v, "target_provider"),
        target_model: json_str(v, "target_model"),
        key_alias: json_str(v, "key_alias"),
        stream: v.get("stream").and_then(Value::as_bool).unwrap_or(false),
        status: json_u64(v, "status") as u16,
        latency_ms: json_u64(v, "latency_ms"),
        finish_reason: json_opt_str(v, "finish_reason"),
        usage_in: v.get("usage_in").and_then(Value::as_u64),
        usage_out: v.get("usage_out").and_then(Value::as_u64),
        usage_cached: v.get("usage_cached").and_then(Value::as_u64),
        usage_total: v.get("usage_total").and_then(Value::as_u64),
        error_hint: json_opt_str(v, "error_hint"),
    })
}

pub(crate) fn parse_events_from_log_text(raw: &str, max_events: usize) -> Vec<RecentEvent> {
    raw.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|v| recent_event_from_log_value(&v))
        .take(max_events)
        .collect()
}

pub(crate) fn parse_optional_json(bytes: &[u8]) -> Result<Option<Value>, (StatusCode, Value)> {
    mux::mux2_lazy(
        bytes.iter().all(|b| b.is_ascii_whitespace()),
        bytes,
        |_| Ok(None),
        |bs| {
            serde_json::from_slice::<Value>(bs).map(Some).map_err(|err| {
                (
                    StatusCode::BAD_REQUEST,
                    json!({
                        "ok": false,
                        "error": "INVALID_JSON",
                        "message": format!("failed to parse JSON body: {err}"),
                    }),
                )
            })
        },
    )
}

pub(crate) fn format_upstream_http_request(
    method: &str,
    api_path: &str,
    host_port: &str,
    body: Option<&Value>,
) -> String {
    mux::mux_opt_lazy(
        body.map(Value::to_string),
        |json_str| {
            format!(
                "{method} {api_path} HTTP/1.1\r\nHost: {host_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_str}",
                json_str.len()
            )
        },
        || format!("{method} {api_path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n"),
    )
}

pub(crate) fn parse_upstream_http_response(text: &str) -> Result<(StatusCode, Value), String> {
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
