//! Thin single-writer supervisor process and atomic state-file shell.
//!
//! Intended to be listed in `tools/v4-ast-gate/shell-allowlist.json`. All
//! lifecycle state transitions and restart generation gating delegate to
//! `v4_lifecycle_step_circuit()`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pipeline_runtime::ontology::CompositeChip;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};
use tokio::signal::unix::{signal, SignalKind};

use crate::step_circuit::{
    v4_lifecycle_step_circuit, LifecycleStepInput, LifecycleStepOutput,
    DEFAULT_LIFECYCLE_STEP_POLICY,
};
use v4_ontology::states::{ServerSupervisorEvent, ServerSupervisorState};

const STATE_FILE_NAME: &str = "supervisor-state.json";
const SERVER_LOG_FILE_NAME: &str = "server.log";
const ONLY_PORT_ENV: &str = "ROUTECODEX_V4_ONLY_PORT";
const DEFAULT_HEALTH_TIMEOUT_MS: u64 = 15_000;
const POLL_INTERVAL_MS: u64 = 50;
const CHILD_STOP_TIMEOUT_MS: u64 = 5_000;
const LOG_TAIL_LINES: usize = 20;

fn read_only_port_env() -> Option<u16> {
    std::env::var(ONLY_PORT_ENV)
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .filter(|port| *port > 0)
}

fn apply_only_port(cmd: &mut Command, only_port: Option<u16>) {
    if let Some(port) = only_port.or_else(read_only_port_env) {
        cmd.args(["--port", &port.to_string()]);
        cmd.env(ONLY_PORT_ENV, port.to_string());
    }
}

/// Listener endpoint persisted by the supervisor for multi-server health checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenerEndpoint {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
}

/// On-disk snapshot persisted atomically by the supervisor process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorStateRecord {
    pub supervisor_pid: u32,
    pub child_pid: u32,
    pub generation: u64,
    pub bind: String,
    pub port: u16,
    #[serde(default)]
    pub listeners: Vec<ListenerEndpoint>,
    pub config_path: String,
    pub state: String,
}

/// Canonical path to the supervisor state file inside `state_dir`.
pub fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
}

fn server_log_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SERVER_LOG_FILE_NAME)
}

fn open_server_log_append(state_dir: &Path) -> Result<File, String> {
    fs::create_dir_all(state_dir).map_err(|err| {
        format!(
            "failed to create supervisor state dir `{}`: {err}",
            state_dir.display()
        )
    })?;
    let path = server_log_path(state_dir);
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| format!("failed to open server log `{}`: {err}", path.display()))
}

fn log_supervisor_event(state_dir: &Path, event: &str, generation: u64, detail: serde_json::Value) {
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let line = serde_json::json!({
        "ts_ms": ts_ms,
        "component": "supervisor",
        "event": event,
        "generation": generation,
        "supervisor_pid": std::process::id(),
        "detail": detail,
    });
    if let Ok(mut file) = open_server_log_append(state_dir) {
        if let Ok(mut bytes) = serde_json::to_vec(&line) {
            bytes.push(b'\n');
            let _ = file.write_all(&bytes);
        }
    }
}

