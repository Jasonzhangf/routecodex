pub mod flight_record;
pub mod flight_record_sanitize;
pub mod flight_record_store;
pub use flight_record::*;
pub use flight_record_store::{
    generate_flight_record_replay, FlightRecordManifest, FlightRecordRead, FlightRecordStore,
};
#[cfg(test)]
mod flight_record_tests;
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
    v3_provider_usage_append_fact, v3_provider_usage_backfill_detail,
    v3_provider_usage_coverage_path, v3_provider_usage_ensure_statistics_coverage,
    v3_provider_usage_facts_path, v3_provider_usage_generation_path,
    v3_provider_usage_mark_detail_started, v3_provider_usage_mark_gap,
    v3_provider_usage_persist_before_detail, v3_provider_usage_read_coverage_with_limits,
    v3_provider_usage_read_generation, v3_provider_usage_read_generation_with_limits,
    v3_provider_usage_reconcile_detail, v3_webui_observability_append_row,
    v3_webui_observability_append_row_with_retention,
    v3_webui_observability_append_row_without_retention_hard_cap,
    v3_webui_observability_read_provider_usage,
    v3_webui_observability_read_provider_usage_with_limits, v3_webui_observability_read_raw_rows,
    v3_webui_observability_read_raw_rows_from, v3_webui_observability_read_rows,
    v3_webui_observability_read_rows_bounded, V3ProviderUsageCapacityReason,
    V3ProviderUsageCoverage, V3ProviderUsageFact, V3ProviderUsageFactResult,
    V3ProviderUsageGenerationState, V3ProviderUsagePersistenceLimits,
    V3ProviderUsagePersistenceStore, V3ProviderUsageRead, V3WebuiObservabilityRawRead,
    V3WebuiObservabilityStoreError, V3_WEBUI_OBSERVABILITY_SCHEMA_VERSION,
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

