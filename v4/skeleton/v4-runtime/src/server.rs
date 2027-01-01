//! Thin Axum HTTP/SSE listener and route dispatch shell.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::io::ErrorKind;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use v4_config::ConfigManifest;
use v4_protocol::format_sse_frame;

use crate::driver::{handle_chat_completions, AppState, DriverOutcome};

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

async fn get_health() -> impl IntoResponse {
    Json(json!({
        "status": "ok",
        "version": "v4-m1",
        "generation": 1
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

async fn post_chat_completions(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(state): State<Arc<AppState>>,
    Json(req_body): Json<Value>,
) -> Response {
    match handle_chat_completions(state.clone(), req_body).await {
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

fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(get_health))
        .route("/_routecodex/inspect", get(get_inspect))
        .route("/v1/chat/completions", post(post_chat_completions))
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

/// Run the V4 HTTP server in foreground using the primary enabled server configuration.
pub async fn run_server(manifest: ConfigManifest) -> Result<(), String> {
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

    let state = Arc::new(AppState::new(manifest));
    let router = build_router(state.clone());
    let axum_task = tokio::spawn(async move {
        let _ = axum::serve(
            inner_listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    tracing::info!(%bind_addr, "rccv4 server listening");
    loop {
        let Ok((client, _)) = outer_listener.accept().await else {
            break;
        };
        let conn_state = state.clone();
        tokio::spawn(relay_connection(client, inner_addr, conn_state));
    }
    axum_task.abort();
    Ok(())
}
