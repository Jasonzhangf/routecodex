//! Thin Axum HTTP/SSE/WS multi-port listener and route dispatch shell.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use v4_config::{CompiledServer, ConfigManifest};
use v4_protocol::{format_sse_frame, SseFrame, WireProtocol};
use v4_router::HealthStore;

use crate::candidate_plan::{build_models_list_json, select_server_for_port};
use crate::continuation_store::ContinuationStore;
use crate::driver::{handle_proxy_request_with_context, AppState, DriverOutcome};
use crate::images::handle_images_generations;
use crate::ws::get_responses_ws;

#[path = "console_meta.rs"]
mod console_meta;

use console_meta::{
    build_health_payload, build_inspect_payload, extract_console_meta, parse_gemini_model_action,
    SERVER_DRAIN_TIMEOUT_MS, SSE_KEEPALIVE_FRAME, SSE_KEEPALIVE_INTERVAL_MS,
};

type DrainTracker = (Arc<AtomicUsize>, Arc<Notify>);

pub(super) struct InFlightGuard {
    active: Arc<AtomicUsize>,
    notify: Arc<Notify>,
}

impl InFlightGuard {
    pub(super) fn acquire(active: &Arc<AtomicUsize>, notify: &Arc<Notify>) -> Self {
        active.fetch_add(1, Ordering::AcqRel);
        Self { active: active.clone(), notify: notify.clone() }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.notify.notify_waiters();
        }
    }
}

struct AbortEntryGuard {
    state: Arc<AppState>,
    addr: SocketAddr,
}

impl Drop for AbortEntryGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.abort_map.lock() { map.remove(&self.addr); }
    }
}

async fn get_health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_health_payload(state.generation, state.supervisor_pid, state.server.id().as_str(), state.server.port()))
}

async fn get_models(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_models_list_json(&state.server))
}

async fn get_inspect(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_inspect_payload(state.health_store.snapshot()))
}

async fn trigger_transport_abort(state: &AppState, peer: SocketAddr, reason: &str) -> Response {
    tracing::warn!(%peer, %reason, "aborting client connection on terminal upstream failure");
    match state.abort_map.lock().ok().and_then(|m| m.get(&peer).cloned()) {
        Some(notify) => { notify.notify_one(); std::future::pending::<Response>().await }
        None => StatusCode::BAD_GATEWAY.into_response(),
    }
}

fn sse_response_headers(resp: &mut Response) {
    let headers = resp.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(header::HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
}

fn build_buffered_sse_response(frames: Vec<SseFrame>) -> Response {
    let body = frames.iter().map(format_sse_frame).collect::<Vec<_>>().concat();
    let mut resp = (StatusCode::OK, body).into_response();
    sse_response_headers(&mut resp);
    resp
}

async fn next_sse_stream_item(
    pending: &mut VecDeque<Vec<u8>>,
    rx: &mut mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    keepalive_ms: u64,
) -> Option<Result<Vec<u8>, std::io::Error>> {
    if let Some(chunk) = pending.pop_front() { return Some(Ok(chunk)); }
    match tokio::time::timeout(Duration::from_millis(keepalive_ms), rx.recv()).await {
        Ok(item) => item,
        Err(_) => Some(Ok(SSE_KEEPALIVE_FRAME.to_vec())),
    }
}

pub(super) fn build_streaming_sse_response_with_keepalive(
    status: u16, initial_chunks: Vec<Vec<u8>>,
    rx: mpsc::Receiver<Result<Vec<u8>, std::io::Error>>,
    keepalive_ms: u64, inflight: InFlightGuard,
) -> Response {
    let stream = futures_util::stream::unfold((VecDeque::from(initial_chunks), rx, inflight), move |(mut p, mut rx, g)| async move {
        let item = next_sse_stream_item(&mut p, &mut rx, keepalive_ms).await?;
        Some((item, (p, rx, g)))
    });
    let mut resp = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    sse_response_headers(&mut resp);
    resp
}

async fn dispatch_http_proxy(
    state: Arc<AppState>, peer: SocketAddr, headers: &HeaderMap, entry_protocol: WireProtocol,
    model_hint: Option<String>, req_body: Value, force_stream: Option<bool>,
) -> Response {
    let inflight = InFlightGuard::acquire(&state.active_requests, &state.drain_notify);
    let meta = extract_console_meta(headers, &req_body);
    let outcome = handle_proxy_request_with_context(
        state.clone(), entry_protocol, model_hint, req_body, force_stream,
        meta.session_id, meta.project, meta.color_key,
    ).await;
    match outcome {
        DriverOutcome::Json { status, body } => (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), Json(body)).into_response(),
        DriverOutcome::Sse(frames) => build_buffered_sse_response(frames),
        DriverOutcome::StreamingSse { status, initial_chunks, rx } => {
            build_streaming_sse_response_with_keepalive(status, initial_chunks, rx, SSE_KEEPALIVE_INTERVAL_MS, inflight)
        }
        DriverOutcome::TransportAbort { reason } => trigger_transport_abort(&state, peer, &reason).await,
    }
}

