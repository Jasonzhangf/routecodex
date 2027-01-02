//! Thin single-writer supervisor process and atomic state-file shell.
//!
//! Listed in `tools/v4-ast-gate/shell-allowlist.json`. All lifecycle state
//! transitions, DTO planning, and restart generation gating delegate to
//! `supervisor_plan` and `v4_lifecycle_step_circuit()`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::process::{Child, Command};
use tokio::signal::unix::{signal, Signal, SignalKind};

pub use crate::supervisor_plan::{state_file_path, ListenerEndpoint, SupervisorStateRecord};
use crate::supervisor_plan::{
    build_record, build_status_value, drive_step, effective_listeners, format_health_url,
    format_listener_timeout, format_log_tail, format_supervisor_event_line, format_temp_state_path,
    is_newer_serving_generation, is_serving_state_for_pid, is_valid_pid, parse_health_generation,
    parse_only_port, remaining_ms, server_log_path, single_listener, CHILD_STOP_TIMEOUT_MS,
    DEFAULT_HEALTH_TIMEOUT_MS, LOG_TAIL_LINES, ONLY_PORT_ENV, POLL_INTERVAL_MS,
};
use v4_ontology::states::{ServerSupervisorEvent, ServerSupervisorState};

struct SupervisorContext {
    config_path: PathBuf,
    state_dir: PathBuf,
    listeners: Vec<ListenerEndpoint>,
    exe_path: PathBuf,
    only_port: Option<u16>,
    supervisor_pid: u32,
}

struct SupervisorSignals {
    sigusr1: Signal,
    sigterm: Signal,
    sigint: Signal,
}

fn read_only_port_env() -> Option<u16> { parse_only_port(std::env::var(ONLY_PORT_ENV).ok()) }
fn apply_only_port(cmd: &mut Command, only_port: Option<u16>) {
    if let Some(port) = only_port.or_else(read_only_port_env) {
        cmd.args(["--port", &port.to_string()]).env(ONLY_PORT_ENV, port.to_string());
    }
}
fn open_server_log_append(state_dir: &Path) -> Result<File, String> {
    fs::create_dir_all(state_dir).map_err(|e| format!("create state dir `{}`: {e}", state_dir.display()))?;
    let path = server_log_path(state_dir);
    OpenOptions::new().create(true).append(true).open(&path)
        .map_err(|e| format!("open server log `{}`: {e}", path.display()))
}
fn clone_log_pair(state_dir: &Path) -> Result<(Stdio, Stdio), String> {
    let stdout_file = open_server_log_append(state_dir)?;
    let stderr_file = stdout_file.try_clone().map_err(|e| format!("clone server log handle: {e}"))?;
    Ok((Stdio::from(stdout_file), Stdio::from(stderr_file)))
}

fn log_supervisor_event(state_dir: &Path, event: &str, generation: u64, detail: serde_json::Value) {
    let ts_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let bytes = match format_supervisor_event_line(ts_ms, event, generation, std::process::id(), detail) {
        Ok(b) => b,
        Err(err) => return eprintln!("{err}"),
    };
    let mut file = match open_server_log_append(state_dir) {
        Ok(f) => f,
        Err(err) => return eprintln!("supervisor log open failed ({event}): {err}"),
    };
    if let Err(err) = file.write_all(&bytes) {
        eprintln!("supervisor log write failed ({event}): {err}");
    }
}

fn read_log_tail(path: &Path, max_lines: usize) -> String {
    match fs::read_to_string(path) {
        Ok(content) => format_log_tail(&content, max_lines),
        Err(_) => "(no log output)".to_string(),
    }
}

pub fn remove_file_ignoring_missing(path: &Path, label: &str) {
    if let Err(err) = fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            eprintln!("failed to remove {label} `{}`: {err}", path.display());
        }
    }
}

/// Read and parse `supervisor-state.json` from `state_dir`.
pub fn read_state(state_dir: &Path) -> Result<SupervisorStateRecord, String> {
    let path = state_file_path(state_dir);
    let raw = fs::read_to_string(&path).map_err(|e| format!("read state `{}`: {e}", path.display()))?;
    serde_json::from_str::<SupervisorStateRecord>(&raw).map_err(|e| format!("parse state `{}`: {e}", path.display()))
}

