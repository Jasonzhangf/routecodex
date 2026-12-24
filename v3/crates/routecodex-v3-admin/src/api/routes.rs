// feature_id: v3.admin_routes
// Routes API：分层树（Port -> Pool -> Tier -> Member）读取、校验与提交。
use crate::AppState;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use routecodex_v3_config_mgmt::{
    apply_user_route_group_view, user_route_groups_from_selection, UserRouteGroupView,
    V3ConfigMgmtError,
};
use serde::Serialize;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/routes", get(get_routes).put(put_routes))
        .route("/api/routes/validate", post(validate_routes))
        .route("/api/routes/active-keys", get(active_keys))
        .route("/api/routes/active-keys/release", post(release_active_key))
        .route("/api/routes/topology", get(routing_topology))
}

#[derive(serde::Deserialize)]
struct ListenerQuery {
    server_id: Option<String>,
}

#[derive(serde::Deserialize)]
struct ReleaseRequest {
    server_id: String,
    routing_group_id: String,
    pool_id: String,
    provider_id: String,
    interface_id: String,
    model_id: String,
    auth_alias: String,
}

type ControlResult = Result<Response, (axum::http::StatusCode, String)>;

/// 提交错误的离散协议键：只从类型穷尽解构，不含任何状态码知识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoutesCommitErrorKey {
    Config,
    Revision,
    Io,
    RevisionAfterReplace,
}

fn routes_commit_error_key(error: &V3ConfigMgmtError) -> RoutesCommitErrorKey {
    match error {
        V3ConfigMgmtError::Config(_) => RoutesCommitErrorKey::Config,
        V3ConfigMgmtError::Revision(_) => RoutesCommitErrorKey::Revision,
        V3ConfigMgmtError::Io(_) => RoutesCommitErrorKey::Io,
        V3ConfigMgmtError::RevisionAfterReplace { .. } => {
            RoutesCommitErrorKey::RevisionAfterReplace
        }
    }
}

type RoutesCommitErrorHttp = (RoutesCommitErrorKey, RoutesCommitErrorClass);

/// 状态类别：具体客户端状态由调用端点决定（routes 用 400，provider bind 用 422），
/// 服务端部分提交固定为 500。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoutesCommitErrorClass {
    ClientError,
    ServerError,
}

// @table:protocols direction=error_map protocol=http module=admin-routes
// 提交错误键到 HTTP 状态类别的唯一真源：Config/Revision/Io 属请求或输入问题 → 调用端点的
// 客户端错误状态；RevisionAfterReplace 是配置已落盘后的服务端部分提交 → 500。
const ROUTES_COMMIT_ERROR_HTTP: [RoutesCommitErrorHttp; 4] = [
    (
        RoutesCommitErrorKey::Config,
        RoutesCommitErrorClass::ClientError,
    ),
    (
        RoutesCommitErrorKey::Revision,
        RoutesCommitErrorClass::ClientError,
    ),
    (
        RoutesCommitErrorKey::Io,
        RoutesCommitErrorClass::ClientError,
    ),
    (
        RoutesCommitErrorKey::RevisionAfterReplace,
        RoutesCommitErrorClass::ServerError,
    ),
];

/// 把提交错误投影成 HTTP 状态与原因文本。`client_error` 是该端点既有的客户端错误状态：
/// 非落盘类原因保持调用方既有行为，只有落盘后的 revision 失败改为服务端错误。
pub(crate) fn project_routes_commit_error_with(
    error: &V3ConfigMgmtError,
    client_error: axum::http::StatusCode,
) -> (axum::http::StatusCode, String) {
    let key = routes_commit_error_key(error);
    let class =
        routecodex_v3_config::table_fsm::select(&ROUTES_COMMIT_ERROR_HTTP, |row| row.0 == key)
            .expect("every routes commit error has a unique HTTP status class")
            .1;
    let status = match class {
        RoutesCommitErrorClass::ClientError => client_error,
        RoutesCommitErrorClass::ServerError => axum::http::StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

fn project_routes_commit_error(error: V3ConfigMgmtError) -> (axum::http::StatusCode, String) {
    project_routes_commit_error_with(&error, axum::http::StatusCode::BAD_REQUEST)
}

struct SelectionControlRawResponse {
    status: axum::http::StatusCode,
    content_type: Option<axum::http::HeaderValue>,
    is_json: bool,
    body_bytes: Vec<u8>,
}

fn is_json_content_type(content_type: Option<&axum::http::HeaderValue>) -> bool {
    let Some(media_type) = content_type
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
    else {
        return false;
    };
    media_type == "application/json"
        || ((media_type.starts_with("application/") || media_type.starts_with("text/"))
            && media_type.ends_with("+json"))
}

fn lossless_error_body(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            use std::fmt::Write;
            let mut hex = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                let _ = write!(&mut hex, "{byte:02x}");
            }
            format!("non-utf8 response ({} bytes): hex:{hex}", bytes.len())
        }
    }
}

