use pipeline_runtime::operators::identity::{canonical_key, AliasRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub mod observability_store;
mod sample_retention;
pub mod sample_store;

pub use observability_store::{
    v3_webui_observability_append_row_with_retention, v3_webui_observability_read_raw_rows_from,
    V3WebuiObservabilityRawRead, V3WebuiObservabilityStoreError,
    V3_WEBUI_OBSERVABILITY_SCHEMA_VERSION,
};
pub use sample_store::{
    encode_v3_codex_sample_path_segment, format_v3_codex_sample_endpoint_dir,
    resolve_v3_codex_samples_root, v3_codex_sample_request_dir, v3_codex_sample_request_dir_in,
    V3CodexSampleExecGuard, V3CodexSamplePersistFailure, V3CodexSamplePersistHandle,
    V3CodexSamplePersistJob, V3CodexSampleStore, V3_CODEX_SAMPLE_REQUEST_RETENTION,
};

pub const V3_DEFAULT_SNAPSHOT_STAGE_SELECTOR: &str =
    "client-request,provider-request,provider-response,client-response";

#[derive(Debug, Default)]
pub struct V3DebugBoundedTextCapture {
    bytes: Vec<u8>,
    total_bytes: usize,
}

impl V3DebugBoundedTextCapture {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn append(&mut self, bytes: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(bytes.len());
        self.bytes.extend_from_slice(bytes);
    }

    pub fn rendered_text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3Debug01NodeEventRegistered {
    pub server_id: String,
    pub method: String,
    pub path: String,
    pub node_id: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct V3DebugRuntimeConfig {
    pub log_console: bool,
    pub log_file: Option<String>,
    pub snapshots_enabled: bool,
    pub snapshot_stages: Option<String>,
    pub dry_run_enabled: bool,
    pub event_retention: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3DebugTraceScope {
    pub server_id: String,
    pub request_id: String,
    pub execution_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3DebugEventProjection {
    pub sequence: u64,
    pub server_id: String,
    pub request_id: String,
    pub execution_id: String,
    pub node_id: String,
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct V3DebugStatusProjection {
    pub log_console: bool,
    pub log_file: Option<String>,
    /// Reason the optional `log_file` sink is unavailable. Absent while the
    /// configured sink works; present means the runtime degraded that sink and
    /// did not report it as a working one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_sink_failure: Option<String>,
    pub snapshots_enabled: bool,
    pub snapshot_stages: String,
    pub dry_run_enabled: bool,
    pub event_count: usize,
    pub dry_run_fixture_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct V3DryRunFixture {
    pub fixture_id: String,
    pub server_id: String,
    pub method: String,
    pub path: String,
    pub request_payload: Value,
    pub response_payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3DryRunExecutionPlan {
    pub fixture_id: String,
    pub server_id: String,
    pub method: String,
    pub path: String,
    pub terminal_effect: &'static str,
}

#[derive(Debug)]
pub enum V3DebugError {
    Disabled(&'static str),
    FixtureNotFound(String),
    MalformedFixture(String),
    Sink(String),
    Poisoned(String),
}

impl std::fmt::Display for V3DebugError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Disabled(feature) => write!(formatter, "debug feature disabled: {feature}"),
            Self::FixtureNotFound(id) => write!(formatter, "dry-run fixture not found: {id}"),
            Self::MalformedFixture(message) => {
                write!(formatter, "malformed dry-run fixture: {message}")
            }
            Self::Sink(message) => write!(formatter, "debug sink failed: {message}"),
            Self::Poisoned(message) => write!(formatter, "debug runtime lock poisoned: {message}"),
        }
    }
}

impl std::error::Error for V3DebugError {}

type V3DebugResult<T> = Result<T, V3DebugError>;

/// Size cap for the debug log file. The sink rotates the live file to a single
/// `.1` generation once it grows past this, so an always-on debug log cannot
/// grow without bound.
pub const V3_DEBUG_LOG_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct V3DebugRuntime {
    config: Arc<V3DebugRuntimeConfig>,
    state: Arc<RwLock<V3DebugState>>,
    sequence: Arc<AtomicU64>,
    /// Long-lived append handle for `config.log_file`. Opening the file per
    /// record cost a `create_dir_all` + `open` + `write` + `close` per debug
    /// line; the handle is re-validated per line so the sink still self-heals
    /// when a log directory is removed underneath a running runtime.
    log_sink: Option<Arc<Mutex<BufWriter<File>>>>,
    /// Reason the optional `log_file` sink is unavailable.
    ///
    /// The debug log sink is optional and Debug is never business truth, so a
    /// runtime whose configured sink cannot be opened stays usable. This records
    /// the failure so a degraded sink is never reported as a working one.
    log_sink_failure: Option<Arc<str>>,
}

#[derive(Debug, Default)]
struct V3DebugState {
    events: VecDeque<V3DebugEventProjection>,
    dry_run_fixtures: BTreeMap<String, V3DryRunFixture>,
}

impl V3DebugRuntime {
    pub fn new(config: V3DebugRuntimeConfig) -> V3DebugResult<Self> {
        let log_sink = match config.log_file.as_deref() {
            Some(path) => Some(Arc::new(Mutex::new(open_v3_debug_log_sink(path)?))),
            None => None,
        };
        Ok(Self {
            config: Arc::new(config),
            state: Arc::new(RwLock::new(V3DebugState::default())),
            sequence: Arc::new(AtomicU64::new(1)),
            log_sink,
            log_sink_failure: None,
        })
    }

    /// Mark the optional `log_file` sink unavailable and record the reason.
    ///
    /// The startup owner calls this when the configured sink could not be
    /// opened. The runtime keeps every other debug capability and reports the
    /// sink as failed instead of silently reporting success; no substitute sink
    /// is created.
    pub fn mark_log_sink_unavailable(&mut self, reason: impl Into<String>) {
        self.log_sink_failure = Some(Arc::from(reason.into()));
    }

    pub fn start_trace(
        &self,
        server_id: impl Into<String>,
        request_id: impl Into<String>,
        execution_id: impl Into<String>,
    ) -> V3DebugResult<V3DebugTraceScope> {
        Ok(V3DebugTraceScope {
            server_id: server_id.into(),
            request_id: request_id.into(),
            execution_id: execution_id.into(),
        })
    }

    pub fn next_execution_id(&self, server_id: &str) -> String {
        format!(
            "{}-exec-{}",
            server_id,
            self.sequence.fetch_add(1, Ordering::SeqCst)
        )
    }

    pub fn node_events_enabled(&self) -> bool {
        self.config.event_retention > 0 || self.log_sink.is_some()
    }

    pub fn record_node_event(
        &self,
        scope: &V3DebugTraceScope,
        node_id: impl Into<String>,
        event: impl Into<String>,
        details: Option<Value>,
    ) -> V3DebugResult<V3DebugEventProjection> {
        if !self.node_events_enabled() {
            return Ok(V3DebugEventProjection {
                sequence: 0,
                server_id: scope.server_id.clone(),
                request_id: scope.request_id.clone(),
                execution_id: scope.execution_id.clone(),
                node_id: node_id.into(),
                event: event.into(),
                details: None,
            });
        }
        let projection = V3DebugEventProjection {
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst),
            server_id: scope.server_id.clone(),
            request_id: scope.request_id.clone(),
            execution_id: scope.execution_id.clone(),
            node_id: node_id.into(),
            event: event.into(),
            details,
        };
        if self.config.event_retention > 0 {
            let mut state = self.write_state()?;
            state.events.push_back(projection.clone());
            while state.events.len() > self.config.event_retention {
                state.events.pop_front();
            }
        }
        self.write_sink(&projection)?;
        Ok(projection)
    }

    pub fn append_human_console_line(&self, line: &str) -> V3DebugResult<()> {
        self.write_log_line(line)
    }

    pub fn should_capture_snapshot_stage(&self, stage: &str) -> bool {
        if !self.config.snapshots_enabled {
            return false;
        }
        should_capture_v3_snapshot_stage(self.config.snapshot_stages.as_deref(), stage)
    }

    pub fn register_dry_run_fixture(&self, fixture: V3DryRunFixture) -> V3DebugResult<()> {
        if !self.config.dry_run_enabled {
            return Err(V3DebugError::Disabled("dry_run"));
        }
        for (value, field) in [
            (&fixture.fixture_id, "fixture_id"),
            (&fixture.server_id, "server_id"),
            (&fixture.method, "method"),
        ] {
            if value.trim().is_empty() {
                return Err(V3DebugError::MalformedFixture(format!("{field} is empty")));
            }
        }
        if !fixture.path.starts_with('/') {
            return Err(V3DebugError::MalformedFixture(
                "path must start with /".to_string(),
            ));
        }
        self.write_state()?
            .dry_run_fixtures
            .insert(fixture.fixture_id.clone(), fixture);
        Ok(())
    }

    pub fn dry_run_fixture(&self, fixture_id: &str) -> V3DebugResult<V3DryRunFixture> {
        self.read_state()?
            .dry_run_fixtures
            .get(fixture_id)
            .cloned()
            .ok_or_else(|| V3DebugError::FixtureNotFound(fixture_id.to_string()))
    }

    pub fn build_dry_run_execution_plan(
        &self,
        fixture_id: &str,
    ) -> V3DebugResult<V3DryRunExecutionPlan> {
        let fixture = self.dry_run_fixture(fixture_id)?;
        Ok(V3DryRunExecutionPlan {
            fixture_id: fixture.fixture_id,
            server_id: fixture.server_id,
            method: fixture.method,
            path: fixture.path,
            terminal_effect: "no_network_send",
        })
    }

    pub fn status(&self) -> V3DebugResult<V3DebugStatusProjection> {
        let state = self.read_state()?;
        Ok(V3DebugStatusProjection {
            log_console: self.config.log_console,
            log_file: self.config.log_file.clone(),
            log_sink_failure: self.log_sink_failure.as_deref().map(str::to_string),
            snapshots_enabled: self.config.snapshots_enabled,
            snapshot_stages: effective_v3_snapshot_stage_selector(
                self.config.snapshot_stages.as_deref(),
            )
            .to_string(),
            dry_run_enabled: self.config.dry_run_enabled,
            event_count: state.events.len(),
            dry_run_fixture_count: state.dry_run_fixtures.len(),
        })
    }

    pub fn logs(&self) -> V3DebugResult<Vec<V3DebugEventProjection>> {
        Ok(self.read_state()?.events.iter().cloned().collect())
    }

    fn write_state(&self) -> V3DebugResult<std::sync::RwLockWriteGuard<'_, V3DebugState>> {
        self.state
            .write()
            .map_err(|error| V3DebugError::Poisoned(error.to_string()))
    }

    fn read_state(&self) -> V3DebugResult<std::sync::RwLockReadGuard<'_, V3DebugState>> {
        self.state
            .read()
            .map_err(|error| V3DebugError::Poisoned(error.to_string()))
    }

    fn write_sink(&self, event: &V3DebugEventProjection) -> V3DebugResult<()> {
        if self.log_sink.is_none() {
            return Ok(());
        }
        let line =
            serde_json::to_string(event).map_err(|error| V3DebugError::Sink(error.to_string()))?;
        // Node events are internal debug evidence. Human-readable console
        // output is emitted explicitly through append_human_console_line.
        self.write_log_line(&line)
    }

    /// Appends one line to the configured debug log file.
    ///
    /// The sink self-heals: a log directory removed underneath a running
    /// runtime is recreated on the next write, so the live file is re-validated
    /// instead of trusting the cached handle. A file that the path no longer
    /// names — removed, or rotated by another writer sharing the same
    /// `log_file` — is reopened so lines keep landing in the current
    /// generation. The same check enforces the size cap by rotating to a single
    /// `.1` generation.
    fn write_log_line(&self, line: &str) -> V3DebugResult<()> {
        let Some(sink) = self.log_sink.as_deref() else {
            return Ok(());
        };
        let path = self
            .config
            .log_file
            .as_deref()
            .expect("a log sink implies a configured log file");
        let mut sink = sink
            .lock()
            .map_err(|error| V3DebugError::Poisoned(error.to_string()))?;
        // Follow a symlinked `log_file`: the comparison is against the file the
        // handle actually writes to, and the cap applies to that file's length.
        let live = fs::metadata(path).ok();
        let live_identity = live
            .as_ref()
            .map(|metadata| (metadata.dev(), metadata.ino()));
        let sink_identity = sink
            .get_ref()
            .metadata()
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()));
        if live_identity.is_some() && live_identity != sink_identity {
            // The cached handle no longer writes to the file the path names.
            *sink = BufWriter::new(open_log_file_for_append(path)?);
        } else if live
            .as_ref()
            .is_none_or(|metadata| metadata.len() > V3_DEBUG_LOG_MAX_BYTES)
        {
            if live.is_some() {
                rotate_v3_debug_log_file(path)?;
            }
            *sink = BufWriter::new(open_log_file_for_append(path)?);
        }
        writeln!(sink, "{line}").map_err(|error| V3DebugError::Sink(error.to_string()))?;
        sink.flush()
            .map_err(|error| V3DebugError::Sink(error.to_string()))
    }
}

/// Opens the debug log sink, rotating an oversized live file first so the
/// cap holds across restarts as well as during a run.
///
/// Rotation here is best effort: a log that cannot be rotated must not stop the
/// runtime from starting. The sink still opens and keeps appending, and the cap
/// is retried on the next write. A rotation that fails outright is announced
/// rather than swallowed, so an oversized live log leaves evidence even when
/// startup continues.
fn open_v3_debug_log_sink(path: &str) -> V3DebugResult<BufWriter<File>> {
    if fs::metadata(path)
        .map(|metadata| metadata.len() > V3_DEBUG_LOG_MAX_BYTES)
        .unwrap_or(false)
    {
        if let Err(error) = rotate_v3_debug_log_file(path) {
            eprintln!(
                "[RouteCodexV3] debug log {path} could not be rotated at startup: {error}; continuing with the oversized file and retrying the cap on the next write"
            );
        }
    }
    open_log_file_for_append(path).map(BufWriter::new)
}

/// Rotates the live log to its single `.1` generation, replacing any previous
/// one.
///
/// A symlinked `log_file` is rotated by its target: renaming the link itself
/// would turn `log_file` into a regular file and leave the real target — the
/// file an external tail is reading — orphaned above the cap forever.
///
/// Rename is preferred because a tail keeps reading a complete file, but it
/// needs write access to the *directory* and a free `.1` name. Truncating the
/// live file needs write access only to the file, which the sink already holds,
/// so it backs the rename up rather than failing the cap outright. Truncating
/// discards the previous generation, so it is announced rather than done
/// silently.
fn rotate_v3_debug_log_file(path: &str) -> V3DebugResult<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    let mut rotated = target.clone().into_os_string();
    rotated.push(".1");
    if fs::rename(&target, PathBuf::from(rotated)).is_ok() {
        return Ok(());
    }
    let file = OpenOptions::new()
        .write(true)
        .open(&target)
        .map_err(|error| V3DebugError::Sink(error.to_string()))?;
    file.set_len(0)
        .map_err(|error| V3DebugError::Sink(error.to_string()))?;
    eprintln!(
        "[RouteCodexV3] debug log {} could not be rotated to its .1 generation; truncated in place to keep the size cap",
        target.display()
    );
    Ok(())
}

