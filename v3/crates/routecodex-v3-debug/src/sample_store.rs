use serde_json::{Map, Value};
use std::fs;
use std::io::{BufWriter, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::sample_retention::enforce_v3_codex_sample_global_retention;

/// Samples are retained by request-id directory. A request may have client
/// request/response plus provider request/response files, but those files are
/// one sample record and consume one retention slot.
pub const V3_CODEX_SAMPLE_REQUEST_RETENTION: usize = 100;
const V3_CODEX_SAMPLE_PERSIST_FAILURE_LIMIT: usize = 256;

enum V3CodexSamplePersistQueueMessage {
    Persist {
        job: V3CodexSamplePersistJob,
    },
    Barrier {
        reply: tokio::sync::oneshot::Sender<Vec<V3CodexSamplePersistFailure>>,
    },
}

#[derive(Default)]
struct V3CodexSamplePersistAdmission {
    sender: Option<tokio::sync::mpsc::UnboundedSender<V3CodexSamplePersistQueueMessage>>,
    quiesced: bool,
}

pub struct V3CodexSampleExecGuard {
    store: Arc<V3CodexSampleStore>,
}

impl std::fmt::Debug for V3CodexSampleExecGuard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3CodexSampleExecGuard")
            .finish_non_exhaustive()
    }
}

impl Drop for V3CodexSampleExecGuard {
    fn drop(&mut self) {
        self.store
            .enqueue
            .write()
            .unwrap_or_else(|error| {
                eprintln!("codex sample persist queue lock poisoned during exec recovery: {error}");
                error.into_inner()
            })
            .quiesced = false;
    }
}

impl V3CodexSampleExecGuard {
    pub fn persist_failures(&self) -> Vec<V3CodexSamplePersistFailure> {
        self.store.persist_failure_snapshot()
    }
}

#[derive(Default)]
struct V3CodexSamplePersistFailureLedger {
    failures: Vec<V3CodexSamplePersistFailure>,
    additional_failures: usize,
}

pub struct V3CodexSampleStore {
    enabled: bool,
    retention: usize,
    enqueue: RwLock<V3CodexSamplePersistAdmission>,
    submitted_write: AtomicBool,
    persist_failures: Mutex<V3CodexSamplePersistFailureLedger>,
}

pub struct V3CodexSamplePersistHandle {
    stop: Option<tokio::sync::mpsc::UnboundedSender<V3CodexSamplePersistQueueMessage>>,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    store: Arc<V3CodexSampleStore>,
}

impl std::fmt::Debug for V3CodexSamplePersistHandle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("V3CodexSamplePersistHandle")
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct V3CodexSamplePersistJob {
    pub port: u16,
    pub entry_protocol: String,
    pub endpoint: String,
    pub request_id: String,
    pub file_name: String,
    pub payload: Arc<Value>,
}

impl Default for V3CodexSamplePersistJob {
    fn default() -> Self {
        Self {
            port: 10000,
            entry_protocol: "responses".to_string(),
            endpoint: "/v1/responses".to_string(),
            request_id: "req-test".to_string(),
            file_name: "request.json".to_string(),
            payload: Arc::new(Value::Object(Map::new())),
        }
    }
}

#[derive(Debug, Clone)]
pub struct V3CodexSamplePersistFailure {
    pub request_id: String,
    pub file_name: String,
    pub reason: String,
}

impl std::fmt::Display for V3CodexSamplePersistFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "request={} file={} reason={}",
            self.request_id, self.file_name, self.reason
        )
    }
}

impl V3CodexSamplePersistHandle {
    pub async fn quiesce_for_exec(&self) -> Result<V3CodexSampleExecGuard, String> {
        let guard = {
            let mut admission =
                self.store.enqueue.write().map_err(|error| {
                    format!("codex sample persist queue lock poisoned: {error}")
                })?;
            let sender = admission
                .sender
                .as_ref()
                .ok_or_else(|| "codex sample persist worker is not running".to_string())?;
            if sender.is_closed() {
                return Err("codex sample persist queue unavailable".to_string());
            }
            if admission.quiesced {
                return Err("codex sample exec preparation already active".to_string());
            }
            admission.quiesced = true;
            V3CodexSampleExecGuard {
                store: Arc::clone(&self.store),
            }
        };
        // Both producers mark the store under the admission read lock. After
        // cutoff an unused worker has nothing to drain, even if its task has
        // not been scheduled. Keep the barrier after any write submission.
        if !self.store.submitted_write.load(Ordering::Relaxed) {
            return Ok(guard);
        }
        self.wait_for_drain().await?;
        Ok(guard)
    }