fn read_log_tail(path: &Path, max_lines: usize) -> String {
    let Ok(content) = fs::read_to_string(path) else {
        return "(no log output)".to_string();
    };
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return "(no log output)".to_string();
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn effective_listeners(rec: &SupervisorStateRecord) -> Vec<ListenerEndpoint> {
    if !rec.listeners.is_empty() {
        return rec.listeners.clone();
    }
    vec![ListenerEndpoint {
        server_id: "default".to_string(),
        bind: rec.bind.clone(),
        port: rec.port,
    }]
}

/// Read and parse `supervisor-state.json` from `state_dir`.
pub fn read_state(state_dir: &Path) -> Result<SupervisorStateRecord, String> {
    let path = state_file_path(state_dir);
    let raw = fs::read_to_string(&path)
        .map_err(|err| format!("failed to read supervisor state `{}`: {err}", path.display()))?;
    serde_json::from_str::<SupervisorStateRecord>(&raw)
        .map_err(|err| format!("failed to parse supervisor state `{}`: {err}", path.display()))
}

/// Atomically persist `rec` via write-temp + fsync + rename inside `state_dir`.
pub fn write_state_atomic(state_dir: &Path, rec: &SupervisorStateRecord) -> Result<(), String> {
    fs::create_dir_all(state_dir).map_err(|err| {
        format!(
            "failed to create supervisor state dir `{}`: {err}",
            state_dir.display()
        )
    })?;
    let target = state_file_path(state_dir);
    let tmp = state_dir.join(format!("{STATE_FILE_NAME}.tmp.{}", std::process::id()));
    let bytes = serde_json::to_vec_pretty(rec).map_err(|e| format!("serialize state: {e}"))?;
    let write_res = (|| -> Result<(), String> {
        let mut file = File::create(&tmp).map_err(|e| format!("create `{}`: {e}", tmp.display()))?;
        file.write_all(&bytes).map_err(|e| format!("write `{}`: {e}", tmp.display()))?;
        file.sync_all().map_err(|e| format!("fsync `{}`: {e}", tmp.display()))?;
        drop(file);
        fs::rename(&tmp, &target).map_err(|e| format!("rename `{}` -> `{}`: {e}", tmp.display(), target.display()))
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

/// Check whether a PID currently exists using signal 0.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    // SAFETY: kill(pid, 0) performs only existence/permission checking.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn send_signal(pid: u32, sig: i32) -> Result<(), String> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(format!("invalid pid {pid} for signal {sig}"));
    }
    // SAFETY: pid has been range-checked for positive i32 and sig is a valid POSIX signal.
    let rc = unsafe { libc::kill(pid as i32, sig) };
    if rc == 0 {
        Ok(())
    } else {
        Err(format!(
            "kill({pid}, {sig}) failed: {}",
            std::io::Error::last_os_error()
        ))
    }
}

fn health_host(bind: &str) -> String {
    match bind {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" => "[::1]".to_string(),
        other if other.contains(':') && !other.starts_with('[') => format!("[{other}]"),
        other => other.to_string(),
    }
}

fn state_label(state: ServerSupervisorState) -> &'static str {
    match state {
        ServerSupervisorState::Stopped => "Stopped",
        ServerSupervisorState::Starting => "Starting",
        ServerSupervisorState::Serving => "Serving",
        ServerSupervisorState::Restarting => "Restarting",
        ServerSupervisorState::Draining => "Draining",
        ServerSupervisorState::Failed => "Failed",
    }
}

fn drive_step(
    supervisor_state: ServerSupervisorState,
    event: ServerSupervisorEvent,
    generation: u64,
    has_healthy_child: bool,
) -> Result<LifecycleStepOutput, String> {
    v4_lifecycle_step_circuit()
        .run(
            &DEFAULT_LIFECYCLE_STEP_POLICY,
            LifecycleStepInput {
                supervisor_state,
                event,
                generation,
                has_healthy_child,
            },
        )
        .and_then(|inner| inner)
}

/// Poll `http://<bind>:<port>/health` until `generation == expected_gen` or timeout.
pub async fn wait_for_generation_health(
    bind: &str,
    port: u16,
    expected_gen: u64,
    timeout_ms: u64,
) -> Result<(), String> {
    let url = format!("http://{}:{port}/health", health_host(bind));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1_000))
        .build()
        .map_err(|err| format!("failed to build health HTTP client: {err}"))?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_detail = "no response yet".to_string();

    while Instant::now() < deadline {
        match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
                Ok(body) => match body.get("generation").and_then(|v| v.as_u64()) {
                    Some(actual) if actual == expected_gen => return Ok(()),
                    other => last_detail = format!("generation mismatch: got {other:?}, expected {expected_gen}"),
                },
                Err(err) => last_detail = format!("invalid health JSON: {err}"),
            },
            Ok(resp) => last_detail = format!("health HTTP {}", resp.status()),
            Err(err) => last_detail = format!("health request error: {err}"),
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }

    Err(format!(
        "timed out after {timeout_ms}ms waiting for {url} generation={expected_gen}: {last_detail}"
    ))
}

