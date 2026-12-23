// feature_id: v3.admin_api
//! Deployment control plane: environment projection, doctor self-check, runtime lifecycle.
//!
//! Read-only projections derive from the existing typed sources (Config Core authoring +
//! compiled manifest, managed lifecycle instance records, installed binary). Mutating
//! endpoints delegate to the official lifecycle CLI for the served config path.

use crate::AppState;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use routecodex_v3_config::lifecycle_fsm::{
    derive_managed_display_state, enabled_lifecycle_operations, parse_managed_run_state,
    V3ManagedLifecycleEnabledOp, V3ManagedLifecycleOpContext,
};
use routecodex_v3_config_mgmt::{list_provider_ids, read_provider_file};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Managed lifecycle state root rule, owned by `routecodex-v3-lifecycle`:
/// `$ROUTECODEX_V3_STATE_DIR` else `$HOME/.rcc/state/runtime-lifecycle/v3`.
// @table:decisions object=ManagedInstanceActiveStates module=admin-deploy
const MANAGED_INSTANCE_ACTIVE_STATES: &[(&str, bool)] =
    &[("running", true), ("starting", true), ("stopping", true)];
// @table:decisions object=ProcStatusDeadStates module=admin-deploy
const PROC_STATUS_DEAD_STATES: &[(&str, bool)] =
    &[("Z", true), ("z", true), ("X", true), ("x", true)];

fn deploy_table_contains(table: &[(&str, bool)], value: &str) -> bool {
    routecodex_v3_config::table_fsm::select(table, |&(row, _)| row == value).is_some()
}

const LIFECYCLE_STATE_DIR_ENV: &str = "ROUTECODEX_V3_STATE_DIR";
/// Hooks sidecar process record inside the managed instance dir, owned by
/// `routecodex-v3-lifecycle::hooks_sidecar::HOOKS_SIDECAR_PROCESS_FILE`.
const HOOKS_SIDECAR_PID_FILE: &str = "hooks-sidecar.pid";
const HOOKS_SIDECAR_SOCKET_FILE: &str = "hooks-sidecar.sock";
/// Per-listener request-records retention threshold, owned by
/// `routecodex-v3-server::webui_observability::V3_WEBUI_HISTORY_MAX_BYTES`.
const REQUEST_RECORDS_HISTORY_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const OUTPUT_TAIL_LINES: usize = 12;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/environment", get(environment))
        .route("/api/environment/doctor", post(doctor))
        .route("/api/runtime/restart", post(restart_runtime))
        .route("/api/admin/session", get(admin_session))
}

// ---------------------------------------------------------------------------
// GET /api/admin/session
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct AdminSession {
    pub token: String,
}

async fn admin_session(
    State(state): State<AppState>,
) -> Result<Json<AdminSession>, (StatusCode, Json<serde_json::Value>)> {
    match state.admin_token.as_deref() {
        Some(token) => Ok(Json(AdminSession {
            token: token.to_string(),
        })),
        None => Err((
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "error_code": "admin_token_unavailable",
                "error": "local admin token is not provisioned; mutating admin endpoints fail closed",
            })),
        )),
    }
}