    async fn wait_for_drain(&self) -> Result<Vec<V3CodexSamplePersistFailure>, String> {
        let sender = self
            .store
            .enqueue
            .read()
            .map_err(|error| format!("codex sample persist queue lock poisoned: {error}"))?
            .sender
            .clone()
            .or_else(|| self.stop.as_ref().cloned())
            .ok_or_else(|| "codex sample persist worker is not running".to_string())?;
        let (reply, result) = tokio::sync::oneshot::channel();
        sender
            .send(V3CodexSamplePersistQueueMessage::Barrier { reply })
            .map_err(|_| "codex sample persist queue unavailable".to_string())?;
        result
            .await
            .map_err(|error| format!("codex sample persist barrier failed: {error}"))
    }

    /// Await worker termination and return failures not already reported by a barrier.
    pub async fn shutdown(&mut self) -> Vec<V3CodexSamplePersistFailure> {
        self.store
            .enqueue
            .write()
            .unwrap_or_else(|error| {
                eprintln!("codex sample persist queue lock poisoned during shutdown: {error}");
                error.into_inner()
            })
            .sender
            .take();
        self.stop.take();
        let task = self
            .task
            .lock()
            .unwrap_or_else(|error| {
                eprintln!("codex sample persist task lock poisoned: {error}");
                error.into_inner()
            })
            .take();
        if let Some(task) = task {
            // Awaiting the handle is the wait. Polling `is_finished` with
            // `yield_now` kept the task runnable and burned a whole core for
            // the duration of the shutdown drain.
            if let Err(error) = task.await {
                eprintln!("codex sample persist worker task failed: {error}");
            }
        }
        self.store.persist_failures()
    }

    pub fn persist_failures(&self) -> Vec<V3CodexSamplePersistFailure> {
        self.store.persist_failures()
    }
}

impl V3CodexSampleStore {
    pub fn new(enabled: bool, retention: usize) -> Self {
        Self {
            enabled,
            retention,
            enqueue: RwLock::new(V3CodexSamplePersistAdmission::default()),
            submitted_write: AtomicBool::new(false),
            persist_failures: Mutex::new(V3CodexSamplePersistFailureLedger::default()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn retention(&self) -> usize {
        self.retention
    }

    #[allow(clippy::too_many_arguments)]
    pub fn persist(
        &self,
        port: u16,
        entry_protocol: &str,
        endpoint: &str,
        request_id: &str,
        file_name: &str,
        payload: &Value,
    ) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let samples_root = resolve_v3_codex_samples_root()?;
        let _filesystem_guard = lock_v3_codex_sample_filesystem(&samples_root)?;
        let dir = v3_codex_sample_request_dir(port, entry_protocol, endpoint, request_id)?;
        let is_new_request_dir = !dir.is_dir();
        fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        // 样本含敏感请求/错误载荷：目录 0700、文件 0600（不依赖 umask）。
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
        let path = dir.join(file_name);
        let file = fs::File::create(&path).map_err(|error| error.to_string())?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|error| error.to_string())?;
        let mut file = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut file, payload).map_err(|error| error.to_string())?;
        file.write_all(b"\n").map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        // Retention counts request directories, so the full-tree sweep only needs
        // to run when this write created one.
        if is_new_request_dir {
            enforce_v3_codex_sample_global_retention(&samples_root, Some(&dir), self.retention)?;
        }
        Ok(())
    }

    pub fn enforce_retention(&self) -> Result<(), String> {
        let samples_root = resolve_v3_codex_samples_root()?;
        if !samples_root.exists() {
            return Ok(());
        }
        let _filesystem_guard = lock_v3_codex_sample_filesystem(&samples_root)?;
        enforce_v3_codex_sample_global_retention(&samples_root, None, self.retention)
    }

