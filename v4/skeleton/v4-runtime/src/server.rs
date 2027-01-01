//! Thin Axum HTTP/SSE/WS multi-port listener and route dispatch shell.
//!
//! Registered in `tools/v4-ast-gate/shell-allowlist.json`.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use v4_config::ConfigManifest;
use v4_protocol::{format_sse_frame, WireProtocol};
use v4_router::HealthStore;

use crate::candidate_plan::{build_models_list_json, select_server_for_port};
use crate::continuation_store::ContinuationStore;
use crate::driver::{handle_proxy_request_with_context, AppState, DriverOutcome};
use crate::images::handle_images_generations;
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
        "version": env!("CARGO_PKG_VERSION"),
        "generation": state.generation,
        "supervisor_pid": state.supervisor_pid,
        "server_id": state.server.id().as_str(),
        "port": state.server.port(),
    }))
}

async fn get_models(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    Json(build_models_list_json(&state.server))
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
        std::future::pending::<Response>().await
    } else {
        StatusCode::BAD_GATEWAY.into_response()
    }
}

struct ConsoleRequestMeta {
    session_id: Option<String>,
    project: Option<String>,
    color_key: Option<String>,
}

fn first_non_empty<'a>(
    keys: &[&str],
    mut lookup: impl FnMut(&str) -> Option<&'a str>,
) -> Option<String> {
    keys.iter().find_map(|key| {
        lookup(key)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    })
}

fn first_header(headers: &HeaderMap, names: &[&str]) -> Option<String> {
    first_non_empty(names, |name| headers.get(name).and_then(|v| v.to_str().ok()))
}

fn extract_cwd_from_text(text: &str) -> Option<String> {
    for marker in ["Current workspace: ", "Working directory: "] {
        if let Some(idx) = text.find(marker) {
            let tail = text[idx + marker.len()..].trim_start();
            if let Some(after_q) = tail.strip_prefix('"') {
                if let Some(end) = after_q.find('"') {
                    let cwd = after_q[..end].trim();
                    if !cwd.is_empty() {
                        return Some(cwd.to_owned());
                    }
                }
            }
        }
    }
    let start = text.find("<cwd>")? + "<cwd>".len();
    let tail = &text[start..];
    let end = tail.find("</cwd>")?;
    let cwd = tail[..end].trim();
    (!cwd.is_empty()).then(|| cwd.to_owned())
}

fn extract_body_workdir(req_body: &Value) -> Option<String> {
    if let Some(instr) = req_body.get("instructions").and_then(Value::as_str) {
        if let Some(cwd) = extract_cwd_from_text(instr) {
            return Some(cwd);
        }
    }
    for key in ["messages", "input"] {
        let Some(arr) = req_body.get(key).and_then(Value::as_array) else {
            continue;
        };
        for item in arr {
            let role = item.get("role").and_then(Value::as_str).unwrap_or("");
            if !role.is_empty()
                && !role.eq_ignore_ascii_case("system")
                && !role.eq_ignore_ascii_case("developer")
            {
                continue;
            }
            let text = match item.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => continue,
            };
            if let Some(cwd) = extract_cwd_from_text(&text) {
                return Some(cwd);
            }
        }
    }
    None
}

fn project_basename(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }
    let name = std::path::Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .or_else(|| trimmed.rsplit(['/', '\\']).find(|s| !s.trim().is_empty()))?;
    let cleaned = name.trim();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn first_json_str(obj: Option<&Value>, keys: &[&str]) -> Option<String> {
    let target = obj?;
    first_non_empty(keys, |key| target.get(key).and_then(Value::as_str))
}

fn extract_body_cache_key(req_body: &Value) -> Option<String> {
    first_json_str(Some(req_body), &["prompt_cache_key", "prompt_cache_id"])
        .or_else(|| first_json_str(req_body.get("metadata"), &["prompt_cache_key", "prompt_cache_id"]))
}

fn extract_body_session_or_cache_key(req_body: &Value) -> Option<String> {
    extract_body_cache_key(req_body)
        .or_else(|| first_json_str(Some(req_body), &["session_id", "conversation_id", "thread_id"]))
        .or_else(|| {
            first_json_str(
                req_body.get("metadata"),
                &["session_id", "conversation_id", "user_id"],
            )
        })
        .or_else(|| first_json_str(Some(req_body), &["user"]))
}