#[derive(serde::Deserialize)]
struct ActiveKeyControlEndpointRecord {
    schema_version: u8,
    server_id: String,
    business_addr: std::net::SocketAddr,
    control_addr: std::net::SocketAddr,
    owner_pid: u32,
}

fn control_record_path(
    config_path: &std::path::Path,
    server_id: &str,
) -> std::io::Result<routecodex_v3_config::V3ActiveKeyControlPaths> {
    routecodex_v3_config::v3_active_key_control_paths(config_path, server_id)
}

async fn routing_topology(
    State(state): State<AppState>,
    Query(query): Query<ListenerQuery>,
) -> Response {
    let Ok(authoring) = state.store.read_authoring() else {
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "failed to read config authoring"})),
        )
            .into_response();
    };
    let Ok(manifest) = state.store.validate(&authoring) else {
        return (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error": "failed to compile manifest"})),
        )
            .into_response();
    };
    let server_id = query
        .server_id
        .or_else(|| manifest.servers.keys().next().cloned())
        .unwrap_or_else(|| "main".to_string());
    if let Some(server) = manifest.servers.get(&server_id) {
        let url = format!(
            "http://127.0.0.1:{}/_routecodex/routing/topology",
            server.port
        );
        if let Ok(client) = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_millis(800))
            .build()
        {
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes().await {
                        if bytes.len() <= 1024 * 1024 {
                            if let Ok(projection) = serde_json::from_slice::<
                                routecodex_v3_runtime::V3RoutingTopologyProjection,
                            >(&bytes)
                            {
                                if projection.server_id == server_id
                                    && projection.port == server.port
                                {
                                    return Json(projection).into_response();
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    (
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
            "ok": false,
            "server_id": server_id,
            "topology_status": "listener_unreachable",
            "routable": serde_json::Value::Null,
        })),
    )
        .into_response()
}

async fn active_keys(
    State(state): State<AppState>,
    Query(query): Query<ListenerQuery>,
) -> ControlResult {
    match query.server_id {
        Some(server_id) => forward_selection_control(&state, &server_id, None).await,
        None => aggregate_active_keys(&state).await,
    }
}

async fn release_active_key(
    State(state): State<AppState>,
    Json(request): Json<ReleaseRequest>,
) -> ControlResult {
    let body = serde_json::json!({
        "routing_group_id": request.routing_group_id, "pool_id": request.pool_id,
        "provider_id": request.provider_id, "interface_id": request.interface_id,
        "model_id": request.model_id, "auth_alias": request.auth_alias,
    });
    forward_selection_control(&state, &request.server_id, Some(body)).await
}

async fn resolve_selection_targets(
    state: &AppState,
    selected: Option<&str>,
) -> Result<
    Vec<(
        String,
        String,
        u16,
        routecodex_v3_config::V3ActiveKeyControlPaths,
    )>,
    (axum::http::StatusCode, String),
> {
    use axum::http::StatusCode;
    let store = state.store.clone();
    let config_path = state.config_path.clone();
    let selected = selected.map(str::to_owned);
    tokio::task::spawn_blocking(move || {
        let mut selection = store
            .read_user_routing()
            .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        match selected {
            Some(server_id) => {
                let server = selection
                    .servers
                    .remove(&server_id)
                    .filter(|server| server.enabled)
                    .ok_or_else(|| {
                        (
                            StatusCode::BAD_REQUEST,
                            format!("unknown or disabled server {server_id:?}"),
                        )
                    })?;
                let record_path = control_record_path(&config_path, &server_id)
                    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
                Ok(vec![(server_id, server.bind, server.port, record_path)])
            }
            None => {
                let mut servers = Vec::new();
                for (server_id, server) in selection.servers {
                    if !server.enabled {
                        continue;
                    }
                    let record_path = control_record_path(&config_path, &server_id)
                        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
                    servers.push((server_id, server.bind, server.port, record_path));
                }
                Ok(servers)
            }
        }
    })
    .await
    .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}

type SelectionControlError = (axum::http::StatusCode, String);

type SelectionControlOutcomeEntry = (
    usize,
    String,
    Result<SelectionControlRawResponse, SelectionControlError>,
);

enum SelectionOutcomeProjection {
    Scoped {
        outcome: Result<SelectionControlRawResponse, SelectionControlError>,
        is_get: bool,
    },
    Aggregate(Result<Vec<SelectionControlOutcomeEntry>, SelectionControlError>),
}

fn project_selection_result(input: SelectionOutcomeProjection) -> ControlResult {
    use axum::http::StatusCode;
    match input {
        SelectionOutcomeProjection::Scoped { outcome, is_get } => {
            let raw = outcome?;
            if raw.status.is_success() {
                let payload: serde_json::Value =
                    serde_json::from_slice(&raw.body_bytes).map_err(|error| {
                        (
                            StatusCode::BAD_GATEWAY,
                            format!("invalid selection control JSON: {error}"),
                        )
                    })?;
                if is_get {
                    let Some(items) = payload.get("pools").and_then(serde_json::Value::as_array)
                    else {
                        return Err((
                            StatusCode::BAD_GATEWAY,
                            "invalid selection control JSON: missing pools array".into(),
                        ));
                    };
                    if !items.iter().all(serde_json::Value::is_object) {
                        return Err((
                            StatusCode::BAD_GATEWAY,
                            "invalid selection control JSON: pool entry must be an object".into(),
                        ));
                    }
                }
            }
            let mut builder = Response::builder().status(raw.status);
            if let Some(content_type) = raw.content_type {
                builder = builder.header(axum::http::header::CONTENT_TYPE, content_type);
            }
            builder
                .body(Body::from(raw.body_bytes))
                .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
        }
        SelectionOutcomeProjection::Aggregate(results) => {
            let results = results?;
            let mut pools = Vec::new();
            let mut errors = Vec::new();
            for (_, server_id, outcome) in results {
                collect_aggregate_listener_outcome(&mut pools, &mut errors, server_id, outcome);
            }
            Ok((
                StatusCode::OK,
                Json(serde_json::json!({ "pools": pools, "errors": errors })),
            )
                .into_response())
        }
    }
}

async fn aggregate_active_keys(state: &AppState) -> ControlResult {
    let outcome = match resolve_selection_targets(state, None).await {
        Ok(targets) => {
            use futures_util::stream::{self, StreamExt};
            let mut results = stream::iter(targets.into_iter().enumerate().map(
                |(index, (server_id, bind, port, record_path))| async move {
                    let outcome =
                        send_selection_control(&server_id, &bind, port, record_path, None).await;
                    (index, server_id, outcome)
                },
            ))
            .buffer_unordered(8)
            .collect::<Vec<_>>()
            .await;
            results.sort_by_key(|(index, _, _)| *index);
            Ok(results)
        }
        Err(error) => Err(error),
    };
    project_selection_result(SelectionOutcomeProjection::Aggregate(outcome))
}

fn collect_aggregate_listener_outcome(
    pools: &mut Vec<serde_json::Value>,
    errors: &mut Vec<serde_json::Value>,
    server_id: String,
    outcome: Result<SelectionControlRawResponse, (axum::http::StatusCode, String)>,
) {
    use axum::http::StatusCode;
    match outcome {
        Ok(raw) if raw.status.is_success() => {
            match serde_json::from_slice::<serde_json::Value>(&raw.body_bytes) {
                Ok(payload) => {
                    if let Some(items) = payload.get("pools").and_then(serde_json::Value::as_array)
                    {
                        let mut malformed = false;
                        for item in items {
                            if let Some(obj) = item.as_object() {
                                let mut pool = obj.clone();
                                pool.insert("server_id".to_string(), serde_json::json!(server_id));
                                pools.push(serde_json::Value::Object(pool));
                            } else {
                                malformed = true;
                            }
                        }
                        if malformed {
                            errors.push(serde_json::json!({
                                "server_id": server_id,
                                "status": StatusCode::BAD_GATEWAY.as_u16(),
                                "error": "invalid selection control JSON: pool entry must be an object",
                            }));
                        }
                    } else {
                        errors.push(serde_json::json!({
                            "server_id": server_id,
                            "status": StatusCode::BAD_GATEWAY.as_u16(),
                            "error": "invalid selection control JSON: missing pools array",
                        }));
                    }
                }
                Err(error) => {
                    errors.push(serde_json::json!({
                        "server_id": server_id,
                        "status": StatusCode::BAD_GATEWAY.as_u16(),
                        "error": format!("invalid selection control JSON: {error}"),
                    }));
                }
            }
        }
        Ok(raw) => {
            let content_type = raw
                .content_type
                .as_ref()
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let (raw_body, raw_body_encoding) = match std::str::from_utf8(&raw.body_bytes) {
                Ok(text) => (text.to_string(), "utf8"),
                Err(_) => {
                    use std::fmt::Write;
                    let mut hex = String::with_capacity(raw.body_bytes.len() * 2);
                    for byte in &raw.body_bytes {
                        let _ = write!(&mut hex, "{byte:02x}");
                    }
                    (hex, "hex")
                }
            };
            let (error, body) = if raw.is_json {
                match serde_json::from_slice::<serde_json::Value>(&raw.body_bytes) {
                    Ok(payload) => {
                        let message = payload
                            .get("error")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| payload.to_string());
                        (message, payload)
                    }
                    Err(_) => {
                        let raw_text = lossless_error_body(&raw.body_bytes);
                        (raw_text.clone(), serde_json::Value::String(raw_text))
                    }
                }
            } else {
                let raw_text = lossless_error_body(&raw.body_bytes);
                (raw_text.clone(), serde_json::Value::String(raw_text))
            };
            let mut entry = serde_json::Map::new();
            entry.insert("server_id".to_string(), serde_json::json!(server_id));
            entry.insert("status".to_string(), serde_json::json!(raw.status.as_u16()));
            if let Some(content_type) = content_type {
                entry.insert("content_type".to_string(), serde_json::json!(content_type));
            }
            entry.insert("body".to_string(), body);
            entry.insert("raw_body".to_string(), serde_json::json!(raw_body));
            entry.insert(
                "raw_body_encoding".to_string(),
                serde_json::json!(raw_body_encoding),
            );
            entry.insert("error".to_string(), serde_json::json!(error));
            errors.push(serde_json::Value::Object(entry));
        }
        Err((status, error)) => {
            errors.push(serde_json::json!({
                "server_id": server_id,
                "status": status.as_u16(),
                "error": error,
            }));
        }
    }
}

