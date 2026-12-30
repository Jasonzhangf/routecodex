use super::projection::{
    merge_v3_obs_request_meta, resolve_v3_obs_raw_artifact_ref, v3_runtime_usage_is_zero_issue,
};
use super::types::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const V3_WEBUI_RECENT_REQUEST_CAPACITY: usize = 10_000;
const V3_WEBUI_PERSISTENCE_QUEUE_CAPACITY: usize = 1_024;
pub(crate) const V3_WEBUI_HISTORY_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// in-process cache used to merge lifecycle fields and enforce terminal
/// immutability; every accepted event is also appended to the JSONL store.
#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservability {
    pub(crate) inner: Arc<std::sync::Mutex<V3WebuiObservabilityInner>>,
    pub(crate) persistence_writer: Option<V3WebuiObservabilityPersistenceWriter>,
    pub(crate) alarm: Arc<RwLock<Option<String>>>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct V3WebuiObservabilityInner {
    pub(crate) requests: BTreeMap<String, V3ObsRequestRow>,
}

#[derive(Debug)]
pub(crate) enum V3WebuiObservabilityPersistenceCommand {
    Append { row: V3ObsRequestRow },
    Flush(mpsc::Sender<Result<(), String>>),
    Shutdown(mpsc::Sender<Result<(), String>>),
}

#[derive(Debug, Clone)]
pub(crate) struct V3WebuiObservabilityPersistenceWriter {
    pub(crate) alarm: Arc<RwLock<Option<String>>>,
    #[allow(dead_code)] // Retained by the writer and inspected by selected fixture consumers.
    pub(crate) pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
    #[allow(dead_code)] // Configures the writer; not every fixture reads it back.
    pub(crate) history_max_bytes: u64,
    pub(crate) lifecycle: Arc<V3WebuiObservabilityPersistenceWriterLifecycle>,
}

#[derive(Debug)]
pub(crate) struct V3WebuiObservabilityPersistenceWriterLifecycle {
    pub(crate) state: std::sync::Mutex<V3WebuiObservabilityPersistenceWriterLifecycleState>,
    pub(crate) wait_for_completion: bool,
    #[cfg(test)]
    pub(crate) test_drop_joined: Option<mpsc::Sender<std::thread::Result<()>>>,
}

#[derive(Debug)]
pub(crate) struct V3WebuiObservabilityPersistenceWriterLifecycleState {
    pub(crate) sender: Option<mpsc::SyncSender<V3WebuiObservabilityPersistenceCommand>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) close_result: Option<Result<(), String>>,
}

impl V3WebuiObservabilityPersistenceWriterLifecycle {
    pub(crate) fn new(
        sender: mpsc::SyncSender<V3WebuiObservabilityPersistenceCommand>,
        wait_for_completion: bool,
    ) -> Self {
        Self {
            state: std::sync::Mutex::new(V3WebuiObservabilityPersistenceWriterLifecycleState {
                sender: Some(sender),
                thread: None,
                close_result: None,
            }),
            wait_for_completion,
            #[cfg(test)]
            test_drop_joined: None,
        }
    }

    pub(crate) fn attach_thread(&self, thread: std::thread::JoinHandle<()>) {
        if let Ok(mut state) = self.state.lock() {
            state.thread = Some(thread);
        }
    }
}

impl Drop for V3WebuiObservabilityPersistenceWriterLifecycle {
    fn drop(&mut self) {
        let completion = self.state.lock().ok().and_then(|mut state| {
            if state.close_result.is_some() {
                return None;
            }
            let sender = state.sender.take()?;
            let thread = state.thread.take();
            Some((sender, thread))
        });
        if let Some((sender, thread)) = completion {
            let wait_for_completion = self.wait_for_completion;
            #[cfg(test)]
            let test_drop_joined = self.test_drop_joined.take();
            std::thread::spawn(move || {
                let (receipt_sender, receipt_receiver) = mpsc::channel();
                if sender
                    .send(V3WebuiObservabilityPersistenceCommand::Shutdown(
                        receipt_sender,
                    ))
                    .is_ok()
                    && wait_for_completion
                {
                    let _ = receipt_receiver.recv();
                }
                drop(sender);
                if let Some(thread) = thread {
                    let joined = thread.join();
                    #[cfg(test)]
                    if let Some(done) = test_drop_joined {
                        let _ = done.send(joined);
                        return;
                    }
                    let _ = joined;
                }
            });
        }
    }
}