    pub fn persist_failures(&self) -> Vec<V3CodexSamplePersistFailure> {
        let mut ledger = self.persist_failures.lock().unwrap_or_else(|error| {
            eprintln!("codex sample persist failure ledger lock poisoned: {error}");
            error.into_inner()
        });
        ledger.take()
    }

    fn persist_failure_snapshot(&self) -> Vec<V3CodexSamplePersistFailure> {
        self.persist_failures
            .lock()
            .unwrap_or_else(|error| {
                eprintln!("codex sample persist failure ledger lock poisoned: {error}");
                error.into_inner()
            })
            .snapshot()
    }

    /// Spawn the single async owner for sample persistence.
    pub fn start_persist_worker(self: &Arc<Self>) -> tokio::io::Result<V3CodexSamplePersistHandle> {
        let mut enqueue = self.enqueue.write().map_err(|error| {
            tokio::io::Error::other(format!("codex sample persist queue lock poisoned: {error}"))
        })?;
        if enqueue.sender.is_some() || enqueue.quiesced {
            return Err(tokio::io::Error::new(
                tokio::io::ErrorKind::AlreadyExists,
                "codex sample persist worker already started",
            ));
        }
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let stop_tx = tx.clone();
        let worker_store = Arc::clone(self);
        enqueue.sender = Some(tx.clone());
        drop(enqueue);
        let task = tokio::spawn(run_v3_codex_sample_persist_worker(worker_store, rx));

        Ok(V3CodexSamplePersistHandle {
            stop: Some(stop_tx),
            task: Mutex::new(Some(task)),
            store: Arc::clone(self),
        })
    }

    /// Hot-path enqueue owner. A rejected diagnostic write is reported out of band so it
    /// cannot turn a passable business request into a server error.
    pub fn enqueue_persist(self: &Arc<Self>, job: V3CodexSamplePersistJob) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        let failure_request_id = job.request_id.clone();
        let failure_file_name = job.file_name.clone();
        let reject = |reason: String| {
            record_v3_codex_sample_persist_failure(
                self,
                failure_request_id.clone(),
                failure_file_name.clone(),
                reason,
            );
            Ok(())
        };
        let enqueue = match self.enqueue.read() {
            Ok(enqueue) => enqueue,
            Err(error) => {
                return reject(format!("codex sample persist queue lock poisoned: {error}"));
            }
        };
        if enqueue.quiesced {
            return reject("codex sample refused during exec preparation".to_string());
        }
        let Some(sender) = enqueue.sender.as_ref() else {
            return reject("codex sample persist worker is not running".to_string());
        };
        self.submitted_write.store(true, Ordering::Relaxed);
        let message = V3CodexSamplePersistQueueMessage::Persist { job };
        match sender.send(message) {
            Ok(()) => Ok(()),
            Err(tokio::sync::mpsc::error::SendError(
                V3CodexSamplePersistQueueMessage::Persist { .. },
            )) => reject("codex sample persist queue unavailable".to_string()),
            Err(_) => unreachable!("sample persistence barriers use the queued send path"),
        }
    }
}

async fn run_v3_codex_sample_persist_worker(
    store: Arc<V3CodexSampleStore>,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<V3CodexSamplePersistQueueMessage>,
) {
    while let Some(message) = rx.recv().await {
        match message {
            V3CodexSamplePersistQueueMessage::Persist { job } => {
                persist_v3_codex_sample_persist_job(Arc::clone(&store), job).await;
            }
            V3CodexSamplePersistQueueMessage::Barrier { reply } => {
                let _ = reply.send(store.persist_failure_snapshot());
            }
        }
    }
}