fn json_proxy_route(protocol: WireProtocol) -> axum::routing::MethodRouter<Arc<AppState>> {
    post(move |ConnectInfo(peer): ConnectInfo<SocketAddr>, State(state): State<Arc<AppState>>, headers: HeaderMap, Json(req_body): Json<Value>| async move {
        dispatch_http_proxy(state, peer, &headers, protocol, None, req_body, None).await
    })
}

async fn post_gemini_models(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(model_action): Path<String>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(req_body): Json<Value>,
) -> Response {
    let (model, stream) = match parse_gemini_model_action(&model_action) {
        Ok(parsed) => parsed,
        Err(code) => return (StatusCode::BAD_REQUEST, Json(json!({ "error": code }))).into_response(),
    };
    dispatch_http_proxy(state, peer, &headers, WireProtocol::GeminiChat, Some(model), req_body, Some(stream)).await
}

async fn post_images_generations(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<Arc<AppState>>,
    Json(req_body): Json<Value>,
) -> Response {
    let _inflight = InFlightGuard::acquire(&state.active_requests, &state.drain_notify);
    match handle_images_generations(state.clone(), req_body).await {
        DriverOutcome::Json { status, body } => (StatusCode::from_u16(status).unwrap_or(StatusCode::OK), Json(body)).into_response(),
        DriverOutcome::TransportAbort { reason } => trigger_transport_abort(&state, peer, &reason).await,
        _ => trigger_transport_abort(&state, peer, "UNEXPECTED_IMAGE_OUTCOME").await,
    }
}

fn build_router(state: Arc<AppState>) -> Router {
    let base = Router::new()
        .route("/health", get(get_health))
        .route("/v1/models", get(get_models))
        .route("/_routecodex/inspect", get(get_inspect))
        .route("/v1/chat/completions", json_proxy_route(WireProtocol::OpenAiChat))
        .route("/v1/responses", json_proxy_route(WireProtocol::OpenAiResponses).get(get_responses_ws))
        .route("/v1/messages", json_proxy_route(WireProtocol::AnthropicMessages))
        .route("/v1/images/generations", post(post_images_generations))
        .route("/v1beta/models/*model_action", post(post_gemini_models));
    crate::webui::attach_webui_routes(base).with_state(state)
}

async fn write_all_raw(writer: &OwnedWriteHalf, data: &[u8]) -> std::io::Result<()> {
    let mut offset = 0;
    while offset < data.len() {
        writer.writable().await?;
        match writer.try_write(&data[offset..]) {
            Ok(0) => return Err(std::io::Error::from(ErrorKind::WriteZero)),
            Ok(n) => offset += n,
            Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

async fn pump_one_way(reader: OwnedReadHalf, mut writer: OwnedWriteHalf) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        reader.readable().await?;
        match reader.try_read(&mut buf) {
            Ok(0) => {
                if let Err(err) = writer.shutdown().await {
                    tracing::debug!(%err, "relay half-close shutdown error");
                }
                return Ok(());
            }
            Ok(n) => write_all_raw(&writer, &buf[..n]).await?,
            Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
            Err(err) => return Err(err),
        }
    }
}

async fn relay_connection(client: TcpStream, inner_addr: SocketAddr, state: Arc<AppState>) {
    let Ok(inner) = TcpStream::connect(inner_addr).await else { return };
    let Ok(local_addr) = inner.local_addr() else { return };
    let notify = Arc::new(Notify::new());
    if let Ok(mut map) = state.abort_map.lock() {
        map.insert(local_addr, notify.clone());
    }
    let _guard = AbortEntryGuard { state, addr: local_addr };
    let (client_r, client_w) = client.into_split();
    let (inner_r, inner_w) = inner.into_split();
    let mut c2i = tokio::spawn(pump_one_way(client_r, inner_w));
    let mut i2c = tokio::spawn(pump_one_way(inner_r, client_w));
    let mut c2i_done = false;
    loop {
        tokio::select! {
            _ = notify.notified() => { c2i.abort(); i2c.abort(); break; }
            _ = &mut i2c => { if !c2i_done { c2i.abort(); } break; }
            c2i_res = &mut c2i, if !c2i_done => {
                c2i_done = true;
                if !matches!(c2i_res, Ok(Ok(()))) { i2c.abort(); break; }
            }
        }
    }
}

async fn spawn_listener(state: Arc<AppState>) -> Result<(JoinHandle<()>, JoinHandle<()>), String> {
    let bind_addr = format!("{}:{}", state.server.bind(), state.server.port());
    let outer_listener = TcpListener::bind(&bind_addr)
        .await
        .map_err(|err| format!("SERVER_BIND_FAILED `{bind_addr}`: {err}"))?;
    let inner_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| format!("SERVER_INNER_BIND_FAILED: {err}"))?;
    let inner_addr = inner_listener
        .local_addr()
        .map_err(|err| format!("SERVER_INNER_ADDR_FAILED: {err}"))?;
    let router = build_router(state.clone());
    let axum_task = tokio::spawn(async move {
        if let Err(err) = axum::serve(inner_listener, router.into_make_service_with_connect_info::<SocketAddr>()).await {
            tracing::warn!(%err, "inner axum listener exited with error");
        }
    });
    tracing::info!(%bind_addr, server_id = %state.server.id().as_str(), generation = state.generation, supervisor_pid = state.supervisor_pid, "rccv4 server listening");
    let accept_task = tokio::spawn(async move {
        while let Ok((client, _)) = outer_listener.accept().await {
            let conn_state = state.clone();
            tokio::spawn(relay_connection(client, inner_addr, conn_state));
        }
    });
    Ok((axum_task, accept_task))
}