impl V3WebuiObservabilityPersistenceWriter {
    pub(crate) fn start(path: PathBuf, alarm: Arc<RwLock<Option<String>>>) -> Self {
        Self::start_with_limit(path, alarm, V3_WEBUI_HISTORY_MAX_BYTES)
    }

    pub(crate) fn start_with_limit(
        path: PathBuf,
        alarm: Arc<RwLock<Option<String>>>,
        history_max_bytes: u64,
    ) -> Self {
        let (sender, receiver) = mpsc::sync_channel(V3_WEBUI_PERSISTENCE_QUEUE_CAPACITY);
        let pending_write_error = Arc::new(std::sync::Mutex::new(None));
        let writer_alarm = Arc::clone(&alarm);
        let writer_pending_error = Arc::clone(&pending_write_error);
        let spawned = Self::spawn_writer(
            path,
            receiver,
            writer_alarm,
            writer_pending_error,
            history_max_bytes,
        );
        Self::after_spawn(
            alarm,
            pending_write_error,
            sender,
            spawned,
            history_max_bytes,
        )
    }

    pub(crate) fn spawn_writer(
        path: PathBuf,
        receiver: mpsc::Receiver<V3WebuiObservabilityPersistenceCommand>,
        writer_alarm: Arc<RwLock<Option<String>>>,
        pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
        history_max_bytes: u64,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        #[cfg(test)]
        {
            if take_v3_webui_force_writer_spawn_failure() {
                return Err(std::io::Error::other(
                    "injected observability persistence writer start failure",
                ));
            }
        }
        std::thread::Builder::new()
            .name("v3-webui-observability-writer".to_string())
            .spawn(move || {
                run_v3_webui_observability_persistence_writer(
                    path,
                    receiver,
                    writer_alarm,
                    pending_write_error,
                    history_max_bytes,
                );
            })
    }

    pub(crate) fn after_spawn(
        alarm: Arc<RwLock<Option<String>>>,
        pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
        sender: mpsc::SyncSender<V3WebuiObservabilityPersistenceCommand>,
        spawned: std::io::Result<std::thread::JoinHandle<()>>,
        history_max_bytes: u64,
    ) -> Self {
        let lifecycle = Arc::new(V3WebuiObservabilityPersistenceWriterLifecycle::new(
            sender.clone(),
            true,
        ));
        match spawned {
            Ok(thread) => lifecycle.attach_thread(thread),
            Err(error) => {
                // The writer thread is the only owner of the receive side. If
                // it cannot start, every append/flush fails the channel and is
                // surfaced through the persistence alarm instead of crashing
                // the listener at startup. Persisted observability is advisory,
                // not business truth.
                eprintln!("[RouteCodexV3] webui observability persistence disabled: {error}");
                set_v3_webui_observability_alarm(
                    &alarm,
                    format!("observability persistence writer start failed: {error}"),
                );
            }
        }
        Self {
            alarm,
            pending_write_error,
            history_max_bytes,
            lifecycle,
        }
    }

    pub(crate) fn enqueue(&self, row: V3ObsRequestRow) {
        let error = {
            let state = match self.lifecycle.state.lock() {
                Ok(state) => state,
                Err(error) => {
                    set_v3_webui_observability_alarm(
                        &self.alarm,
                        format!("observability persistence lifecycle poisoned: {error}"),
                    );
                    return;
                }
            };
            let Some(sender) = state.sender.as_ref() else {
                return;
            };
            sender
                .try_send(V3WebuiObservabilityPersistenceCommand::Append { row })
                .err()
        };
        if let Some(error) = error {
            set_v3_webui_observability_alarm(
                &self.alarm,
                format!("observability persistence queue rejected row: {error}"),
            );
        }
    }

    pub(crate) async fn flush_for_exec(&self) -> Result<(), String> {
        let (sender, receiver) = mpsc::channel();
        self.lifecycle
            .state
            .lock()
            .map_err(|error| format!("observability persistence lifecycle poisoned: {error}"))?
            .sender
            .as_ref()
            .ok_or_else(|| "observability persistence writer is closed".to_string())?
            .try_send(V3WebuiObservabilityPersistenceCommand::Flush(sender))
            .map_err(|error| format!("observability persistence queue unavailable: {error}"))?;
        loop {
            match receiver.try_recv() {
                Ok(result) => return result,
                Err(mpsc::TryRecvError::Disconnected) => {
                    return Err("observability persistence flush receipt missing".into())
                }
                Err(mpsc::TryRecvError::Empty) => {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await
                }
            }
        }
    }