fn open_log_file_for_append(path: &str) -> V3DebugResult<File> {
    ensure_log_file_parent_dir(path)?;
    let open = || OpenOptions::new().create(true).append(true).open(path);
    match open() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure_log_file_parent_dir(path)?;
            open().map_err(|error| V3DebugError::Sink(error.to_string()))
        }
        result => result.map_err(|error| V3DebugError::Sink(error.to_string())),
    }
}

fn ensure_log_file_parent_dir(path: &str) -> V3DebugResult<()> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        fs::create_dir_all(parent).map_err(|error| V3DebugError::Sink(error.to_string()))?;
    }
    Ok(())
}

pub fn effective_v3_snapshot_stage_selector(selector: Option<&str>) -> &str {
    selector
        .map(str::trim)
        .filter(|selector| !selector.is_empty())
        .unwrap_or(V3_DEFAULT_SNAPSHOT_STAGE_SELECTOR)
}

// @table:protocols id=debug.snapshot_stage_token_aliases direction=debug
#[rustfmt::skip]
const V3_SNAPSHOT_STAGE_TOKEN_ALIASES: &[AliasRow] = &[AliasRow { alias: "all", canonical: "*" }];

pub fn should_capture_v3_snapshot_stage(selector: Option<&str>, stage: &str) -> bool {
    should_capture_v3_snapshot_stage_with(V3_SNAPSHOT_STAGE_TOKEN_ALIASES, selector, stage)
}