fn write_and_rename_state(tmp: &Path, target: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = File::create(tmp).map_err(|e| format!("create `{}`: {e}", tmp.display()))?;
    file.write_all(bytes).map_err(|e| format!("write `{}`: {e}", tmp.display()))?;
    file.sync_all().map_err(|e| format!("fsync `{}`: {e}", tmp.display()))?;
    drop(file);
    fs::rename(tmp, target).map_err(|e| format!("rename `{}` -> `{}`: {e}", tmp.display(), target.display()))
}

/// Atomically persist `rec` via write-temp + fsync + rename inside `state_dir`.
pub fn write_state_atomic(state_dir: &Path, rec: &SupervisorStateRecord) -> Result<(), String> {
    fs::create_dir_all(state_dir).map_err(|e| format!("create state dir `{}`: {e}", state_dir.display()))?;
    let target = state_file_path(state_dir);
    let tmp = format_temp_state_path(state_dir, std::process::id());
    let bytes = serde_json::to_vec_pretty(rec).map_err(|e| format!("serialize state: {e}"))?;
    let res = write_and_rename_state(&tmp, &target, &bytes);
    if res.is_err() {
        remove_file_ignoring_missing(&tmp, "temp supervisor state");
    }
    res
}

/// Check whether a PID currently exists using signal 0.
pub fn is_pid_alive(pid: u32) -> bool {
    if !is_valid_pid(pid) {
        return false;
    }
    // SAFETY: kill(pid, 0) performs only existence/permission checking.
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn send_signal(pid: u32, sig: i32) -> Result<(), String> {
    if !is_valid_pid(pid) {
        return Err(format!("invalid pid {pid} for signal {sig}"));
    }
    // SAFETY: pid has been range-checked for positive i32 and sig is a valid POSIX signal.
    if unsafe { libc::kill(pid as i32, sig) } == 0 {
        return Ok(());
    }
    Err(format!("kill({pid}, {sig}) failed: {}", std::io::Error::last_os_error()))
}

async fn probe_generation_once(client: &reqwest::Client, url: &str, expected_gen: u64) -> Result<(), String> {
    let resp = client.get(url).send().await.map_err(|e| format!("health request error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("health HTTP {}", resp.status()));
    }
    let body = resp.json::<serde_json::Value>().await.map_err(|e| format!("invalid health JSON: {e}"))?;
    parse_health_generation(&body, expected_gen)
}

/// Poll `http://<bind>:<port>/health` until `generation == expected_gen` or timeout.
pub async fn wait_for_generation_health(bind: &str, port: u16, expected_gen: u64, timeout_ms: u64) -> Result<(), String> {
    let url = format_health_url(bind, port);
    let client = reqwest::Client::builder().timeout(Duration::from_millis(1_000)).build()
        .map_err(|e| format!("build health HTTP client: {e}"))?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_detail = "no response yet".to_string();
    while Instant::now() < deadline {
        match probe_generation_once(&client, &url, expected_gen).await {
            Ok(()) => return Ok(()),
            Err(detail) => last_detail = detail,
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
    Err(format!("timed out after {timeout_ms}ms waiting for {url} generation={expected_gen}: {last_detail}"))
}

async fn wait_for_all_listeners_health(listeners: &[ListenerEndpoint], expected_gen: u64, timeout_ms: u64) -> Result<(), String> {
    if listeners.is_empty() {
        return Err("cannot verify health with zero listeners".to_string());
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    for ep in listeners {
        let left = remaining_ms(deadline);
        if left == 0 {
            return Err(format_listener_timeout(timeout_ms, ep, expected_gen));
        }
        wait_for_generation_health(&ep.bind, ep.port, expected_gen, left).await
            .map_err(|e| format!("listener `{}` health check failed: {e}", ep.server_id))?;
    }
    Ok(())
}

fn spawn_child(ctx: &SupervisorContext, generation: u64) -> Result<Child, String> {
    let (stdout, stderr) = clone_log_pair(&ctx.state_dir)?;
    let mut cmd = Command::new(&ctx.exe_path);
    cmd.args(["server", "serve", "-c"]).arg(&ctx.config_path)
        .args(["--generation", &generation.to_string()])
        .env("ROUTECODEX_V4_SUPERVISOR_PID", ctx.supervisor_pid.to_string())
        .stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    apply_only_port(&mut cmd, ctx.only_port);
    cmd.spawn().map_err(|e| format!("spawn child `{}` (gen {generation}): {e}", ctx.exe_path.display()))
}

async fn stop_child(child: &mut Child) -> Result<(), String> {
    if let Some(pid) = child.id() {
        if let Err(err) = send_signal(pid, libc::SIGTERM) {
            eprintln!("supervisor SIGTERM to child failed: {err}");
        }
    }
    match tokio::time::timeout(Duration::from_millis(CHILD_STOP_TIMEOUT_MS), child.wait()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(format!("wait for child exit: {err}")),
        Err(_) => {
            if let Err(err) = child.start_kill() {
                eprintln!("supervisor child start_kill failed: {err}");
            }
            child.wait().await.map(|_| ()).map_err(|e| format!("wait for killed child: {e}"))
        }
    }
}

fn install_signals() -> Result<SupervisorSignals, String> {
    Ok(SupervisorSignals {
        sigusr1: signal(SignalKind::user_defined1()).map_err(|e| format!("install SIGUSR1: {e}"))?,
        sigterm: signal(SignalKind::terminate()).map_err(|e| format!("install SIGTERM: {e}"))?,
        sigint: signal(SignalKind::interrupt()).map_err(|e| format!("install SIGINT: {e}"))?,
    })
}

fn record_fatal_and_cleanup(ctx: &SupervisorContext, sup_state: ServerSupervisorState, generation: u64, event: &str, detail: serde_json::Value) {
    if let Err(step_err) = drive_step(sup_state, ServerSupervisorEvent::FatalError, generation, false) {
        eprintln!("supervisor fatal transition skipped ({event}): {step_err}");
    }
    log_supervisor_event(&ctx.state_dir, event, generation, detail);
    remove_file_ignoring_missing(&state_file_path(&ctx.state_dir), "supervisor state");
}

async fn await_child_or_fail(ctx: &SupervisorContext, sup_state: ServerSupervisorState, generation: u64, child: &mut Child, fail_event: &str) -> Result<(), String> {
    let Err(err) = wait_for_all_listeners_health(&ctx.listeners, generation, DEFAULT_HEALTH_TIMEOUT_MS).await else {
        return Ok(());
    };
    if let Err(stop_err) = stop_child(child).await {
        eprintln!("supervisor failed child cleanup ({fail_event}): {stop_err}");
    }
    record_fatal_and_cleanup(ctx, sup_state, generation, fail_event, serde_json::json!({ "error": &err }));
    Err(err)
}

fn persist_state(ctx: &SupervisorContext, child_pid: u32, generation: u64, sup_state: ServerSupervisorState) -> Result<(), String> {
    write_state_atomic(&ctx.state_dir, &build_record(ctx.supervisor_pid, child_pid, generation, &ctx.listeners, &ctx.config_path, sup_state))
}

async fn start_initial_child(ctx: &SupervisorContext) -> Result<(ServerSupervisorState, Child), String> {
    let starting = drive_step(ServerSupervisorState::Stopped, ServerSupervisorEvent::Start, 1, false)?.next_state;
    log_supervisor_event(&ctx.state_dir, "supervisor_starting", 1, serde_json::json!({ "listeners": &ctx.listeners, "only_port": ctx.only_port }));
    let mut child = spawn_child(ctx, 1)?;
    await_child_or_fail(ctx, starting, 1, &mut child, "supervisor_start_failed").await?;
    let serving = drive_step(starting, ServerSupervisorEvent::Ready, 1, true)?.next_state;
    let child_pid = child.id().unwrap_or(0);
    persist_state(ctx, child_pid, 1, serving)?;
    log_supervisor_event(&ctx.state_dir, "supervisor_serving", 1, serde_json::json!({ "child_pid": child_pid }));
    Ok((serving, child))
}

async fn perform_hot_restart(ctx: &SupervisorContext, sup_state: &mut ServerSupervisorState, generation: &mut u64, child: &mut Child) -> Result<(), String> {
    let child_pid = child.id().unwrap_or(0);
    let healthy = child_pid != 0 && is_pid_alive(child_pid);
    let restarting = drive_step(*sup_state, ServerSupervisorEvent::RequestRestart, *generation, healthy)?;
    *sup_state = restarting.next_state;
    let next_gen = restarting.next_generation;
    persist_state(ctx, child_pid, *generation, *sup_state)?;
    log_supervisor_event(&ctx.state_dir, "restart_requested", next_gen, serde_json::json!({ "prev_generation": *generation, "healthy": healthy }));
    *sup_state = drive_step(*sup_state, ServerSupervisorEvent::BeginDrain, *generation, true)?.next_state;
    stop_child(child).await?;
    let mut next_child = spawn_child(ctx, next_gen)?;
    await_child_or_fail(ctx, *sup_state, next_gen, &mut next_child, "restart_failed").await?;
    *sup_state = drive_step(*sup_state, ServerSupervisorEvent::DrainComplete, next_gen, true)?.next_state;
    *generation = next_gen;
    *child = next_child;
    let next_pid = child.id().unwrap_or(0);
    persist_state(ctx, next_pid, *generation, *sup_state)?;
    log_supervisor_event(&ctx.state_dir, "restart_complete", *generation, serde_json::json!({ "child_pid": next_pid }));
    Ok(())
}

async fn shutdown_supervisor(ctx: &SupervisorContext, sup_state: ServerSupervisorState, generation: u64, child: &mut Child, signal_name: &str) {
    if let Err(err) = drive_step(sup_state, ServerSupervisorEvent::Stop, generation, true) {
        eprintln!("supervisor stop transition skipped ({signal_name}): {err}");
    }
    log_supervisor_event(&ctx.state_dir, "supervisor_stopping", generation, serde_json::json!({ "signal": signal_name }));
    if let Err(err) = stop_child(child).await {
        eprintln!("supervisor child shutdown failed ({signal_name}): {err}");
    }
    remove_file_ignoring_missing(&state_file_path(&ctx.state_dir), "supervisor state");
}

/// Long-running single-writer supervisor loop validating `/health` across ALL listeners.
pub async fn run_supervisor_loop_multi(config_path: PathBuf, state_dir: PathBuf, listeners: Vec<ListenerEndpoint>, exe_path: PathBuf) -> Result<(), String> {
    run_supervisor_loop_multi_for_port(config_path, state_dir, listeners, exe_path, read_only_port_env()).await
}

/// Long-running single-writer supervisor loop validating `/health` across selected listeners.
pub async fn run_supervisor_loop_multi_for_port(config_path: PathBuf, state_dir: PathBuf, listeners: Vec<ListenerEndpoint>, exe_path: PathBuf, only_port: Option<u16>) -> Result<(), String> {
    if listeners.is_empty() {
        return Err("supervisor requires at least one listener endpoint".to_string());
    }
    fs::create_dir_all(&state_dir).map_err(|e| format!("create state dir `{}`: {e}", state_dir.display()))?;
    let mut signals = install_signals()?;
    let ctx = SupervisorContext { config_path, state_dir, listeners, exe_path, only_port, supervisor_pid: std::process::id() };
    let (mut sup_state, mut child) = start_initial_child(&ctx).await?;
    let mut generation: u64 = 1;
    loop {
        tokio::select! {
            _ = signals.sigusr1.recv() => perform_hot_restart(&ctx, &mut sup_state, &mut generation, &mut child).await?,
            _ = signals.sigterm.recv() => { shutdown_supervisor(&ctx, sup_state, generation, &mut child, "SIGTERM").await; return Ok(()); }
            _ = signals.sigint.recv() => { shutdown_supervisor(&ctx, sup_state, generation, &mut child, "SIGINT").await; return Ok(()); }
            exit = child.wait() => {
                record_fatal_and_cleanup(&ctx, sup_state, generation, "child_exited_unexpectedly", serde_json::json!({ "exit": format!("{exit:?}") }));
                return Err(format!("supervisor child exited unexpectedly: {exit:?}"));
            }
        }
    }
}

/// Single-listener wrapper delegating to [`run_supervisor_loop_multi`].
pub async fn run_supervisor_loop(config_path: PathBuf, state_dir: PathBuf, bind: String, port: u16, exe_path: PathBuf) -> Result<(), String> {
    run_supervisor_loop_multi(config_path, state_dir, single_listener(bind, port), exe_path).await
}
/// Spawn detached supervisor and wait until `Serving` and ALL listeners pass `/health`.
pub async fn spawn_detached_supervisor(exe_path: &Path, config_path: &Path, state_dir: &Path, timeout_ms: u64) -> Result<SupervisorStateRecord, String> {
    spawn_detached_supervisor_for_port(exe_path, config_path, state_dir, timeout_ms, None).await
}

fn build_detached_cmd(exe_path: &Path, config_path: &Path, state_dir: &Path, only_port: Option<u16>) -> Result<Command, String> {
    let (stdout, stderr) = clone_log_pair(state_dir)?;
    let mut cmd = Command::new(exe_path);
    cmd.args(["start", "-c"]).arg(config_path).args(["--state-dir"]).arg(state_dir).arg("--foreground")
        .stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    apply_only_port(&mut cmd, only_port);
    // SAFETY: setsid() is async-signal-safe and detaches the daemon into its own session.
    unsafe { cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }); }
    Ok(cmd)
}

async fn poll_detached_serving(child: &mut Child, state_dir: &Path, log_path: &Path, timeout_ms: u64) -> Result<SupervisorStateRecord, String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().map_err(|e| format!("poll detached supervisor: {e}"))? {
            return Err(format!("detached supervisor exited early ({status}); log tail ({}):\n{}", log_path.display(), read_log_tail(log_path, LOG_TAIL_LINES)));
        }
        if let Ok(curr) = read_state(state_dir) {
            if is_serving_state_for_pid(&curr, is_pid_alive(curr.supervisor_pid)) {
                wait_for_all_listeners_health(&effective_listeners(&curr), curr.generation, remaining_ms(deadline).max(1_000)).await?;
                return Ok(curr);
            }
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
    Err(format!("timed out after {timeout_ms}ms waiting for Serving; log tail ({}):\n{}", log_path.display(), read_log_tail(log_path, LOG_TAIL_LINES)))
}

/// Spawn detached supervisor optionally pinned to a single listener `--port`.
pub async fn spawn_detached_supervisor_for_port(exe_path: &Path, config_path: &Path, state_dir: &Path, timeout_ms: u64, only_port: Option<u16>) -> Result<SupervisorStateRecord, String> {
    let mut cmd = build_detached_cmd(exe_path, config_path, state_dir, only_port)?;
    let mut child = cmd.spawn().map_err(|e| format!("spawn detached supervisor `{}`: {e}", exe_path.display()))?;
    poll_detached_serving(&mut child, state_dir, &server_log_path(state_dir), timeout_ms).await
}

/// Signal the running supervisor with `SIGUSR1` and wait until a newer generation serves.
pub async fn request_restart(state_dir: &Path, timeout_ms: u64) -> Result<SupervisorStateRecord, String> {
    let prev = read_state(state_dir)?;
    if !is_pid_alive(prev.supervisor_pid) {
        return Err(format!("supervisor pid {} is not alive", prev.supervisor_pid));
    }
    send_signal(prev.supervisor_pid, libc::SIGUSR1)?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if let Ok(curr) = read_state(state_dir) {
            if is_newer_serving_generation(&curr, prev.generation) {
                wait_for_all_listeners_health(&effective_listeners(&curr), curr.generation, remaining_ms(deadline).max(1_000)).await?;
                return Ok(curr);
            }
        }
        tokio::time::sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
    }
    Err(format!("timed out after {timeout_ms}ms waiting for supervisor generation > {}", prev.generation))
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
    Err(format!("timed out after {timeout_ms}ms waiting for supervisor pid {} to exit", rec.supervisor_pid))
}

/// Return current supervisor state JSON augmented with `alive` and `child_alive`.
pub fn query_status(state_dir: &Path) -> Result<serde_json::Value, String> {
    let rec = read_state(state_dir)?;
    build_status_value(&rec, is_pid_alive(rec.supervisor_pid), is_pid_alive(rec.child_pid))
}