async fn wait_for_all_listeners_health(
    listeners: &[ListenerEndpoint],
    expected_gen: u64,
    timeout_ms: u64,
) -> Result<(), String> {
    if listeners.is_empty() {
        return Err("cannot verify health with zero listeners".to_string());
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    for ep in listeners {
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        if remaining_ms == 0 {
            return Err(format!(
                "timed out after {timeout_ms}ms waiting for listener `{}` ({}:{}) generation={expected_gen}",
                ep.server_id, ep.bind, ep.port
            ));
        }
        wait_for_generation_health(&ep.bind, ep.port, expected_gen, remaining_ms)
            .await
            .map_err(|err| format!("listener `{}` health check failed: {err}", ep.server_id))?;
    }
    Ok(())
}

fn spawn_child(
    exe_path: &Path,
    config_path: &Path,
    state_dir: &Path,
    generation: u64,
    supervisor_pid: u32,
    only_port: Option<u16>,
) -> Result<Child, String> {
    let stdout_file = open_server_log_append(state_dir)?;
    let stderr_file = stdout_file
        .try_clone()
        .map_err(|err| format!("failed to clone server log handle: {err}"))?;
    let mut cmd = Command::new(exe_path);
    cmd.args(["server", "serve", "-c"])
        .arg(config_path)
        .args(["--generation", &generation.to_string()])
        .env("ROUTECODEX_V4_SUPERVISOR_PID", supervisor_pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    apply_only_port(&mut cmd, only_port);
    cmd.spawn().map_err(|err| {
        format!(
            "failed to spawn child `{}` (gen {generation}): {err}",
            exe_path.display()
        )
    })
}

async fn stop_child(child: &mut Child) -> Result<(), String> {
    if let Some(pid) = child.id() {
        let _ = send_signal(pid, libc::SIGTERM);
    }
    match tokio::time::timeout(Duration::from_millis(CHILD_STOP_TIMEOUT_MS), child.wait()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(format!("failed waiting for child exit: {err}")),
        Err(_) => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Ok(())
        }
    }
}

fn build_record(
    supervisor_pid: u32,
    child_pid: u32,
    generation: u64,
    listeners: &[ListenerEndpoint],
    config_path: &Path,
    state: ServerSupervisorState,
) -> SupervisorStateRecord {
    let (bind, port) = listeners
        .first()
        .map(|ep| (ep.bind.clone(), ep.port))
        .unwrap_or_default();
    SupervisorStateRecord {
        supervisor_pid,
        child_pid,
        generation,
        bind,
        port,
        listeners: listeners.to_vec(),
        config_path: config_path.display().to_string(),
        state: state_label(state).to_string(),
    }
}

/// Long-running single-writer supervisor loop validating `/health` across ALL
/// listeners on startup and `SIGUSR1` hot restarts.
pub async fn run_supervisor_loop_multi(
    config_path: PathBuf,
    state_dir: PathBuf,
    listeners: Vec<ListenerEndpoint>,
    exe_path: PathBuf,
) -> Result<(), String> {
    let only_port = read_only_port_env();
    run_supervisor_loop_multi_for_port(config_path, state_dir, listeners, exe_path, only_port).await
}

/// Long-running single-writer supervisor loop validating `/health` across ALL
/// selected listeners on startup and `SIGUSR1` hot restarts, propagating `only_port`.
pub async fn run_supervisor_loop_multi_for_port(
    config_path: PathBuf,
    state_dir: PathBuf,
    listeners: Vec<ListenerEndpoint>,
    exe_path: PathBuf,
    only_port: Option<u16>,
) -> Result<(), String> {
    if listeners.is_empty() {
        return Err("supervisor requires at least one listener endpoint".to_string());
    }
    fs::create_dir_all(&state_dir).map_err(|err| {
        format!(
            "failed to create supervisor state dir `{}`: {err}",
            state_dir.display()
        )
    })?;
    let mut sigusr1 = signal(SignalKind::user_defined1())
        .map_err(|err| format!("failed to install SIGUSR1 handler: {err}"))?;
    let mut sigterm = signal(SignalKind::terminate())
        .map_err(|err| format!("failed to install SIGTERM handler: {err}"))?;
    let mut sigint = signal(SignalKind::interrupt())
        .map_err(|err| format!("failed to install SIGINT handler: {err}"))?;
    let supervisor_pid = std::process::id();
    let mut generation: u64 = 1;
    let mut sup_state =
        drive_step(ServerSupervisorState::Stopped, ServerSupervisorEvent::Start, generation, false)?
            .next_state;
    log_supervisor_event(&state_dir, "supervisor_starting", generation, serde_json::json!({ "listeners": &listeners, "only_port": only_port }));
    let mut child = spawn_child(&exe_path, &config_path, &state_dir, generation, supervisor_pid, only_port)?;
    if let Err(err) =
        wait_for_all_listeners_health(&listeners, generation, DEFAULT_HEALTH_TIMEOUT_MS).await
    {
        let _ = stop_child(&mut child).await;
        let _ = drive_step(sup_state, ServerSupervisorEvent::FatalError, generation, false);
        log_supervisor_event(&state_dir, "supervisor_start_failed", generation, serde_json::json!({ "error": &err }));
        let _ = fs::remove_file(state_file_path(&state_dir));
        return Err(err);
    }
    sup_state = drive_step(sup_state, ServerSupervisorEvent::Ready, generation, true)?.next_state;
    let mut child_pid = child.id().unwrap_or(0);
    write_state_atomic(
        &state_dir,
        &build_record(supervisor_pid, child_pid, generation, &listeners, &config_path, sup_state),
    )?;
    log_supervisor_event(&state_dir, "supervisor_serving", generation, serde_json::json!({ "child_pid": child_pid }));

    loop {
        tokio::select! {
            _ = sigusr1.recv() => {
                let healthy = child_pid != 0 && is_pid_alive(child_pid);
                let restarting = drive_step(sup_state, ServerSupervisorEvent::RequestRestart, generation, healthy)?;
                sup_state = restarting.next_state;
                let next_gen = restarting.next_generation;
                write_state_atomic(&state_dir, &build_record(supervisor_pid, child_pid, generation, &listeners, &config_path, sup_state))?;
                log_supervisor_event(&state_dir, "restart_requested", next_gen, serde_json::json!({ "prev_generation": generation, "healthy": healthy }));
                sup_state = drive_step(sup_state, ServerSupervisorEvent::BeginDrain, generation, true)?.next_state;
                stop_child(&mut child).await?;
                let mut next_child = spawn_child(&exe_path, &config_path, &state_dir, next_gen, supervisor_pid, only_port)?;
                if let Err(err) = wait_for_all_listeners_health(&listeners, next_gen, DEFAULT_HEALTH_TIMEOUT_MS).await {
                    let _ = stop_child(&mut next_child).await;
                    let _ = drive_step(sup_state, ServerSupervisorEvent::FatalError, next_gen, false);
                    log_supervisor_event(&state_dir, "restart_failed", next_gen, serde_json::json!({ "error": &err }));
                    let _ = fs::remove_file(state_file_path(&state_dir));
                    return Err(err);
                }
                sup_state = drive_step(sup_state, ServerSupervisorEvent::DrainComplete, next_gen, true)?.next_state;
                generation = next_gen;
                child = next_child;
                child_pid = child.id().unwrap_or(0);
                write_state_atomic(&state_dir, &build_record(supervisor_pid, child_pid, generation, &listeners, &config_path, sup_state))?;
                log_supervisor_event(&state_dir, "restart_complete", generation, serde_json::json!({ "child_pid": child_pid }));
            }
            _ = sigterm.recv() => {
                let _ = drive_step(sup_state, ServerSupervisorEvent::Stop, generation, true);
                log_supervisor_event(&state_dir, "supervisor_stopping", generation, serde_json::json!({ "signal": "SIGTERM" }));
                let _ = stop_child(&mut child).await;
                let _ = fs::remove_file(state_file_path(&state_dir));
                return Ok(());
            }
            _ = sigint.recv() => {
                let _ = drive_step(sup_state, ServerSupervisorEvent::Stop, generation, true);
                log_supervisor_event(&state_dir, "supervisor_stopping", generation, serde_json::json!({ "signal": "SIGINT" }));
                let _ = stop_child(&mut child).await;
                let _ = fs::remove_file(state_file_path(&state_dir));
                return Ok(());
            }
            exit = child.wait() => {
                let _ = drive_step(sup_state, ServerSupervisorEvent::FatalError, generation, false);
                log_supervisor_event(&state_dir, "child_exited_unexpectedly", generation, serde_json::json!({ "exit": format!("{exit:?}") }));
                let _ = fs::remove_file(state_file_path(&state_dir));
                return Err(format!("supervisor child exited unexpectedly: {exit:?}"));
            }
        }
    }
}

/// Single-listener wrapper delegating to [`run_supervisor_loop_multi`].
pub async fn run_supervisor_loop(
    config_path: PathBuf,
    state_dir: PathBuf,
    bind: String,
    port: u16,
    exe_path: PathBuf,
) -> Result<(), String> {
    let listeners = vec![ListenerEndpoint {
        server_id: "default".to_string(),
        bind,
        port,
    }];
    run_supervisor_loop_multi(config_path, state_dir, listeners, exe_path).await
}

/// Spawn `<exe_path> start -c <config_path> --state-dir <state_dir> --foreground`
/// detached (stdout/stderr appended to `<state_dir>/server.log`), and wait until
/// `supervisor-state.json` reports `Serving` and ALL listeners pass `/health`.
pub async fn spawn_detached_supervisor(
    exe_path: &Path,
    config_path: &Path,
    state_dir: &Path,
    timeout_ms: u64,
) -> Result<SupervisorStateRecord, String> {
    spawn_detached_supervisor_for_port(exe_path, config_path, state_dir, timeout_ms, None).await
}

/// Spawn detached supervisor optionally pinned to a single listener `--port`.
pub async fn spawn_detached_supervisor_for_port(
    exe_path: &Path,
    config_path: &Path,
    state_dir: &Path,
    timeout_ms: u64,
    only_port: Option<u16>,
) -> Result<SupervisorStateRecord, String> {
    let stdout_file = open_server_log_append(state_dir)?;
    let stderr_file = stdout_file
        .try_clone()
        .map_err(|err| format!("failed to clone server log handle: {err}"))?;
    let log_path = server_log_path(state_dir);

    let mut cmd = Command::new(exe_path);
    cmd.args(["start", "-c"])
        .arg(config_path)
        .args(["--state-dir"])
        .arg(state_dir)
        .arg("--foreground")
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    apply_only_port(&mut cmd, only_port);
    // SAFETY: setsid() is async-signal-safe and detaches the daemon into its own session.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|err| {
        format!(
            "failed to spawn detached supervisor `{}`: {err}",
            exe_path.display()
        )
    })?;

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if let Some(status) = child
            .try_wait()
            .map_err(|err| format!("failed to poll detached supervisor exit: {err}"))?
        {
            let tail = read_log_tail(&log_path, LOG_TAIL_LINES);
            return Err(format!(
                "detached supervisor exited early with status {status}; log tail ({}):\n{tail}",
                log_path.display()
            ));
        }
        if let Ok(curr) = read_state(state_dir) {
            if curr.state == "Serving" && is_pid_alive(curr.supervisor_pid) {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                wait_for_all_listeners_health(
                    &effective_listeners(&curr),
                    curr.generation,
                    remaining.max(1_000),
                )
                .await?;
                return Ok(curr);
            }
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }

    let tail = read_log_tail(&log_path, LOG_TAIL_LINES);
    Err(format!(
        "timed out after {timeout_ms}ms waiting for detached supervisor Serving state; log tail ({}):\n{tail}",
        log_path.display()
    ))
}