    pub(crate) async fn close_async(&self) -> Result<(), String> {
        let completion = {
            let mut state = self.lifecycle.state.lock().map_err(|error| {
                format!("observability persistence lifecycle poisoned: {error}")
            })?;
            if let Some(result) = state.close_result.clone() {
                return result;
            }
            // Taking the sole sender seals admission before the first await.
            // The completion worker owns both the terminal command and join,
            // even when a caller stops waiting for it.
            state
                .sender
                .take()
                .map(|sender| (sender, state.thread.take()))
        };
        if let Some((sender, thread)) = completion {
            let writer = self.clone();
            tokio::task::spawn_blocking(move || {
                let result = writer.finish_close(sender, thread);
                let _ = writer.set_close_result(result);
            });
        }
        loop {
            if let Some(result) = self
                .lifecycle
                .state
                .lock()
                .map_err(|error| format!("observability persistence lifecycle poisoned: {error}"))?
                .close_result
                .clone()
            {
                return result;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    pub(crate) fn finish_close(
        &self,
        sender: mpsc::SyncSender<V3WebuiObservabilityPersistenceCommand>,
        thread: Option<std::thread::JoinHandle<()>>,
    ) -> Result<(), String> {
        let (receipt_sender, receipt_receiver) = mpsc::channel();
        let send_result = sender
            .send(V3WebuiObservabilityPersistenceCommand::Shutdown(
                receipt_sender,
            ))
            .map_err(|error| format!("observability persistence writer unavailable: {error}"));
        let shutdown_result = send_result.and_then(|()| {
            receipt_receiver.recv().unwrap_or_else(|error| {
                Err(format!(
                    "observability persistence shutdown receipt missing: {error}"
                ))
            })
        });
        drop(sender);
        let join_result = match thread {
            Some(thread) => thread
                .join()
                .map_err(|_| "observability persistence writer thread panicked".to_string()),
            None => Err("observability persistence writer thread unavailable".to_string()),
        };
        match (shutdown_result, join_result) {
            (Err(error), Err(join_error)) => Err(format!("{error}; {join_error}")),
            (Err(error), _) | (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(())) => Ok(()),
        }
    }

    pub(crate) fn set_close_result(&self, result: Result<(), String>) -> Result<(), String> {
        self.lifecycle
            .state
            .lock()
            .map_err(|error| format!("observability persistence lifecycle poisoned: {error}"))?
            .close_result = Some(result);
        Ok(())
    }
}

pub(crate) fn run_v3_webui_observability_persistence_writer(
    path: PathBuf,
    receiver: mpsc::Receiver<V3WebuiObservabilityPersistenceCommand>,
    writer_alarm: Arc<RwLock<Option<String>>>,
    pending_write_error: Arc<std::sync::Mutex<Option<String>>>,
    history_max_bytes: u64,
) {
    while let Ok(command) = receiver.recv() {
        match command {
            V3WebuiObservabilityPersistenceCommand::Append { row } => {
                if let Err(error) = V3WebuiObservability::append_persisted_row_with_limit(
                    &path,
                    &row,
                    history_max_bytes,
                ) {
                    if let Ok(mut pending_error) = pending_write_error.lock() {
                        if pending_error.is_none() {
                            *pending_error = Some(error.clone());
                        }
                    }
                    set_v3_webui_observability_alarm(
                        &writer_alarm,
                        format!("observability persistence write failed: {error}"),
                    );
                }
            }
            V3WebuiObservabilityPersistenceCommand::Flush(receipt) => {
                let pending_result = pending_write_error
                    .lock()
                    .map_err(|error| {
                        format!("observability persistence write error state poisoned: {error}")
                    })
                    .map(|mut pending| pending.take())
                    .and_then(|pending| pending.map_or(Ok(()), Err));
                if let Err(ref error) = pending_result {
                    set_v3_webui_observability_alarm(&writer_alarm, error.clone());
                }
                let _ = receipt.send(pending_result);
            }
            V3WebuiObservabilityPersistenceCommand::Shutdown(receipt) => {
                let pending_result = pending_write_error
                    .lock()
                    .map_err(|error| {
                        format!("observability persistence write error state poisoned: {error}")
                    })
                    .map(|mut pending| pending.take())
                    .and_then(|pending| pending.map_or(Ok(()), Err));
                if let Err(ref error) = pending_result {
                    set_v3_webui_observability_alarm(&writer_alarm, error.clone());
                }
                let _ = receipt.send(pending_result);
                break;
            }
        }
    }
}

fn set_v3_webui_observability_alarm(alarm: &RwLock<Option<String>>, message: String) {
    if let Ok(mut alarm) = alarm.write() {
        if alarm.is_none() {
            *alarm = Some(message);
        }
    }
}

// Test-only fault injection: a real thread spawn only fails under OS resource
// exhaustion, so tests force the failure to exercise the listener startup path
// without exhausting the process. The flag is thread-local and consumed once, so
// it never leaks into another test's writer.
#[cfg(test)]
thread_local! {
    static V3_WEBUI_FORCE_WRITER_SPAWN_FAILURE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn take_v3_webui_force_writer_spawn_failure() -> bool {
    V3_WEBUI_FORCE_WRITER_SPAWN_FAILURE.with(|flag| flag.replace(false))
}

#[cfg(test)]
thread_local! {
    pub(crate) static V3_WEBUI_TEST_HISTORY_MAX_BYTES: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn take_v3_webui_test_history_max_bytes() -> Option<u64> {
    V3_WEBUI_TEST_HISTORY_MAX_BYTES.with(|limit| limit.take())
}

impl Default for V3WebuiObservability {
    fn default() -> Self {
        Self::new()
    }
}

impl V3WebuiObservability {
    pub(crate) fn new() -> Self {
        Self::with_persistence_path(None)
    }

    pub(crate) fn with_persistence_path(path: Option<std::path::PathBuf>) -> Self {
        let alarm = Arc::new(RwLock::new(None));
        #[cfg(test)]
        let history_limit = take_v3_webui_test_history_max_bytes();
        #[cfg(not(test))]
        let history_limit: Option<u64> = None;
        let persistence_writer = path.as_ref().map(|path| match history_limit {
            #[cfg(test)]
            Some(limit) => V3WebuiObservabilityPersistenceWriter::start_with_limit(
                path.clone(),
                Arc::clone(&alarm),
                limit,
            ),
            _ => V3WebuiObservabilityPersistenceWriter::start(path.clone(), Arc::clone(&alarm)),
        });
        Self {
            inner: Arc::new(std::sync::Mutex::new(V3WebuiObservabilityInner::default())),
            persistence_writer,
            alarm,
        }
    }

    /// Load the persisted request projection without ever blocking listener
    /// startup. The store is Debug surface: legacy rows missing late fields
    /// decode through serde defaults, and any line a strict read or row decode
    /// still rejects is skipped into the alarm instead of failing the load.
    pub(crate) fn load_persisted(path: &std::path::Path) -> Self {
        let handle = Self::with_persistence_path(Some(path.to_path_buf()));
        let report = routecodex_v3_debug::observability_store::v3_webui_observability_read_rows_bounded_lenient(
            path,
            V3_WEBUI_RECENT_REQUEST_CAPACITY,
        );
        let mut skipped = report.skipped;
        match handle.inner.lock() {
            Ok(mut inner) => {
                for value in report.rows {
                    match serde_json::from_value::<V3ObsRequestRow>(value) {
                        Ok(row) => {
                            inner.requests.insert(row.request_key.clone(), row);
                        }
                        Err(error) => {
                            skipped.push(format!(
                                "observability record {} skipped: {error}",
                                path.display()
                            ));
                        }
                    }
                }
            }
            Err(_) => skipped.push("v3 webui observability state is poisoned".to_string()),
        }
        if !skipped.is_empty() {
            set_v3_webui_observability_alarm(
                &handle.alarm,
                format!(
                    "observability load skipped {} undecodable record(s) in {}: {}",
                    skipped.len(),
                    path.display(),
                    skipped.join("; ")
                ),
            );
        }
        handle
    }

    pub(crate) async fn flush_persistence_for_exec(&self) -> Result<(), String> {
        match self.persistence_writer.as_ref() {
            Some(writer) => writer.flush_for_exec().await,
            None => Ok(()),
        }
    }

    pub(crate) async fn close_persistence_async(&self) -> Result<(), String> {
        match self.persistence_writer.as_ref() {
            Some(writer) => writer.close_async().await,
            None => Ok(()),
        }
    }

    #[cfg(test)]
    pub(crate) fn rows(&self) -> Result<BTreeMap<String, V3ObsRequestRow>, String> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "v3 webui observability state is poisoned".to_string())?;
        Ok(inner.requests.clone())
    }

    pub(crate) fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    pub(crate) fn is_request_terminal(&self, request_key: &str) -> bool {
        self.inner.lock().ok().is_some_and(|inner| {
            inner
                .requests
                .get(request_key)
                .is_some_and(|row| row.result.is_some())
        })
    }

    pub(crate) fn record_observed(
        &self,
        event_type: V3ObsEventType,
        request_key: &str,
        scope: V3ObsScope,
        meta: V3ObsRequestMeta,
        observability: &crate::V3RuntimeObservability,
    ) -> Result<u64, String> {
        let now = Self::now_ms();

        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "v3 webui observability state is poisoned".to_string())?;
        let event_type_str = event_type.as_str().to_string();
        let is_terminal = matches!(
            event_type,
            V3ObsEventType::Completed | V3ObsEventType::Failed | V3ObsEventType::Cancelled
        );
        if !is_terminal
            && inner
                .requests
                .get(request_key)
                .is_some_and(|row| row.result.is_some())
        {
            return Err(format!(
                "request {request_key} is already terminal; refusing {} restart",
                event_type_str
            ));
        }
        let terminal_event_after_terminal_row = is_terminal
            && inner
                .requests
                .get(request_key)
                .is_some_and(|row| row.result.is_some());
        let incoming_establishes_completed_terminal =
            event_type == V3ObsEventType::Completed && !terminal_event_after_terminal_row;
        let established_result_is_success = terminal_event_after_terminal_row
            && inner
                .requests
                .get(request_key)
                .is_some_and(|row| row.result.as_deref() == Some("success"));
        // A request terminates once, so a second terminal event must not restart
        // its outcome, duration or counters. It DOES still merge its metadata:
        // several lanes project terminal error truth for one request (the relay
        // lane records the honest absence marker, the direct lane records the real
        // chain), and whichever lands first must not decide what the row says.
        // `merge_v3_obs_error_truth` owns that precedence, and it is monotonic, so
        // a later lane can only strengthen the recorded truth, never weaken it.
        let mut row;
        if terminal_event_after_terminal_row {
            // A request terminates once. A second terminal event must not
            // restart the row's outcome, duration or counters; it only merges
            // metadata, and `merge_v3_obs_error_truth`'s monotonic precedence
            // can only strengthen the recorded truth. Both branches converge
            // on the single persist site below, so "release the mutex before
            // touching the writer" is structurally one site: it cannot be
            // satisfied by one branch while another violates it.
            row = inner.requests.get(request_key).cloned().unwrap_or_default();
            row.request_key = request_key.to_string();
            row.meta =
                merge_v3_obs_request_meta(row.meta, meta, false, established_result_is_success);
            // A terminal replay must not move an ordinary lifecycle row to the
            // front of the bounded startup fold. The durable fact file already
            // owns replay idempotency.
        } else {
            if !inner.requests.contains_key(request_key)
                && inner.requests.len() >= V3_WEBUI_RECENT_REQUEST_CAPACITY
            {
                if let Some(oldest_terminal_key) = inner
                    .requests
                    .iter()
                    .filter(|(_, row)| row.result.is_some())
                    .min_by_key(|(_, row)| row.updated_epoch_ms)
                    .map(|(key, _)| key.clone())
                {
                    inner.requests.remove(&oldest_terminal_key);
                } else {
                    set_v3_webui_observability_alarm(
                        &self.alarm,
                        format!(
                            "observability active request cache reached {} rows",
                            V3_WEBUI_RECENT_REQUEST_CAPACITY
                        ),
                    );
                    return Ok(0);
                }
            }

            row = inner.requests.get(request_key).cloned().unwrap_or_default();
            row.request_key = request_key.to_string();
            row.event_type = event_type_str.clone();
            row.meta = merge_v3_obs_request_meta(
                row.meta,
                meta,
                incoming_establishes_completed_terminal,
                false,
            );
            row.scope.port = scope.port;
            if scope.workdir.is_some() {
                row.scope.workdir = scope.workdir.clone();
            }
            if scope.session.is_some() {
                row.scope.session = scope.session.clone();
            }
            row.updated_epoch_ms = now;
            if row.started_epoch_ms == 0 {
                row.started_epoch_ms = now;
            }
            // maintain attempt/switch counters and terminal result
            match event_type {
                V3ObsEventType::ProviderAttemptFailed => {
                    row.failed_attempts += 1;
                    let attempt_index = row.attempts.max(1);
                    if let Some(truth) = row.meta.observed_error.as_mut() {
                        truth.attempt_index = Some(attempt_index);
                    }
                }
                V3ObsEventType::ProviderSwitched => row.switches += 1,
                V3ObsEventType::Completed => {
                    row.duration_ms = Some(now.saturating_sub(row.started_epoch_ms));
                    row.finished_epoch_ms = Some(now);
                    row.result = Some(
                        if observability
                            .usage
                            .as_ref()
                            .is_some_and(v3_runtime_usage_is_zero_issue)
                        {
                            "issue"
                        } else {
                            "success"
                        }
                        .to_string(),
                    );
                    if let Some(usage) = observability.usage.as_ref() {
                        row.usage = Some(V3ObsUsageSummary {
                            input_tokens: usage.input_tokens,
                            output_tokens: usage.output_tokens,
                            total_tokens: usage.total_tokens,
                            cached_tokens: usage.cached_tokens,
                            cache_read_input_tokens: usage.cache_read_input_tokens,
                            cache_creation_input_tokens: usage.cache_creation_input_tokens,
                        });
                    }
                    row.timing_internal_ms = observability
                        .timing
                        .as_ref()
                        .map(|t| t.internal.as_millis() as u64);
                    row.timing_external_ms = observability
                        .timing
                        .as_ref()
                        .map(|t| t.external.as_millis() as u64);
                    row.servertool = false;
                }
                V3ObsEventType::Failed => {
                    row.duration_ms = Some(now.saturating_sub(row.started_epoch_ms));
                    row.finished_epoch_ms = Some(now);
                    row.result = Some("error".to_string());
                }
                V3ObsEventType::Cancelled => {
                    row.duration_ms = Some(now.saturating_sub(row.started_epoch_ms));
                    row.finished_epoch_ms = Some(now);
                    row.result = Some("cancelled".to_string());
                }
                V3ObsEventType::Started => {}
                _ => {}
            }
            // Controlled artifact reference: resolved only when the debug sample
            // directory for this request actually exists. A missing directory is
            // "no artifact captured", never proof that a stage succeeded, and a
            // path is never fabricated.
            if row.raw_artifact_ref.is_none()
                && matches!(
                    event_type,
                    V3ObsEventType::ProviderAttemptFailed
                        | V3ObsEventType::Completed
                        | V3ObsEventType::Failed
                        | V3ObsEventType::Cancelled
                )
            {
                row.raw_artifact_ref = resolve_v3_obs_raw_artifact_ref(
                    row.scope.port,
                    row.meta.entry_protocol.as_deref(),
                    Some(row.meta.endpoint.as_str()).filter(|value| !value.is_empty()),
                    &row.meta.request_id,
                );
            }
        }
        inner.requests.insert(request_key.to_string(), row.clone());
        drop(inner);
        // A provider switch is a lifecycle control event, not a second failure.
        // The provider_attempt_failed row already carries this attempt's upstream
        // status, category, detail and typed error truth; persisting them again on
        // the switch line makes one failure look like two in request-records.jsonl
        // and in every facet/streak consumer that reads the raw lifecycle lines.
        // The in-memory row keeps its last-failure projection for the live table;
        // only the persisted switch snapshot drops the duplicated failure fields.
        if event_type == V3ObsEventType::ProviderSwitched {
            row.meta.provider_status = None;
            row.meta.error_category = None;
            row.meta.error_detail = None;
            row.meta.observed_error = None;
        }
        if let Some(writer) = self.persistence_writer.as_ref() {
            writer.enqueue(row);
        }
        Ok(1)
    }

    pub(crate) fn append_persisted_row_with_limit(
        path: &std::path::Path,
        row: &V3ObsRequestRow,
        max_history_bytes: u64,
    ) -> Result<(), String> {
        let row = serde_json::to_value(row)
            .map_err(|error| format!("encode observability record failed: {error}"))?;
        routecodex_v3_debug::v3_webui_observability_append_row_with_retention(
            path,
            &row,
            max_history_bytes,
        )
        .map_err(|error| format!("write observability store failed: {error}"))
    }
}