async fn persist_v3_codex_sample_persist_job(
    store: Arc<V3CodexSampleStore>,
    job: V3CodexSamplePersistJob,
) {
    let failure_request_id = job.request_id.clone();
    let failure_file_name = job.file_name.clone();
    let io_failure_store = Arc::clone(&store);
    let join_failure_store = Arc::clone(&store);
    let join_failure_request_id = job.request_id.clone();
    let join_failure_file_name = job.file_name.clone();
    tokio::task::spawn_blocking(move || {
        let result = store.persist(
            job.port,
            &job.entry_protocol,
            &job.endpoint,
            &job.request_id,
            &job.file_name,
            &job.payload,
        );
        if let Err(error) = result {
            record_v3_codex_sample_persist_failure(
                &io_failure_store,
                failure_request_id,
                failure_file_name,
                error,
            );
        }
    })
    .await
    .unwrap_or_else(|error| {
        record_v3_codex_sample_persist_failure(
            &join_failure_store,
            join_failure_request_id,
            join_failure_file_name,
            format!("codex sample persist worker join failed: {error}"),
        );
    })
}

fn record_v3_codex_sample_persist_failure(
    store: &Arc<V3CodexSampleStore>,
    request_id: String,
    file_name: String,
    reason: String,
) {
    let mut failures = store.persist_failures.lock().unwrap_or_else(|error| {
        eprintln!("codex sample persist failure ledger lock poisoned: {error}");
        error.into_inner()
    });
    let failure = V3CodexSamplePersistFailure {
        request_id,
        file_name,
        reason,
    };
    if failures.record(failure.clone()) {
        eprintln!("codex sample persist failed: {failure}");
    }
}

impl V3CodexSamplePersistFailureLedger {
    fn record(&mut self, failure: V3CodexSamplePersistFailure) -> bool {
        if self.failures.len() < V3_CODEX_SAMPLE_PERSIST_FAILURE_LIMIT {
            self.failures.push(failure);
            true
        } else {
            self.additional_failures = self.additional_failures.saturating_add(1);
            false
        }
    }

    fn snapshot(&self) -> Vec<V3CodexSamplePersistFailure> {
        Self::with_omitted_summary(self.failures.clone(), self.additional_failures)
    }

    fn take(&mut self) -> Vec<V3CodexSamplePersistFailure> {
        let failures = std::mem::take(&mut self.failures);
        let additional_failures = std::mem::take(&mut self.additional_failures);
        Self::with_omitted_summary(failures, additional_failures)
    }

    fn with_omitted_summary(
        mut failures: Vec<V3CodexSamplePersistFailure>,
        additional_failures: usize,
    ) -> Vec<V3CodexSamplePersistFailure> {
        if additional_failures > 0 {
            failures.push(V3CodexSamplePersistFailure {
                request_id: "multiple".to_string(),
                file_name: "multiple".to_string(),
                reason: format!(
                    "{additional_failures} additional codex sample persistence failures omitted"
                ),
            });
        }
        failures
    }
}

/// Single owner of the debug sample root: `<HOME>/.rcc/codex-samples`.
/// The runtime sample writer, the server observability projection and the admin
/// artifact reader all resolve artifact locations through this function so the
/// layout never gets a second implementation.
pub fn resolve_v3_codex_samples_root() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "codex sample filesystem requires HOME".to_string())?;
    if home.to_string_lossy().trim().is_empty() {
        return Err("codex sample filesystem requires non-empty HOME".to_string());
    }
    Ok(PathBuf::from(home).join(".rcc").join("codex-samples"))
}

/// Single owner of the `<endpointDir>` mapping used below the samples root.
pub fn format_v3_codex_sample_endpoint_dir(entry_protocol: &str, endpoint: &str) -> String {
    format_v3_codex_sample_endpoint_dir_with(
        V3_CODEX_SAMPLE_ENDPOINT_DIRS,
        entry_protocol,
        endpoint,
    )
}