/// Signal the running supervisor with `SIGUSR1` and wait until a newer
/// generation is persisted and ALL listeners pass `/health`.
pub async fn request_restart(
    state_dir: &Path,
    timeout_ms: u64,
) -> Result<SupervisorStateRecord, String> {
    let prev = read_state(state_dir)?;
    if !is_pid_alive(prev.supervisor_pid) {
        return Err(format!("supervisor pid {} is not alive", prev.supervisor_pid));
    }
    send_signal(prev.supervisor_pid, libc::SIGUSR1)?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    while Instant::now() < deadline {
        if let Ok(curr) = read_state(state_dir) {
            if curr.generation > prev.generation && curr.state == "Serving" {
                let remaining = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64;
                wait_for_all_listeners_health(
                    &effective_listeners(&curr),
                    curr.generation,
                    remaining.max(1_000),
                )
                .await?;
                return Ok(curr);
            }
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }

    Err(format!(
        "timed out after {timeout_ms}ms waiting for supervisor generation > {}",
        prev.generation
    ))
}

/// Signal the running supervisor with `SIGTERM` and wait until its PID exits.
pub async fn request_stop(state_dir: &Path, timeout_ms: u64) -> Result<(), String> {
    let rec = read_state(state_dir)?;
    if !is_pid_alive(rec.supervisor_pid) {
        return Ok(());
    }
    send_signal(rec.supervisor_pid, libc::SIGTERM)?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);

    while Instant::now() < deadline {
        if !is_pid_alive(rec.supervisor_pid) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }

    Err(format!(
        "timed out after {timeout_ms}ms waiting for supervisor pid {} to exit",
        rec.supervisor_pid
    ))
}

/// Return current supervisor state JSON augmented with `alive` and `child_alive`.
pub fn query_status(state_dir: &Path) -> Result<serde_json::Value, String> {
    let rec = read_state(state_dir)?;
    let alive = is_pid_alive(rec.supervisor_pid);
    let child_alive = is_pid_alive(rec.child_pid);
    let mut val = serde_json::to_value(&rec)
        .map_err(|err| format!("failed to serialize supervisor status: {err}"))?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("alive".to_string(), serde_json::Value::Bool(alive));
        obj.insert("child_alive".to_string(), serde_json::Value::Bool(child_alive));
    }
    Ok(val)
}