async fn forward_selection_control(
    state: &AppState,
    server_id: &str,
    body: Option<serde_json::Value>,
) -> ControlResult {
    let is_get = body.is_none();
    let outcome = match resolve_selection_targets(state, Some(server_id)).await {
        Ok(mut targets) => {
            let (resolved_id, bind, port, record_path) = targets.remove(0);
            send_selection_control(&resolved_id, &bind, port, record_path, body).await
        }
        Err(error) => Err(error),
    };
    project_selection_result(SelectionOutcomeProjection::Scoped { outcome, is_get })
}

async fn send_selection_control(
    server_id: &str,
    bind: &str,
    port: u16,
    record_path: routecodex_v3_config::V3ActiveKeyControlPaths,
    body: Option<serde_json::Value>,
) -> Result<SelectionControlRawResponse, (axum::http::StatusCode, String)> {
    use axum::http::StatusCode;
    let business_addr = format!("{bind}:{port}")
        .parse::<std::net::SocketAddr>()
        .or_else(|_| bind.parse().map(|ip| std::net::SocketAddr::new(ip, port)))
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    let address = match record_path.read_until(deadline).await {
        Ok(bytes) => {
            let record: ActiveKeyControlEndpointRecord =
                serde_json::from_slice(&bytes).map_err(|error| {
                    (
                        StatusCode::BAD_GATEWAY,
                        format!("invalid Server control address record: {error}"),
                    )
                })?;
            if record.schema_version != 1
                || record.server_id != server_id
                || record.business_addr != business_addr
                || record.owner_pid == 0
                || !record.control_addr.ip().is_loopback()
                || record.control_addr.port() == 0
            {
                return Err((
                    StatusCode::BAD_GATEWAY,
                    "Server control address record does not match selected listener".into(),
                ));
            }
            record.control_addr
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match business_addr.ip() {
            std::net::IpAddr::V4(ip) if ip.is_loopback() => business_addr,
            std::net::IpAddr::V6(ip) if ip.is_loopback() => business_addr,
            std::net::IpAddr::V4(_) | std::net::IpAddr::V6(_) => match business_addr {
                std::net::SocketAddr::V4(addr) if addr.ip().is_unspecified() => {
                    std::net::SocketAddr::new(
                        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                        addr.port(),
                    )
                }
                std::net::SocketAddr::V6(addr) if addr.ip().is_unspecified() => {
                    std::net::SocketAddr::new(
                        std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
                        addr.port(),
                    )
                }
                _ => {
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Server-owned loopback control address is unavailable".into(),
                    ));
                }
            },
        },
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                format!("active-key control storage lock unavailable: {error}"),
            ));
        }
        Err(error) => return Err((StatusCode::INTERNAL_SERVER_ERROR, error.to_string())),
    };
    let suffix = if body.is_some() { "/release" } else { "" };
    let url = format!("http://{address}/_routecodex/selection/active-keys{suffix}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let request = match body {
        Some(body) => client.post(url).json(&body),
        None => client.get(url),
    };
    let response = request.send().await.map_err(|error| {
        (
            StatusCode::BAD_GATEWAY,
            format!("selection control unavailable: {error}"),
        )
    })?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| axum::http::HeaderValue::from_bytes(value.as_bytes()).ok());
    let is_json = is_json_content_type(content_type.as_ref());
    let body_bytes = response
        .bytes()
        .await
        .map_err(|error| {
            (
                StatusCode::BAD_GATEWAY,
                format!("failed reading selection control response: {error}"),
            )
        })?
        .to_vec();
    Ok(SelectionControlRawResponse {
        status,
        content_type,
        is_json,
        body_bytes,
    })
}

