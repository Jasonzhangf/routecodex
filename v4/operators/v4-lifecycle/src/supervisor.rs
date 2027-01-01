//! Thin single-writer supervisor process and atomic state-file shell.
//!
//! Listed in `.appsdk/shell-manifest.json`. All
//! lifecycle state transitions and restart generation gating delegate to
//! `v4_lifecycle_step_circuit()`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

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
const DEFAULT_HEALTH_TIMEOUT_MS: u64 = 15_000;
const POLL_INTERVAL_MS: u64 = 50;
const CHILD_STOP_TIMEOUT_MS: u64 = 5_000;

/// On-disk snapshot persisted atomically by the supervisor process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorStateRecord {
    pub supervisor_pid: u32,
    pub child_pid: u32,
    pub generation: u64,
    pub bind: String,
    pub port: u16,
    pub config_path: String,
    pub state: String,
}

/// Canonical path to the supervisor state file inside `state_dir`.
pub fn state_file_path(state_dir: &Path) -> PathBuf {
    state_dir.join(STATE_FILE_NAME)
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
        warn_err(fs::remove_file(&tmp), "remove temp supervisor state failed");
    }
    write_res
}

fn warn_err<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) {
    if let Err(err) = res {
        eprintln!("{ctx}: {err}");
    }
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

fn spawn_child(
    exe_path: &Path,
    config_path: &Path,
    generation: u64,
    supervisor_pid: u32,
) -> Result<Child, String> {
    Command::new(exe_path)
        .args(["server", "serve", "-c"])
        .arg(config_path)
        .args(["--generation", &generation.to_string()])
        .env("ROUTECODEX_V4_SUPERVISOR_PID", supervisor_pid.to_string())
        .spawn()
        .map_err(|err| {
            format!(
                "failed to spawn child `{}` (gen {generation}): {err}",
                exe_path.display()
            )
        })
}

async fn stop_child(child: &mut Child) -> Result<(), String> {
    if let Some(pid) = child.id() { warn_err(send_signal(pid, libc::SIGTERM), "SIGTERM child failed"); }
    match tokio::time::timeout(Duration::from_millis(CHILD_STOP_TIMEOUT_MS), child.wait()).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(err)) => Err(format!("failed waiting for child exit: {err}")),
        Err(_) => {
            warn_err(child.start_kill(), "force kill child failed");
            warn_err(child.wait().await, "wait after force kill failed");
            Ok(())
        }
    }
}

fn build_record(
    supervisor_pid: u32,
    child_pid: u32,
    generation: u64,
    bind: &str,
    port: u16,
    config_path: &Path,
    state: ServerSupervisorState,
) -> SupervisorStateRecord {
    SupervisorStateRecord {
        supervisor_pid,
        child_pid,
        generation,
        bind: bind.to_string(),
        port,
        config_path: config_path.display().to_string(),
        state: state_label(state).to_string(),
    }
}

struct SupervisorCtx {
    config_path: PathBuf,
    state_dir: PathBuf,
    bind: String,
    port: u16,
    exe_path: PathBuf,
    supervisor_pid: u32,
}

impl SupervisorCtx {
    async fn spawn_ready(&self, generation: u64, sup_state: ServerSupervisorState) -> Result<Child, String> {
        let mut child = spawn_child(&self.exe_path, &self.config_path, generation, self.supervisor_pid)?;
        if let Err(err) = wait_for_generation_health(&self.bind, self.port, generation, DEFAULT_HEALTH_TIMEOUT_MS).await {
            warn_err(stop_child(&mut child).await, "stop unhealthy child failed");
            warn_err(drive_step(sup_state, ServerSupervisorEvent::FatalError, generation, false), "supervisor FatalError step failed");
            warn_err(fs::remove_file(state_file_path(&self.state_dir)), "remove supervisor state file failed");
            return Err(err);
        }
        Ok(child)
    }

    fn persist(&self, child_pid: u32, generation: u64, state: ServerSupervisorState) -> Result<(), String> {
        write_state_atomic(
            &self.state_dir,
            &build_record(self.supervisor_pid, child_pid, generation, &self.bind, self.port, &self.config_path, state),
        )
    }