type V3CodexSampleEndpointDirRow = (Option<&'static str>, &'static str, &'static str);

// @table:protocols id=debug.codex_sample_endpoint_dirs direction=debug hit=ordered
#[rustfmt::skip]
const V3_CODEX_SAMPLE_ENDPOINT_DIRS: &[V3CodexSampleEndpointDirRow] = &[
    (Some("/v1/responses"), "responses", "openai-responses"),
    (Some("/v1/chat/completions"), "openai_chat", "openai-chat-completions"),
    (Some("/v1/images/generations"), "openai_images", "openai-images-generations"),
    (Some("/v1/images/edits"), "openai_images", "openai-images-edits"),
    (Some("/v1/messages"), "anthropic", "anthropic-messages"),
    (None, "gemini", "gemini-generate-content"),
];

fn format_v3_codex_sample_endpoint_dir_with(
    rows: &[V3CodexSampleEndpointDirRow],
    entry_protocol: &str,
    endpoint: &str,
) -> String {
    routecodex_v3_fsm::ordered(rows, |row| {
        row.1 == entry_protocol && (row.0.is_none() || row.0 == Some(endpoint))
    })
    .map_or_else(
        || {
            encode_v3_codex_sample_path_segment(
                endpoint.trim_start_matches('/').replace('/', "-").as_str(),
            )
        },
        |row| row.2.to_string(),
    )
}

/// Single owner of the per-request sample directory segment encoding.
pub fn encode_v3_codex_sample_path_segment(value: &str) -> String {
    let path_safe = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let path_safe = path_safe.trim_matches('_');
    if path_safe.is_empty() {
        "unknown".to_string()
    } else {
        path_safe.to_string()
    }
}

/// Single owner of the per-request debug sample directory:
/// `<samples_root>/<endpointDir>/ports/<port>/<encoded request id>`.
///
/// Callers must treat a missing directory as "no artifact captured", never as
/// proof that the request succeeded or failed.
pub fn v3_codex_sample_request_dir(
    port: u16,
    entry_protocol: &str,
    endpoint: &str,
    request_id: &str,
) -> Result<PathBuf, String> {
    Ok(v3_codex_sample_request_dir_in(
        &resolve_v3_codex_samples_root()?,
        port,
        entry_protocol,
        endpoint,
        request_id,
    ))
}

/// Same layout, with the samples root supplied by the caller. Only the root
/// lookup is environment dependent, so this is the form pure callers and tests
/// use.
pub fn v3_codex_sample_request_dir_in(
    samples_root: &Path,
    port: u16,
    entry_protocol: &str,
    endpoint: &str,
    request_id: &str,
) -> PathBuf {
    samples_root
        .join(format_v3_codex_sample_endpoint_dir(
            entry_protocol,
            endpoint,
        ))
        .join("ports")
        .join(port.to_string())
        .join(encode_v3_codex_sample_path_segment(request_id))
}

// Startup retention and persistence share this directory across stores and
// processes. Keep the lock inode outside the request directories that retention
// removes; closing the File releases the lock on every success/error path.
pub(crate) fn lock_v3_codex_sample_filesystem(samples_root: &Path) -> Result<fs::File, String> {
    fs::create_dir_all(samples_root).map_err(|error| error.to_string())?;
    let path = samples_root.join(".retention.lock");
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(|error| format!("codex sample filesystem lock {}: {error}", path.display()))?;
    file.lock()
        .map_err(|error| format!("codex sample filesystem lock {}: {error}", path.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_dir_table_maps_protocol_endpoint_and_wildcard_fallback() {
        assert_eq!(
            format_v3_codex_sample_endpoint_dir("responses", "/v1/responses"),
            "openai-responses"
        );
        assert_eq!(
            format_v3_codex_sample_endpoint_dir("openai_chat", "/v1/chat/completions"),
            "openai-chat-completions"
        );
        assert_eq!(
            format_v3_codex_sample_endpoint_dir("openai_images", "/v1/images/edits"),
            "openai-images-edits"
        );
        assert_eq!(
            format_v3_codex_sample_endpoint_dir("gemini", "/v1beta/models/x:generateContent"),
            "gemini-generate-content"
        );
        assert_eq!(
            format_v3_codex_sample_endpoint_dir("custom", "/v1/other/path"),
            "v1-other-path"
        );
    }

    #[test]
    fn endpoint_dir_table_row_change_changes_sample_directory() {
        let rows = [(Some("/v1/responses"), "responses", "table-changed-dir")];
        assert_eq!(
            format_v3_codex_sample_endpoint_dir_with(&rows, "responses", "/v1/responses"),
            "table-changed-dir"
        );
        let wildcard_rows = [(None, "gemini", "gemini-wildcard-row")];
        assert_eq!(
            format_v3_codex_sample_endpoint_dir_with(&wildcard_rows, "gemini", "/anything"),
            "gemini-wildcard-row"
        );
    }
}