pub fn register_v3_debug_01_pending_endpoint_event(
    server_id: impl Into<String>,
    method: impl Into<String>,
    path: impl Into<String>,
) -> V3Debug01NodeEventRegistered {
    V3Debug01NodeEventRegistered {
        server_id: server_id.into(),
        method: method.into(),
        path: path.into(),
        node_id: "V3Debug01NodeEventRegistered",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3DebugRuntimeConfig {
    pub log_console: bool,
    pub log_file: Option<String>,
    pub snapshots_enabled: bool,
    pub snapshot_stages: Option<String>,
    pub dry_run_enabled: bool,
    pub raw_request_retention: usize,
    pub raw_response_retention: usize,
    pub event_retention: usize,
    pub redaction: V3RedactionPolicy,
}

impl Default for V3DebugRuntimeConfig {
    fn default() -> Self {
        Self {
            log_console: false,
            log_file: None,
            snapshots_enabled: false,
            snapshot_stages: None,
            dry_run_enabled: false,
            raw_request_retention: 16,
            raw_response_retention: 16,
            event_retention: 512,
            redaction: V3RedactionPolicy,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3RedactionPolicy;

impl Default for V3RedactionPolicy {
    fn default() -> Self {
        Self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct V3DebugTraceScope {
    pub server_id: String,
    pub request_id: String,
    pub execution_id: String,
}

impl V3DebugTraceScope {
    fn key(&self) -> String {
        format!(
            "{}:{}:{}",
            self.server_id, self.request_id, self.execution_id
        )
    }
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

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3DebugRawCaptureProjection {
    pub sequence: u64,
    pub server_id: String,
    pub request_id: String,
    pub execution_id: String,
    pub kind: String,
    pub payload: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct V3DebugSnapshotProjection {
    pub sequence: u64,
    pub session_id: String,
    pub server_id: String,
    pub request_id: String,
    pub execution_id: String,
    pub node_id: String,
    pub payload: Value,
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
    pub raw_request_count: usize,
    pub raw_response_count: usize,
    pub snapshot_count: usize,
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
    SnapshotSessionNotFound(String),
    SnapshotScopeMismatch(String),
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
            Self::SnapshotSessionNotFound(id) => {
                write!(formatter, "snapshot session not found: {id}")
            }
            Self::SnapshotScopeMismatch(id) => {
                write!(formatter, "snapshot session scope mismatch: {id}")
            }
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
    raw_requests: VecDeque<V3DebugRawCaptureProjection>,
    raw_responses: VecDeque<V3DebugRawCaptureProjection>,
    snapshot_sessions: BTreeMap<String, V3SnapshotSession>,
    snapshots: VecDeque<V3DebugSnapshotProjection>,
    dry_run_fixtures: BTreeMap<String, V3DryRunFixture>,
}

#[derive(Debug, Clone)]
struct V3SnapshotSession {
    scope_key: String,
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

    pub fn next_request_id(&self, server_id: &str) -> String {
        format!(
            "{}-req-{}",
            server_id,
            self.sequence.fetch_add(1, Ordering::SeqCst)
        )
    }

    pub fn next_execution_id(&self, server_id: &str) -> String {
        format!(
            "{}-exec-{}",
            server_id,
            self.sequence.fetch_add(1, Ordering::SeqCst)
        )
    }

    pub fn record_node_event(
        &self,
        scope: &V3DebugTraceScope,
        node_id: impl Into<String>,
        event: impl Into<String>,
        details: Option<Value>,
    ) -> V3DebugResult<V3DebugEventProjection> {
        let projection = V3DebugEventProjection {
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst),
            server_id: scope.server_id.clone(),
            request_id: scope.request_id.clone(),
            execution_id: scope.execution_id.clone(),
            node_id: node_id.into(),
            event: event.into(),
            details: details
                .map(|value| project_debug_value_verbatim(&self.config.redaction, value)),
        };
        {
            let mut state = self.write_state()?;
            state.events.push_back(projection.clone());
            retain_latest(&mut state.events, self.config.event_retention);
        }
        self.write_sink(&projection)?;
        Ok(projection)
    }

    pub fn append_human_console_line(&self, line: &str) -> V3DebugResult<()> {
        self.write_log_line(line)
    }

    pub fn project_payload_verbatim(&self, payload: Value) -> Value {
        project_debug_value_verbatim(&self.config.redaction, payload)
    }

    pub fn capture_raw_request(
        &self,
        scope: &V3DebugTraceScope,
        payload: Value,
    ) -> V3DebugResult<Option<V3DebugRawCaptureProjection>> {
        self.capture_raw(scope, "request", payload, self.config.raw_request_retention)
    }

    pub fn capture_raw_response(
        &self,
        scope: &V3DebugTraceScope,
        payload: Value,
    ) -> V3DebugResult<Option<V3DebugRawCaptureProjection>> {
        self.capture_raw(
            scope,
            "response",
            project_debug_value_verbatim(&self.config.redaction, payload),
            self.config.raw_response_retention,
        )
    }

    fn capture_raw(
        &self,
        scope: &V3DebugTraceScope,
        kind: &str,
        payload: Value,
        retention: usize,
    ) -> V3DebugResult<Option<V3DebugRawCaptureProjection>> {
        if retention == 0 {
            return Ok(None);
        }
        let mut state = self.write_state()?;
        if let Some(existing) = match kind {
            "request" => state.raw_requests.iter().find(|capture| {
                capture.server_id == scope.server_id
                    && capture.request_id == scope.request_id
                    && capture.execution_id == scope.execution_id
            }),
            "response" => state.raw_responses.iter().find(|capture| {
                capture.server_id == scope.server_id
                    && capture.request_id == scope.request_id
                    && capture.execution_id == scope.execution_id
            }),
            _ => unreachable!("fixed raw capture kind"),
        } {
            return Ok(Some(existing.clone()));
        }
        let projection = V3DebugRawCaptureProjection {
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst),
            server_id: scope.server_id.clone(),
            request_id: scope.request_id.clone(),
            execution_id: scope.execution_id.clone(),
            kind: kind.to_string(),
            payload: project_debug_value_verbatim(&self.config.redaction, payload),
        };
        match kind {
            "request" => {
                state.raw_requests.push_back(projection.clone());
                retain_latest(&mut state.raw_requests, retention);
            }
            "response" => {
                state.raw_responses.push_back(projection.clone());
                retain_latest(&mut state.raw_responses, retention);
            }
            _ => unreachable!("fixed raw capture kind"),
        }
        Ok(Some(projection))
    }

    pub fn start_snapshot_session(
        &self,
        scope: &V3DebugTraceScope,
        reason: impl AsRef<str>,
    ) -> V3DebugResult<String> {
        if !self.config.snapshots_enabled {
            return Err(V3DebugError::Disabled("snapshots"));
        }
        let session_id = format!(
            "snap-{}-{}",
            reason.as_ref(),
            self.sequence.fetch_add(1, Ordering::SeqCst)
        );
        self.write_state()?.snapshot_sessions.insert(
            session_id.clone(),
            V3SnapshotSession {
                scope_key: scope.key(),
            },
        );
        Ok(session_id)
    }

    pub fn should_capture_snapshot_stage(&self, stage: &str) -> bool {
        if !self.config.snapshots_enabled {
            return false;
        }
        should_capture_v3_snapshot_stage(self.config.snapshot_stages.as_deref(), stage)
    }

    pub fn record_snapshot(
        &self,
        scope: &V3DebugTraceScope,
        session_id: &str,
        node_id: impl Into<String>,
        payload: Value,
    ) -> V3DebugResult<V3DebugSnapshotProjection> {
        if !self.config.snapshots_enabled {
            return Err(V3DebugError::Disabled("snapshots"));
        }
        let mut state = self.write_state()?;
        let session = state
            .snapshot_sessions
            .get(session_id)
            .ok_or_else(|| V3DebugError::SnapshotSessionNotFound(session_id.to_string()))?;
        if session.scope_key != scope.key() {
            return Err(V3DebugError::SnapshotScopeMismatch(session_id.to_string()));
        }
        let snapshot = V3DebugSnapshotProjection {
            sequence: self.sequence.fetch_add(1, Ordering::SeqCst),
            session_id: session_id.to_string(),
            server_id: scope.server_id.clone(),
            request_id: scope.request_id.clone(),
            execution_id: scope.execution_id.clone(),
            node_id: node_id.into(),
            payload,
        };
        state.snapshots.push_back(snapshot.clone());
        retain_latest(&mut state.snapshots, self.config.event_retention);
        Ok(snapshot)
    }

    pub fn close_snapshot_session_keep_snapshots(
        &self,
        scope: &V3DebugTraceScope,
        session_id: &str,
    ) -> V3DebugResult<()> {
        let mut state = self.write_state()?;
        let session = state
            .snapshot_sessions
            .get(session_id)
            .ok_or_else(|| V3DebugError::SnapshotSessionNotFound(session_id.to_string()))?;
        if session.scope_key != scope.key() {
            return Err(V3DebugError::SnapshotScopeMismatch(session_id.to_string()));
        }
        state.snapshot_sessions.remove(session_id);
        Ok(())
    }

    pub fn release_snapshot_session(
        &self,
        scope: &V3DebugTraceScope,
        session_id: &str,
    ) -> V3DebugResult<()> {
        let mut state = self.write_state()?;
        let session = state
            .snapshot_sessions
            .get(session_id)
            .ok_or_else(|| V3DebugError::SnapshotSessionNotFound(session_id.to_string()))?;
        if session.scope_key != scope.key() {
            return Err(V3DebugError::SnapshotScopeMismatch(session_id.to_string()));
        }
        state.snapshot_sessions.remove(session_id);
        state
            .snapshots
            .retain(|snapshot| snapshot.session_id != session_id);
        Ok(())
    }

    pub fn register_dry_run_fixture(&self, fixture: V3DryRunFixture) -> V3DebugResult<()> {
        if !self.config.dry_run_enabled {
            return Err(V3DebugError::Disabled("dry_run"));
        }
        if fixture.fixture_id.trim().is_empty() {
            return Err(V3DebugError::MalformedFixture(
                "fixture_id is empty".to_string(),
            ));
        }
        if fixture.server_id.trim().is_empty() {
            return Err(V3DebugError::MalformedFixture(
                "server_id is empty".to_string(),
            ));
        }
        if fixture.method.trim().is_empty() {
            return Err(V3DebugError::MalformedFixture(
                "method is empty".to_string(),
            ));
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
            raw_request_count: state.raw_requests.len(),
            raw_response_count: state.raw_responses.len(),
            snapshot_count: state.snapshots.len(),
            dry_run_fixture_count: state.dry_run_fixtures.len(),
        })
    }

    pub fn logs(&self) -> V3DebugResult<Vec<V3DebugEventProjection>> {
        Ok(self.read_state()?.events.iter().cloned().collect())
    }

    pub fn snapshots(&self) -> V3DebugResult<Vec<V3DebugSnapshotProjection>> {
        Ok(self.read_state()?.snapshots.iter().cloned().collect())
    }

    pub fn raw_requests(&self) -> V3DebugResult<Vec<V3DebugRawCaptureProjection>> {
        Ok(self.read_state()?.raw_requests.iter().cloned().collect())
    }

    pub fn raw_responses(&self) -> V3DebugResult<Vec<V3DebugRawCaptureProjection>> {
        Ok(self.read_state()?.raw_responses.iter().cloned().collect())
    }

    pub fn project_verbatim(&self, value: Value) -> Value {
        project_debug_value_verbatim(&self.config.redaction, value)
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
    ensure_log_file_parent_dir(path)?;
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
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => Ok(file),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure_log_file_parent_dir(path)?;
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|error| V3DebugError::Sink(error.to_string()))
        }
        Err(error) => Err(V3DebugError::Sink(error.to_string())),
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

pub fn should_capture_v3_snapshot_stage(selector: Option<&str>, stage: &str) -> bool {
    let normalized_stage = stage.trim().to_ascii_lowercase();
    if normalized_stage.is_empty() {
        return false;
    }
    let selector = effective_v3_snapshot_stage_selector(selector);
    let mut has_token = false;
    for token in selector
        .split(|character: char| character == ',' || character.is_ascii_whitespace())
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        has_token = true;
        let token = token.to_ascii_lowercase();
        if token == "*" || token == "all" {
            return true;
        }
        if let Some(prefix) = token.strip_suffix('*') {
            if !prefix.is_empty() && normalized_stage.starts_with(prefix) {
                return true;
            }
            continue;
        }
        if normalized_stage == token {
            return true;
        }
    }
    if !has_token {
        return should_capture_v3_snapshot_stage(None, &normalized_stage);
    }
    false
}

fn retain_latest<T>(values: &mut VecDeque<T>, limit: usize) {
    while values.len() > limit {
        values.pop_front();
    }
}

pub fn project_debug_value_verbatim(_policy: &V3RedactionPolicy, value: Value) -> Value {
    value
}