struct SharedRuntime {
    manifest: Arc<ConfigManifest>,
    health: Arc<HealthStore>,
    continuation: Arc<ContinuationStore>,
    slots: Arc<crate::slot_store::SlotStore>,
    events: Arc<crate::event_ring::EventRing>,
    generation: u64,
    supervisor_pid: u32,
    config_path: Option<PathBuf>,
}

struct ListenerHandles {
    axum_tasks: Vec<JoinHandle<()>>,
    accept_tasks: Vec<JoinHandle<()>>,
    trackers: Vec<DrainTracker>,
}

async fn spawn_all_listeners(servers: Vec<CompiledServer>, shared: &SharedRuntime) -> Result<ListenerHandles, String> {
    let mut handles = ListenerHandles { axum_tasks: Vec::new(), accept_tasks: Vec::new(), trackers: Vec::new() };
    for srv in servers {
        let state = Arc::new(AppState::for_server(
            shared.manifest.clone(), srv, shared.health.clone(), shared.continuation.clone(),
            shared.slots.clone(), shared.events.clone(), shared.generation, shared.supervisor_pid,
            shared.config_path.clone(),
        ));
        let tracker = (state.active_requests.clone(), state.drain_notify.clone());
        match spawn_listener(state).await {
            Ok((axum_task, accept_task)) => {
                handles.axum_tasks.push(axum_task);
                handles.accept_tasks.push(accept_task);
                handles.trackers.push(tracker);
            }
            Err(err) => {
                for task in handles.accept_tasks.into_iter().chain(handles.axum_tasks) { task.abort(); }
                return Err(err);
            }
        }
    }
    Ok(handles)
}

pub(super) async fn wait_for_inflight_drain(trackers: &[DrainTracker], timeout_ms: u64) {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    while trackers.iter().any(|(active, _)| active.load(Ordering::Acquire) > 0) {
        if tokio::time::Instant::now() >= deadline { return; }
        let waiters = trackers.iter().filter(|(a, _)| a.load(Ordering::Acquire) > 0).map(|(_, n)| Box::pin(n.notified()));
        if tokio::time::timeout_at(deadline, futures_util::future::select_all(waiters)).await.is_err() {
            return;
        }
    }
}

async fn wait_for_shutdown_signal(generation: u64) -> Result<(), String> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate())
            .map_err(|err| format!("SERVER_SIGTERM_HOOK_FAILED: {err}"))?;
        sigterm.recv().await;
        tracing::info!(generation, "rccv4 child received SIGTERM");
    }
    #[cfg(not(unix))]
    {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::warn!(%err, "ctrl_c signal wait failed");
        }
    }
    Ok(())
}

/// Run enabled V4 HTTP/WS servers concurrently (or a single server matching `only_port`).
pub async fn run_server(
    manifest: ConfigManifest,
    generation: u64,
    supervisor_pid: u32,
    only_port: Option<u16>,
    config_path: Option<PathBuf>,
) -> Result<(), String> {
    let servers: Vec<_> = select_server_for_port(&manifest, only_port)?.into_iter().cloned().collect();
    let shared = SharedRuntime {
        manifest: Arc::new(manifest),
        health: Arc::new(HealthStore::new()),
        continuation: Arc::new(ContinuationStore::default()),
        slots: Arc::new(crate::slot_store::SlotStore::new()),
        events: Arc::new(crate::event_ring::EventRing::default()),
        generation: if generation == 0 { 1 } else { generation },
        supervisor_pid: if supervisor_pid == 0 { std::process::id() } else { supervisor_pid },
        config_path,
    };
    let handles = spawn_all_listeners(servers, &shared).await?;
    let wait_res = wait_for_shutdown_signal(shared.generation).await;
    for task in handles.accept_tasks { task.abort(); }
    wait_for_inflight_drain(&handles.trackers, SERVER_DRAIN_TIMEOUT_MS).await;
    for task in handles.axum_tasks { task.abort(); }
    wait_res
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod server_tests;