fn should_capture_v3_snapshot_stage_with(
    token_aliases: &[AliasRow],
    selector: Option<&str>,
    stage: &str,
) -> bool {
    let normalized_stage = stage.trim().to_ascii_lowercase();
    if normalized_stage.is_empty() {
        return false;
    }
    let selector = effective_v3_snapshot_stage_selector(selector);
    let mut tokens = selector
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .peekable();
    if tokens.peek().is_none() {
        return should_capture_v3_snapshot_stage(None, &normalized_stage);
    }
    tokens.any(|token| {
        let token = canonical_key(token, token_aliases).unwrap_or_default();
        token == "*"
            || token.strip_suffix('*').map_or_else(
                || normalized_stage == token,
                |prefix| !prefix.is_empty() && normalized_stage.starts_with(prefix),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_stage_selector_accepts_defaults_exact_prefix_and_wildcards() {
        assert!(should_capture_v3_snapshot_stage(None, "client-request"));
        assert!(should_capture_v3_snapshot_stage(
            Some("provider-*"),
            "provider-response"
        ));
        assert!(should_capture_v3_snapshot_stage(
            Some("client-request, provider-request"),
            "provider-request"
        ));
        assert!(should_capture_v3_snapshot_stage(Some("all"), "anything"));
        assert!(should_capture_v3_snapshot_stage(Some("*"), "anything"));
        assert!(!should_capture_v3_snapshot_stage(
            Some("provider-*"),
            "client-response"
        ));
        assert!(!should_capture_v3_snapshot_stage(Some("provider-*"), ""));
    }

    #[test]
    fn snapshot_stage_wildcard_table_row_change_changes_capture() {
        assert!(!should_capture_v3_snapshot_stage_with(
            V3_SNAPSHOT_STAGE_TOKEN_ALIASES,
            Some("every"),
            "client-request"
        ));
        let aliases = [
            AliasRow {
                alias: "all",
                canonical: "*",
            },
            AliasRow {
                alias: "every",
                canonical: "*",
            },
        ];
        assert!(should_capture_v3_snapshot_stage_with(
            &aliases,
            Some("every"),
            "client-request"
        ));
    }
}