// ---------------------------------------------------------------------------
// GET /api/environment
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct EnvironmentProjection {
    pub generated_at_epoch_ms: u64,
    pub admin: AdminProjection,
    pub binary: BinaryProjection,
    pub config: ConfigProjection,
    pub instance: Option<ManagedInstanceProjection>,
    pub instances: Vec<String>,
    pub listeners: Vec<ListenerHealthProjection>,
    pub logs: Vec<LogFileProjection>,
    pub hooks_sidecar: Option<HooksSidecarProjection>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AdminProjection {
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BinaryProjection {
    pub path: String,
    pub version: Option<String>,
    pub sha256: Option<String>,
    pub size_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigProjection {
    pub path: String,
    pub sha256: Option<String>,
    pub server_count: Option<usize>,
    pub provider_count: Option<usize>,
    pub route_group_count: Option<usize>,
    pub debug_log_file: Option<String>,
    pub servers: Vec<ServerProjection>,
    pub providers: Vec<ProviderProjection>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServerProjection {
    pub id: String,
    pub enabled: bool,
    pub bind: String,
    pub port: u16,
    pub routing_group: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderProjection {
    pub id: String,
    pub enabled: bool,
    pub provider_type: String,
    pub base_url: String,
    pub interfaces: Vec<ProviderInterfaceProjection>,
    pub model_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderInterfaceProjection {
    pub id: String,
    pub enabled: bool,
    pub provider_type: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ListenerHealthProjection {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
    pub url: String,
    pub reachable: bool,
    pub http_status: Option<u16>,
    pub status: Option<String>,
    pub build_version: Option<String>,
    pub manifest_version: Option<u64>,
    pub reported_server_id: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedInstanceProjection {
    pub state_root: String,
    pub instance_dir: String,
    pub instance_id: String,
    pub config_match: bool,
    pub config_path: Option<String>,
    pub config_digest: Option<String>,
    pub executable_path: Option<String>,
    pub state: Option<String>,
    pub display_state: String,
    #[serde(rename = "availableOperations")]
    pub available_operations: Vec<V3ManagedLifecycleEnabledOp>,
    pub status_updated_at_epoch_ms: Option<u64>,
    pub status_detail: Option<serde_json::Value>,
    pub pid: Option<u32>,
    pub pid_alive: Option<bool>,
    pub start_nonce: Option<String>,
    pub started_at_epoch_ms: Option<u64>,
    pub listeners: Vec<ManagedListenerProjection>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagedListenerProjection {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogFileProjection {
    pub path: String,
    pub exists: bool,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HooksSidecarProjection {
    pub pid_file: String,
    pub pid_file_present: bool,
    pub socket_file: String,
    pub socket_present: bool,
}

async fn environment(State(state): State<AppState>) -> Json<EnvironmentProjection> {
    Json(build_environment(&state).await)
}

async fn build_environment(state: &AppState) -> EnvironmentProjection {
    let binary = read_binary_projection();
    let config = read_config_projection(state);
    let instances = read_instance_records();
    let instance = select_and_project_instance(&instances, &state.config_path);
    let listeners = probe_listeners(&config.servers).await;
    let logs = collect_log_files(&state.config_path, &config);
    let hooks_sidecar = instance.as_ref().map(|instance| HooksSidecarProjection {
        pid_file: Path::new(&instance.instance_dir)
            .join(HOOKS_SIDECAR_PID_FILE)
            .display()
            .to_string(),
        pid_file_present: Path::new(&instance.instance_dir)
            .join(HOOKS_SIDECAR_PID_FILE)
            .is_file(),
        socket_file: Path::new(&instance.instance_dir)
            .join(HOOKS_SIDECAR_SOCKET_FILE)
            .display()
            .to_string(),
        socket_present: Path::new(&instance.instance_dir)
            .join(HOOKS_SIDECAR_SOCKET_FILE)
            .exists(),
    });
    EnvironmentProjection {
        generated_at_epoch_ms: epoch_ms(),
        admin: project_admin(state),
        binary,
        config,
        instance,
        instances: instances
            .iter()
            .map(|record| record.instance_id.clone())
            .collect(),
        listeners,
        logs,
        hooks_sidecar,
    }
}

fn project_admin(state: &AppState) -> AdminProjection {
    // Authoring truth for the admin listener (the published manifest drops this section).
    match state.store.read_authoring() {
        Ok(authoring) => AdminProjection {
            enabled: authoring.admin_webui.enabled,
            bind: authoring.admin_webui.bind.clone(),
            port: authoring.admin_webui.port,
            source: "config.authoring.admin_webui".to_string(),
        },
        Err(error) => AdminProjection {
            enabled: false,
            bind: String::new(),
            port: 0,
            source: format!("unavailable: {error}"),
        },
    }
}

fn read_binary_projection() -> BinaryProjection {
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            return BinaryProjection {
                path: String::new(),
                version: None,
                sha256: None,
                size_bytes: None,
                error: Some(format!("current_exe failed: {error}")),
            };
        }
    };
    let version =
        routecodex_v3_config::resolve_routecodex_package_version_from_executable(&executable);
    match std::fs::read(&executable) {
        Ok(bytes) => BinaryProjection {
            path: executable.display().to_string(),
            version,
            sha256: Some(format!("{:x}", Sha256::digest(&bytes))),
            size_bytes: Some(bytes.len() as u64),
            error: None,
        },
        Err(error) => BinaryProjection {
            path: executable.display().to_string(),
            version,
            sha256: None,
            size_bytes: None,
            error: Some(format!("read {} failed: {error}", executable.display())),
        },
    }
}

fn read_config_projection(state: &AppState) -> ConfigProjection {
    let config_path = state.config_path.display().to_string();
    let sha256 = std::fs::read(&state.config_path)
        .map(|bytes| format!("{:x}", Sha256::digest(&bytes)))
        .ok();
    let authoring = match state.store.read_authoring() {
        Ok(authoring) => authoring,
        Err(error) => {
            return ConfigProjection {
                path: config_path,
                sha256,
                server_count: None,
                provider_count: None,
                route_group_count: None,
                debug_log_file: None,
                servers: Vec::new(),
                providers: Vec::new(),
                error: Some(format!("config authoring read failed: {error}")),
            };
        }
    };
    match state.store.validate(&authoring) {
        Ok(manifest) => ConfigProjection {
            path: config_path,
            sha256,
            server_count: Some(manifest.servers.len()),
            provider_count: Some(manifest.providers.len()),
            route_group_count: Some(manifest.route_groups.len()),
            debug_log_file: manifest.debug.log_file.clone(),
            servers: manifest
                .servers
                .values()
                .map(|server| ServerProjection {
                    id: server.id.clone(),
                    enabled: server.enabled,
                    bind: server.bind.clone(),
                    port: server.port,
                    routing_group: server.routing_group.clone(),
                })
                .collect(),
            providers: manifest
                .providers
                .values()
                .map(|provider| ProviderProjection {
                    id: provider.id.clone(),
                    enabled: provider.enabled,
                    provider_type: provider.provider_type.clone(),
                    base_url: provider.base_url.clone(),
                    interfaces: provider
                        .interfaces
                        .values()
                        .map(|interface| ProviderInterfaceProjection {
                            id: interface.id.clone(),
                            enabled: interface.enabled,
                            provider_type: interface.provider_type.clone(),
                            base_url: interface.base_url.clone(),
                        })
                        .collect(),
                    model_count: provider.models.len(),
                })
                .collect(),
            error: None,
        },
        Err(error) => ConfigProjection {
            path: config_path,
            sha256,
            server_count: None,
            provider_count: None,
            route_group_count: None,
            debug_log_file: None,
            servers: Vec::new(),
            providers: Vec::new(),
            error: Some(format!("config compile failed: {error}")),
        },
    }
}

async fn probe_listeners(servers: &[ServerProjection]) -> Vec<ListenerHealthProjection> {
    let client = reqwest::Client::builder()
        .timeout(HEALTH_PROBE_TIMEOUT)
        .build();
    let client = match client {
        Ok(client) => client,
        Err(error) => {
            return servers
                .iter()
                .filter(|server| server.enabled)
                .map(|server| ListenerHealthProjection {
                    server_id: server.id.clone(),
                    bind: server.bind.clone(),
                    port: server.port,
                    url: format!("http://127.0.0.1:{}/health", server.port),
                    reachable: false,
                    http_status: None,
                    status: None,
                    build_version: None,
                    manifest_version: None,
                    reported_server_id: None,
                    error: Some(format!("http client build failed: {error}")),
                })
                .collect();
        }
    };
    let mut projections = Vec::new();
    for server in servers.iter().filter(|server| server.enabled) {
        let url = format!("http://127.0.0.1:{}/health", server.port);
        let mut projection = ListenerHealthProjection {
            server_id: server.id.clone(),
            bind: server.bind.clone(),
            port: server.port,
            url: url.clone(),
            reachable: false,
            http_status: None,
            status: None,
            build_version: None,
            manifest_version: None,
            reported_server_id: None,
            error: None,
        };
        match client.get(&url).send().await {
            Ok(response) => {
                let http_status = response.status().as_u16();
                projection.http_status = Some(http_status);
                projection.reachable = response.status().is_success();
                match response.text().await {
                    Ok(text) => match serde_json::from_str::<ListenerHealthBody>(&text) {
                        Ok(body) => {
                            projection.status = body.status;
                            projection.build_version = body.build_version;
                            projection.manifest_version = body.manifest_version;
                            projection.reported_server_id = body.server_id;
                            if !projection.reachable {
                                projection.error =
                                    Some(format!("listener returned HTTP {http_status}"));
                            }
                        }
                        Err(error) => {
                            projection.error = Some(format!(
                                "listener /health body is not the typed health projection: {error}"
                            ));
                        }
                    },
                    Err(error) => {
                        projection.error =
                            Some(format!("listener /health body read failed: {error}"));
                    }
                }
            }
            Err(error) => {
                projection.error = Some(format!("listener /health unreachable: {error}"));
            }
        }
        projections.push(projection);
    }
    projections
}

fn collect_log_files(config_path: &Path, config: &ConfigProjection) -> Vec<LogFileProjection> {
    let config_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let mut paths: BTreeSet<PathBuf> = BTreeSet::new();
    match config.debug_log_file.as_deref() {
        Some(log_file) => {
            let path = PathBuf::from(log_file);
            paths.insert(if path.is_absolute() {
                path
            } else {
                config_dir.join(path)
            });
        }
        None => {
            for server in config.servers.iter().filter(|server| server.enabled) {
                paths.insert(
                    config_dir
                        .join("logs")
                        .join(format!("server-v3-{}.log", server.port)),
                );
            }
        }
    }
    paths
        .into_iter()
        .map(|path| {
            let metadata = std::fs::metadata(&path);
            LogFileProjection {
                exists: metadata.is_ok(),
                size_bytes: metadata.ok().map(|metadata| metadata.len()),
                path: path.display().to_string(),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Managed lifecycle instance records (read-only projection of the lifecycle state root)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ManagedInstanceDeclaration {
    instance_id: String,
    #[serde(default)]
    config_path: String,
    #[serde(default)]
    config_digest: String,
    #[serde(default)]
    executable_path: String,
    #[serde(default)]
    listeners: Vec<ManagedListenerDeclaration>,
}

#[derive(Debug, Deserialize)]
struct ManagedListenerDeclaration {
    #[serde(default)]
    server_id: String,
    #[serde(default)]
    bind: String,
    port: u16,
}

#[derive(Debug, Deserialize)]
struct ManagedStatusRecord {
    #[serde(default)]
    state: String,
    #[serde(default)]
    updated_at_epoch_ms: u64,
    #[serde(default)]
    detail: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ManagedPidCache {
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    start_nonce: String,
    #[serde(default)]
    started_at_epoch_ms: u64,
    #[serde(default)]
    process_start_token: Option<String>,
}

#[derive(Debug)]
struct ManagedInstanceRecord {
    instance_id: String,
    dir: PathBuf,
    declaration: Result<ManagedInstanceDeclaration, String>,
    status: Result<ManagedStatusRecord, String>,
    pid_cache: Result<ManagedPidCache, String>,
}

fn managed_state_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(LIFECYCLE_STATE_DIR_ENV) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home)
            .join(".rcc")
            .join("state")
            .join("runtime-lifecycle")
            .join("v3")
    })
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| format!("{} read failed: {error}", path.display()))?;
    serde_json::from_str(&raw).map_err(|error| format!("{} parse failed: {error}", path.display()))
}

fn read_instance_records() -> Vec<ManagedInstanceRecord> {
    let Some(state_root) = managed_state_root() else {
        return Vec::new();
    };
    let instances_root = state_root.join("instances");
    let Ok(entries) = std::fs::read_dir(&instances_root) else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        records.push(ManagedInstanceRecord {
            instance_id: entry.file_name().to_string_lossy().to_string(),
            declaration: read_json(&dir.join("instance.json")),
            status: read_json(&dir.join("status.json")),
            pid_cache: read_json(&dir.join("pid.cache")),
            dir,
        });
    }
    records.sort_by(|left, right| left.instance_id.cmp(&right.instance_id));
    records
}

#[derive(Clone)]
enum RawPidProbe {
    Dead,
    #[cfg(any(target_os = "linux", test))]
    Linux(ProcTokenProbe<u64>),
    #[cfg(any(target_os = "windows", test))]
    Windows(ProcTokenProbe<u64>),
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    Unix {
        is_alive: bool,
        macos: ProcTokenProbe<String>,
        linux: ProcTokenProbe<u64>,
        windows: ProcTokenProbe<u64>,
    },
}

fn capture_host_pid_probe(pid: u32) -> RawPidProbe {
    if pid == 0 {
        return RawPidProbe::Dead;
    }
    #[cfg(target_os = "linux")]
    {
        return RawPidProbe::Linux(linux_proc_probe(pid));
    }
    #[cfg(target_os = "windows")]
    {
        return RawPidProbe::Windows(windows_process_start_probe(pid));
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        if !pid_is_alive(pid) {
            return RawPidProbe::Dead;
        }
        let macos = macos_process_start_probe(pid);
        if matches!(macos, ProcTokenProbe::Dead) {
            return RawPidProbe::Dead;
        }
        RawPidProbe::Unix {
            is_alive: true,
            macos,
            linux: ProcTokenProbe::Unverified,
            windows: ProcTokenProbe::Unverified,
        }
    }
}

fn evaluate_raw_pid_probe(
    raw: &RawPidProbe,
    pid: u32,
    expected_token: Option<&str>,
) -> PidOwnershipLiveness {
    match raw {
        RawPidProbe::Dead => PidOwnershipLiveness::Dead,
        #[cfg(any(target_os = "linux", test))]
        RawPidProbe::Linux(probe) => {
            pid_ownership_liveness_linux(pid, expected_token, |_| probe.clone())
        }
        #[cfg(any(target_os = "windows", test))]
        RawPidProbe::Windows(probe) => {
            pid_ownership_liveness_windows(pid, expected_token, |_| probe.clone())
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        RawPidProbe::Unix {
            is_alive,
            macos,
            linux,
            windows,
        } => {
            if !*is_alive || matches!(macos, ProcTokenProbe::Dead) {
                return PidOwnershipLiveness::Dead;
            }
            verify_start_token(
                pid,
                expected_token,
                |_| macos.clone(),
                |_| linux.clone(),
                |_| windows.clone(),
            )
        }
    }
}

fn select_and_project_instance(
    records: &[ManagedInstanceRecord],
    served_config_path: &Path,
) -> Option<ManagedInstanceProjection> {
    select_and_project_instance_with(records, served_config_path, &capture_host_pid_probe)
}

fn select_and_project_instance_with(
    records: &[ManagedInstanceRecord],
    served_config_path: &Path,
    probe_for_pid: &dyn Fn(u32) -> RawPidProbe,
) -> Option<ManagedInstanceProjection> {
    let cache = std::cell::RefCell::new(std::collections::HashMap::<u32, RawPidProbe>::new());
    let cached_liveness = |pid: u32, token: Option<&str>| -> PidOwnershipLiveness {
        let raw = {
            let existing = cache.borrow().get(&pid).cloned();
            if let Some(raw) = existing {
                raw
            } else {
                let raw = probe_for_pid(pid);
                cache.borrow_mut().insert(pid, raw.clone());
                raw
            }
        };
        evaluate_raw_pid_probe(&raw, pid, token)
    };
    select_instance_with(records, served_config_path, &cached_liveness)
        .map(|record| project_instance_with(record, served_config_path, &cached_liveness))
}

#[cfg(test)]
fn select_instance<'a>(
    records: &'a [ManagedInstanceRecord],
    served_config_path: &Path,
) -> Option<&'a ManagedInstanceRecord> {
    select_instance_with(records, served_config_path, &pid_ownership_liveness)
}

fn select_instance_with<'a>(
    records: &'a [ManagedInstanceRecord],
    served_config_path: &Path,
    liveness_for: &dyn Fn(u32, Option<&str>) -> PidOwnershipLiveness,
) -> Option<&'a ManagedInstanceRecord> {
    let served = std::fs::canonicalize(served_config_path).ok();
    if let Some(served) = served.as_deref() {
        if let Some(record) = records
            .iter()
            .filter(|record| {
                record
                    .declaration
                    .as_ref()
                    .ok()
                    .and_then(|declaration| std::fs::canonicalize(&declaration.config_path).ok())
                    .as_deref()
                    == Some(served)
            })
            .max_by_key(|record| instance_liveness_rank_with(record, liveness_for))
        {
            return Some(record);
        }
    }
    records
        .iter()
        .max_by_key(|record| instance_updated_at(record))
}

fn instance_liveness_rank_with(
    record: &ManagedInstanceRecord,
    liveness_for: &dyn Fn(u32, Option<&str>) -> PidOwnershipLiveness,
) -> (bool, bool, bool, bool, bool, bool, u64) {
    let state = record.status.as_ref().map(|status| status.state.as_str());
    let is_running = matches!(state, Ok("running"));
    let is_active =
        state.is_ok_and(|state| deploy_table_contains(MANAGED_INSTANCE_ACTIVE_STATES, state));
    let liveness = record
        .pid_cache
        .as_ref()
        .ok()
        .filter(|cache| cache.pid > 0)
        .map(|cache| liveness_for(cache.pid, cache.process_start_token.as_deref()))
        .unwrap_or(PidOwnershipLiveness::Dead);
    let has_pid = record.pid_cache.is_ok();
    (
        liveness == PidOwnershipLiveness::AliveVerified && is_active,
        liveness == PidOwnershipLiveness::AliveVerified,
        liveness != PidOwnershipLiveness::Dead && is_active,
        is_running,
        liveness != PidOwnershipLiveness::Dead,
        has_pid,
        instance_updated_at(record),
    )
}

fn instance_updated_at(record: &ManagedInstanceRecord) -> u64 {
    if let Ok(status) = &record.status {
        if status.updated_at_epoch_ms > 0 {
            return status.updated_at_epoch_ms;
        }
    }
    if let Ok(pid_cache) = &record.pid_cache {
        return pid_cache.started_at_epoch_ms;
    }
    std::fs::metadata(&record.dir)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
fn project_instance(
    record: &ManagedInstanceRecord,
    served_config_path: &Path,
) -> ManagedInstanceProjection {
    project_instance_with(record, served_config_path, &pid_ownership_liveness)
}

fn project_instance_with(
    record: &ManagedInstanceRecord,
    served_config_path: &Path,
    liveness_for: &dyn Fn(u32, Option<&str>) -> PidOwnershipLiveness,
) -> ManagedInstanceProjection {
    let mut errors = Vec::new();
    let declaration = record.declaration.as_ref().inspect_err(|error| {
        errors.push((*error).clone());
    });
    let status = record.status.as_ref().inspect_err(|error| {
        errors.push((*error).clone());
    });
    let pid_cache = record.pid_cache.as_ref().inspect_err(|error| {
        errors.push((*error).clone());
    });
    let config_match = match declaration {
        Ok(declaration) => {
            if declaration.instance_id != record.instance_id {
                errors.push(format!(
                    "instance.json declares instance_id {} but lives in directory {}",
                    declaration.instance_id, record.instance_id
                ));
            }
            match (
                std::fs::canonicalize(&declaration.config_path).ok(),
                std::fs::canonicalize(served_config_path).ok(),
            ) {
                (Some(declared), Some(served)) => declared == served,
                _ => false,
            }
        }
        Err(_) => false,
    };
    let pid = pid_cache.ok().map(|cache| cache.pid).filter(|pid| *pid > 0);
    let pid_alive =
        pid_cache
            .ok()
            .filter(|cache| cache.pid > 0)
            .and_then(|cache| {
                match liveness_for(cache.pid, cache.process_start_token.as_deref()) {
                    PidOwnershipLiveness::AliveVerified => Some(true),
                    PidOwnershipLiveness::Dead => Some(false),
                    PidOwnershipLiveness::AliveUnverified => None,
                }
            });
    let raw_state = status.ok().map(|status| status.state.clone());
    let parsed_state = parse_managed_run_state(raw_state.as_deref());
    let lifecycle_ctx = V3ManagedLifecycleOpContext {
        pid_alive,
        config_match,
    };
    let display_state = derive_managed_display_state(parsed_state, pid_alive).to_string();
    let available_operations = enabled_lifecycle_operations(parsed_state, &lifecycle_ctx);
    ManagedInstanceProjection {
        state_root: managed_state_root()
            .map(|root| root.display().to_string())
            .unwrap_or_default(),
        instance_dir: record.dir.display().to_string(),
        instance_id: record.instance_id.clone(),
        config_match,
        config_path: declaration
            .ok()
            .map(|declaration| declaration.config_path.clone()),
        config_digest: declaration
            .ok()
            .map(|declaration| declaration.config_digest.clone()),
        executable_path: declaration
            .ok()
            .map(|declaration| declaration.executable_path.clone()),
        state: raw_state,
        display_state,
        available_operations,
        status_updated_at_epoch_ms: status
            .ok()
            .map(|status| status.updated_at_epoch_ms)
            .filter(|value| *value > 0),
        status_detail: status.ok().and_then(|status| status.detail.clone()),
        pid,
        pid_alive,
        start_nonce: pid_cache
            .ok()
            .map(|cache| cache.start_nonce.clone())
            .filter(|value| !value.is_empty()),
        started_at_epoch_ms: pid_cache
            .ok()
            .map(|cache| cache.started_at_epoch_ms)
            .filter(|value| *value > 0),
        listeners: declaration
            .ok()
            .map(|declaration| {
                declaration
                    .listeners
                    .iter()
                    .map(|listener| ManagedListenerProjection {
                        server_id: listener.server_id.clone(),
                        bind: listener.bind.clone(),
                        port: listener.port,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        errors,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PidOwnershipLiveness {
    Dead,
    AliveUnverified,
    AliveVerified,
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn run_ps(args: &[&str]) -> Option<String> {
    for program in ["ps", "/bin/ps", "/usr/bin/ps"] {
        match Command::new(program).args(args).output() {
            Ok(output) if output.status.success() => {
                return Some(String::from_utf8_lossy(&output.stdout).trim().to_string());
            }
            Ok(_) => return None,
            Err(_) => continue,
        }
    }
    None
}

#[cfg(target_os = "windows")]
mod win32_proc {
    #[repr(C)]
    pub(super) struct FileTime {
        pub(super) dw_low_date_time: u32,
        pub(super) dw_high_date_time: u32,
    }

    pub(super) const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    pub(super) const SYNCHRONIZE: u32 = 0x0010_0000;
    pub(super) const WAIT_OBJECT_0: u32 = 0x0000_0000;
    pub(super) const WAIT_TIMEOUT: u32 = 0x0000_0102;
    pub(super) const ERROR_ACCESS_DENIED: u32 = 5;

    #[link(name = "kernel32")]
    extern "system" {
        pub(super) fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut core::ffi::c_void;
        pub(super) fn WaitForSingleObject(handle: *mut core::ffi::c_void, milliseconds: u32)
            -> u32;
        pub(super) fn GetProcessTimes(
            process: *mut core::ffi::c_void,
            creation_time: *mut FileTime,
            exit_time: *mut FileTime,
            kernel_time: *mut FileTime,
            user_time: *mut FileTime,
        ) -> i32;
        pub(super) fn CloseHandle(object: *mut core::ffi::c_void) -> i32;
        pub(super) fn GetLastError() -> u32;
    }
}

#[cfg(any(not(any(target_os = "linux", target_os = "windows")), test))]
fn parse_ps_stat_is_live(stat_out: &str) -> bool {
    let trimmed = stat_out.trim();
    !trimmed.is_empty() && !matches!(trimmed.chars().next(), Some('Z' | 'z' | 'X' | 'x'))
}

/// Explicit-PID liveness check via `ps -o stat=` (never a pattern kill, never reads `/proc`).
/// Rejects zombie (`Z`) / dead (`X`) states on macOS/BSD.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let pid_text = pid.to_string();
    run_ps(&["-p", &pid_text, "-o", "stat="]).is_some_and(|out| parse_ps_stat_is_live(&out))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ProcTokenProbe<T> {
    Live(T),
    Dead,
    Unverified,
}

#[cfg(any(target_os = "windows", test))]
fn windows_eval_wait_and_times(
    wait_status: u32,
    exit_low: u32,
    exit_high: u32,
    creation_low: u32,
    creation_high: u32,
) -> ProcTokenProbe<u64> {
    const WIN_WAIT_OBJECT_0: u32 = 0x0000_0000;
    const WIN_WAIT_TIMEOUT: u32 = 0x0000_0102;
    if wait_status == WIN_WAIT_OBJECT_0 || exit_low != 0 || exit_high != 0 {
        return ProcTokenProbe::Dead;
    }
    if wait_status != WIN_WAIT_TIMEOUT {
        return ProcTokenProbe::Unverified;
    }
    ProcTokenProbe::Live((u64::from(creation_high) << 32) | u64::from(creation_low))
}

#[cfg(target_os = "windows")]
fn windows_process_start_probe(pid: u32) -> ProcTokenProbe<u64> {
    if pid == 0 {
        return ProcTokenProbe::Dead;
    }
    unsafe {
        let handle = win32_proc::OpenProcess(
            win32_proc::PROCESS_QUERY_LIMITED_INFORMATION | win32_proc::SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            return if win32_proc::GetLastError() == win32_proc::ERROR_ACCESS_DENIED {
                ProcTokenProbe::Unverified
            } else {
                ProcTokenProbe::Dead
            };
        }
        let wait_status = win32_proc::WaitForSingleObject(handle, 0);
        if wait_status == win32_proc::WAIT_OBJECT_0 {
            win32_proc::CloseHandle(handle);
            return ProcTokenProbe::Dead;
        }
        if wait_status != win32_proc::WAIT_TIMEOUT {
            win32_proc::CloseHandle(handle);
            return ProcTokenProbe::Unverified;
        }
        let mut creation = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut exit = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut kernel = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let mut user = win32_proc::FileTime {
            dw_low_date_time: 0,
            dw_high_date_time: 0,
        };
        let got_times =
            win32_proc::GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
                != 0;
        win32_proc::CloseHandle(handle);
        if !got_times {
            return ProcTokenProbe::Unverified;
        }
        windows_eval_wait_and_times(
            wait_status,
            exit.dw_low_date_time,
            exit.dw_high_date_time,
            creation.dw_low_date_time,
            creation.dw_high_date_time,
        )
    }
}

#[cfg(all(not(target_os = "windows"), test))]
fn windows_process_start_probe(_pid: u32) -> ProcTokenProbe<u64> {
    ProcTokenProbe::Unverified
}

#[cfg(target_os = "macos")]
fn macos_process_start_probe(pid: u32) -> ProcTokenProbe<String> {
    if pid == 0 {
        return ProcTokenProbe::Dead;
    }
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int,
        )
    };
    if size <= 0 {
        return if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            ProcTokenProbe::Dead
        } else {
            ProcTokenProbe::Unverified
        };
    }
    if size != std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int {
        return ProcTokenProbe::Unverified;
    }
    // `SZOMB` (`pbi_status == 5` in macOS `<sys/proc.h>`) or mismatched PID confirms process exit.
    if info.pbi_pid != pid || info.pbi_status == 5 {
        return ProcTokenProbe::Dead;
    }
    ProcTokenProbe::Live(format!(
        "macos:{}:{}",
        info.pbi_start_tvsec, info.pbi_start_tvusec
    ))
}

#[cfg(all(not(target_os = "macos"), test))]
fn macos_process_start_probe(_pid: u32) -> ProcTokenProbe<String> {
    ProcTokenProbe::Unverified
}

#[cfg(any(target_os = "linux", test))]
fn linux_proc_stat_start_ticks_if_live(stat: &str) -> ProcTokenProbe<u64> {
    let Some((_, fields)) = stat.rsplit_once(") ") else {
        return ProcTokenProbe::Unverified;
    };
    let mut parts = fields.split_whitespace();
    let Some(state) = parts.next() else {
        return ProcTokenProbe::Unverified;
    };
    if deploy_table_contains(PROC_STATUS_DEAD_STATES, state) {
        return ProcTokenProbe::Dead;
    }
    // `state` is field #3; field #22 (`starttime`) is 18 fields further along.
    match parts.nth(18).and_then(|value| value.parse::<u64>().ok()) {
        Some(ticks) => ProcTokenProbe::Live(ticks),
        None => ProcTokenProbe::Unverified,
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_proc_probe_stat_result(stat_res: Result<String, std::io::Error>) -> ProcTokenProbe<u64> {
    match stat_res {
        Ok(stat) => linux_proc_stat_start_ticks_if_live(&stat),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => ProcTokenProbe::Dead,
        Err(_) => ProcTokenProbe::Unverified,
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_proc_probe(pid: u32) -> ProcTokenProbe<u64> {
    linux_proc_probe_stat_result(std::fs::read_to_string(format!("/proc/{pid}/stat")))
}

fn verify_start_token(
    pid: u32,
    expected_token: Option<&str>,
    macos_lookup: impl FnOnce(u32) -> ProcTokenProbe<String>,
    linux_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
    windows_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
) -> PidOwnershipLiveness {
    let Some(token) = expected_token.map(str::trim).filter(|t| !t.is_empty()) else {
        return PidOwnershipLiveness::AliveUnverified;
    };
    if token.starts_with("macos:") {
        let Some(parts) = token.strip_prefix("macos:").and_then(|rest| {
            let mut it = rest.split(':');
            let sec = it.next()?.parse::<u64>().ok()?;
            let usec = it.next()?.parse::<u64>().ok()?;
            if it.next().is_some() {
                return None;
            }
            Some((sec, usec))
        }) else {
            return PidOwnershipLiveness::Dead;
        };
        let normalized = format!("macos:{}:{}", parts.0, parts.1);
        return match macos_lookup(pid) {
            ProcTokenProbe::Live(actual) if actual == normalized => {
                PidOwnershipLiveness::AliveVerified
            }
            ProcTokenProbe::Live(_) | ProcTokenProbe::Dead => PidOwnershipLiveness::Dead,
            ProcTokenProbe::Unverified => PidOwnershipLiveness::AliveUnverified,
        };
    }
    if let Some(rest) = token.strip_prefix("linux:") {
        let Ok(expected_ticks) = rest.parse::<u64>() else {
            return PidOwnershipLiveness::Dead;
        };
        return match linux_lookup(pid) {
            ProcTokenProbe::Live(actual_ticks) if actual_ticks == expected_ticks => {
                PidOwnershipLiveness::AliveVerified
            }
            ProcTokenProbe::Live(_) | ProcTokenProbe::Dead => PidOwnershipLiveness::Dead,
            ProcTokenProbe::Unverified => PidOwnershipLiveness::AliveUnverified,
        };
    }
    if let Some(rest) = token.strip_prefix("windows:") {
        let Ok(expected_ticks) = rest.parse::<u64>() else {
            return PidOwnershipLiveness::Dead;
        };
        return match windows_lookup(pid) {
            ProcTokenProbe::Live(actual_ticks) if actual_ticks == expected_ticks => {
                PidOwnershipLiveness::AliveVerified
            }
            ProcTokenProbe::Live(_) | ProcTokenProbe::Dead => PidOwnershipLiveness::Dead,
            ProcTokenProbe::Unverified => PidOwnershipLiveness::AliveUnverified,
        };
    }
    PidOwnershipLiveness::AliveUnverified
}

#[cfg(any(target_os = "linux", test))]
fn pid_ownership_liveness_linux(
    pid: u32,
    expected_token: Option<&str>,
    linux_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
) -> PidOwnershipLiveness {
    if pid == 0 {
        return PidOwnershipLiveness::Dead;
    }
    match linux_lookup(pid) {
        ProcTokenProbe::Dead => PidOwnershipLiveness::Dead,
        ProcTokenProbe::Live(ticks) => verify_start_token(
            pid,
            expected_token,
            |_| ProcTokenProbe::Unverified,
            |_| ProcTokenProbe::Live(ticks),
            |_| ProcTokenProbe::Unverified,
        ),
        // Single `/proc/{pid}/stat` read only: do not re-invoke `ps` over procfs when
        // procfs returned permission-denied or unparseable fields; surface unverified.
        ProcTokenProbe::Unverified => PidOwnershipLiveness::AliveUnverified,
    }
}

#[cfg(any(target_os = "windows", test))]
fn pid_ownership_liveness_windows(
    pid: u32,
    expected_token: Option<&str>,
    windows_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
) -> PidOwnershipLiveness {
    if pid == 0 {
        return PidOwnershipLiveness::Dead;
    }
    match windows_lookup(pid) {
        ProcTokenProbe::Dead => PidOwnershipLiveness::Dead,
        ProcTokenProbe::Live(ticks) => verify_start_token(
            pid,
            expected_token,
            |_| ProcTokenProbe::Unverified,
            |_| ProcTokenProbe::Unverified,
            |_| ProcTokenProbe::Live(ticks),
        ),
        // Single handle probe only: surface WAIT_FAILED / ERROR_ACCESS_DENIED / GetProcessTimes
        // failure directly as AliveUnverified instead of opening a second handle.
        ProcTokenProbe::Unverified => PidOwnershipLiveness::AliveUnverified,
    }
}

#[cfg(test)]
fn pid_ownership_liveness_with(
    pid: u32,
    expected_token: Option<&str>,
    is_alive: impl FnOnce(u32) -> bool,
    macos_lookup: impl FnOnce(u32) -> ProcTokenProbe<String>,
    linux_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
    windows_lookup: impl FnOnce(u32) -> ProcTokenProbe<u64>,
) -> PidOwnershipLiveness {
    #[cfg(target_os = "linux")]
    {
        let _ = (&is_alive, &macos_lookup, &windows_lookup);
        return pid_ownership_liveness_linux(pid, expected_token, linux_lookup);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (&is_alive, &macos_lookup, &linux_lookup);
        return pid_ownership_liveness_windows(pid, expected_token, windows_lookup);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        if !is_alive(pid) {
            return PidOwnershipLiveness::Dead;
        }
        let macos_probe = macos_lookup(pid);
        if matches!(macos_probe, ProcTokenProbe::Dead) {
            return PidOwnershipLiveness::Dead;
        }
        verify_start_token(
            pid,
            expected_token,
            |_| macos_probe,
            linux_lookup,
            windows_lookup,
        )
    }
}

#[cfg(test)]
fn pid_ownership_liveness(pid: u32, expected_token: Option<&str>) -> PidOwnershipLiveness {
    #[cfg(target_os = "linux")]
    {
        return pid_ownership_liveness_linux(pid, expected_token, linux_proc_probe);
    }
    #[cfg(target_os = "windows")]
    {
        return pid_ownership_liveness_windows(pid, expected_token, windows_process_start_probe);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        pid_ownership_liveness_with(
            pid,
            expected_token,
            pid_is_alive,
            macos_process_start_probe,
            linux_proc_probe,
            windows_process_start_probe,
        )
    }
}

// ---------------------------------------------------------------------------
// POST /api/environment/doctor
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct DoctorItem {
    pub id: String,
    pub status: String,
    pub detail: String,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    pub generated_at_epoch_ms: u64,
    pub status: String,
    pub items: Vec<DoctorItem>,
}

async fn doctor(State(state): State<AppState>) -> Json<DoctorReport> {
    Json(build_doctor(&state).await)
}

fn append_instance_pid_consistency_item(
    items: &mut Vec<DoctorItem>,
    instance: &ManagedInstanceProjection,
    mut make_item: impl FnMut(&str, &str, String, Option<&str>) -> DoctorItem,
) {
    let state_name = instance.state.as_deref().unwrap_or("unknown");
    match (state_name, instance.pid, instance.pid_alive) {
        ("running", Some(pid), Some(true)) => items.push(make_item(
            "instance.pid_consistency",
            "pass",
            format!(
                "instance {} is running with live PID {pid}",
                instance.instance_id
            ),
            None,
        )),
        ("running", Some(pid), Some(false)) => items.push(make_item(
            "instance.pid_consistency",
            "fail",
            format!(
                "instance {} reports state running but PID {pid} is not alive",
                instance.instance_id
            ),
            Some("restart the runtime to republish a live instance record"),
        )),
        ("running", Some(pid), None) => items.push(make_item(
            "instance.pid_consistency",
            "warn",
            format!(
                "instance {} reports state running for PID {pid}, but OS start-token ownership could not be verified",
                instance.instance_id
            ),
            Some("inspect process permissions or restart the runtime under the owning user"),
        )),
        ("running", None, _) => items.push(make_item(
            "instance.pid_consistency",
            "fail",
            format!(
                "instance {} reports state running but no usable pid.cache exists",
                instance.instance_id
            ),
            Some("restart the runtime to republish a live instance record"),
        )),
        (state_name, Some(pid), Some(true)) => items.push(make_item(
            "instance.pid_consistency",
            "warn",
            format!(
                "instance {} reports state {state_name} but PID {pid} is still alive",
                instance.instance_id
            ),
            Some("inspect the managed instance before restarting it"),
        )),
        (state_name, Some(pid), None) => items.push(make_item(
            "instance.pid_consistency",
            "warn",
            format!(
                "instance {} reports state {state_name} with unverified PID {pid}",
                instance.instance_id
            ),
            Some("inspect process permissions before assuming PID ownership"),
        )),
        (state_name, _, _) => items.push(make_item(
            "instance.pid_consistency",
            "pass",
            format!(
                "instance {} reports state {state_name} with no live managed PID",
                instance.instance_id
            ),
            None,
        )),
    }
}

async fn build_doctor(state: &AppState) -> DoctorReport {
    let environment = build_environment(state).await;
    let mut items: Vec<DoctorItem> = Vec::new();

    // 1. config compile
    match &environment.config.error {
        None => items.push(item(
            "config.compile",
            "pass",
            format!(
                "config compiled: {} server(s), {} provider(s), {} route group(s)",
                environment.config.server_count.unwrap_or(0),
                environment.config.provider_count.unwrap_or(0),
                environment.config.route_group_count.unwrap_or(0),
            ),
            None,
        )),
        Some(error) => items.push(item(
            "config.compile",
            "fail",
            error.clone(),
            Some("fix the reported compile error and re-run doctor"),
        )),
    }

    // 2. per-listener health + build_version equality with the installed binary
    if environment.listeners.is_empty() && environment.config.error.is_none() {
        items.push(item(
            "listener.inventory",
            "warn",
            "no enabled server listener is declared by the served config".to_string(),
            Some("declare at least one [servers.<id>] block"),
        ));
    }
    for listener in &environment.listeners {
        if listener.reachable {
            items.push(item(
                &format!("listener.{}.reachable", listener.server_id),
                "pass",
                format!(
                    "GET {} returned HTTP {}",
                    listener.url,
                    listener.http_status.unwrap_or(0)
                ),
                None,
            ));
        } else {
            items.push(item(
                &format!("listener.{}.reachable", listener.server_id),
                "fail",
                format!(
                    "GET {} is not reachable: {}",
                    listener.url,
                    listener.error.as_deref().unwrap_or("unknown error")
                ),
                Some("start the runtime with `rccv3 restart -c <served config>`"),
            ));
        }
        let installed = environment.binary.version.as_deref();
        match (listener.build_version.as_deref(), installed) {
            (Some(observed), Some(installed)) if observed == installed => items.push(item(
                &format!("listener.{}.build_version", listener.server_id),
                "pass",
                format!("listener build_version {observed} matches the installed binary"),
                None,
            )),
            (Some(observed), Some(installed)) => items.push(item(
                &format!("listener.{}.build_version", listener.server_id),
                "fail",
                format!(
                    "listener build_version {observed} differs from the installed binary {installed} (install/run drift)"
                ),
                Some("reinstall the CLI and restart the runtime so the listener loads the installed binary"),
            )),
            (Some(observed), None) => items.push(item(
                &format!("listener.{}.build_version", listener.server_id),
                "warn",
                format!("listener reports build_version {observed} but the installed binary version is unknown"),
                None,
            )),
            (None, _) => items.push(item(
                &format!("listener.{}.build_version", listener.server_id),
                "warn",
                "listener /health did not report build_version".to_string(),
                None,
            )),
        }
    }

    // 3. managed instance status.json vs live PID consistency
    match &environment.instance {
        None => items.push(item(
            "instance.pid_consistency",
            "warn",
            format!(
                "no managed lifecycle instance record under {}",
                managed_state_root()
                    .map(|root| root.display().to_string())
                    .unwrap_or_else(|| "<unknown state root>".to_string())
            ),
            Some("start the managed runtime: `rccv3 restart -c <served config>`"),
        )),
        Some(instance) => {
            if !instance.config_match {
                items.push(item(
                    "instance.config_match",
                    "warn",
                    format!(
                        "managed instance {} was not published for the served config; its instance.json points at {}",
                        instance.instance_id,
                        instance.config_path.as_deref().unwrap_or("unknown")
                    ),
                    Some("restart the served config so the instance declaration matches it"),
                ));
            }
            append_instance_pid_consistency_item(&mut items, instance, &mut item);
        }
    }

    // 4. default-config-path ambiguity
    items.push(default_config_path_item(state));

    // 5. admin port vs declared server ports
    items.push(admin_port_conflict_item(&environment));

    // 6. provider inventory
    items.extend(provider_inventory_items(state, &environment));

    // 7. per-port request-records JSONL size vs the 64MB halving threshold
    items.extend(request_records_size_items(state, &environment));

    // 8. local admin token provisioning
    match state.admin_token.as_deref() {
        Some(_) => items.push(item(
            "admin.token",
            "pass",
            "local admin token is provisioned; mutating endpoints require it".to_string(),
            None,
        )),
        None => items.push(item(
            "admin.token",
            "fail",
            "local admin token is not provisioned; mutating endpoints fail closed with 503".to_string(),
            Some(
                "make the config directory writable so <config_dir>/state/admin-token (0600) can be created, then restart the admin",
            ),
        )),
    }

    DoctorReport {
        generated_at_epoch_ms: epoch_ms(),
        status: aggregate_status(&items),
        items,
    }
}

fn aggregate_status(items: &[DoctorItem]) -> String {
    if items.iter().any(|item| item.status == "fail") {
        return "fail".to_string();
    }
    if items.iter().any(|item| item.status == "warn") {
        return "warn".to_string();
    }
    "pass".to_string()
}

fn item(
    id: &str,
    status: &str,
    detail: impl Into<String>,
    remediation: Option<&str>,
) -> DoctorItem {
    DoctorItem {
        id: id.to_string(),
        status: status.to_string(),
        detail: detail.into(),
        remediation: remediation.map(str::to_string),
    }
}

fn default_config_path_item(state: &AppState) -> DoctorItem {
    let Some(home) = std::env::var_os("HOME") else {
        return item(
            "config.default_path_ambiguity",
            "warn",
            "HOME is unset, so the default config path cannot be checked".to_string(),
            None,
        );
    };
    let default_path = PathBuf::from(&home).join(".rcc").join("config.toml");
    let legacy_path = PathBuf::from(&home).join(".rcc").join("config.v3.toml");
    let served = std::fs::canonicalize(&state.config_path).ok();
    let default_exists = default_path.is_file();
    let legacy_exists = legacy_path.is_file();
    let served_is_default = served.is_some()
        && std::fs::canonicalize(&default_path).ok().as_deref() == served.as_deref();
    if default_exists && legacy_exists {
        return item(
            "config.default_path_ambiguity",
            "warn",
            format!(
                "both {} and {} exist; the admin serves {}",
                default_path.display(),
                legacy_path.display(),
                state.config_path.display()
            ),
            Some("keep one config path as the single source and remove or rename the other"),
        );
    }
    if !served_is_default && default_exists {
        return item(
            "config.default_path_ambiguity",
            "warn",
            format!(
                "the admin serves {} but the CLI default {} exists",
                state.config_path.display(),
                default_path.display()
            ),
            Some(
                "run CLI commands with `-c <served config>` or point the admin at the default path",
            ),
        );
    }
    item(
        "config.default_path_ambiguity",
        "pass",
        format!(
            "served config {} is the only default-path candidate present",
            state.config_path.display()
        ),
        None,
    )
}

fn admin_port_conflict_item(environment: &EnvironmentProjection) -> DoctorItem {
    if !environment.admin.enabled || environment.admin.port == 0 {
        return item(
            "admin.port_conflict",
            "warn",
            format!(
                "admin listener bind/port is unavailable ({})",
                environment.admin.source
            ),
            None,
        );
    }
    let conflicts: Vec<String> = environment
        .config
        .servers
        .iter()
        .filter(|server| server.enabled && server.port == environment.admin.port)
        .map(|server| format!("{} ({}:{})", server.id, server.bind, server.port))
        .collect();
    if conflicts.is_empty() {
        return item(
            "admin.port_conflict",
            "pass",
            format!(
                "admin listener {}:{} shares no port with an enabled server",
                environment.admin.bind, environment.admin.port
            ),
            None,
        );
    }
    item(
        "admin.port_conflict",
        "fail",
        format!(
            "admin listener port {} collides with enabled server(s): {}",
            environment.admin.port,
            conflicts.join(", ")
        ),
        Some("change the admin_webui port or the colliding server port"),
    )
}

fn provider_inventory_items(
    state: &AppState,
    environment: &EnvironmentProjection,
) -> Vec<DoctorItem> {
    let config_dir = state.config_path.parent().unwrap_or_else(|| Path::new("."));
    let present = match list_provider_ids(config_dir) {
        Ok(ids) => ids,
        Err(error) => {
            return vec![item(
                "provider.inventory",
                "fail",
                error,
                Some("make the provider directory readable"),
            )];
        }
    };
    let mut items = Vec::new();
    let referenced: BTreeSet<String> = environment
        .config
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect();
    let missing: Vec<String> = referenced
        .iter()
        .filter(|id| !present.contains(id))
        .cloned()
        .collect();
    if missing.is_empty() {
        items.push(item(
            "provider.inventory.referenced_missing",
            "pass",
            format!(
                "all {} referenced provider(s) have a config file",
                referenced.len()
            ),
            None,
        ));
    } else {
        items.push(item(
            "provider.inventory.referenced_missing",
            "fail",
            format!(
                "referenced provider(s) without a config file under {}: {}",
                config_dir.join("provider").display(),
                missing.join(", ")
            ),
            Some("create the missing provider file or remove the routing reference"),
        ));
    }
    let unreferenced: Vec<String> = present
        .iter()
        .filter(|id| !referenced.contains(*id))
        .cloned()
        .collect();
    if unreferenced.is_empty() {
        items.push(item(
            "provider.inventory.unreferenced",
            "pass",
            "no provider file is left unreferenced".to_string(),
            None,
        ));
    } else {
        items.push(item(
            "provider.inventory.unreferenced",
            "warn",
            format!(
                "provider file(s) not referenced by any route: {}",
                unreferenced.join(", ")
            ),
            Some("reference them from a route pool or remove them"),
        ));
    }
    for id in &present {
        let entry = match read_provider_file(config_dir, id) {
            Ok(entry) => entry,
            Err(error) => {
                items.push(item(
                    &format!("provider.{id}.parse"),
                    "fail",
                    error,
                    Some("fix the provider file so it parses as a v2 provider config"),
                ));
                continue;
            }
        };
        let is_referenced = referenced.contains(id);
        if entry.config.provider.models.is_empty() {
            items.push(item(
                &format!("provider.{id}.models"),
                if is_referenced { "fail" } else { "warn" },
                format!("provider {id} declares an empty model list"),
                Some("declare at least one [provider.models.<model>] entry"),
            ));
        }
        let auth = &entry.config.provider.auth;
        let has_handle = auth.api_key.is_some()
            || auth.env.is_some()
            || auth.token_file.is_some()
            || auth.secret_file.is_some()
            || auth
                .entries
                .as_ref()
                .is_some_and(|entries| !entries.is_empty());
        if !has_handle {
            items.push(item(
                &format!("provider.{id}.auth"),
                if is_referenced { "fail" } else { "warn" },
                format!("provider {id} declares no auth handle (apiKey/env/tokenFile/secretFile/entries)"),
                Some("declare a provider auth handle so provider requests can authenticate"),
            ));
        }
    }
    items
}

fn request_records_size_items(
    state: &AppState,
    environment: &EnvironmentProjection,
) -> Vec<DoctorItem> {
    let mut items = Vec::new();
    for server in environment
        .config
        .servers
        .iter()
        .filter(|server| server.enabled)
    {
        let path = routecodex_v3_config::v3_webui_observability_store_path(
            &state.config_path,
            environment.config.debug_log_file.as_deref(),
            server.port,
        );
        let size = std::fs::metadata(&path).map(|metadata| metadata.len()).ok();
        match size {
            None => items.push(item(
                &format!("request_records.{}.size", server.port),
                "pass",
                format!("{} is absent (no request records persisted yet)", path.display()),
                None,
            )),
            Some(bytes) if bytes >= REQUEST_RECORDS_HISTORY_LIMIT_BYTES => items.push(item(
                &format!("request_records.{}.size", server.port),
                "warn",
                format!(
                    "{} is {bytes} bytes, at or above the {REQUEST_RECORDS_HISTORY_LIMIT_BYTES} byte retention threshold",
                    path.display()
                ),
                Some("verify the runtime retention owner is running; a live server halves the store when it exceeds the limit"),
            )),
            Some(bytes) => items.push(item(
                &format!("request_records.{}.size", server.port),
                "pass",
                format!(
                    "{} is {bytes} bytes, below the {REQUEST_RECORDS_HISTORY_LIMIT_BYTES} byte retention threshold",
                    path.display()
                ),
                None,
            )),
        }
    }
    items
}

#[derive(Debug, Deserialize)]
struct ListenerHealthBody {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    build_version: Option<String>,
    #[serde(default)]
    manifest_version: Option<u64>,
    #[serde(default)]
    server_id: Option<String>,
}

// ---------------------------------------------------------------------------
// POST /api/runtime/restart
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct RestartResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout_tail: Option<String>,
    pub stderr_tail: Option<String>,
    pub duration_ms: u64,
    pub executable: Option<String>,
    pub command: Option<String>,
    pub error: Option<String>,
}

async fn restart_runtime(State(state): State<AppState>) -> Json<RestartResult> {
    Json(run_lifecycle_restart(&state.config_path).await)
}

/// Resolve the managed lifecycle CLI: sibling of the running executable first, then PATH.
pub fn resolve_lifecycle_executable() -> Option<PathBuf> {
    let sibling_dir = std::env::current_exe()
        .ok()
        .and_then(|executable| executable.parent().map(Path::to_path_buf));
    let path_env = std::env::var_os("PATH");
    resolve_lifecycle_executable_in(sibling_dir.as_deref(), path_env.as_deref())
}

/// Pure resolution helper (no environment access) so the search rule stays testable.
pub fn resolve_lifecycle_executable_in(
    sibling_dir: Option<&Path>,
    path_env: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(dir) = sibling_dir {
        if let Some(candidate) = lifecycle_candidate_in(dir) {
            return Some(candidate);
        }
    }
    for dir in std::env::split_paths(path_env?) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if let Some(candidate) = lifecycle_candidate_in(&dir) {
            return Some(candidate);
        }
    }
    None
}

fn lifecycle_candidate_in(dir: &Path) -> Option<PathBuf> {
    for name in ["rccv3", "rccv3.exe"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) async fn run_lifecycle_restart(config_path: &Path) -> RestartResult {
    let Some(executable) = resolve_lifecycle_executable() else {
        return RestartResult {
            ok: false,
            exit_code: None,
            stdout_tail: None,
            stderr_tail: None,
            duration_ms: 0,
            executable: None,
            command: None,
            error: Some(
                "managed lifecycle CLI `rccv3` was not found next to the running executable or on PATH; restart was not attempted"
                    .to_string(),
            ),
        };
    };
    let command_line = format!(
        "{} restart -c {}",
        executable.display(),
        config_path.display()
    );
    let started = Instant::now();
    let executable_for_task = executable.clone();
    let config_for_task = config_path.to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(&executable_for_task)
            .arg("restart")
            .arg("-c")
            .arg(&config_for_task)
            .output()
    })
    .await;
    let duration_ms = started.elapsed().as_millis() as u64;
    match output {
        Ok(Ok(output)) => {
            let ok = output.status.success();
            RestartResult {
                ok,
                exit_code: output.status.code(),
                stdout_tail: tail_of(&output.stdout),
                stderr_tail: tail_of(&output.stderr),
                duration_ms,
                executable: Some(executable.display().to_string()),
                command: Some(command_line),
                error: if ok {
                    None
                } else {
                    Some(format!(
                        "`rccv3 restart -c {}` exited with {:?}",
                        config_path.display(),
                        output.status.code()
                    ))
                },
            }
        }
        Ok(Err(error)) => RestartResult {
            ok: false,
            exit_code: None,
            stdout_tail: None,
            stderr_tail: None,
            duration_ms,
            executable: Some(executable.display().to_string()),
            command: Some(command_line.clone()),
            error: Some(format!("failed to execute `{command_line}`: {error}")),
        },
        Err(error) => RestartResult {
            ok: false,
            exit_code: None,
            stdout_tail: None,
            stderr_tail: None,
            duration_ms,
            executable: Some(executable.display().to_string()),
            command: Some(command_line),
            error: Some(format!("restart task failed: {error}")),
        },
    }
}

pub(crate) fn tail_of(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let tail: Vec<&str> = text.lines().rev().take(OUTPUT_TAIL_LINES).collect();
    Some(tail.iter().rev().cloned().collect::<Vec<_>>().join("\n"))
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod instance_selection_tests {
    use super::*;

    fn instance_record(
        dir: &Path,
        instance_id: &str,
        config_path: &Path,
        state: &str,
        updated_at_epoch_ms: u64,
        pid: Option<u32>,
        process_start_token: Option<&str>,
    ) -> ManagedInstanceRecord {
        ManagedInstanceRecord {
            instance_id: instance_id.to_string(),
            dir: dir.join(instance_id),
            declaration: Ok(ManagedInstanceDeclaration {
                instance_id: instance_id.to_string(),
                config_path: config_path.display().to_string(),
                config_digest: "abc".to_string(),
                executable_path: "/tmp/rccv3".to_string(),
                listeners: Vec::new(),
            }),
            status: Ok(ManagedStatusRecord {
                state: state.to_string(),
                updated_at_epoch_ms,
                detail: None,
            }),
            pid_cache: match pid {
                Some(pid) => Ok(ManagedPidCache {
                    pid,
                    start_nonce: "nonce".to_string(),
                    started_at_epoch_ms: updated_at_epoch_ms,
                    process_start_token: process_start_token.map(str::to_string),
                }),
                None => Err("missing pid.cache".to_string()),
            },
        }
    }

    #[test]
    fn select_instance_prefers_live_pid_over_stale_running_and_preserves_nomatch_timestamp_fallback(
    ) {
        let dir = std::env::temp_dir().join(format!("rcc-select-inst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        let other_path = dir.join("other.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();
        std::fs::write(&other_path, "version = 3\n").unwrap();
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "__nonexistent_liveness_probe__"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn exited helper");
        let dead_pid = child.id();
        let _ = child.wait();
        let live_pid = std::process::id();
        let live_token = match macos_process_start_probe(live_pid) {
            ProcTokenProbe::Live(token) => Some(token),
            ProcTokenProbe::Dead | ProcTokenProbe::Unverified => None,
        }
        .or_else(|| match linux_proc_probe(live_pid) {
            ProcTokenProbe::Live(ticks) => Some(format!("linux:{ticks}")),
            ProcTokenProbe::Dead | ProcTokenProbe::Unverified => None,
        })
        .or_else(|| match windows_process_start_probe(live_pid) {
            ProcTokenProbe::Live(ticks) => Some(format!("windows:{ticks}")),
            ProcTokenProbe::Dead | ProcTokenProbe::Unverified => None,
        })
        .expect("host start token must resolve for current process");
        assert_eq!(
            pid_ownership_liveness(live_pid, Some(&live_token)),
            PidOwnershipLiveness::AliveVerified
        );
        let stale_recycled_token = match live_token.as_str() {
            token if token.starts_with("macos:") => {
                let mut parts = token.split(':');
                let _ = parts.next();
                let sec = parts.next().unwrap_or("1");
                let usec: u64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                format!("macos:{sec}:{}", usec.wrapping_add(1))
            }
            token if token.starts_with("windows:") => "windows:1".to_string(),
            _ => "linux:1".to_string(),
        };
        assert_eq!(
            pid_ownership_liveness(live_pid, Some(&stale_recycled_token)),
            PidOwnershipLiveness::Dead
        );

        let records = vec![
            instance_record(&dir, "v3-0222", &config_path, "stopped", 1000, None, None),
            instance_record(
                &dir,
                "v3-c6c3",
                &config_path,
                "running",
                2000,
                Some(live_pid),
                Some(&live_token),
            ),
            instance_record(
                &dir,
                "v3-dead",
                &config_path,
                "running",
                9000,
                Some(dead_pid),
                None,
            ),
            instance_record(
                &dir,
                "v3-recycled",
                &config_path,
                "running",
                9500,
                Some(live_pid),
                Some(&stale_recycled_token),
            ),
        ];
        let selected = select_instance(&records, &config_path).expect("selected instance");
        assert_eq!(selected.instance_id, "v3-c6c3");
        let recycled_proj = project_instance(&records[3], &config_path);
        assert_eq!(recycled_proj.pid_alive, Some(false));

        let nomatch_records = vec![
            instance_record(
                &dir,
                "v3-old-running",
                &other_path,
                "running",
                1000,
                Some(live_pid),
                Some(&live_token),
            ),
            instance_record(
                &dir,
                "v3-newest-stopped",
                &other_path,
                "stopped",
                5000,
                None,
                None,
            ),
        ];
        let selected = select_instance(&nomatch_records, &config_path).expect("selected instance");
        assert_eq!(selected.instance_id, "v3-newest-stopped");

        let transition_records = vec![
            instance_record(
                &dir,
                "v3-stale-running",
                &config_path,
                "running",
                9500,
                Some(dead_pid),
                None,
            ),
            instance_record(
                &dir,
                "v3-live-starting",
                &config_path,
                "starting",
                2000,
                Some(live_pid),
                Some(&live_token),
            ),
        ];
        let transition_selected =
            select_instance(&transition_records, &config_path).expect("transition instance");
        assert_eq!(transition_selected.instance_id, "v3-live-starting");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deterministic_ranking_rejects_zombie_running_in_favor_of_verified_starting() {
        let dir = std::env::temp_dir().join(format!("rcc-select-zombie-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        // Linux zombie (`Z`) and `ps` `Z+` states must fail liveness before token comparison,
        // while unparseable live procfs lines must degrade to Unverified rather than Dead.
        let zombie_stat = "101 (rccv3) Z 1 101 101 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654 0 0";
        assert_eq!(
            linux_proc_stat_start_ticks_if_live(zombie_stat),
            ProcTokenProbe::Dead
        );
        assert_eq!(
            linux_proc_stat_start_ticks_if_live("102 (rccv3) S malformed"),
            ProcTokenProbe::Unverified
        );
        assert_eq!(
            linux_proc_probe_stat_result(Ok("102 (rccv3) S malformed".to_string())),
            ProcTokenProbe::Unverified
        );
        assert_eq!(
            linux_proc_stat_start_ticks_if_live(
                "102 (rccv3) S 1 102 102 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987655 0 0"
            ),
            ProcTokenProbe::Live(987655)
        );
        #[cfg(not(target_os = "windows"))]
        {
            assert!(!parse_ps_stat_is_live("Z+"));
            assert!(!parse_ps_stat_is_live("Z"));
            assert!(!parse_ps_stat_is_live("X"));
            assert!(parse_ps_stat_is_live("Ss"));
        }

        let records = vec![
            instance_record(
                &dir,
                "v3-zombie-running",
                &config_path,
                "running",
                9500,
                Some(101),
                Some("linux:987654"),
            ),
            instance_record(
                &dir,
                "v3-live-starting",
                &config_path,
                "starting",
                2000,
                Some(102),
                Some("linux:987655"),
            ),
        ];
        let liveness = |pid: u32, token: Option<&str>| -> PidOwnershipLiveness {
            match pid {
                // Observing a zombie `Z` stat in `/proc/<pid>/stat` must return `Dead` on every host.
                101 => pid_ownership_liveness_linux(pid, token, |_| {
                    linux_proc_probe_stat_result(Ok(zombie_stat.to_string()))
                }),
                102 => pid_ownership_liveness_linux(pid, token, |_| {
                    linux_proc_probe_stat_result(Ok(
                        "102 (rccv3) S 1 102 102 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987655 0 0"
                            .to_string(),
                    ))
                }),
                _ => PidOwnershipLiveness::Dead,
            }
        };
        assert_eq!(
            liveness(101, Some("linux:987654")),
            PidOwnershipLiveness::Dead
        );
        assert_eq!(
            project_instance_with(&records[0], &config_path, &liveness).pid_alive,
            Some(false)
        );
        assert_eq!(
            liveness(102, Some("linux:987655")),
            PidOwnershipLiveness::AliveVerified
        );
        let selected =
            select_instance_with(&records, &config_path, &liveness).expect("selected instance");
        assert_eq!(selected.instance_id, "v3-live-starting");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_start_token_matching_and_recycled_pid_cases() {
        assert_eq!(
            verify_start_token(
                4242,
                Some("windows:133700000000000000"),
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Live(133700000000000000)
            ),
            PidOwnershipLiveness::AliveVerified
        );
        assert_eq!(
            verify_start_token(
                4242,
                Some("windows:133700000000000001"),
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Live(133700000000000000)
            ),
            PidOwnershipLiveness::Dead
        );
        assert_eq!(
            verify_start_token(
                4242,
                Some("windows:bad"),
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Live(133700000000000000)
            ),
            PidOwnershipLiveness::Dead
        );
        assert_eq!(
            verify_start_token(
                4242,
                Some("windows:133700000000000000"),
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Dead
            ),
            PidOwnershipLiveness::Dead
        );
        assert_eq!(
            verify_start_token(
                4242,
                Some("windows:133700000000000000"),
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified
            ),
            PidOwnershipLiveness::AliveUnverified
        );
        assert_eq!(
            verify_start_token(
                4242,
                Some("macos:1700000000:123"),
                |_| ProcTokenProbe::Dead,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified
            ),
            PidOwnershipLiveness::Dead
        );
    }

    #[test]
    fn linux_unverified_probe_performs_single_stat_read_and_preserves_unverified() {
        let stat_reads = std::cell::Cell::new(0usize);
        let result = pid_ownership_liveness_linux(4242, Some("linux:12345"), |_| {
            stat_reads.set(stat_reads.get() + 1);
            ProcTokenProbe::Unverified
        });
        assert_eq!(result, PidOwnershipLiveness::AliveUnverified);
        assert_eq!(stat_reads.get(), 1);

        let malformed_token_reads = std::cell::Cell::new(0usize);
        let malformed_result =
            pid_ownership_liveness_linux(4242, Some("linux:not-a-number"), |_| {
                malformed_token_reads.set(malformed_token_reads.get() + 1);
                ProcTokenProbe::Unverified
            });
        assert_eq!(malformed_result, PidOwnershipLiveness::AliveUnverified);
        assert_eq!(malformed_token_reads.get(), 1);

        let unparseable_stat_reads = std::cell::Cell::new(0usize);
        let unparseable_result = pid_ownership_liveness_linux(4242, Some("linux:12345"), |_| {
            unparseable_stat_reads.set(unparseable_stat_reads.get() + 1);
            linux_proc_probe_stat_result(Ok("4242 (rccv3) S broken-fields".to_string()))
        });
        assert_eq!(unparseable_result, PidOwnershipLiveness::AliveUnverified);
        assert_eq!(unparseable_stat_reads.get(), 1);

        let enoent_result = pid_ownership_liveness_linux(4242, Some("linux:12345"), |_| {
            linux_proc_probe_stat_result(Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "missing",
            )))
        });
        assert_eq!(enoent_result, PidOwnershipLiveness::Dead);
    }

    #[test]
    fn windows_wait_status_and_exit_time_semantics() {
        assert_eq!(
            windows_eval_wait_and_times(0x0000_0000, 0, 0, 100, 1),
            ProcTokenProbe::Dead
        );
        assert_eq!(
            windows_eval_wait_and_times(0xFFFF_FFFF, 0, 0, 100, 1),
            ProcTokenProbe::Unverified
        );
        assert_eq!(
            windows_eval_wait_and_times(0x0000_0102, 1, 0, 100, 1),
            ProcTokenProbe::Dead
        );
        assert_eq!(
            windows_eval_wait_and_times(0x0000_0102, 0, 1, 100, 1),
            ProcTokenProbe::Dead
        );
        assert_eq!(
            windows_eval_wait_and_times(0x0000_0102, 0, 0, 2, 1),
            ProcTokenProbe::Live((1u64 << 32) | 2u64)
        );
    }

    #[test]
    fn unverified_pid_maps_to_none_and_warns_in_doctor() {
        let dir = std::env::temp_dir().join(format!("rcc-unverified-pid-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        let record = instance_record(
            &dir,
            "v3-unverified",
            &config_path,
            "running",
            9500,
            Some(4242),
            Some("windows:133700000000000000"),
        );
        let projected = project_instance_with(&record, &config_path, &|_, _| {
            PidOwnershipLiveness::AliveUnverified
        });
        assert_eq!(projected.pid, Some(4242));
        assert_eq!(projected.pid_alive, None);

        let mut items = Vec::new();
        append_instance_pid_consistency_item(&mut items, &projected, |id, status, detail, rem| {
            DoctorItem {
                id: id.to_string(),
                status: status.to_string(),
                detail,
                remediation: rem.map(str::to_string),
            }
        });
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].status, "warn");
        assert!(items[0].detail.contains("could not be verified"));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn select_and_project_instance_probes_each_pid_once() {
        let dir = std::env::temp_dir().join(format!("rcc-select-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        // Two records share the same PID with different start tokens (recycled-PID scenario);
        // the OS probe must still execute at most once per unique PID across selection + projection.
        let records = vec![
            instance_record(
                &dir,
                "v3-stale-recycled",
                &config_path,
                "running",
                9900,
                Some(4242),
                Some("linux:111111"),
            ),
            instance_record(
                &dir,
                "v3-live",
                &config_path,
                "running",
                9500,
                Some(4242),
                Some("linux:987655"),
            ),
        ];
        let probe_calls = std::cell::Cell::new(0usize);
        let probe_pid = |_pid: u32| -> RawPidProbe {
            probe_calls.set(probe_calls.get() + 1);
            RawPidProbe::Linux(ProcTokenProbe::Live(987655))
        };
        let projected = select_and_project_instance_with(&records, &config_path, &probe_pid)
            .expect("selected projection");
        assert_eq!(projected.instance_id, "v3-live");
        assert_eq!(projected.pid_alive, Some(true));
        assert_eq!(
            probe_calls.get(),
            1,
            "selection + projection must probe each unique PID at most once even across different start tokens"
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_wait_failed_single_probe_maps_to_unverified_and_none() {
        let dir = std::env::temp_dir().join(format!("rcc-win-waitfail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        let handle_opens = std::cell::Cell::new(0usize);
        let records = vec![instance_record(
            &dir,
            "v3-win-waitfail",
            &config_path,
            "running",
            9500,
            Some(4242),
            Some("windows:133700000000000000"),
        )];
        let probe_pid = |_pid: u32| -> RawPidProbe {
            handle_opens.set(handle_opens.get() + 1);
            RawPidProbe::Windows(windows_eval_wait_and_times(0xFFFF_FFFF, 0, 0, 100, 1))
        };
        let projected = select_and_project_instance_with(&records, &config_path, &probe_pid)
            .expect("projected instance");
        assert_eq!(handle_opens.get(), 1);
        assert_eq!(projected.pid_alive, None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    #[test]
    fn macos_exit_esrch_between_reads_returns_dead() {
        let dir = std::env::temp_dir().join(format!("rcc-macos-esrch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        let liveness = |pid: u32, token: Option<&str>| -> PidOwnershipLiveness {
            pid_ownership_liveness_with(
                pid,
                token,
                // Simulate initial liveness probe seeing true right before process exits (`ESRCH`).
                |_| true,
                |_| ProcTokenProbe::Dead,
                |_| ProcTokenProbe::Unverified,
                |_| ProcTokenProbe::Unverified,
            )
        };
        assert_eq!(
            liveness(4242, Some("macos:1700000000:123")),
            PidOwnershipLiveness::Dead
        );
        assert_eq!(liveness(4242, None), PidOwnershipLiveness::Dead);
        let record = instance_record(
            &dir,
            "v3-macos-exited",
            &config_path,
            "running",
            9500,
            Some(4242),
            Some("macos:1700000000:123"),
        );
        assert_eq!(
            project_instance_with(&record, &config_path, &liveness).pid_alive,
            Some(false)
        );

        #[cfg(target_os = "macos")]
        {
            let mut child = Command::new(std::env::current_exe().expect("test executable"))
                .args(["--exact", "__nonexistent_esrch_probe__"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("spawn exited helper");
            let dead_pid = child.id();
            let _ = child.wait();
            assert_eq!(macos_process_start_probe(dead_pid), ProcTokenProbe::Dead);
        }

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn windows_exit_between_reads_returns_dead() {
        let dir = std::env::temp_dir().join(format!("rcc-win-exit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.toml");
        std::fs::write(&config_path, "version = 3\n").unwrap();

        let liveness = |pid: u32, token: Option<&str>| -> PidOwnershipLiveness {
            pid_ownership_liveness_windows(pid, token, |_| ProcTokenProbe::Dead)
        };
        assert_eq!(
            liveness(4242, Some("windows:133700000000000000")),
            PidOwnershipLiveness::Dead
        );
        let record = instance_record(
            &dir,
            "v3-win-exited",
            &config_path,
            "running",
            9500,
            Some(4242),
            Some("windows:133700000000000000"),
        );
        assert_eq!(
            project_instance_with(&record, &config_path, &liveness).pid_alive,
            Some(false)
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