fn extract_console_meta(headers: &HeaderMap, req_body: &Value) -> ConsoleRequestMeta {
    let prompt_cache_key = first_header(
        headers,
        &[
            "x-prompt-cache-key",
            "prompt-cache-key",
            "prompt_cache_key",
            "prompt-cache-id",
            "prompt_cache_id",
        ],
    )
    .or_else(|| extract_body_cache_key(req_body));
    let header_session = first_header(
        headers,
        &[
            "session-id",
            "session_id",
            "x-session-id",
            "x-routecodex-session-id",
            "x-rcc-session-id",
            "thread-id",
            "thread_id",
            "conversation-id",
            "conversation_id",
            "x-conversation-id",
            "x-routecodex-conversation-id",
        ],
    );
    let session_id = header_session.or_else(|| extract_body_session_or_cache_key(req_body));
    let project = first_header(
        headers,
        &["x-routecodex-workdir", "x-rcc-workdir", "x-workdir"],
    )
    .or_else(|| extract_body_workdir(req_body))
    .and_then(|raw| project_basename(&raw));

    let ua = first_header(headers, &["user-agent", "originator"])
        .unwrap_or_default()
        .to_ascii_lowercase();
    let client = if ua.contains("codex") {
        Some("codex")
    } else if ua.contains("claude") {
        Some("claude")
    } else {
        None
    };

    let color_key = prompt_cache_key
        .or_else(|| session_id.clone())
        .or_else(|| match (client, project.as_deref()) {
            (Some(c), Some(p)) => Some(format!("rcc-session:{c}:{p}")),
            (Some(c), None) => Some(format!("rcc-session:{c}")),
            (None, Some(p)) => Some(format!("rcc-session:{p}")),
            (None, None) => None,
        });

    ConsoleRequestMeta {
        session_id,
        project,
        color_key,
    }
}

