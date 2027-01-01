//! Thin Axum HTTP/SSE/WS listener and route dispatch shell.
//!
//! Registered in `.appsdk/shell-manifest.json`.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use v4_config::ConfigManifest;
use v4_protocol::{format_sse_frame, WireProtocol};

use crate::driver::{handle_proxy_request_with_session, AppState, DriverOutcome};
use crate::ws::get_responses_ws;

struct AbortEntryGuard {
    state: Arc<AppState>,
    addr: SocketAddr,
}

impl Drop for AbortEntryGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.state.abort_map.lock() {
            map.remove(&self.addr);
        }
    }
}

async fn get_health(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": "v4-m4",
        "generation": state.generation,
        "supervisor_pid": state.supervisor_pid
    }))
}

async fn get_inspect(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let mut payload = v4_ontology::registry::inspect_ontology_json();
    let health_rows: Vec<Value> = state
        .health_store
        .snapshot()
        .into_iter()
        .map(|(provider, health)| {
            json!({
                "provider": provider,
                "state": format!("{health:?}"),
            })
        })
        .collect();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("provider_health".to_owned(), Value::Array(health_rows));
    }
    Json(payload)
}

async fn trigger_transport_abort(state: &AppState, peer: SocketAddr, reason: &str) -> Response {
    tracing::warn!(%peer, %reason, "aborting client connection on terminal upstream failure");
    let maybe_notify = state
        .abort_map
        .lock()
        .ok()
        .and_then(|map| map.get(&peer).cloned());
    if let Some(notify) = maybe_notify {
        notify.notify_one();
        // Wait for the outer TCP relay to close both sockets so zero HTTP bytes are emitted.
        std::future::pending::<Response>().await
    } else {
        StatusCode::BAD_GATEWAY.into_response()
    }
}

fn extract_session_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn dispatch_http_proxy(
    state: Arc<AppState>,
    peer: SocketAddr,
    headers: &HeaderMap,
    entry_protocol: WireProtocol,
    model_hint: Option<String>,
    req_body: Value,
    force_stream: Option<bool>,
) -> Response {
    let session_id = extract_session_header(headers);
    match handle_proxy_request_with_session(
        state.clone(),
        entry_protocol,
        model_hint,
        req_body,
        force_stream,
        session_id,
    )
    .await
    {
        DriverOutcome::Json { status, body } => {
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            (code, Json(body)).into_response()
        }
        DriverOutcome::Sse(frames) => {
            let body = frames
                .iter()
                .map(format_sse_frame)
                .collect::<Vec<_>>()
                .concat();
            let mut resp = (StatusCode::OK, body).into_response();
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream"),
            );
            headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            resp
        }
        DriverOutcome::TransportAbort { reason } => {
            trigger_transport_abort(&state, peer, &reason).await
        }
    }
}

fn json_proxy_route(protocol: WireProtocol) -> axum::routing::MethodRouter<Arc<AppState>> {
    post(
        move |ConnectInfo(peer): ConnectInfo<SocketAddr>,
              State(state): State<Arc<AppState>>,
              headers: HeaderMap,
              Json(req_body): Json<Value>| async move {
            dispatch_http_proxy(state, peer, &headers, protocol, None, req_body, None).await
        },
    )
}

fn parse_gemini_model_action(raw: &str) -> Result<(String, bool), &'static str> {
    let trimmed = raw.trim().trim_start_matches('/');
    let (model, stream) = if let Some(m) = trimmed.strip_suffix(":streamGenerateContent") {
        (m, true)
    } else if let Some(m) = trimmed.strip_suffix(":generateContent") {
        (m, false)
    } else {
        return Err("UNSUPPORTED_GEMINI_ACTION");
    };
    if model.is_empty() {
        return Err("EMPTY_GEMINI_MODEL");
    }
    Ok((model.to_owned(), stream))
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
        Err(code) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": code }))).into_response();
        }
    };
    dispatch_http_proxy(
        state,
        peer,
        &headers,
        WireProtocol::GeminiChat,
        Some(model),
        req_body,
        Some(stream),
    )
    .await
}

fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(get_health))
        .route("/_routecodex/inspect", get(get_inspect))
        .route(
            "/v1/chat/completions",
            json_proxy_route(WireProtocol::OpenAiChat),
        )
        .route(
            "/v1/responses",
            json_proxy_route(WireProtocol::OpenAiResponses).get(get_responses_ws),
        )
        .route(
            "/v1/messages",
            json_proxy_route(WireProtocol::AnthropicMessages),
        )
        .route("/v1beta/models/*model_action", post(post_gemini_models))
        .with_state(state)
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

async fn pump_one_way(reader: OwnedReadHalf, writer: OwnedWriteHalf) -> std::io::Result<()> {
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        reader.readable().await?;
        match reader.try_read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => write_all_raw(&writer, &buf[..n]).await?,
            Err(err) if err.kind() == ErrorKind::WouldBlock => continue,
            Err(err) => return Err(err),
        }
    }
}

async fn relay_connection(client: TcpStream, inner_addr: SocketAddr, state: Arc<AppState>) {
    let Ok(inner) = TcpStream::connect(inner_addr).await else {
        return;
    };
    let Ok(local_addr) = inner.local_addr() else {
        return;
    };
    let notify = Arc::new(Notify::new());
    if let Ok(mut map) = state.abort_map.lock() {
        map.insert(local_addr, notify.clone());
    }
    let _guard = AbortEntryGuard {
        state,
        addr: local_addr,
    };

    let (client_r, client_w) = client.into_split();
    let (inner_r, inner_w) = inner.into_split();
    let mut c2i = tokio::spawn(pump_one_way(client_r, inner_w));
    let mut i2c = tokio::spawn(pump_one_way(inner_r, client_w));

    tokio::select! {
        _ = notify.notified() => {
            c2i.abort();
            i2c.abort();
        }
        _ = &mut c2i => {
            i2c.abort();
        }
        _ = &mut i2c => {
            c2i.abort();
        }
    }
}

async fn accept_until_shutdown(
    outer_listener: TcpListener,
    inner_addr: SocketAddr,
    state: Arc<AppState>,
    generation: u64,
) -> Result<(), String> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate())
            .map_err(|err| format!("SERVER_SIGTERM_HOOK_FAILED: {err}"))?;
        loop {
            tokio::select! {
                _ = sigterm.recv() => {
                    tracing::info!(generation, "rccv4 child received SIGTERM");
                    return Ok(());
                }
                accepted = outer_listener.accept() => {
                    let Ok((client, _)) = accepted else { return Ok(()); };
                    tokio::spawn(relay_connection(client, inner_addr, state.clone()));
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        while let Ok((client, _)) = outer_listener.accept().await {
            tokio::spawn(relay_connection(client, inner_addr, state.clone()));
        }
        Ok(())
    }
}

fn log_serve_error(res: std::io::Result<()>) {
    if let Err(err) = res {
        tracing::error!(error = %err, "inner axum server exited with error");
    }
}

/// Run the V4 HTTP/WS server in foreground using the primary enabled server configuration.
pub async fn run_server(
    manifest: ConfigManifest,
    generation: u64,
    supervisor_pid: u32,
) -> Result<(), String> {
    let primary = manifest
        .primary_server()
        .ok_or_else(|| "CFG_NO_ENABLED_SERVER: no enabled server in manifest".to_owned())?;
    let bind_addr = format!("{}:{}", primary.bind(), primary.port());
    let outer_listener = TcpListener::bind(&bind_addr)
        .await
        .map_err(|err| format!("SERVER_BIND_FAILED `{bind_addr}`: {err}"))?;
    let inner_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| format!("SERVER_INNER_BIND_FAILED: {err}"))?;
    let inner_addr = inner_listener
        .local_addr()
        .map_err(|err| format!("SERVER_INNER_ADDR_FAILED: {err}"))?;
    let eff_gen = if generation == 0 { 1 } else { generation };
    let eff_pid = if supervisor_pid == 0 { std::process::id() } else { supervisor_pid };
    let state = Arc::new(AppState::new(manifest, eff_gen, eff_pid));
    let router = build_router(state.clone());
    let axum_task = tokio::spawn(async move {
        log_serve_error(axum::serve(inner_listener, router.into_make_service_with_connect_info::<SocketAddr>()).await);
    });
    tracing::info!(%bind_addr, generation = eff_gen, supervisor_pid = eff_pid, "rccv4 server listening");
    let res = accept_until_shutdown(outer_listener, inner_addr, state, eff_gen).await;
    axum_task.abort();
    res
}