#[cfg(test)]
mod selection_control_tests {
    use super::*;

    async fn response_json(response: Response) -> (axum::http::StatusCode, serde_json::Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// Controlled endpoint verifies admin forwarding only; it is not Runtime acceptance.
    #[tokio::test]
    async fn forwards_selected_listener_and_exact_release_without_health_calls() {
        use axum::routing::{get, post};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        let get_sender = sender.clone();
        let controlled = Router::new()
            .route(
                "/_routecodex/selection/active-keys",
                get(move || async move {
                    get_sender
                        .send(serde_json::json!({"method": "GET"}))
                        .await
                        .unwrap();
                    Json(serde_json::json!({"pools": []}))
                }),
            )
            .route(
                "/_routecodex/selection/active-keys/release",
                post(move |Json(body): Json<serde_json::Value>| async move {
                    sender.send(body).await.unwrap();
                    (
                        axum::http::StatusCode::CONFLICT,
                        Json(serde_json::json!({"error": "not held"})),
                    )
                }),
            );
        let server_task = tokio::spawn(async move {
            axum::serve(listener, controlled).await.unwrap();
        });
        let dir = std::env::temp_dir().join(format!(
            "rcc-active-ui-control-{}-{port}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, format!("version = 3\n[servers.test]\nbind = \"127.0.0.1\"\nport = {port}\n[servers.test.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n")).unwrap();
        let state = AppState::new(path);
        let (status, body) = response_json(
            forward_selection_control(&state, "test", None)
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
        assert_eq!(body, serde_json::json!({"pools": []}));
        assert_eq!(receiver.recv().await.unwrap()["method"], "GET");
        let release = serde_json::json!({"routing_group_id":"test", "pool_id":"default", "provider_id":"p", "interface_id":"responses", "model_id":"m", "auth_alias":"key"});
        let (status, body) = response_json(
            forward_selection_control(&state, "test", Some(release.clone()))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::CONFLICT);
        assert_eq!(body["error"], "not held");
        assert_eq!(receiver.recv().await.unwrap(), release);
        assert_eq!(
            forward_selection_control(&state, "missing", None)
                .await
                .unwrap_err()
                .0,
            axum::http::StatusCode::BAD_REQUEST
        );
        server_task.abort();
        let _ = server_task.await;
        assert!(tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn active_keys_aggregates_enabled_listeners_when_server_id_omitted() {
        use axum::routing::get;
        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        let task_a = tokio::spawn(async move {
            axum::serve(
                listener_a,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        Json(serde_json::json!({"pools": [{"routing_group_id": "a", "pool_id": "default"}]}))
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let task_b = tokio::spawn(async move {
            axum::serve(
                listener_b,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        Json(serde_json::json!({"pools": [{"routing_group_id": "b", "pool_id": "default"}]}))
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let dir =
            std::env::temp_dir().join(format!("rcc-active-ui-agg-{}-{port_a}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!(
                "version = 3\n\
                 [servers.alpha]\nbind = \"127.0.0.1\"\nport = {port_a}\n[servers.alpha.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.beta]\nbind = \"127.0.0.1\"\nport = {port_b}\n[servers.beta.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n"
            ),
        )
        .unwrap();
        let state = AppState::new(path);
        let (status, body) = response_json(
            active_keys(State(state), Query(ListenerQuery { server_id: None }))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
        let pools = body["pools"].as_array().unwrap();
        assert_eq!(pools.len(), 2);
        assert_eq!(pools[0]["routing_group_id"], "a");
        assert_eq!(pools[0]["server_id"], "alpha");
        assert_eq!(pools[1]["routing_group_id"], "b");
        assert_eq!(pools[1]["server_id"], "beta");
        assert_eq!(body["errors"].as_array().unwrap().len(), 0);
        task_a.abort();
        task_b.abort();
        let _ = task_a.await;
        let _ = task_b.await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn active_keys_route_keeps_healthy_pools_and_surfaces_unavailable_and_malformed_listeners(
    ) {
        use axum::routing::get;

        let listener_ok = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_ok = listener_ok.local_addr().unwrap().port();
        let listener_bad_json = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_bad_json = listener_bad_json.local_addr().unwrap().port();

        let task_ok = tokio::spawn(async move {
            axum::serve(
                listener_ok,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        Json(serde_json::json!({"pools": [{"routing_group_id": "ok", "pool_id": "default"}]}))
                    }),
                ),
            )
            .await
            .unwrap();
        });
        let task_bad = tokio::spawn(async move {
            axum::serve(
                listener_bad_json,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async { Json(serde_json::json!({"unexpected": true})) }),
                ),
            )
            .await
            .unwrap();
        });

        let dir = std::env::temp_dir().join(format!(
            "rcc-active-ui-mixed-{}-{port_ok}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!(
                "version = 3\n\
                 [servers.alpha]\nbind = \"127.0.0.1\"\nport = {port_ok}\n[servers.alpha.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.beta_non_loopback]\nbind = \"192.0.2.1\"\nport = 18081\n[servers.beta_non_loopback.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.gamma_malformed]\nbind = \"127.0.0.1\"\nport = {port_bad_json}\n[servers.gamma_malformed.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n"
            ),
        )
        .unwrap();

        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_port = admin_listener.local_addr().unwrap().port();
        let app = routes().with_state(AppState::new(path));
        let admin_task = tokio::spawn(async move {
            axum::serve(admin_listener, app).await.unwrap();
        });

        let response = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!(
                "http://127.0.0.1:{admin_port}/api/routes/active-keys"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = response.json().await.unwrap();
        let pools = body["pools"].as_array().unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0]["routing_group_id"], "ok");

        let errors = body["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 2);
        assert_eq!(errors[0]["server_id"], "beta_non_loopback");
        assert_eq!(errors[0]["status"], 503);
        assert_eq!(errors[1]["server_id"], "gamma_malformed");
        assert_eq!(errors[1]["status"], 502);
        assert!(errors[1]["error"]
            .as_str()
            .unwrap()
            .contains("missing pools array"));

        admin_task.abort();
        task_ok.abort();
        task_bad.abort();
        let _ = admin_task.await;
        let _ = task_ok.await;
        let _ = task_bad.await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn active_keys_stamps_authoritative_server_id_rejects_non_object_pools_and_preserves_plain_text_status(
    ) {
        use axum::routing::get;
        let listener_ok = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_ok = listener_ok.local_addr().unwrap().port();
        let task_ok = tokio::spawn(async move {
            axum::serve(
                listener_ok,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        Json(serde_json::json!({
                            "pools": [
                                {"server_id": null, "routing_group_id": "ok", "pool_id": "default"},
                                null
                            ]
                        }))
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let listener_503 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_503 = listener_503.local_addr().unwrap().port();
        let task_503 = tokio::spawn(async move {
            axum::serve(
                listener_503,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            [(
                                axum::http::header::CONTENT_TYPE,
                                "text/plain; profile=\"application/json\"",
                            )],
                            "{\"error\":\"draining\"}\n",
                        )
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let listener_plain_json = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_plain_json = listener_plain_json.local_addr().unwrap().port();
        let task_plain_json = tokio::spawn(async move {
            axum::serve(
                listener_plain_json,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            "{\"fake\":true}\n",
                        )
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let listener_non_utf8 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_non_utf8 = listener_non_utf8.local_addr().unwrap().port();
        let task_non_utf8 = tokio::spawn(async move {
            axum::serve(
                listener_non_utf8,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(|| async {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            [(axum::http::header::CONTENT_TYPE, "application/octet-stream")],
                            vec![0xffu8, 0xfe, b'X'],
                        )
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let listener_json_503 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_json_503 = listener_json_503.local_addr().unwrap().port();
        let raw_json_503 =
            "{\"error\":\"draining\",\"retry_after_ms\":1500,\"large\":9007199254740993.0}\n";
        let task_json_503 = tokio::spawn(async move {
            axum::serve(
                listener_json_503,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(move || async move {
                        (
                            axum::http::StatusCode::SERVICE_UNAVAILABLE,
                            [(
                                axum::http::header::CONTENT_TYPE,
                                "application/json; charset=utf-8",
                            )],
                            raw_json_503,
                        )
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let dir = std::env::temp_dir().join(format!(
            "rcc-active-ui-edge-{}-{port_ok}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!(
                "version = 3\n\
                 [servers.alpha]\nbind = \"127.0.0.1\"\nport = {port_ok}\n[servers.alpha.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.delta_plain_json]\nbind = \"127.0.0.1\"\nport = {port_plain_json}\n[servers.delta_plain_json.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.epsilon_non_utf8]\nbind = \"127.0.0.1\"\nport = {port_non_utf8}\n[servers.epsilon_non_utf8.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.gamma_draining]\nbind = \"127.0.0.1\"\nport = {port_503}\n[servers.gamma_draining.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.zeta_json_503]\nbind = \"127.0.0.1\"\nport = {port_json_503}\n[servers.zeta_json_503.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n"
            ),
        )
        .unwrap();

        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_port = admin_listener.local_addr().unwrap().port();
        let app = routes().with_state(AppState::new(path));
        let admin_task = tokio::spawn(async move {
            axum::serve(admin_listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let agg = client
            .get(format!(
                "http://127.0.0.1:{admin_port}/api/routes/active-keys"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(agg.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = agg.json().await.unwrap();
        let pools = body["pools"].as_array().unwrap();
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0]["server_id"], "alpha");
        let errors = body["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 5);
        assert_eq!(errors[0]["server_id"], "alpha");
        assert_eq!(errors[0]["status"], 502);
        assert!(errors[0]["error"]
            .as_str()
            .unwrap()
            .contains("pool entry must be an object"));
        assert_eq!(errors[1]["server_id"], "delta_plain_json");
        assert_eq!(errors[1]["status"], 503);
        assert_eq!(errors[1]["error"], "{\"fake\":true}\n");
        assert_eq!(errors[2]["server_id"], "epsilon_non_utf8");
        assert_eq!(errors[2]["status"], 503);
        assert_eq!(
            errors[2]["error"],
            "non-utf8 response (3 bytes): hex:fffe58"
        );
        assert_eq!(errors[2]["raw_body_encoding"], "hex");
        assert_eq!(errors[2]["raw_body"], "fffe58");
        assert_eq!(errors[3]["server_id"], "gamma_draining");
        assert_eq!(errors[3]["status"], 503);
        assert_eq!(errors[3]["error"], "{\"error\":\"draining\"}\n");
        assert_eq!(errors[4]["server_id"], "zeta_json_503");
        assert_eq!(errors[4]["status"], 503);
        assert_eq!(errors[4]["content_type"], "application/json; charset=utf-8");
        assert_eq!(errors[4]["error"], "draining");
        assert_eq!(errors[4]["body"]["retry_after_ms"], 1500);
        assert_eq!(errors[4]["raw_body_encoding"], "utf8");
        assert_eq!(errors[4]["raw_body"], raw_json_503);

        let direct_malformed = client
            .get(format!(
                "http://127.0.0.1:{admin_port}/api/routes/active-keys?server_id=alpha"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(direct_malformed.status(), reqwest::StatusCode::BAD_GATEWAY);
        assert!(direct_malformed
            .text()
            .await
            .unwrap()
            .contains("pool entry must be an object"));

        let direct = client
            .get(format!(
                "http://127.0.0.1:{admin_port}/api/routes/active-keys?server_id=gamma_draining"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(direct.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            direct
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/plain; profile=\"application/json\"")
        );
        assert_eq!(direct.text().await.unwrap(), "{\"error\":\"draining\"}\n");

        let direct_bin = client
            .get(format!(
                "http://127.0.0.1:{admin_port}/api/routes/active-keys?server_id=epsilon_non_utf8"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(
            direct_bin.status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            direct_bin.bytes().await.unwrap().as_ref(),
            &[0xffu8, 0xfe, b'X']
        );

        admin_task.abort();
        task_ok.abort();
        task_503.abort();
        task_plain_json.abort();
        task_non_utf8.abort();
        task_json_503.abort();
        let _ = admin_task.await;
        let _ = task_ok.await;
        let _ = task_503.await;
        let _ = task_plain_json.await;
        let _ = task_non_utf8.await;
        let _ = task_json_503.await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn active_keys_aggregates_concurrently_without_serial_head_of_line_blocking() {
        use axum::routing::get;
        use std::sync::Arc;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));

        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_a = listener_a.local_addr().unwrap().port();
        let barrier_a = Arc::clone(&barrier);
        let task_a = tokio::spawn(async move {
            axum::serve(
                listener_a,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(move || {
                        let barrier = Arc::clone(&barrier_a);
                        async move {
                            barrier.wait().await;
                            Json(serde_json::json!({"pools": [{"routing_group_id": "a", "pool_id": "default"}]}))
                        }
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port_b = listener_b.local_addr().unwrap().port();
        let barrier_b = Arc::clone(&barrier);
        let task_b = tokio::spawn(async move {
            axum::serve(
                listener_b,
                Router::new().route(
                    "/_routecodex/selection/active-keys",
                    get(move || {
                        let barrier = Arc::clone(&barrier_b);
                        async move {
                            barrier.wait().await;
                            Json(serde_json::json!({"pools": [{"routing_group_id": "b", "pool_id": "default"}]}))
                        }
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let dir = std::env::temp_dir().join(format!(
            "rcc-active-ui-conc-{}-{port_a}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            format!(
                "version = 3\n\
                 [servers.alpha]\nbind = \"127.0.0.1\"\nport = {port_a}\n[servers.alpha.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n\
                 [servers.beta]\nbind = \"127.0.0.1\"\nport = {port_b}\n[servers.beta.routes.default]\ntiers = [[{{ use = \"p/m\" }}]]\n"
            ),
        )
        .unwrap();

        let admin_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_port = admin_listener.local_addr().unwrap().port();
        let app = routes().with_state(AppState::new(path));
        let admin_task = tokio::spawn(async move {
            axum::serve(admin_listener, app).await.unwrap();
        });

        let agg = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap()
                .get(format!(
                    "http://127.0.0.1:{admin_port}/api/routes/active-keys"
                ))
                .send(),
        )
        .await
        .expect("concurrent aggregation must satisfy shared listener barrier well within 2s")
        .unwrap();
        assert_eq!(agg.status(), reqwest::StatusCode::OK);
        let body: serde_json::Value = agg.json().await.unwrap();
        let pools = body["pools"].as_array().unwrap();
        assert_eq!(pools.len(), 2);
        assert_eq!(pools[0]["server_id"], "alpha");
        assert_eq!(pools[1]["server_id"], "beta");
        assert_eq!(body["errors"].as_array().unwrap().len(), 0);

        admin_task.abort();
        task_a.abort();
        task_b.abort();
        let _ = admin_task.await;
        let _ = task_a.await;
        let _ = task_b.await;
        std::fs::remove_dir_all(dir).unwrap();
    }
}

async fn get_routes(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let selection = state.store.read_user_routing().map_err(|error| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            error.to_string(),
        )
    })?;
    let servers = user_route_groups_from_selection(&selection);
    Ok(Json(serde_json::json!({ "servers": servers })))
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RoutesUpdateRequest {
    pub servers: Vec<UserRouteGroupView>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutesUpdateResult {
    pub ok: bool,
    pub backup: Option<String>,
    pub revision_seq: u64,
    pub servers: Vec<UserRouteGroupView>,
}

async fn put_routes(
    State(state): State<AppState>,
    Json(request): Json<RoutesUpdateRequest>,
) -> Result<Json<RoutesUpdateResult>, (axum::http::StatusCode, String)> {
    let mut selection = state.store.read_user_routing().map_err(|error| {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            error.to_string(),
        )
    })?;
    for group in &request.servers {
        apply_user_route_group_view(&mut selection, group)
            .map_err(|error| (axum::http::StatusCode::BAD_REQUEST, error))?;
    }
    let outcome = state
        .store
        .commit_user_routing_with_backup(
            &selection,
            "route.update",
            request.reason.as_deref().unwrap_or("webui routes update"),
        )
        .map_err(project_routes_commit_error)?;
    let servers = user_route_groups_from_selection(&selection);
    Ok(Json(RoutesUpdateResult {
        ok: true,
        backup: outcome
            .backup
            .as_ref()
            .map(|path| path.display().to_string()),
        revision_seq: outcome.revision.seq,
        servers,
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct RoutesValidateResult {
    pub ok: bool,
    pub error: Option<String>,
    pub servers: Vec<UserRouteGroupView>,
}

async fn validate_routes(
    State(state): State<AppState>,
    Json(request): Json<RoutesUpdateRequest>,
) -> Json<RoutesValidateResult> {
    let mut selection = match state.store.read_user_routing() {
        Ok(selection) => selection,
        Err(error) => {
            return Json(RoutesValidateResult {
                ok: false,
                error: Some(error.to_string()),
                servers: Vec::new(),
            });
        }
    };
    for group in &request.servers {
        if let Err(error) = apply_user_route_group_view(&mut selection, group) {
            return Json(RoutesValidateResult {
                ok: false,
                error: Some(error),
                servers: Vec::new(),
            });
        }
    }
    match state.store.validate_user_routing(selection.clone()) {
        Ok(_) => Json(RoutesValidateResult {
            ok: true,
            error: None,
            servers: user_route_groups_from_selection(&selection),
        }),
        Err(error) => Json(RoutesValidateResult {
            ok: false,
            error: Some(error.to_string()),
            servers: Vec::new(),
        }),
    }
}

#[cfg(test)]
mod routes_commit_error_projection_tests {
    use super::*;

    #[test]
    fn commit_error_table_projects_each_declared_row() {
        for (key, expected) in [
            (
                RoutesCommitErrorKey::Config,
                RoutesCommitErrorClass::ClientError,
            ),
            (
                RoutesCommitErrorKey::Revision,
                RoutesCommitErrorClass::ClientError,
            ),
            (
                RoutesCommitErrorKey::Io,
                RoutesCommitErrorClass::ClientError,
            ),
            (
                RoutesCommitErrorKey::RevisionAfterReplace,
                RoutesCommitErrorClass::ServerError,
            ),
        ] {
            let row = routecodex_v3_config::table_fsm::select(&ROUTES_COMMIT_ERROR_HTTP, |row| {
                row.0 == key
            });
            assert_eq!(row, Some(&(key, expected)), "table row for {key:?}");
        }
    }

    #[test]
    fn client_error_status_is_owned_by_the_calling_endpoint() {
        let revision = V3ConfigMgmtError::Revision("revision store: disk full".into());
        assert_eq!(
            project_routes_commit_error_with(&revision, axum::http::StatusCode::BAD_REQUEST).0,
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            project_routes_commit_error_with(
                &revision,
                axum::http::StatusCode::UNPROCESSABLE_ENTITY
            )
            .0,
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
            "provider bind keeps its own client-error status for non-commit causes"
        );

        let replaced = V3ConfigMgmtError::RevisionAfterReplace {
            path: "config.toml".into(),
            cause: "revision store: expected value at line 1 column 1".into(),
        };
        for client_error in [
            axum::http::StatusCode::BAD_REQUEST,
            axum::http::StatusCode::UNPROCESSABLE_ENTITY,
        ] {
            assert_eq!(
                project_routes_commit_error_with(&replaced, client_error).0,
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "partial commit is server-side regardless of the endpoint"
            );
        }
    }

    #[test]
    fn commit_errors_map_to_table_status_and_keep_cause_text() {
        let config = V3ConfigMgmtError::Config("bad candidate".into());
        assert_eq!(
            project_routes_commit_error(config.clone()),
            (axum::http::StatusCode::BAD_REQUEST, config.to_string())
        );

        let replaced = V3ConfigMgmtError::RevisionAfterReplace {
            path: "config.toml".into(),
            cause: "revision store: expected value at line 1 column 1".into(),
        };
        let (status, body) = project_routes_commit_error(replaced.clone());
        assert_eq!(status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, replaced.to_string());
        assert!(body.contains("was replaced but the revision entry failed"));
        assert!(body.contains("expected value at line 1 column 1"));
    }
}