fn sse_response_headers(resp: &mut Response) {
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        header::HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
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
    let meta = extract_console_meta(headers, &req_body);
    match handle_proxy_request_with_context(
        state.clone(),
        entry_protocol,
        model_hint,
        req_body,
        force_stream,
        meta.session_id,
        meta.project,
        meta.color_key,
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
            sse_response_headers(&mut resp);
            resp
        }
        DriverOutcome::StreamingSse {
            status,
            initial_chunks,
            rx,
        } => {
            let pending = VecDeque::from(initial_chunks);
            let stream = futures_util::stream::unfold(
                (pending, rx),
                |(mut pending, mut rx)| async move {
                    if let Some(chunk) = pending.pop_front() {
                        return Some((Ok::<Vec<u8>, std::io::Error>(chunk), (pending, rx)));
                    }
                    rx.recv().await.map(|item| (item, (pending, rx)))
                },
            );
            let code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            let mut resp = Response::builder()
                .status(code)
                .body(Body::from_stream(stream))
                .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
            sse_response_headers(&mut resp);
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

async fn post_images_generations(
    State(state): State<Arc<AppState>>,
    Json(req_body): Json<Value>,
) -> Response {
    handle_images_generations(state, req_body).await
}

fn build_router(state: Arc<AppState>) -> Router {
    let base = Router::new()
        .route("/health", get(get_health))
        .route("/v1/models", get(get_models))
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
                let _ = writer.shutdown().await;
                return Ok(());
            }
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
    let mut c2i_done = false;

    loop {
        tokio::select! {
            _ = notify.notified() => {
                c2i.abort();
                i2c.abort();
                break;
            }
            _ = &mut i2c => {
                if !c2i_done {
                    c2i.abort();
                }
                break;
            }
            c2i_res = &mut c2i, if !c2i_done => {
                c2i_done = true;
                if !matches!(c2i_res, Ok(Ok(()))) {
                    i2c.abort();
                    break;
                }
            }
        }
    }
}

async fn spawn_listener(
    state: Arc<AppState>,
) -> Result<(JoinHandle<()>, JoinHandle<()>), String> {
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
        let _ = axum::serve(
            inner_listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    tracing::info!(
        %bind_addr,
        server_id = %state.server.id().as_str(),
        generation = state.generation,
        supervisor_pid = state.supervisor_pid,
        "rccv4 server listening"
    );
    let accept_task = tokio::spawn(async move {
        while let Ok((client, _)) = outer_listener.accept().await {
            let conn_state = state.clone();
            tokio::spawn(relay_connection(client, inner_addr, conn_state));
        }
    });
    Ok((axum_task, accept_task))
}

/// Run enabled V4 HTTP/WS servers concurrently (or a single server matching `only_port`).
pub async fn run_server(
    manifest: ConfigManifest,
    generation: u64,
    supervisor_pid: u32,
    only_port: Option<u16>,
    config_path: Option<PathBuf>,
) -> Result<(), String> {
    let servers: Vec<_> = select_server_for_port(&manifest, only_port)?
        .into_iter()
        .cloned()
        .collect();
    let effective_generation = if generation == 0 { 1 } else { generation };
    let effective_supervisor_pid = if supervisor_pid == 0 {
        std::process::id()
    } else {
        supervisor_pid
    };
    let shared_manifest = Arc::new(manifest);
    let shared_health = Arc::new(HealthStore::new());
    let shared_cont = Arc::new(ContinuationStore::default());
    let shared_slots = Arc::new(crate::slot_store::SlotStore::new());
    let shared_events = Arc::new(crate::event_ring::EventRing::default());

    let mut tasks: Vec<JoinHandle<()>> = Vec::with_capacity(servers.len() * 2);
    for srv in servers {
        let state = Arc::new(AppState::for_server(
            shared_manifest.clone(),
            srv,
            shared_health.clone(),
            shared_cont.clone(),
            shared_slots.clone(),
            shared_events.clone(),
            effective_generation,
            effective_supervisor_pid,
            config_path.clone(),
        ));
        match spawn_listener(state).await {
            Ok((axum_task, accept_task)) => {
                tasks.push(axum_task);
                tasks.push(accept_task);
            }
            Err(err) => {
                for task in tasks {
                    task.abort();
                }
                return Err(err);
            }
        }
    }

    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate())
            .map_err(|err| format!("SERVER_SIGTERM_HOOK_FAILED: {err}"))?;
        sigterm.recv().await;
        tracing::info!(generation = effective_generation, "rccv4 child received SIGTERM");
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    for task in tasks {
        task.abort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_console_meta_prioritizes_cache_key_and_session_over_project() {
        let mut headers = HeaderMap::new();
        headers.insert("user-agent", HeaderValue::from_static("codex-cli/1.0"));
        headers.insert("x-workdir", HeaderValue::from_static("/Users/me/repo"));

        let meta_ck = extract_console_meta(
            &headers,
            &json!({ "prompt_cache_key": "cache-alpha" }),
        );
        assert_eq!(meta_ck.color_key.as_deref(), Some("cache-alpha"));
        assert_eq!(meta_ck.session_id.as_deref(), Some("cache-alpha"));
        assert_eq!(meta_ck.project.as_deref(), Some("repo"));

        let meta_cid = extract_console_meta(
            &headers,
            &json!({ "prompt_cache_id": "cache-beta" }),
        );
        assert_eq!(meta_cid.color_key.as_deref(), Some("cache-beta"));
        assert_eq!(meta_cid.session_id.as_deref(), Some("cache-beta"));

        let mut sess_headers = headers.clone();
        sess_headers.insert("x-session-id", HeaderValue::from_static("sess-gamma"));
        let meta_sess = extract_console_meta(&sess_headers, &json!({}));
        assert_eq!(meta_sess.color_key.as_deref(), Some("sess-gamma"));
        assert_eq!(meta_sess.session_id.as_deref(), Some("sess-gamma"));

        let meta_ck_beats_sess = extract_console_meta(
            &sess_headers,
            &json!({ "prompt_cache_key": "cache-override" }),
        );
        assert_eq!(meta_ck_beats_sess.color_key.as_deref(), Some("cache-override"));
        assert_eq!(meta_ck_beats_sess.session_id.as_deref(), Some("sess-gamma"));

        let meta_fallback = extract_console_meta(&headers, &json!({}));
        assert_eq!(meta_fallback.color_key.as_deref(), Some("rcc-session:codex:repo"));
        assert_eq!(meta_fallback.session_id, None);
    }
}