    async fn restart_generation(
        &self,
        child: &mut Child,
        child_pid: u32,
        generation: u64,
        sup_state: ServerSupervisorState,
    ) -> Result<(Child, u64, ServerSupervisorState), String> {
        let healthy = child_pid != 0 && is_pid_alive(child_pid);
        let restarting = drive_step(sup_state, ServerSupervisorEvent::RequestRestart, generation, healthy)?;
        let next_gen = restarting.next_generation;
        self.persist(child_pid, generation, restarting.next_state)?;
        let draining = drive_step(restarting.next_state, ServerSupervisorEvent::BeginDrain, generation, true)?.next_state;
        stop_child(child).await?;
        let next_child = self.spawn_ready(next_gen, draining).await?;
        let serving = drive_step(draining, ServerSupervisorEvent::DrainComplete, next_gen, true)?.next_state;
        self.persist(next_child.id().unwrap_or(0), next_gen, serving)?;
        Ok((next_child, next_gen, serving))
    }

    async fn shutdown(&self, child: &mut Child, sup_state: ServerSupervisorState, generation: u64) {
        warn_err(drive_step(sup_state, ServerSupervisorEvent::Stop, generation, true), "supervisor Stop step failed");
        warn_err(stop_child(child).await, "stop child on shutdown failed");
        warn_err(fs::remove_file(state_file_path(&self.state_dir)), "remove supervisor state on shutdown failed");
    }
}

/// Long-running single-writer supervisor loop handling `SIGUSR1` hot restarts
/// and `SIGTERM`/`SIGINT` graceful shutdown.
pub async fn run_supervisor_loop(
    config_path: PathBuf,
    state_dir: PathBuf,
    bind: String,
    port: u16,
    exe_path: PathBuf,
) -> Result<(), String> {
    let mut sigusr1 = signal(SignalKind::user_defined1()).map_err(|e| format!("failed to install SIGUSR1 handler: {e}"))?;
    let mut sigterm = signal(SignalKind::terminate()).map_err(|e| format!("failed to install SIGTERM handler: {e}"))?;
    let mut sigint = signal(SignalKind::interrupt()).map_err(|e| format!("failed to install SIGINT handler: {e}"))?;
    let ctx = SupervisorCtx { config_path, state_dir, bind, port, exe_path, supervisor_pid: std::process::id() };
    let mut generation: u64 = 1;
    let starting = drive_step(ServerSupervisorState::Stopped, ServerSupervisorEvent::Start, generation, false)?.next_state;
    let mut child = ctx.spawn_ready(generation, starting).await?;
    let mut sup_state = drive_step(starting, ServerSupervisorEvent::Ready, generation, true)?.next_state;
    let mut child_pid = child.id().unwrap_or(0);
    ctx.persist(child_pid, generation, sup_state)?;

    loop {
        tokio::select! {
            _ = sigusr1.recv() => {
                let (next_child, next_gen, next_state) = ctx.restart_generation(&mut child, child_pid, generation, sup_state).await?;
                child = next_child; generation = next_gen; sup_state = next_state; child_pid = child.id().unwrap_or(0);
            }
            _ = sigterm.recv() => { ctx.shutdown(&mut child, sup_state, generation).await; return Ok(()); }
            _ = sigint.recv() => { ctx.shutdown(&mut child, sup_state, generation).await; return Ok(()); }
            exit = child.wait() => {
                let _ = drive_step(sup_state, ServerSupervisorEvent::FatalError, generation, false);
                let _ = fs::remove_file(state_file_path(&ctx.state_dir));
                return Err(format!("supervisor child exited unexpectedly: {exit:?}"));
            }
        }
    }
}

/// Signal the running supervisor with `SIGUSR1` and wait until a newer
/// generation is persisted and passes `/health`.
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
                wait_for_generation_health(&curr.bind, curr.port, curr.generation, remaining.max(1_000)).await?;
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
