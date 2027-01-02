// @chip:circuit-pure
//! Pure supervisor state DTOs, endpoint planning, event/arg builders, and step-circuit adapter.

use std::path::{Path, PathBuf};
use std::time::Instant;

use pipeline_runtime::ontology::CompositeChip;
use pipeline_runtime::operators::{cmp, logic, lut, mux};
use serde::{Deserialize, Serialize};

use crate::step_circuit::{
    v4_lifecycle_step_circuit, LifecycleStepInput, LifecycleStepOutput,
    DEFAULT_LIFECYCLE_STEP_POLICY,
};
use v4_ontology::states::{ServerSupervisorEvent, ServerSupervisorState};

pub(crate) const STATE_FILE_NAME: &str = "supervisor-state.json";
pub(crate) const SERVER_LOG_FILE_NAME: &str = "server.log";
pub(crate) const ONLY_PORT_ENV: &str = "ROUTECODEX_V4_ONLY_PORT";
pub(crate) const DEFAULT_HEALTH_TIMEOUT_MS: u64 = 15_000;
pub(crate) const POLL_INTERVAL_MS: u64 = 50;
pub(crate) const CHILD_STOP_TIMEOUT_MS: u64 = 5_000;
pub(crate) const LOG_TAIL_LINES: usize = 20;

const STATE_LABELS: &[(ServerSupervisorState, &str)] = &[
    (ServerSupervisorState::Stopped, "Stopped"),
    (ServerSupervisorState::Starting, "Starting"),
    (ServerSupervisorState::Serving, "Serving"),
    (ServerSupervisorState::Restarting, "Restarting"),
    (ServerSupervisorState::Draining, "Draining"),
    (ServerSupervisorState::Failed, "Failed"),
];

const WILDCARD_HEALTH_HOSTS: &[(&str, &str)] = &[
    ("0.0.0.0", "127.0.0.1"),
    ("::", "[::1]"),
    ("[::]", "[::1]"),
];

/// Listener endpoint persisted by the supervisor for multi-server health checks.
// @ontology:external-dto
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenerEndpoint {
    pub server_id: String,
    pub bind: String,
    pub port: u16,
}

/// On-disk snapshot persisted atomically by the supervisor process.
// @ontology:external-dto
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

pub(crate) fn server_log_path(state_dir: &Path) -> PathBuf {
    state_dir.join(SERVER_LOG_FILE_NAME)
}

pub(crate) fn parse_only_port(raw: Option<String>) -> Option<u16> {
    raw.and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|port| cmp::gt(*port, 0))
}

pub(crate) fn is_valid_pid(pid: u32) -> bool {
    logic::and(cmp::gt(pid, 0), cmp::le(pid, i32::MAX as u32))
}

pub(crate) fn format_log_tail(content: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = content.lines().collect();
    mux::mux2_lazy(
        lines.is_empty(),
        lines,
        |_| "(no log output)".to_string(),
        |ls| {
            let start = ls.len().saturating_sub(max_lines);
            ls[start..].join("\n")
        },
    )
}

pub(crate) fn effective_listeners(rec: &SupervisorStateRecord) -> Vec<ListenerEndpoint> {
    mux::mux2_lazy(
        logic::not(rec.listeners.is_empty()),
        rec,
        |r| r.listeners.clone(),
        |r| single_listener(r.bind.clone(), r.port),
    )
}

pub(crate) fn health_host(bind: &str) -> String {
    lut::lookup_unique(WILDCARD_HEALTH_HOSTS, |(k, _)| cmp::eq(*k, bind))
        .map(|(_, mapped)| (*mapped).to_string())
        .unwrap_or_else(|_| {
            let needs_brackets = logic::and(bind.contains(':'), logic::not(bind.starts_with('[')));
            mux::mux2_lazy(
                needs_brackets,
                bind,
                |other| format!("[{other}]"),
                |other| other.to_string(),
            )
        })
}

pub(crate) fn state_label(state: ServerSupervisorState) -> &'static str {
    lut::lookup_unique(STATE_LABELS, |(k, _)| cmp::eq(*k, state))
        .map(|(_, label)| *label)
        .unwrap_or("Failed")
}

pub(crate) fn drive_step(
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

pub(crate) fn build_record(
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

pub(crate) fn build_status_value(
    rec: &SupervisorStateRecord,
    alive: bool,
    child_alive: bool,
) -> Result<serde_json::Value, String> {
    let mut val = serde_json::to_value(rec)
        .map_err(|err| format!("failed to serialize supervisor status: {err}"))?;
    val.as_object_mut().into_iter().for_each(|obj| {
        let prev_alive = obj.insert("alive".to_string(), serde_json::Value::Bool(alive));
        let prev_child = obj.insert(
            "child_alive".to_string(),
            serde_json::Value::Bool(child_alive),
        );
        drop(prev_alive);
        drop(prev_child);
    });
    Ok(val)
}

pub(crate) fn format_supervisor_event_line(
    ts_ms: u64,
    event: &str,
    generation: u64,
    supervisor_pid: u32,
    detail: serde_json::Value,
) -> Result<Vec<u8>, String> {
    let line = serde_json::json!({
        "ts_ms": ts_ms, "component": "supervisor", "event": event,
        "generation": generation, "supervisor_pid": supervisor_pid, "detail": detail,
    });
    let mut bytes = serde_json::to_vec(&line)
        .map_err(|err| format!("supervisor log serialize failed ({event}): {err}"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn parse_health_generation(
    body: &serde_json::Value,
    expected_gen: u64,
) -> Result<(), String> {
    let actual = body.get("generation").and_then(|v| v.as_u64());
    mux::mux2_lazy(
        cmp::eq(actual, Some(expected_gen)),
        (),
        |()| Ok(()),
        |()| Err(format!("generation mismatch: got {actual:?}, expected {expected_gen}")),
    )
}

pub(crate) fn remaining_ms(deadline: Instant) -> u64 {
    deadline.saturating_duration_since(Instant::now()).as_millis() as u64
}

pub(crate) fn is_serving_state_for_pid(rec: &SupervisorStateRecord, pid_alive: bool) -> bool {
    logic::and(cmp::eq(rec.state.as_str(), "Serving"), pid_alive)
}

pub(crate) fn is_newer_serving_generation(rec: &SupervisorStateRecord, prev_gen: u64) -> bool {
    logic::and(cmp::gt(rec.generation, prev_gen), cmp::eq(rec.state.as_str(), "Serving"))
}

pub(crate) fn single_listener(bind: String, port: u16) -> Vec<ListenerEndpoint> {
    vec![ListenerEndpoint {
        server_id: "default".to_string(),
        bind,
        port,
    }]
}

pub(crate) fn format_temp_state_path(state_dir: &Path, pid: u32) -> PathBuf {
    state_dir.join(format!("{STATE_FILE_NAME}.tmp.{pid}"))
}

pub(crate) fn format_health_url(bind: &str, port: u16) -> String {
    format!("http://{}:{port}/health", health_host(bind))
}

pub(crate) fn format_listener_timeout(
    timeout_ms: u64,
    ep: &ListenerEndpoint,
    expected_gen: u64,
) -> String {
    format!(
        "timed out after {timeout_ms}ms waiting for listener `{}` ({}:{}) generation={expected_gen}",
        ep.server_id, ep.bind, ep.port
    )
}
